use scrypto_test::prelude::*;
use defiplaza::stablepair::stablepair_test::*;
use defiplaza::types::*;

// Earlier versions of scrypto had serious issues with token divisibility for the TwoResourcePool native component.
// This test suite ensures that the PlazaStablePair component works correctly with tokens of different divisibilities
// and that it can handle swaps and liquidity additions correctly.

// Generic setup
pub fn publish_and_setup<F>(func: F) -> Result<(), RuntimeError>
   where
    F: FnOnce(DefaultTestEnvironment, &mut PlazaStablePair, Bucket, Bucket) -> Result<(), RuntimeError> 
{
    let mut env = DefaultTestEnvironment::new();
    let package = PackageFactory::compile_and_publish(this_package!(), &mut env, CompileProfile::Fast)?;

    let base_bucket: Bucket = ResourceBuilder::new_fungible(OwnerRole::None) 
        .divisibility(6)
        .mint_initial_supply(500000, &mut env)?.into();
    let quote_bucket: Bucket = ResourceBuilder::new_fungible(OwnerRole::None) 
        .divisibility(8)
        .mint_initial_supply(500000, &mut env)?.into();

    let config = PairConfig {
        k_in: dec!("0.5"),
        k_out: dec!("1"),
        fee: dec!("0.02"),
        decay_factor: dec!("0.9512"),
    };

    let mut pair = PlazaStablePair::instantiate_pair(
        OwnerRole::None,
        base_bucket.resource_address(&mut env)?,
        quote_bucket.resource_address(&mut env)?,
        config,
        package,
        &mut env,
    )?;

    let _ = pair.add_liquidity(base_bucket.take(dec!(49), &mut env)?, None, &mut env)?;
    let _ = pair.add_liquidity(quote_bucket.take(dec!(49), &mut env)?, None, &mut env)?;

    Ok(func(env, &mut pair, base_bucket, quote_bucket)?)
}

// Individual tests
#[test]
fn swaps_6_to_8() -> Result<(), RuntimeError> {
    publish_and_setup(|
        mut env: DefaultTestEnvironment, 
        pair: &mut PlazaStablePair,
        base_bucket: Bucket,
        _quote_bucket: Bucket,
    | -> Result<(), RuntimeError> {
        let (output, _) = pair.swap(base_bucket.take(dec!(49), &mut env)?, &mut env)?;
        let output_amount = output.amount(&mut env)?;
        assert!(output_amount == dec!(24.01), "Incorrect output amount: {}", output_amount);
        
        // Do another random swap to test divisibility works
        let (output, _) = pair.swap(base_bucket.take(dec!(1.234567), &mut env)?, &mut env)?;
        assert!(output.amount(&mut env)? > dec!(0), "Swap did not return an output bucket.");
        Ok(())
    })
}

#[test]
fn swaps_8_to_6() -> Result<(), RuntimeError> {
    publish_and_setup(|
        mut env: DefaultTestEnvironment, 
        pair: &mut PlazaStablePair,
        _base_bucket: Bucket,
        quote_bucket: Bucket,
    | -> Result<(), RuntimeError> {
        let (output, _) = pair.swap(quote_bucket.take(dec!(49), &mut env)?, &mut env)?;
        let output_amount = output.amount(&mut env)?;
        assert!(output_amount == dec!(24.01), "Incorrect output amount: {}", output_amount);
        
        // Do another random swap to test divisibility works
        let (output, _) = pair.swap(quote_bucket.take(dec!(1.23456789), &mut env)?, &mut env)?;
        assert!(output.amount(&mut env)? > dec!(0), "Swap did not return an output bucket.");
        Ok(())
    })
}

