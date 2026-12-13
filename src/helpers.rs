//! Code shared by `PlazaPair` and `PlazaStablePair`: everything except the pricing in their `quote` methods.
//!
//! Both blueprints keep their fields flat and pass the ones a helper needs, so the shared code doesn't change the
//! components' state layout.

use scrypto::prelude::*;
use crate::constants::*;
use crate::events::*;
use crate::types::*;

/// Asserts that `config` is in range for a pair whose `k_in` may go down to `min_k_in`.
pub fn validate_config(config: &PairConfig, min_k_in: Decimal) {
    assert!(config.k_in >= min_k_in, "Invalid k_in value");
    assert!(config.k_out > config.k_in, "k_out should be larger than k_in");
    validate_fee(config.fee);
    assert!(config.decay_factor >= ZERO && config.decay_factor < ONE, "Invalid decay factor");
}

/// Asserts that `fee` is a valid trading fee fraction: at least zero and below `ONE_TENTH`.
pub fn validate_fee(fee: Decimal) {
    assert!(fee >= ZERO && fee < ONE_TENTH, "Invalid fee level");
}

/// Sets the trading fee in `config` to `new_fee` and emits a `FeeUpdatedEvent`.
///
/// # Panics
/// If `new_fee` is negative or not below `ONE_TENTH`.
pub fn update_fee(config: &mut PairConfig, new_fee: Decimal) {
    validate_fee(new_fee);
    Runtime::emit_event(FeeUpdatedEvent { old_fee: config.fee, new_fee });
    config.fee = new_fee;
}

/// Emits a `PauseUpdatedEvent` with the pause state `paused`, after a pause or unpause. These are idempotent: setting
/// a flag that is already set is allowed, and emits the event all the same.
pub fn emit_pause_event(paused: &PauseState) {
    Runtime::emit_event(PauseUpdatedEvent { swaps_paused: paused.swaps, deposits_paused: paused.deposits });
}

/// Asserts that swaps are not paused.
pub fn assert_swaps_open(paused: &PauseState) {
    assert!(!paused.swaps, "Swaps are paused");
}

/// Asserts that deposits are not paused.
pub fn assert_deposits_open(paused: &PauseState) {
    assert!(!paused.deposits, "Deposits are paused");
}

/// The component metadata of a pair: a name built from the token symbols, a description, tags and links. All entries
/// are updatable, and the metadata roles fall back to the owner, so the owner can change them and add more (notably
/// `dapp_definition`, which has to point at the dApp definition account of the network the pair is deployed on).
pub fn pair_metadata(
    base_address: ResourceAddress,
    quote_address: ResourceAddress,
    kind: &str,
    description: &str,
) -> ModuleConfig<MetadataInit> {
    let name = match (token_symbol(base_address), token_symbol(quote_address)) {
        (Some(base), Some(quote)) => format!("DefiPlaza {}/{} {}", base, quote, kind),
        _ => format!("DefiPlaza {}", kind),
    };
    metadata! {
        init {
            "name" => name, updatable;
            "description" => description.to_owned(), updatable;
            "tags" => vec!["defiplaza".to_owned(), "dex".to_owned(), "amm".to_owned()], updatable;
            "info_url" => Url::of(PAIR_INFO_URL), updatable;
            "icon_url" => Url::of(LP_ICON_URL), updatable;
        }
    }
}

/// The `symbol` metadata of a token, if it has one.
fn token_symbol(address: ResourceAddress) -> Option<String> {
    ResourceManager::from(address).get_metadata::<_, String>("symbol").ok().flatten()
}

/// The initial role assignment of a pair: no guardian until the owner sets one with `SET_ROLE`.
pub fn pair_roles() -> RoleAssignmentInit {
    let mut roles = RoleAssignmentInit::new();
    roles.define_role(GUARDIAN_ROLE, rule!(deny_all));
    roles
}

