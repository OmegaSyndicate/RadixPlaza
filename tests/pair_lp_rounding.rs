//! Regression tests for the TwoResourcePool contribute rounding issue.
//!
//! The native `TwoResourcePool::contribute` mints pool units for the *unrounded* amount of the
//! non-binding token, but only takes that amount rounded down to the token's divisibility. With a
//! low-divisibility, high-value token (BTC, 8 decimals) the missing smallest unit can be worth more
//! than a transaction fee, so repeatedly contributing and then redeeming extracts value from the
//! existing LPs.
//!
//! These tests check the invariant the pair must uphold on every `add_liquidity`: for each token in
//! the pool, the reserve backing one LP unit never decreases, i.e.
//! `reserve_after * supply_before >= reserve_before * supply_after` (evaluated exactly).

use defiplaza::pair::plazapair_test::*;
use defiplaza::stablepair::stablepair_test::*;
use defiplaza::types::*;
use scrypto_test::prelude::*;

mod common;
use common::*;

type PairStateTuple = (
    PairConfig,
    PairState,
    ResourceAddress,
    ResourceAddress,
    u8,
    u8,
    ComponentAddress,
    ComponentAddress,
    PauseState,
);

const CONFIG: PairConfig = PairConfig {
    k_in: Decimal::from_attos(I192::from_digits([500000000000000000, 0, 0])),   // 0.5
    k_out: Decimal::from_attos(I192::from_digits([1000000000000000000, 0, 0])), // 1
    fee: Decimal::from_attos(I192::from_digits([20000000000000000, 0, 0])),     // 0.02
    decay_factor: Decimal::from_attos(I192::from_digits([951200000000000000, 0, 0])), // 0.9512
};

/// A BTC-like token (divisibility 8) as base and an XRD-like token (divisibility 18) as quote.
struct Setup {
    env: DefaultTestEnvironment,
    package: PackageAddress,
    btc: Bucket,
    xrd: Bucket,
}

fn setup() -> Result<Setup, RuntimeError> {
    let mut env = DefaultTestEnvironment::new();
    let package = publish(&mut env)?;
    let btc: Bucket = ResourceBuilder::new_fungible(OwnerRole::None)
        .divisibility(8)
        .mint_initial_supply(1_000, &mut env)?.into();
    let xrd: Bucket = ResourceBuilder::new_fungible(OwnerRole::None)
        .divisibility(18)
        .mint_initial_supply(100_000_000, &mut env)?.into();
    // The whole test runs as one transaction; lift the per-transaction event/substate limits so the attack and
    // fuzz loops can run for many iterations. Auth stays enabled, so the pool manager role is still enforced.
    env.disable_limits_module();
    Ok(Setup { env, package, btc, xrd })
}

/// Abstracts over PlazaPair and PlazaStablePair, which share the liquidity interface.
#[derive(Clone, Copy)]
enum AnyPair {
    Plaza(PlazaPair),
    Stable(PlazaStablePair),
}

impl AnyPair {
    fn add_liquidity(
        &mut self,
        input: Bucket,
        co: Option<Bucket>,
        env: &mut DefaultTestEnvironment,
    ) -> Result<(Bucket, Option<Bucket>), RuntimeError> {
        match self {
            AnyPair::Plaza(p) => p.add_liquidity(input, co, env),
            AnyPair::Stable(p) => p.add_liquidity(input, co, env),
        }
    }

    fn remove_liquidity(
        &mut self,
        lp: Bucket,
        env: &mut DefaultTestEnvironment,
    ) -> Result<(Bucket, Bucket), RuntimeError> {
        match self {
            AnyPair::Plaza(p) => p.remove_liquidity(lp, env),
            AnyPair::Stable(p) => p.remove_liquidity(lp, env),
        }
    }

    fn swap(&mut self, input: Bucket, env: &mut DefaultTestEnvironment) -> Result<(Bucket, Option<Bucket>), RuntimeError> {
        match self {
            AnyPair::Plaza(p) => p.swap(input, env),
            AnyPair::Stable(p) => p.swap(input, env),
        }
    }

