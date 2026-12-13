use defiplaza::pair::plazapair_test::*;
use defiplaza::types::*;
use scrypto_test::prelude::*;
use std::sync::OnceLock;

// Precision of the reference price refit of a `PlazaPair` near equilibrium.
//
// The pair re-derives its shortfall from the stored `target_ratio`, which has 18 decimals. When a trade's output is
// small next to the reserves, the ratio can only record it to the nearest atto, and the fee donation rounds it again.
// A refit of `surplus / shortfall` against such a coarse shortfall would move the reference price far more than the
// trade justifies. `quote` therefore keeps the stored reference price while the recorded shortfall is below
// `MIN_FIT_SHORTFALL` of the reserves, and clamps a refit to the prices traded since leaving equilibrium.
//
// These tests check that very small trades, and sequences of them, leave the reference price and later quotes where
// a high-precision calculation would put them. The pairs start at the market price of 1 with a single trader, so the
// trader's net result at that price shows whether the pair kept pricing correctly.

const ZERO: Decimal = Decimal::zero();
const ONE: Decimal = Decimal::one();
const LIQUIDITY: Decimal = dec!(1_000_000);

fn package_code() -> &'static (Vec<u8>, PackageDefinition) {
    static CODE: OnceLock<(Vec<u8>, PackageDefinition)> = OnceLock::new();
    CODE.get_or_init(|| PackageFactory::compile(this_package!(), CompileProfile::Fast))
}

struct Ctx {
    env: DefaultTestEnvironment,
    pair: PlazaPair,
    base: Bucket,
    quote: Bucket,
    now: i64,
}

impl Ctx {
    /// A pair with the default volatile curve (k_in = 1, k_out = 2, decay 0.9995), 18-decimal tokens and
    /// `liquidity` / `liquidity` at price 1.
    fn new(fee: Decimal, liquidity: Decimal) -> Result<Self, RuntimeError> {
        let mut env = DefaultTestEnvironment::new();
        env.disable_limits_module();
        let (code, definition) = package_code().clone();
        let package = PackageFactory::publish_advanced(
            OwnerRole::None, definition, code, Default::default(), None, &mut env,
        )?;

        let supply = liquidity * dec!(10);
        let base: Bucket = ResourceBuilder::new_fungible(OwnerRole::None)
            .divisibility(18)
            .mint_initial_supply(supply, &mut env)?.into();
        let quote: Bucket = ResourceBuilder::new_fungible(OwnerRole::None)
            .divisibility(18)
            .mint_initial_supply(supply, &mut env)?.into();
        let base_address = base.resource_address(&mut env)?;
        let quote_address = quote.resource_address(&mut env)?;

        let now = (env.get_current_time().seconds_since_unix_epoch / 60 + 1) * 60;
        env.set_current_time(Instant::new(now));

        let config = PairConfig { k_in: dec!(1), k_out: dec!(2), fee, decay_factor: dec!("0.9995") };
        let mut pair = PlazaPair::instantiate_pair(
            OwnerRole::None, base_address, quote_address, config, ONE, package, &mut env,
        )?;
        let _ = pair.add_liquidity(base.take(liquidity, &mut env)?, None, &mut env)?;
        let _ = pair.add_liquidity(quote.take(liquidity, &mut env)?, None, &mut env)?;

        Ok(Ctx { env, pair, base, quote, now })
    }

    fn advance(&mut self, seconds: i64) {
        self.now += seconds;
        self.env.set_current_time(Instant::new(self.now));
    }

    fn state(&mut self) -> Result<PairState, RuntimeError> {
        self.pair.get_state(&mut self.env)
    }

    /// Swaps `amount` of quote (`input_is_quote`) or base tokens and returns the amount received.
    fn swap(&mut self, amount: Decimal, input_is_quote: bool) -> Result<Decimal, RuntimeError> {
        let input = match input_is_quote {
            true => self.quote.take(amount, &mut self.env)?,
            false => self.base.take(amount, &mut self.env)?,
        };
        let (output, remainder) = self.pair.swap(input, &mut self.env)?;
        assert!(remainder.is_none(), "Unexpected remainder");
        let out = output.amount(&mut self.env)?;
        match input_is_quote {
            true => self.base.put(output, &mut self.env)?,
            false => self.quote.put(output, &mut self.env)?,
        }
        Ok(out)
    }
}

/// A pair at equilibrium that has been idle for a day.
fn idle_pair(fee: Decimal) -> Result<Ctx, RuntimeError> {
    let mut ctx = Ctx::new(fee, LIQUIDITY)?;
    ctx.advance(24 * 3600);
    Ok(ctx)
}

