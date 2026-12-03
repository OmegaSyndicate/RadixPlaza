use scrypto::prelude::*;
use crate::constants::*;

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
/// LP token to `owner_role`. Requires the pool to still be owned by this package (see `instantiate_pair` of
/// either pair blueprint).
///
/// # Arguments
/// * `pool: &Global<TwoResourcePool>` - The pool whose LP token is to be configured.
/// * `symbol: &str` - Symbol for the LP token.
/// * `owner_role: &OwnerRole` - The final owner of the pool and its LP token.
pub fn finalize_pool(pool: &Global<TwoResourcePool>, symbol: &str, owner_role: &OwnerRole) {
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