/// Reads the divisibility of the base and quote tokens and asserts that both are at least 6.
pub fn token_divisibilities(base_address: ResourceAddress, quote_address: ResourceAddress) -> (u8, u8) {
    let base_divisibility = ResourceManager::from(base_address).resource_type().divisibility().unwrap();
    let quote_divisibility = ResourceManager::from(quote_address).resource_type().divisibility().unwrap();
    assert!(base_divisibility >= 6, "Bad base divisibility");
    assert!(quote_divisibility >= 6, "Bad quote divisibility");
    (base_divisibility, quote_divisibility)
}

/// Creates the base and quote pools of a pair, managed by the pair component at `component_address`, and hands their
/// ownership (and that of their LP tokens) to `owner_role`.
///
/// The order of the resources is load-bearing: each pool's own token comes first (see `pool_reserves`).
pub fn create_pools(
    component_address: ComponentAddress,
    base_address: ResourceAddress,
    quote_address: ResourceAddress,
    owner_role: &OwnerRole,
) -> (Global<TwoResourcePool>, Global<TwoResourcePool>) {
    let access_rule = rule!(require(NonFungibleGlobalId::global_caller_badge(component_address)));

    // The pools (and their LP tokens) are created with a temporary owner that only this package can satisfy, so
    // `finalize_pool` can set the LP token metadata before handing ownership to `owner_role`.
    let temp_owner_role = OwnerRole::Updatable(rule!(require(
        NonFungibleGlobalId::package_of_direct_caller_badge(Runtime::package_address())
    )));
    let base_pool = Blueprint::<TwoResourcePool>::instantiate(
        temp_owner_role.clone(),
        access_rule.clone(),
        (base_address, quote_address),
        None,
    );
    let quote_pool = Blueprint::<TwoResourcePool>::instantiate(
        temp_owner_role,
        access_rule,
        (quote_address, base_address),
        None,
    );
    finalize_pool(&base_pool, "BASELP", owner_role);
    finalize_pool(&quote_pool, "QUOTELP", owner_role);

    (base_pool, quote_pool)
}

/// Adds the tokens in `input_bucket` to `pool`, their own pool, in return for its LP tokens.
///
/// If that token is in shortage, the pool also holds counter tokens and the liquidity has to be added in the same
/// ratio: `co_liquidity_bucket` must then hold the counter tokens. If the pool is empty instead, the shortage is void
/// and `state` is reset to equilibrium at its current reference price. Emits an `AddLiquidityEvent`.
///
/// Returns the LP tokens and the part of the input that was not needed, if any.
pub fn add_liquidity_to_pool(
    state: &mut PairState,
    pool: &mut Global<TwoResourcePool>,
    input_bucket: Bucket,
    co_liquidity_bucket: Option<Bucket>,
    counter_address: ResourceAddress,
    is_quote: bool,
) -> (Bucket, Option<Bucket>) {
    let input_amount = input_bucket.amount();
    let in_shortage = state.in_shortage(is_quote);
    let pool_is_empty = pool_reserves(pool).0 == ZERO;

    // An empty pool can't be in shortage. Otherwise, a pool in shortage needs co-liquidity. This is the only case
    // where the native pool rounds a contribution down; `contribute_to_pool` makes up the difference.
    if pool_is_empty && in_shortage {
        *state = PairState::equilibrium(state.p0, state.last_outgoing);
    }
    let co_liquidity = match in_shortage && !pool_is_empty {
        true => co_liquidity_bucket.expect("In shortage: co-liquidity required."),
        false => Bucket::new(counter_address),
    };
    let (lp_bucket, remainder) = contribute_to_pool(pool, (input_bucket, co_liquidity));

    let lp_amount = lp_bucket.amount();
    Runtime::emit_event(AddLiquidityEvent{is_quote, token_amount: input_amount, lp_amount});

    (lp_bucket.into(), remainder.map(Into::into))
}