/// Sells dust in `dust_is_quote`, then crosses equilibrium with the other token, and returns the trader's net result
/// at the market price of 1.
fn dust_then_cross(dust_is_quote: bool, fee: Decimal) -> Result<Decimal, RuntimeError> {
    let mut ctx = idle_pair(fee)?;
    let mut spent = ZERO;
    let mut received = ZERO;

    // 1. Dust trades away from equilibrium. Each output stays below 1e-18 of the 1M reserves, so `target_ratio`
    //    stays at exactly one, while each input is kept by the pool as surplus.
    let dust = dec!("0.0000000000009"); // 9e-13
    for _ in 0..100 {
        received += ctx.swap(dust, dust_is_quote)?;
        spent += dust;
    }
    let s = ctx.state()?;
    let expected_shortage = if dust_is_quote { Shortage::BaseShortage } else { Shortage::QuoteShortage };
    assert!(s.shortage == expected_shortage, "Dust trades should put the pair in shortage");
    assert!(s.target_ratio == ONE, "Dust trades should leave the target ratio at one, got {}", s.target_ratio);

    // 2. One slightly larger trade records the smallest shortfall the ratio can represent (one atto of ratio, about
    //    1e-12 tokens), against roughly a hundred times that in surplus. With a fee, donating it to the pool in
    //    shortage takes one atto back off the ratio, so the trade has to record two.
    let register = match fee > ZERO {
        true => dec!("0.0000000000025"), // 2.5e-12
        false => dec!("0.0000000000015"), // 1.5e-12
    };
    received += ctx.swap(register, dust_is_quote)?;
    spent += register;
    let s = ctx.state()?;
    assert!(s.target_ratio == dec!("1.000000000000000001"), "Expected a one-atto target ratio, got {}", s.target_ratio);
    println!("after dust:   p0 {}  target_ratio {}  spent {}", s.p0, s.target_ratio, spent);

    // 3. Give the filter three hours (with a decay of 0.9995 per minute, ~8.6% of the way to a refit)
    ctx.advance(3 * 3600);

    // 4. Cross equilibrium with the other token
    let size = dec!(10_000);
    let out = ctx.swap(size, !dust_is_quote)?;
    spent += size;
    received += out;
    let s = ctx.state()?;
    println!("final trade:  {} in -> {} out  p0 now {}  shortage {}", size, out, s.p0, s.shortage);

    let net = received - spent;
    println!("trader net result at price 1: {}", net);
    Ok(net)
}

/// Control: the same final trade without the dust, after the same waiting time.
fn plain_crossing(input_is_quote: bool) -> Result<Decimal, RuntimeError> {
    let mut ctx = idle_pair(ZERO)?;
    ctx.advance(3 * 3600);
    let size = dec!(10_000);
    let out = ctx.swap(size, input_is_quote)?;
    println!("plain trade:  {} in -> {} out", size, out);
    Ok(out - size)
}

#[test]
fn crossing_from_equilibrium_costs_the_trader() -> Result<(), RuntimeError> {
    assert!(plain_crossing(false)? < ZERO);
    assert!(plain_crossing(true)? < ZERO);
    Ok(())
}

#[test]
fn dust_trades_keep_base_price() -> Result<(), RuntimeError> {
    let net = dust_then_cross(true, ZERO)?;
    assert!(net <= ZERO, "Trader came out {} quote ahead", net);
    Ok(())
}

#[test]
fn dust_trades_keep_quote_price() -> Result<(), RuntimeError> {
    let net = dust_then_cross(false, ZERO)?;
    assert!(net <= ZERO, "Trader came out {} base ahead", net);
    Ok(())
}

#[test]
fn dust_trades_keep_base_price_with_fee() -> Result<(), RuntimeError> {
    let net = dust_then_cross(true, dec!("0.003"))?;
    assert!(net <= ZERO, "Trader came out {} quote ahead", net);
    Ok(())
}

