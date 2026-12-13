//! Checks that the stable pair prices trades around its peg, whatever the peg is. Every expectation is derived from
//! the pair's own `p0` (base priced in quote), so these tests hold for any value of `PEG`.
use defiplaza::stablepair::stablepair_test::*;
use defiplaza::types::*;
use scrypto_test::prelude::*;

/// Base liquidity. The quote pool gets the same value in quote tokens, so both pools are mirror images.
const BASE_LIQUIDITY: i64 = 10_000;

fn config() -> PairConfig {
    PairConfig { k_in: dec!(0.001), k_out: dec!(0.002), fee: dec!(0), decay_factor: dec!(0.9) }
}

struct Setup {
    env: DefaultTestEnvironment,
    pair: PlazaStablePair,
    base: Bucket,
    quote: Bucket,
    peg: Decimal,
}

fn setup() -> Result<Setup, RuntimeError> {
    let mut env = DefaultTestEnvironment::new();
    let package = PackageFactory::compile_and_publish(this_package!(), &mut env, CompileProfile::Fast)?;
    let base: Bucket = ResourceBuilder::new_fungible(OwnerRole::None)
        .divisibility(18)
        .mint_initial_supply(1_000_000_000, &mut env)?.into();
    let quote: Bucket = ResourceBuilder::new_fungible(OwnerRole::None)
        .divisibility(18)
        .mint_initial_supply(1_000_000_000, &mut env)?.into();
    let mut pair = PlazaStablePair::instantiate_pair(
        OwnerRole::None,
        base.resource_address(&mut env)?,
        quote.resource_address(&mut env)?,
        config(),
        package,
        &mut env,
    )?;
    let peg = pair.get_state(&mut env)?.p0;

    let base_liquidity = Decimal::from(BASE_LIQUIDITY);
    let quote_liquidity = (base_liquidity * peg).checked_round(18, RoundingMode::ToZero).unwrap();
    let _ = pair.add_liquidity(base.take(base_liquidity, &mut env)?, None, &mut env)?;
    let _ = pair.add_liquidity(quote.take(quote_liquidity, &mut env)?, None, &mut env)?;
    Ok(Setup { env, pair, base, quote, peg })
}

impl Setup {
    fn swap(&mut self, amount: Decimal, is_quote: bool) -> Result<Decimal, RuntimeError> {
        let src = if is_quote { &mut self.quote } else { &mut self.base };
        let input = src.take(amount, &mut self.env)?;
        let (output, remainder) = self.pair.swap(input, &mut self.env)?;
        assert!(remainder.is_none(), "Unexpected remainder");
        output.amount(&mut self.env)
    }

    fn state(&mut self) -> Result<PairState, RuntimeError> {
        self.pair.get_state(&mut self.env)
    }
}

fn assert_rel_close(actual: Decimal, expected: Decimal, tolerance: Decimal, what: &str) {
    let diff = (actual - expected).checked_abs().unwrap();
    assert!(diff <= tolerance * expected, "{}: {} vs expected {} (rel diff {})", what, actual, expected, diff / expected);
}

#[test]
fn reports_peg_as_p0_and_spot() -> Result<(), RuntimeError> {
    let mut s = setup()?;
    let state = s.state()?;
    assert!(state.p0 == s.peg && state.last_out_spot == s.peg, "Equilibrium state should sit at the peg");
    Ok(())
}

#[test]
fn small_base_trade_executes_at_peg() -> Result<(), RuntimeError> {
    let mut s = setup()?;
    let peg = s.peg;
    let output = s.swap(dec!(0.001), false)?;
    assert_rel_close(output, dec!(0.001) * peg, dec!(0.000001), "quote received per base");
    Ok(())
}

#[test]
fn small_quote_trade_executes_at_peg() -> Result<(), RuntimeError> {
    let mut s = setup()?;
    let peg = s.peg;
    let output = s.swap(dec!(0.001), true)?;
    assert_rel_close(output, dec!(0.001) / peg, dec!(0.000001), "base received per quote");
    Ok(())
}