    fn state(&self, env: &mut DefaultTestEnvironment) -> PairStateTuple {
        match self {
            AnyPair::Plaza(p) => env.with_component_state::<PairStateTuple, _, _, _>(*p, |s, _| s.clone()),
            AnyPair::Stable(p) => env.with_component_state::<PairStateTuple, _, _, _>(*p, |s, _| s.clone()),
        }
        .expect("Error reading state")
    }

    /// (base_pool, quote_pool)
    fn pools(&self, env: &mut DefaultTestEnvironment) -> (ComponentAddress, ComponentAddress) {
        let (_, _, _, _, _, _, base_pool, quote_pool, _) = self.state(env);
        (base_pool, quote_pool)
    }

    fn shortage(&self, env: &mut DefaultTestEnvironment) -> Shortage {
        self.state(env).1.shortage
    }
}

/// Instantiates a pair with 1 BTC of base liquidity and 100k XRD of quote liquidity, at p0 = 100k for a PlazaPair
/// (a PlazaStablePair is always at p0 = 1, which doesn't matter for the rounding being tested here).
/// Returns the pair and the LP tokens of the initial LPs, which are the ones that must stay whole.
fn instantiate(s: &mut Setup, stable: bool) -> Result<(AnyPair, Bucket, Bucket), RuntimeError> {
    let btc_address = s.btc.resource_address(&mut s.env)?;
    let xrd_address = s.xrd.resource_address(&mut s.env)?;
    let mut pair = if stable {
        AnyPair::Stable(PlazaStablePair::instantiate_pair(
            OwnerRole::None, btc_address, xrd_address, CONFIG, s.package, &mut s.env,
        )?)
    } else {
        AnyPair::Plaza(PlazaPair::instantiate_pair(
            OwnerRole::None, btc_address, xrd_address, CONFIG, dec!(100_000), s.package, &mut s.env,
        )?)
    };
    let (base_lp, _) = pair.add_liquidity(s.btc.take(dec!(1), &mut s.env)?, None, &mut s.env)?;
    let (quote_lp, _) = pair.add_liquidity(s.xrd.take(dec!(100_000), &mut s.env)?, None, &mut s.env)?;
    Ok((pair, base_lp, quote_lp))
}

/// Puts the pair in BaseShortage (BTC taken out of base_pool, XRD surplus deposited there).
fn make_base_shortage(s: &mut Setup, pair: &mut AnyPair) -> Result<(), RuntimeError> {
    let (out, rem) = pair.swap(s.xrd.take(dec!(10_000), &mut s.env)?, &mut s.env)?;
    s.btc.put(out, &mut s.env)?;
    if let Some(r) = rem { s.xrd.put(r, &mut s.env)?; }
    assert!(pair.shortage(&mut s.env) == Shortage::BaseShortage, "Expected BaseShortage");
    Ok(())
}

/// Puts the pair in QuoteShortage (XRD taken out of quote_pool, BTC surplus deposited there).
fn make_quote_shortage(s: &mut Setup, pair: &mut AnyPair) -> Result<(), RuntimeError> {
    let (out, rem) = pair.swap(s.btc.take(dec!(0.1), &mut s.env)?, &mut s.env)?;
    s.xrd.put(out, &mut s.env)?;
    if let Some(r) = rem { s.btc.put(r, &mut s.env)?; }
    assert!(pair.shortage(&mut s.env) == Shortage::QuoteShortage, "Expected QuoteShortage");
    Ok(())
}

#[derive(Debug, Clone)]
struct PoolSnapshot {
    reserves: IndexMap<ResourceAddress, Decimal>,
    supply: Decimal,
}

fn snapshot_lp_address(env: &mut DefaultTestEnvironment, pool: ComponentAddress) -> Result<ResourceAddress, RuntimeError> {
    let lp_address: Option<GlobalAddress> = env.call_module_method_typed(
        pool,
        AttachedModuleId::Metadata,
        METADATA_GET_IDENT,
        &MetadataGetInput { key: "pool_unit".to_owned() },
    ).map(|v: Option<MetadataValue>| match v {
        Some(MetadataValue::GlobalAddress(a)) => Some(a),
        _ => None,
    })?;
    Ok(ResourceAddress::try_from(lp_address.expect("pool_unit metadata missing")).unwrap())
}