#[test]
fn adds_6_divisibility_token() -> Result<(), RuntimeError> {
    publish_and_setup(|
        mut env: DefaultTestEnvironment, 
        pair: &mut PlazaStablePair,
        base_bucket: Bucket,
        _quote_bucket: Bucket,
    | -> Result<(), RuntimeError> {
        let (lp_bucket, _) = pair.add_liquidity(
            base_bucket.take_advanced(
                dec!(49),
                WithdrawStrategy::Rounded(RoundingMode::AwayFromZero),
                &mut env
            )?,
            None,
            &mut env
        )?;
        let lp_amount = lp_bucket.amount(&mut env)?;
        let lp_expected = dec!(49);
        assert!(lp_amount == lp_expected, "Expected {} LP tokens, received {}", lp_expected, lp_amount);

        Ok(())
    })
}

#[test]
fn adds_8_divisibility_token() -> Result<(), RuntimeError> {
    publish_and_setup(|
        mut env: DefaultTestEnvironment, 
        pair: &mut PlazaStablePair,
        _base_bucket: Bucket,
        quote_bucket: Bucket,
    | -> Result<(), RuntimeError> {
        let (lp_bucket, _) = pair.add_liquidity(
            quote_bucket.take_advanced(
                dec!(49),
                WithdrawStrategy::Rounded(RoundingMode::AwayFromZero),
                &mut env
            )?,
            None,
            &mut env
        )?;
        let lp_amount = lp_bucket.amount(&mut env)?;
        let lp_expected = dec!(49);
        assert!(lp_amount == lp_expected, "Expected {} LP tokens, received {}", lp_expected, lp_amount);

        Ok(())
    })
}

#[test]
fn adds_more_than_100_times_base_in_ratio() -> Result<(), RuntimeError> {
    publish_and_setup(|
        mut env: DefaultTestEnvironment, 
        pair: &mut PlazaStablePair,
        base_bucket: Bucket,
        _quote_bucket: Bucket,
    | -> Result<(), RuntimeError> {
        let (lp_bucket, _) = pair.add_liquidity(
            base_bucket.take_advanced(
                dec!(98_000),
                WithdrawStrategy::Rounded(RoundingMode::AwayFromZero),
                &mut env
            )?,
            None,
            &mut env
        )?;
        let lp_amount = lp_bucket.amount(&mut env)?;
        let lp_expected = dec!(98_000);
        assert!(lp_amount == lp_expected, "Expected {} LP tokens, received {}", lp_expected, lp_amount);

        Ok(())
    })
}

#[test]
fn adds_more_than_100_times_quote_in_ratio() -> Result<(), RuntimeError> {
    publish_and_setup(|
        mut env: DefaultTestEnvironment, 
        pair: &mut PlazaStablePair,
        _base_bucket: Bucket,
        quote_bucket: Bucket,
    | -> Result<(), RuntimeError> {
        let (lp_bucket, _) = pair.add_liquidity(
            quote_bucket.take_advanced(
                dec!(98_000),
                WithdrawStrategy::Rounded(RoundingMode::AwayFromZero),
                &mut env
            )?,
            None,
            &mut env
        )?;
        let lp_amount = lp_bucket.amount(&mut env)?;
        let lp_expected = dec!(98_000);
        assert!(lp_amount == lp_expected, "Expected {} LP tokens, received {}", lp_expected, lp_amount);

        Ok(())
    })
}

#[test]
fn adds_large_base_during_shortage() -> Result<(), RuntimeError> {
    publish_and_setup(|
        mut env: DefaultTestEnvironment, 
        pair: &mut PlazaStablePair,
        base_bucket: Bucket,
        quote_bucket: Bucket,
    | -> Result<(), RuntimeError> {
        let _ = pair.swap(quote_bucket.take(dec!(0.0001), &mut env)?, &mut env)?;
        let (lp_bucket, _) = pair.add_liquidity(
            base_bucket.take_advanced(
                dec!(100_000),
                WithdrawStrategy::Rounded(RoundingMode::AwayFromZero),
                &mut env
            )?,
            Some(
                quote_bucket.take_advanced(
                    dec!(100),
                    WithdrawStrategy::Rounded(RoundingMode::AwayFromZero),
                    &mut env
                )?
            ),
            &mut env
        )?;
        let lp_amount = lp_bucket.amount(&mut env)?;
        let lp_expected = dec!(100_000);
        assert!(lp_amount > dec!(1.000) * lp_expected, "Expected close to {} LP tokens, received {}", lp_expected, lp_amount);
        assert!(lp_amount < dec!(1.001) * lp_expected, "Expected close to {} LP tokens, received {}", lp_expected, lp_amount);

        Ok(())
    })
}