/// With value-symmetric pools, selling x base must mirror selling x * peg quote.
#[test]
fn trades_in_both_directions_are_mirror_images() -> Result<(), RuntimeError> {
    let mut s = setup()?;
    let peg = s.peg;
    let quote_out = s.swap(dec!(2_000), false)?;
    let base_state = s.state()?;

    let mut m = setup()?;
    let quote_in = (dec!(2_000) * peg).checked_round(18, RoundingMode::ToZero).unwrap();
    let base_out = m.swap(quote_in, true)?;
    let quote_state = m.state()?;

    assert_rel_close(quote_out / peg, base_out, dec!(0.000000001), "mirrored output");
    assert!(base_state.shortage == Shortage::QuoteShortage && quote_state.shortage == Shortage::BaseShortage);
    assert_rel_close(base_state.target_ratio, quote_state.target_ratio, dec!(0.000000001), "mirrored target ratio");
    // Spot prices are base in quote: a quote shortage makes base cheaper than the peg, a base shortage dearer,
    // by mirrored factors.
    assert!(base_state.last_out_spot < peg && quote_state.last_out_spot > peg, "Spot price on the wrong side of the peg");
    assert_rel_close(peg / base_state.last_out_spot, quote_state.last_out_spot / peg, dec!(0.000000001), "mirrored spot");
    Ok(())
}

/// Selling base and immediately buying it back can't return more base than was sold.
#[test]
fn round_trip_does_not_create_value() -> Result<(), RuntimeError> {
    let mut s = setup()?;
    let quote_out = s.swap(dec!(2_000), false)?;
    let base_back = s.swap(quote_out, true)?;
    assert!(base_back <= dec!(2_000), "Round trip returned {} base for 2000", base_back);
    assert!(base_back > dec!(1_990), "Round trip lost too much: {} base for 2000", base_back);
    Ok(())
}

/// A trade that crosses equilibrium pays out the whole surplus and continues on the other side, with p0 at the peg.
#[test]
fn crosses_equilibrium_at_peg() -> Result<(), RuntimeError> {
    let mut s = setup()?;
    let peg = s.peg;
    let quote_out = s.swap(dec!(2_000), false)?;
    assert!(s.state()?.shortage == Shortage::QuoteShortage);

    // Buy back all base and about 1000 more: crosses into base shortage.
    let quote_in = quote_out + (dec!(1_000) * peg).checked_round(18, RoundingMode::ToZero).unwrap();
    let base_out = s.swap(quote_in, true)?;
    let state = s.state()?;
    assert!(state.shortage == Shortage::BaseShortage, "Should have crossed into base shortage");
    assert!(state.p0 == peg, "p0 should stay at the peg");
    assert!(state.last_out_spot > peg, "Base should be dearer than the peg in base shortage");
    assert!(base_out > dec!(2_990) && base_out < dec!(3_000), "Unexpected crossing output {}", base_out);

    // And back again: sell the 1000 base bought beyond equilibrium plus 1000 more, crossing into quote shortage.
    let quote_out = s.swap(dec!(2_000), false)?;
    let state = s.state()?;
    assert!(state.shortage == Shortage::QuoteShortage, "Should have crossed into quote shortage");
    assert!(state.p0 == peg, "p0 should stay at the peg");
    assert!(state.last_out_spot < peg, "Base should be cheaper than the peg in quote shortage");
    let expected = dec!(2_000) * peg;
    assert!(quote_out > dec!(0.995) * expected && quote_out < expected, "Unexpected crossing output {}", quote_out);
    Ok(())
}

/// After an outgoing trade the bid-ask spread is wide; once the price filter has decayed, buying and selling a tiny
/// amount happen at the same price again (the price of the incoming curve).
#[test]
fn spread_closes_after_decay() -> Result<(), RuntimeError> {
    let mut s = setup()?;
    let _ = s.swap(dec!(2_000), false)?;
    let tiny = dec!(0.0001);
    let round_trip_rate = |s: &mut Setup| -> Result<Decimal, RuntimeError> {
        // Selling base continues away from equilibrium, buying it back goes towards it.
        let quote_out = s.pair.quote(tiny, false, &mut s.env)?.output;
        let base_out = s.pair.quote(tiny, true, &mut s.env)?.output;
        Ok((quote_out / tiny) * (base_out / tiny))
    };

    let before = round_trip_rate(&mut s)?;
    let now = s.env.get_current_time();
    s.env.set_current_time(now.add_minutes(1_000).unwrap());
    let after = round_trip_rate(&mut s)?;

    assert!(before < dec!(0.9995), "Spread should be wide right after the outgoing trade: {}", before);
    assert!(after > dec!(0.99999), "Spread should have closed after decay: {}", after);
    assert!(after <= dec!(1), "Round trip at the spot price can't create value: {}", after);
    Ok(())
}