fn snapshot(env: &mut DefaultTestEnvironment, pool: ComponentAddress) -> Result<PoolSnapshot, RuntimeError> {
    let reserves: IndexMap<ResourceAddress, Decimal> = env.call_method_typed(pool, "get_vault_amounts", &())?;
    let lp_address = snapshot_lp_address(env, pool)?;
    let supply = ResourceManager(lp_address).total_supply(env)?.unwrap();
    Ok(PoolSnapshot { reserves, supply })
}

/// Exact check (Decimal * Decimal fits exactly in PreciseDecimal's 36 decimals) that the reserves
/// backing one LP unit did not decrease for any token in the pool.
fn assert_lp_not_diluted(before: &PoolSnapshot, after: &PoolSnapshot, context: &str) {
    for (address, r_before) in before.reserves.iter() {
        let r_after = after.reserves[address];
        let lhs = PreciseDecimal::from(r_after) * PreciseDecimal::from(before.supply);
        let rhs = PreciseDecimal::from(*r_before) * PreciseDecimal::from(after.supply);
        assert!(
            lhs >= rhs,
            "{}: LP value diluted for {:?}: reserve {} -> {}, supply {} -> {}",
            context, address, r_before, r_after, before.supply, after.supply
        );
    }
}

/// Wraps add_liquidity with the dilution check.
fn checked_add(
    s: &mut Setup,
    pair: &mut AnyPair,
    pool: ComponentAddress,
    input: Bucket,
    co: Option<Bucket>,
    context: &str,
) -> Result<(Bucket, Option<Bucket>), RuntimeError> {
    let before = snapshot(&mut s.env, pool)?;
    let result = pair.add_liquidity(input, co, &mut s.env)?;
    let after = snapshot(&mut s.env, pool)?;
    if before.supply > Decimal::ZERO {
        assert_lp_not_diluted(&before, &after, context);
    }
    Ok(result)
}

/// Returns a bucket's contents to the matching source bucket.
fn put_back(s: &mut Setup, bucket: Bucket) -> Result<(), RuntimeError> {
    let address = bucket.resource_address(&mut s.env)?;
    if address == s.btc.resource_address(&mut s.env)? {
        s.btc.put(bucket, &mut s.env)
    } else {
        s.xrd.put(bucket, &mut s.env)
    }
}

/// The attack: contribute so that the required BTC is 1.99 satoshi (rounded down to 1 by the pool
/// while LP units are minted for 1.99), many times, then redeem everything. Asserts the attacker
/// never gets back more of either token than they put in, and that existing LPs are never diluted.
fn run_attack(s: &mut Setup, pair: &mut AnyPair, is_quote: bool, iterations: usize) -> Result<(), RuntimeError> {
    let (base_pool, quote_pool) = pair.pools(&mut s.env);
    let pool = if is_quote { quote_pool } else { base_pool };
    let btc_address = s.btc.resource_address(&mut s.env)?;
    let xrd_address = s.xrd.resource_address(&mut s.env)?;

    let btc_start = s.btc.amount(&mut s.env)?;
    let xrd_start = s.xrd.amount(&mut s.env)?;
    let mut lp_total: Option<Bucket> = None;

    for i in 0..iterations {
        let reserves = snapshot(&mut s.env, pool)?.reserves;
        let (r_btc, r_xrd) = (reserves[&btc_address], reserves[&xrd_address]);
        let xrd_amount = (dec!("0.0000000199") * r_xrd / r_btc)
            .checked_round(18, RoundingMode::ToZero).unwrap();
        let btc_amount = dec!("0.00000002");

        let btc = s.btc.take(btc_amount, &mut s.env)?;
        let xrd = s.xrd.take(xrd_amount, &mut s.env)?;
        // The input bucket is the token in shortage, the co-liquidity is the surplus token.
        let (input, co) = if is_quote { (xrd, btc) } else { (btc, xrd) };

        let (lp, change) = checked_add(s, pair, pool, input, Some(co), &format!("attack iteration {}", i))?;
        if let Some(change) = change { put_back(s, change)?; }
        match &lp_total {
            Some(total) => total.put(lp, &mut s.env)?,
            None => lp_total = Some(lp),
        }
    }

    let btc_spent = btc_start - s.btc.amount(&mut s.env)?;
    let xrd_spent = xrd_start - s.xrd.amount(&mut s.env)?;

    let (a, b) = pair.remove_liquidity(lp_total.unwrap(), &mut s.env)?;
    let (btc_back, xrd_back) = if a.resource_address(&mut s.env)? == btc_address {
        (a.amount(&mut s.env)?, b.amount(&mut s.env)?)
    } else {
        (b.amount(&mut s.env)?, a.amount(&mut s.env)?)
    };

    assert!(btc_back <= btc_spent, "Attacker profited in BTC: spent {}, got back {}", btc_spent, btc_back);
    assert!(xrd_back <= xrd_spent, "Attacker profited in XRD: spent {}, got back {}", xrd_spent, xrd_back);
    Ok(())
}