/// Moves the spot price with a real outgoing trade, undoes almost all of it with an incoming trade in the same
/// minute, records a tiny shortfall, waits, and crosses equilibrium. The unwind refits `target_ratio` down to exactly
/// one while some surplus stays behind and `last_out_spot` stays high, so this checks the shortfall threshold rather
/// than the clamp. Returns the trader's net result at the market price of 1.
fn round_trip_then_cross(push: Decimal, wait_minutes: i64, size: Decimal) -> Result<Decimal, RuntimeError> {
    let mut ctx = idle_pair(ZERO)?;
    let mut spent = ZERO;
    let mut received = ZERO;

    // 1. Buy base with `push` quote, moving the spot price up
    received += ctx.swap(push, true)?;
    spent += push;
    let s = ctx.state()?;
    println!("after push:   last_out_spot {}  target_ratio {}", s.last_out_spot, s.target_ratio);

    // 2. Sell base back, as much as possible while staying in base shortage
    let (mut lo, mut hi) = (ZERO, push * dec!(2));
    for _ in 0..200 {
        let mid = (lo + hi) / dec!(2);
        if mid == lo || mid == hi { break; }
        let q_state = ctx.pair.quote(mid, false, &mut ctx.env)?.state;
        match q_state.shortage == Shortage::BaseShortage {
            true => lo = mid,
            false => hi = mid,
        }
    }
    let back = lo.checked_round(18, RoundingMode::ToZero).unwrap();
    received += ctx.swap(back, false)?;
    spent += back;
    let s = ctx.state()?;
    println!("after unwind: last_out_spot {}  target_ratio {}  shortage {}", s.last_out_spot, s.target_ratio, s.shortage);

    // 3. Record a tiny shortfall: take the first size whose quote has a nonnegative output and raises the ratio
    for i in 1..=100 {
        let amount = dec!("0.000000000001") * Decimal::from(i);
        let Quote { output: q_out, state: q_state, .. } = ctx.pair.quote(amount, true, &mut ctx.env)?;
        if q_out >= ZERO && q_state.target_ratio > ONE {
            received += ctx.swap(amount, true)?;
            spent += amount;
            break;
        }
    }
    let s = ctx.state()?;
    println!("after record: p0 {}  last_out_spot {}  target_ratio {}", s.p0, s.last_out_spot, s.target_ratio);

    // 4. Wait, then cross equilibrium selling base
    ctx.advance(wait_minutes * 60);
    let out = ctx.swap(size, false)?;
    spent += size;
    received += out;
    let s = ctx.state()?;
    println!("final trade:  {} in -> {} out  p0 now {}", size, out, s.p0);

    let net = received - spent;
    println!("trader net result at price 1: {}", net);
    Ok(net)
}

#[test]
fn round_trip_then_tiny_shortfall_keeps_price() -> Result<(), RuntimeError> {
    for (push, wait_minutes, size) in [
        (dec!(10_000), 3 * 1440, dec!(10_000)),
        (dec!(50_000), 3 * 1440, dec!(20_000)),
        (dec!(100_000), 7 * 1440, dec!(50_000)),
    ] {
        let net = round_trip_then_cross(push, wait_minutes, size)?;
        assert!(net <= ZERO, "Trader came out {} quote ahead", net);
    }
    Ok(())
}

/// Returns (fresh one-unit quote, one-unit quote a week after a single `fill`, p0 in that later quote's state).
fn quote_after_fill(liquidity: Decimal, fill: Decimal, input_is_quote: bool) -> Result<(Decimal, Decimal, Decimal), RuntimeError> {
    let mut ctx = Ctx::new(dec!("0.003"), liquidity)?;
    let fresh = ctx.pair.quote(ONE, input_is_quote, &mut ctx.env)?.output;
    ctx.swap(fill, input_is_quote)?;
    ctx.advance(7 * 24 * 3600);
    let Quote { output: later, state, .. } = ctx.pair.quote(ONE, input_is_quote, &mut ctx.env)?;
    Ok((fresh, later, state.p0))
}

/// A single small trade near equilibrium, with a 0.3% fee, must not move later quotes: a week on (the filter fully
/// decayed), the one-unit quote in the same direction stays within 1e-4 of the fresh-pair quote. Sweeps fill sizes
/// from 1e-12 to 1e-3, both directions and three liquidity scales.
#[test]
fn small_fill_keeps_later_quotes() -> Result<(), RuntimeError> {
    let fills = [
        dec!("0.000000000001"), dec!("0.0000000000025"), dec!("0.00000000001"), dec!("0.0000000001"),
        dec!("0.000000001"), dec!("0.00000001"), dec!("0.000001"), dec!("0.001"),
    ];
    let mut failures = vec![];
    for liquidity in [dec!(1_000), dec!(1_000_000), dec!(1_000_000_000)] {
        for input_is_quote in [false, true] {
            for fill in fills {
                let (fresh, later, p0) = quote_after_fill(liquidity, fill, input_is_quote)?;
                let drift = (later - fresh) / fresh;
                println!(
                    "liq {:>13} quote_in {:<5} fill {:<16} fresh {} later {} drift {} p0 {}",
                    liquidity, input_is_quote, fill, fresh, later, drift, p0,
                );
                if drift.checked_abs().unwrap() > dec!("0.0001") {
                    failures.push((liquidity, input_is_quote, fill, drift));
                }
            }
        }
    }
    assert!(failures.is_empty(), "One-unit quote moved after a small fill: {:?}", failures);
    Ok(())
}