#[test]
fn adds_small_amount_during_small_base_shortage() -> Result<(), RuntimeError> {
    publish_and_setup(|
        mut env: DefaultTestEnvironment, 
        pair: &mut PlazaStablePair,
        base_bucket: Bucket,
        quote_bucket: Bucket,
    | -> Result<(), RuntimeError> {
        let _ = pair.swap(quote_bucket.take(dec!(0.1), &mut env)?, &mut env)?;
        let (lp_bucket, _) = pair.add_liquidity(
            base_bucket.take_advanced(
                dec!(0.01),
                WithdrawStrategy::Rounded(RoundingMode::AwayFromZero),
                &mut env
            )?,
            Some(
                quote_bucket.take_advanced(
                    dec!(100),
                    WithdrawStrategy::Rounded(RoundingMode::AwayFromZero),
                    &mut env
                )?
            ),
            &mut env
        )?;
        let lp_amount = lp_bucket.amount(&mut env)?;
        assert!(lp_amount == dec!(0.010019999100244978), "Unexpected LP amount: {}", lp_amount);

        Ok(())
    })
}
/// A fill whose output rounds to nothing, before or after the fee, must not keep the input: the whole input comes
/// back, no fee is taken and the pair's state is unchanged. Checked at equilibrium (outgoing leg) and in shortage
/// of the input token (incoming leg).
#[test]
fn dust_swap_without_net_output_returns_input() -> Result<(), RuntimeError> {
    publish_and_setup(|
        mut env: DefaultTestEnvironment,
        pair: &mut PlazaStablePair,
        base_bucket: Bucket,
        quote_bucket: Bucket,
    | -> Result<(), RuntimeError> {
        for setup in [None, Some(dec!(10))] {
            if let Some(amount) = setup {
                // Sell base, leaving quote in shortage: quote input then trades on the incoming curve
                let _ = pair.swap(base_bucket.take(amount, &mut env)?, &mut env)?;
            }
            // One unit of the 8-decimal quote buys less than one unit of the 6-decimal base; 1.5 millionths buy
            // exactly one unit on either curve, which the 2% fee (rounded up) takes in full.
            for amount in [dec!("0.00000001"), dec!("0.0000015")] {
                let before = pair.get_state(&mut env)?;
                let Quote { output, remainder, fee, allocation, state } = pair.quote(amount, true, &mut env)?;
                assert!(output == dec!(0) && remainder == amount && fee == dec!(0), "quote of {}: {} out, {} back, {} fee", amount, output, remainder, fee);
                assert!(
                    allocation.base_base == dec!(0) && allocation.base_quote == dec!(0)
                        && allocation.quote_base == dec!(0) && allocation.quote_quote == dec!(0),
                    "quote of {} allocated something", amount
                );
                assert_same_state(&state, &before, "quote");

                let (out, back) = pair.swap(quote_bucket.take(amount, &mut env)?, &mut env)?;
                assert!(out.amount(&mut env)? == dec!(0), "swap of {} paid out", amount);
                let back = back.expect("input should come back");
                assert!(back.amount(&mut env)? == amount, "swap of {} kept part of the input", amount);
                assert_same_state(&pair.get_state(&mut env)?, &before, "swap");
            }
        }
        Ok(())
    })
}

fn assert_same_state(a: &PairState, b: &PairState, what: &str) {
    assert!(
        a.p0 == b.p0 && a.shortage == b.shortage && a.target_ratio == b.target_ratio
            && a.last_outgoing == b.last_outgoing && a.last_out_spot == b.last_out_spot,
        "{} changed the state", what
    );
}