/// Deterministic pseudo-random generator (no external crates in tests).
struct Lcg(u64);
impl Lcg {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        self.0 >> 33
    }
    /// Uniform-ish value in [lo, hi) with `decimals` decimals.
    fn amount(&mut self, lo: u64, hi: u64, decimals: u8) -> Decimal {
        let raw = lo + self.next() % (hi - lo);
        Decimal::from(raw) / Decimal::from(10u64.pow(decimals as u32))
    }
}

/// Random contributions of varying size and co-liquidity ratio (both above and below what the pool
/// needs, so either side can be the binding one), checking the dilution invariant every time.
fn run_fuzz(s: &mut Setup, pair: &mut AnyPair, is_quote: bool, seed: u64, iterations: usize) -> Result<(), RuntimeError> {
    let (base_pool, quote_pool) = pair.pools(&mut s.env);
    let pool = if is_quote { quote_pool } else { base_pool };
    let btc_address = s.btc.resource_address(&mut s.env)?;
    let xrd_address = s.xrd.resource_address(&mut s.env)?;
    let mut rng = Lcg(seed);
    let mut lp_total: Option<Bucket> = None;

    for i in 0..iterations {
        let reserves = snapshot(&mut s.env, pool)?.reserves;
        let (r_btc, r_xrd) = (reserves[&btc_address], reserves[&xrd_address]);

        // BTC between 10 satoshi and 0.01 BTC; XRD between 50% and 200% of what matches it.
        let btc_amount = rng.amount(10, 1_000_000, 8);
        let ratio = rng.amount(500_000_000, 2_000_000_000, 9);
        let xrd_amount = (btc_amount * r_xrd / r_btc * ratio)
            .checked_round(18, RoundingMode::ToZero).unwrap();

        let btc = s.btc.take(btc_amount, &mut s.env)?;
        let xrd = s.xrd.take(xrd_amount, &mut s.env)?;
        let (input, co) = if is_quote { (xrd, btc) } else { (btc, xrd) };

        let (lp, change) = checked_add(s, pair, pool, input, Some(co), &format!("fuzz seed {} iteration {}", seed, i))?;
        if let Some(change) = change { put_back(s, change)?; }
        match &lp_total {
            Some(total) => total.put(lp, &mut s.env)?,
            None => lp_total = Some(lp),
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------------
// PlazaPair
// ---------------------------------------------------------------------------------------------------

#[test]
fn attack_in_base_shortage_is_not_profitable() -> Result<(), RuntimeError> {
    let mut s = setup()?;
    let (mut pair, _, _) = instantiate(&mut s, false)?;
    make_base_shortage(&mut s, &mut pair)?;
    run_attack(&mut s, &mut pair, false, 50)
}

#[test]
fn attack_in_quote_shortage_is_not_profitable() -> Result<(), RuntimeError> {
    let mut s = setup()?;
    let (mut pair, _, _) = instantiate(&mut s, false)?;
    make_quote_shortage(&mut s, &mut pair)?;
    run_attack(&mut s, &mut pair, true, 50)
}

#[test]
fn random_adds_in_base_shortage_never_dilute_lps() -> Result<(), RuntimeError> {
    let mut s = setup()?;
    let (mut pair, _, _) = instantiate(&mut s, false)?;
    make_base_shortage(&mut s, &mut pair)?;
    run_fuzz(&mut s, &mut pair, false, 0xB7C, 60)
}

#[test]
fn random_adds_in_quote_shortage_never_dilute_lps() -> Result<(), RuntimeError> {
    let mut s = setup()?;
    let (mut pair, _, _) = instantiate(&mut s, false)?;
    make_quote_shortage(&mut s, &mut pair)?;
    run_fuzz(&mut s, &mut pair, true, 0x0DD, 60)
}

/// The initial LPs' redeemable amounts must not drop after the attack has run and been unwound.
#[test]
fn initial_lps_keep_their_value_after_attack() -> Result<(), RuntimeError> {
    let mut s = setup()?;
    let (mut pair, base_lp, _) = instantiate(&mut s, false)?;
    make_base_shortage(&mut s, &mut pair)?;
    let (base_pool, _) = pair.pools(&mut s.env);
    let base_lp_amount = base_lp.amount(&mut s.env)?;

    let value_before: IndexMap<ResourceAddress, Decimal> =
        s.env.call_method_typed(base_pool, "get_redemption_value", &(base_lp_amount,))?;
    run_attack(&mut s, &mut pair, false, 50)?;
    let value_after: IndexMap<ResourceAddress, Decimal> =
        s.env.call_method_typed(base_pool, "get_redemption_value", &(base_lp_amount,))?;

    for (address, before) in value_before.iter() {
        assert!(
            value_after[address] >= *before,
            "Initial LP lost value in {:?}: {} -> {}", address, before, value_after[address]
        );
    }
    Ok(())
}

/// Honest contributors pay at most one smallest unit of the rounded token on top of the exact
/// amount, and still receive the LP units the pool computed.
#[test]
fn honest_add_in_shortage_costs_at_most_one_unit_extra() -> Result<(), RuntimeError> {
    let mut s = setup()?;
    let (mut pair, _, _) = instantiate(&mut s, false)?;
    make_base_shortage(&mut s, &mut pair)?;
    let (base_pool, _) = pair.pools(&mut s.env);
    let btc_address = s.btc.resource_address(&mut s.env)?;
    let xrd_address = s.xrd.resource_address(&mut s.env)?;

    let before = snapshot(&mut s.env, base_pool)?;
    let btc = s.btc.take(dec!("0.12345678"), &mut s.env)?;
    let xrd = s.xrd.take(dec!(5_000), &mut s.env)?;
    let (lp, change) = checked_add(&mut s, &mut pair, base_pool, btc, Some(xrd), "honest add")?;
    let after = snapshot(&mut s.env, base_pool)?;
    let minted = lp.amount(&mut s.env)?;
    assert!(minted > Decimal::ZERO);
    assert!(change.is_some(), "Expected XRD change");

    // Exact (unrounded) amounts that correspond to the minted LP units.
    for (address, divisibility) in [(btc_address, 8u8), (xrd_address, 18u8)] {
        let exact = PreciseDecimal::from(before.reserves[&address]) * PreciseDecimal::from(minted)
            / PreciseDecimal::from(before.supply);
        let paid = PreciseDecimal::from(after.reserves[&address] - before.reserves[&address]);
        let unit = PreciseDecimal::from(Decimal::ONE / Decimal::from(10u64.pow(divisibility as u32)));
        // The native pool truncates the minted LP amount at 18 decimals, which by itself can leave up to one
        // atto-LP unit's worth of reserve with the pool. That slack favours the pool and is not ours to remove.
        let one_atto_lp = PreciseDecimal::from(before.reserves[&address]) * PreciseDecimal::from(Decimal::from_attos(I192::ONE))
            / PreciseDecimal::from(before.supply);
        assert!(paid >= exact, "Paid less than the LP units are worth in {:?}", address);
        assert!(
            paid <= exact + unit + one_atto_lp,
            "Paid more than one unit extra in {:?}: {} vs {}", address, paid, exact
        );
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------------
// PlazaStablePair (same add_liquidity code path)
// ---------------------------------------------------------------------------------------------------

#[test]
fn stable_attack_in_base_shortage_is_not_profitable() -> Result<(), RuntimeError> {
    let mut s = setup()?;
    let (mut pair, _, _) = instantiate(&mut s, true)?;
    make_base_shortage(&mut s, &mut pair)?;
    run_attack(&mut s, &mut pair, false, 50)
}

#[test]
fn stable_random_adds_in_quote_shortage_never_dilute_lps() -> Result<(), RuntimeError> {
    let mut s = setup()?;
    let (mut pair, _, _) = instantiate(&mut s, true)?;
    make_quote_shortage(&mut s, &mut pair)?;
    run_fuzz(&mut s, &mut pair, true, 0x57AB1E, 60)
}

// ---------------------------------------------------------------------------------------------------
// New LPs: a deposit must mint at least MIN_LP_MINT LP units (both blueprints)
// ---------------------------------------------------------------------------------------------------
//
// The native pool truncates the LP units it mints to 18 decimals, so a depositor loses less than one smallest LP
// unit. That is only noticeable when one LP unit is backed by far more than one token: when a pool's LP supply has
// been redeemed down to almost nothing and fees have built up behind what is left. Requiring every deposit to mint
// at least 10^-9 LP units, 10^9 smallest units, caps the loss at 10^-9 of the deposit.

/// The pair's `MIN_LP_MINT` (`src/constants.rs`).
const MIN_LP_MINT: Decimal = dec!("0.000000001");

/// Leaves `kept` LP units in the base pool and builds up fees behind them. With quote in shortage, buying BTC takes it
/// from the quote pool's surplus, and the 2% fee is paid into the base pool, which mints nothing for it. Returns the
/// base pool, which then holds about 0.001 BTC for `kept` LP units.
fn base_pool_with_fees_behind(
    s: &mut Setup,
    pair: &mut AnyPair,
    base_lp: Bucket,
    kept: Decimal,
    stable: bool,
) -> Result<ComponentAddress, RuntimeError> {
    make_quote_shortage(s, pair)?;
    let redeemed = base_lp.take(base_lp.amount(&mut s.env)? - kept, &mut s.env)?;
    let (main, other) = pair.remove_liquidity(redeemed, &mut s.env)?;
    put_back(s, main)?;
    put_back(s, other)?;

    let spend = if stable { dec!("0.05") } else { dec!(5_000) };
    let (out, remainder) = pair.swap(s.xrd.take(spend, &mut s.env)?, &mut s.env)?;
    put_back(s, out)?;
    if let Some(remainder) = remainder { put_back(s, remainder)?; }
    assert!(pair.shortage(&mut s.env) == Shortage::QuoteShortage, "Expected QuoteShortage");

    let (base_pool, _) = pair.pools(&mut s.env);
    let pool = snapshot(&mut s.env, base_pool)?;
    let btc_address = s.btc.resource_address(&mut s.env)?;
    assert_eq!(pool.supply, kept);
    assert!(pool.reserves[&btc_address] > dec!("0.0009"), "base pool reserves: {:?}", pool.reserves);
    Ok(base_pool)
}

/// A deposit whose exact LP amount is about 1.5 smallest units. The native pool would mint 1, leaving about a fifth of
/// the deposit to the LP units already in the pool; the pair rejects it instead.
fn deposit_rounded_to_few_lp_units_is_rejected(stable: bool) -> Result<(), RuntimeError> {
    let mut s = setup()?;
    let (mut pair, base_lp, _) = instantiate(&mut s, stable)?;
    let base_pool = base_pool_with_fees_behind(&mut s, &mut pair, base_lp, Decimal::from_attos(I192::from(2)), stable)?;
    let btc_address = s.btc.resource_address(&mut s.env)?;
    let reserve = snapshot(&mut s.env, base_pool)?.reserves[&btc_address];

    let amount = (reserve * dec!("0.75")).checked_round(8, RoundingMode::ToZero).unwrap();
    let result = pair.add_liquidity(s.btc.take(amount, &mut s.env)?, None, &mut s.env);
    assert_panics_with(result, "Deposit too small for this pool");
    Ok(())
}

/// A deposit whose exact LP amount is about 1.5 times the minimum goes through, and its LP units are worth what it
/// put in, less at most 10^-9 of it. The LPs already in the pool are not diluted either.
fn deposit_above_the_minimum_loses_at_most_the_bound(stable: bool) -> Result<(), RuntimeError> {
    let mut s = setup()?;
    let (mut pair, base_lp, _) = instantiate(&mut s, stable)?;
    let kept = dec!("0.000000000001");
    let base_pool = base_pool_with_fees_behind(&mut s, &mut pair, base_lp, kept, stable)?;
    let btc_address = s.btc.resource_address(&mut s.env)?;
    let reserve = snapshot(&mut s.env, base_pool)?.reserves[&btc_address];

    let amount = (MIN_LP_MINT * dec!("1.5") / kept * reserve).checked_round(8, RoundingMode::ToZero).unwrap();
    let input = s.btc.take(amount, &mut s.env)?;
    let (lp, change) = checked_add(&mut s, &mut pair, base_pool, input, None, "deposit above the minimum")?;
    assert!(change.is_none(), "Unexpected change");
    let minted = lp.amount(&mut s.env)?;
    assert!(minted >= MIN_LP_MINT, "minted {}", minted);

    let after = snapshot(&mut s.env, base_pool)?;
    let value = PreciseDecimal::from(minted) * PreciseDecimal::from(after.reserves[&btc_address])
        / PreciseDecimal::from(after.supply);
    let deposited = PreciseDecimal::from(amount);
    assert!(value <= deposited, "LP units worth {} for a deposit of {}", value, deposited);
    assert!(
        deposited - value <= deposited * PreciseDecimal::from(MIN_LP_MINT),
        "Lost {} of a deposit of {}", deposited - value, deposited
    );
    Ok(())
}

/// The first deposit into an empty pool mints as many LP units as tokens, so it has to bring at least the minimum.
fn first_deposit_below_the_minimum_is_rejected(stable: bool) -> Result<(), RuntimeError> {
    let mut s = setup()?;
    let btc_address = s.btc.resource_address(&mut s.env)?;
    let xrd_address = s.xrd.resource_address(&mut s.env)?;
    let mut pair = match stable {
        true => AnyPair::Stable(PlazaStablePair::instantiate_pair(OwnerRole::None, btc_address, xrd_address, CONFIG, s.package, &mut s.env)?),
        false => AnyPair::Plaza(PlazaPair::instantiate_pair(OwnerRole::None, btc_address, xrd_address, CONFIG, dec!(100_000), s.package, &mut s.env)?),
    };

    // Exactly the minimum is fine
    let (lp, _) = pair.add_liquidity(s.xrd.take(MIN_LP_MINT, &mut s.env)?, None, &mut s.env)?;
    assert_eq!(lp.amount(&mut s.env)?, MIN_LP_MINT);
    let (main, other) = pair.remove_liquidity(lp, &mut s.env)?;
    put_back(&mut s, main)?;
    put_back(&mut s, other)?;

    let result = pair.add_liquidity(s.xrd.take(MIN_LP_MINT / dec!(10), &mut s.env)?, None, &mut s.env);
    assert_panics_with(result, "Deposit too small for this pool");
    Ok(())
}

#[test]
fn plaza_deposit_rounded_to_few_lp_units_is_rejected() -> Result<(), RuntimeError> {
    deposit_rounded_to_few_lp_units_is_rejected(false)
}

#[test]
fn stable_deposit_rounded_to_few_lp_units_is_rejected() -> Result<(), RuntimeError> {
    deposit_rounded_to_few_lp_units_is_rejected(true)
}

#[test]
fn plaza_deposit_above_the_minimum_loses_at_most_the_bound() -> Result<(), RuntimeError> {
    deposit_above_the_minimum_loses_at_most_the_bound(false)
}

#[test]
fn stable_deposit_above_the_minimum_loses_at_most_the_bound() -> Result<(), RuntimeError> {
    deposit_above_the_minimum_loses_at_most_the_bound(true)
}

#[test]
fn plaza_first_deposit_below_the_minimum_is_rejected() -> Result<(), RuntimeError> {
    first_deposit_below_the_minimum_is_rejected(false)
}

#[test]
fn stable_first_deposit_below_the_minimum_is_rejected() -> Result<(), RuntimeError> {
    first_deposit_below_the_minimum_is_rejected(true)
}