/// Redeems the LP tokens in `lp_bucket` from `pool`, the base pool (`is_quote` false) or the quote pool (true).
/// Emits a `RemoveLiquidityEvent`.
///
/// Returns the pool's own tokens and the counter tokens it held in their place.
pub fn remove_liquidity_from_pool(
    pool: &mut Global<TwoResourcePool>,
    lp_bucket: Bucket,
    is_quote: bool,
) -> (Bucket, Bucket) {
    let lp_amount = lp_bucket.amount();
    let (main_bucket, other_bucket) = pool.redeem(lp_bucket.as_fungible());

    let (main_amount, other_amount) = (main_bucket.amount(), other_bucket.amount());
    Runtime::emit_event(RemoveLiquidityEvent{is_quote, main_amount, other_amount, lp_amount});

    (main_bucket.into(), other_bucket.into())
}

/// Emits the `SwapEvent` of a trade of `input_amount` for `output_amount`, signed from the pair's point of view.
pub fn emit_swap_event(input_amount: Decimal, output_amount: Decimal, input_is_quote: bool) {
    let (base_amount, quote_amount) = match input_is_quote {
        true => (-output_amount, input_amount),
        false => (input_amount, -output_amount),
    };
    Runtime::emit_event(SwapEvent{base_amount, quote_amount});
}

/// Moves the amounts of a `TradeAllocation` between the trader and the pools: each pool takes its share of the input
/// from `input_bucket` and pays out its share of the output, which is returned in a new bucket of `output_address`.
pub fn apply_allocation(
    base_pool: &mut Global<TwoResourcePool>,
    quote_pool: &mut Global<TwoResourcePool>,
    input_bucket: &mut Bucket,
    allocation: &TradeAllocation,
    input_is_quote: bool,
    output_address: ResourceAddress,
) -> Bucket {
    let ((base_in, quote_in), (base_out, quote_out)) = match input_is_quote {
        true => (
            (allocation.base_quote, allocation.quote_quote),
            (allocation.base_base, allocation.quote_base),
        ),
        false => (
            (allocation.base_base, allocation.quote_base),
            (allocation.base_quote, allocation.quote_quote),
        ),
    };

    deposit_to_pool(base_pool, input_bucket, base_in);
    deposit_to_pool(quote_pool, input_bucket, quote_in);

    let mut output_bucket = Bucket::new(output_address);
    withdraw_from_pool(base_pool, &mut output_bucket, base_out);
    withdraw_from_pool(quote_pool, &mut output_bucket, quote_out);
    output_bucket
}

/// Carries out `quote` for `input_bucket`: deposits and withdraws the allocated amounts, deposits the fee into the
/// output token's pool, stores the quoted state and returns the output. The quote already accounts for everything
/// this does, so the output and the state match it exactly.
///
/// # Panics
/// If the output doesn't match the quote, which would mean `quote` allocated inconsistently.
pub fn apply_quote(
    state: &mut PairState,
    base_pool: &mut Global<TwoResourcePool>,
    quote_pool: &mut Global<TwoResourcePool>,
    input_bucket: &mut Bucket,
    quote: &Quote,
    input_is_quote: bool,
    output_address: ResourceAddress,
) -> Bucket {
    let mut output_bucket = apply_allocation(base_pool, quote_pool, input_bucket, &quote.allocation, input_is_quote, output_address);
    let fee_pool = match input_is_quote {
        true => base_pool,
        false => quote_pool,
    };
    deposit_to_pool(fee_pool, &mut output_bucket, quote.fee);
    *state = quote.state;
    assert!(output_bucket.amount() == quote.output, "Something doesn't add up");
    output_bucket
}

/// The state after `amount` tokens are donated to their own pool, whose primary reserves are `actual`. If that token is
/// in shortage, the donation adds to the target as well as to the actual reserves, which raises the target ratio;
/// otherwise the state doesn't change.
pub fn state_after_donation(state: PairState, donation_is_quote: bool, actual: Decimal, amount: Decimal) -> PairState {
    let mut state = state;
    if amount > ZERO && state.in_shortage(donation_is_quote) {
        let new_target = state.target_ratio * actual + amount;
        state.target_ratio = new_target / (actual + amount);
    }
    state
}

/// The state after a trade's `fee` is donated to the output token's pool: `state` is the state after the trade
/// itself, and `allocation` what the trade pays out of each pool, so the pool's reserves are read as they will be
/// once the trade is applied.
pub fn state_after_fee(
    state: PairState,
    base_pool: &Global<TwoResourcePool>,
    quote_pool: &Global<TwoResourcePool>,
    allocation: &TradeAllocation,
    input_is_quote: bool,
    fee: Decimal,
) -> PairState {
    let (pool, paid_out) = match input_is_quote {
        true => (base_pool, allocation.base_base),
        false => (quote_pool, allocation.quote_quote),
    };
    let actual = pool_reserves(pool).0 - paid_out;
    state_after_donation(state, !input_is_quote, actual, fee)
}

/// Deposits the tokens in `donation_bucket` into `pool`, their own pool, to the benefit of its liquidity providers,
/// and updates `state` as `state_after_donation` describes.
///
/// # Panics
/// If `donation_bucket` doesn't hold `token_address`, the pool's own token.
pub fn donate_to_own_pool(
    state: &mut PairState,
    pool: &mut Global<TwoResourcePool>,
    token_address: ResourceAddress,
    donation_bucket: Bucket,
    donation_is_quote: bool,
) {
    assert!(donation_bucket.resource_address() == token_address, "Wrong token");
    let actual = pool_reserves(pool).0;
    *state = state_after_donation(*state, donation_is_quote, actual, donation_bucket.amount());
    pool.protected_deposit(donation_bucket.as_fungible());
}

/// Applied to the result of a `quote`: if the trade would take input but pay nothing out, net of the fee, it is
/// replaced by a full refund. The whole input comes back as remainder, without fee or allocation, and the pair keeps
/// `state`, its state before the quote. Without this a dust input whose output rounds to zero (or to the fee) would
/// be kept by the pools. A quote that traded nothing, for lack of liquidity in the outgoing direction, is returned
/// unchanged.
pub fn refund_without_output(input_amount: Decimal, state: PairState, quote: Quote) -> Quote {
    match quote.output == ZERO && quote.remainder < input_amount {
        true => Quote {
            output: ZERO,
            remainder: input_amount,
            fee: ZERO,
            allocation: TradeAllocation { base_base: ZERO, base_quote: ZERO, quote_base: ZERO, quote_quote: ZERO },
            state,
        },
        false => quote,
    }
}

/// Returns `bucket` if it holds anything, and drops it otherwise.
pub fn non_empty(bucket: Bucket) -> Option<Bucket> {
    match bucket.is_empty() {
        true => {
            bucket.drop_empty();
            None
        },
        false => Some(bucket),
    }
}

/// Rounds an amount entering a pool, in favour of the pool.
pub fn round_in(amount: Decimal, divisibility: u8) -> Decimal {
    amount.checked_round(divisibility, RoundingMode::AwayFromZero).unwrap()
}

/// Rounds an amount leaving a pool, in favour of the pool.
pub fn round_out(amount: Decimal, divisibility: u8) -> Decimal {
    amount.checked_round(divisibility, RoundingMode::ToZero).unwrap()
}

/// The weight of the old value in the price filter at time `now`: `decay_factor` to the power of the whole minutes
/// since `last_outgoing`.
pub fn filter_factor(decay_factor: Decimal, last_outgoing: i64, now: i64) -> Decimal {
    let minutes = (now - last_outgoing).max(0) / 60;
    Decimal::checked_powi(&decay_factor, minutes).unwrap()
}

/// Helper function `deposit_to_pool` enables a deposit transaction to occur from a `bucket` to the `pool`. The
/// deposit is only carried out if the `amount` exceeds zero. 
///
/// Arguments:
/// * `pool`: The global of type `TwoResourcePool`, where the deposit will be placed.
/// * `bucket`: The user's bucket, the source of the deposit.
/// * `amount`: The quantity to be transferred from `bucket` to `pool`.
///
/// The deposit operation will only take place if the `amount` is strictly positive.
pub fn deposit_to_pool(pool: &mut Global<TwoResourcePool>, bucket: &mut Bucket, amount: Decimal) {
    if amount > ZERO {
        pool.protected_deposit(bucket.take(amount).as_fungible());
    }
}

/// Helper function `withdraw_from_pool` enables a withdrawal operation from a `pool` to a `bucket`. The withdrawal is 
/// only conducted if the specified `amount` is greater than zero.
///
/// Arguments:
/// * `pool`: The global of type `TwoResourcePool` from which the withdrawal is executed.
/// * `bucket`: The user's bucket where the withdrawn tokens will be placed.
/// * `amount`: The quantity of tokens to be withdrawn from `pool` to `bucket`.
///
/// A withdrawal operation will only be performed if the `amount` is strictly positive.
pub fn withdraw_from_pool(pool: &mut Global<TwoResourcePool>, bucket: &mut Bucket, amount: Decimal) {
    let address = bucket.resource_address();
    if amount > ZERO {
        bucket.put(pool.protected_withdraw(address, amount, WithdrawStrategy::Rounded(RoundingMode::ToZero)).into());
    }
}

/// Sets the LP token metadata of a freshly instantiated pool and hands ownership of both the pool and its
/// LP token to `owner_role`. Requires the pool to still be owned by this package (see `create_pools`).
///
/// # Arguments
/// * `pool: &Global<TwoResourcePool>` - The pool whose LP token is to be configured.
/// * `symbol: &str` - Symbol for the LP token.
/// * `owner_role: &OwnerRole` - The final owner of the pool and its LP token.
fn finalize_pool(pool: &Global<TwoResourcePool>, symbol: &str, owner_role: &OwnerRole) {
    let lp_address: GlobalAddress = pool.get_metadata("pool_unit")
        .expect("Invalid pool_unit metadata")
        .expect("Missing pool_unit metadata");
    let lp_manager = ResourceManager::from(
        ResourceAddress::try_from(lp_address).expect("pool_unit is not a resource")
    );
    lp_manager.set_metadata("symbol", symbol.to_owned());
    lp_manager.set_metadata("icon_url", Url::of(LP_ICON_URL));

    // Replicate the semantics of `OwnerRole` on both the pool and the LP token. Locking requires the new owner
    // rule to be satisfied, so `Fixed(rule)` needs `rule` present (e.g. a calling component's global caller badge).
    // `None` is not locked (deny_all can never be satisfied), but an owner-updatable deny_all owner is
    // equivalent: nobody can ever change it.
    let (rule, locked) = match owner_role {
        OwnerRole::None => (rule!(deny_all), false),
        OwnerRole::Fixed(rule) => (rule.clone(), true),
        OwnerRole::Updatable(rule) => (rule.clone(), false),
    };
    lp_manager.set_owner_role(rule.clone());
    pool.set_owner_role(rule);
    if locked {
        lp_manager.lock_owner_role();
        pool.lock_owner_role();
    }
}

/// Reads the reserves of `pool` as `(primary, counter)`: the pool's own token at index 0 and the other token of the
/// pair, held in place of primary tokens that were traded away, at index 1.
pub fn pool_reserves(pool: &Global<TwoResourcePool>) -> (Decimal, Decimal) {
    let reserves = pool.get_vault_amounts();
    let primary = *reserves.get_index(0).map(|(_addr, amount)| amount).unwrap();
    let counter = *reserves.get_index(1).map(|(_addr, amount)| amount).unwrap();
    (primary, counter)
}

/// Contributes `buckets` to `pool` and guarantees that the contribution never dilutes the LPs already in it.
///
/// The native `TwoResourcePool::contribute` computes the pool units to mint from the *unrounded* amount of the
/// non-binding resource, but then takes that amount rounded *down* to the resource's divisibility. Each call can
/// therefore leave the pool short of up to one smallest unit of that resource while minting LP units for it. For a
/// low-divisibility, high-value token (e.g. BTC at 8 decimals) that unit is worth more than a transaction fee, so
/// contributing and redeeming in a loop would drain value from existing LPs.
///
/// After the native contribution, this tops up any shortfall from the contributor's change, i.e. it rounds the
/// amounts entering the pool up instead of down. The change bucket is always in the resource that was rounded down
/// and holds at least one smallest unit of it, so the top-up can always be paid. It then asserts, for every resource
/// in the pool, that the reserve backing each LP unit did not decrease:
///
/// `reserve_after * supply_before >= reserve_before * supply_after`
///
/// If that cannot be met the transaction aborts, so existing LPs are protected either way.
///
/// Arguments:
/// * `pool`: The pool to contribute to. This component must hold its pool manager role.
/// * `buckets`: The two buckets to contribute, as passed to `TwoResourcePool::contribute`.
///
/// Returns the minted LP units and the change, if any is left.
pub fn contribute_to_pool(
    pool: &mut Global<TwoResourcePool>,
    buckets: (Bucket, Bucket),
) -> (FungibleBucket, Option<FungibleBucket>) {
    let reserves_before = pool.get_vault_amounts();
    let (lp_bucket, mut change) = pool.contribute((buckets.0.as_fungible(), buckets.1.as_fungible()));

    let minted = lp_bucket.amount();
    let supply_after = ResourceManager::from(lp_bucket.resource_address())
        .total_supply()
        .expect("Pool unit supply is always tracked");
    let supply_before = supply_after - minted;

    // Without pre-existing LP units there is nobody to dilute (new or fully redeemed pool).
    if supply_before == ZERO {
        return (lp_bucket, change);
    }

    let reserves_after = pool.get_vault_amounts();
    for (address, reserve_before) in reserves_before.iter() {
        let mut reserve = *reserves_after.get(address).unwrap();

        if !lp_backing_preserved(*reserve_before, reserve, supply_before, supply_after) {
            let divisibility = ResourceManager::from(*address).resource_type().divisibility().unwrap();
            let required = required_reserve(*reserve_before, supply_before, supply_after, divisibility);
            let source = change
                .as_mut()
                .filter(|bucket| bucket.resource_address() == *address)
                .expect("Contribution does not cover the LP units minted");
            pool.protected_deposit(source.take(required - reserve));
            reserve = *pool.get_vault_amounts().get(address).unwrap();
        }

        assert!(
            lp_backing_preserved(*reserve_before, reserve, supply_before, supply_after),
            "Contribution would dilute existing LPs"
        );
    }

    let change = change.and_then(|bucket| {
        if bucket.is_empty() {
            bucket.drop_empty();
            None
        } else {
            Some(bucket)
        }
    });

    (lp_bucket, change)
}

/// Exact check that `reserve_after / supply_after >= reserve_before / supply_before`. A product of two `Decimal`s
/// (18 decimals each) fits exactly in a `PreciseDecimal` (36 decimals), so no rounding is involved.
fn lp_backing_preserved(reserve_before: Decimal, reserve_after: Decimal, supply_before: Decimal, supply_after: Decimal) -> bool {
    let lhs = PreciseDecimal::from(reserve_after)
        .checked_mul(PreciseDecimal::from(supply_before))
        .expect("Overflow in LP backing check");
    let rhs = PreciseDecimal::from(reserve_before)
        .checked_mul(PreciseDecimal::from(supply_after))
        .expect("Overflow in LP backing check");
    lhs >= rhs
}

/// The smallest reserve, at the resource's `divisibility`, that keeps the backing of each LP unit at least what it
/// was before the contribution: `reserve_before * supply_after / supply_before`, rounded up.
fn required_reserve(reserve_before: Decimal, supply_before: Decimal, supply_after: Decimal, divisibility: u8) -> Decimal {
    let required = PreciseDecimal::from(reserve_before)
        .checked_mul(PreciseDecimal::from(supply_after))
        .and_then(|value| value.checked_div(PreciseDecimal::from(supply_before)))
        .and_then(|value| value.checked_round(divisibility, RoundingMode::ToPositiveInfinity))
        .and_then(|value| Decimal::try_from(value).ok())
        .expect("Overflow computing required reserve");

    // The division above truncates at 36 decimals. If the true value lay just above a divisibility step, the
    // rounded-up result can fall one step short: add that step back.
    match lp_backing_preserved(reserve_before, required, supply_before, supply_after) {
        true => required,
        false => required + Decimal::ONE / Decimal::from(10u64.pow(divisibility as u32)),
    }
}
