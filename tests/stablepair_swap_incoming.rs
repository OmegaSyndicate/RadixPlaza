use scrypto_test::prelude::*;
use defiplaza::stablepair::stablepair_test::*;
use defiplaza::types::*;

// This test module cherry-picks numbers for k_in, k_out and the initial shortage such that the
// math works out nicely and we get round numbers everywhere.
//
// Selling 3000 into a 1000/1000 pair leaves 250 primary tokens backed by a surplus of 3000 counter tokens. Unlike a
// PlazaPair, which keeps the target fixed (ratio 1000/250 = 4), a stable pair stores the target ratio that puts these
// reserves on the incoming curve: (2k - 1 + sqrt(1 + 4k * 3000 / 250)) / 2k = sqrt(25) = 5 for k_in = 0.5. The spot
// price towards equilibrium is then 1 + k_in * (5^2 - 1) = 13.

// Generic setup
pub fn publish_and_setup<F>(func: F) -> Result<(), RuntimeError>
   where
    F: FnOnce(DefaultTestEnvironment, &mut PlazaStablePair, Bucket, Bucket) -> Result<(), RuntimeError> 
{
    let mut env = DefaultTestEnvironment::new();
    let package = PackageFactory::compile_and_publish(this_package!(), &mut env, CompileProfile::Fast)?;

    let base_bucket: Bucket = ResourceBuilder::new_fungible(OwnerRole::None) 
        .divisibility(18)
        .mint_initial_supply(20000, &mut env)?.into();
    let quote_bucket: Bucket = ResourceBuilder::new_fungible(OwnerRole::None) 
        .divisibility(18)
        .mint_initial_supply(20000, &mut env)?.into();

    let config = PairConfig {
        k_in: dec!("0.5"),
        k_out: dec!("1"),
        fee: dec!(0),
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

    let _ = pair.add_liquidity(base_bucket.take(dec!(1000), &mut env)?, None, &mut env)?;
    let _ = pair.add_liquidity(quote_bucket.take(dec!(1000), &mut env)?, None, &mut env)?;

    Ok(func(env, &mut pair, base_bucket, quote_bucket)?)
}


// Individual tests
#[test]
fn setup_correct_quote_shortage() -> Result<(), RuntimeError> {
    publish_and_setup(|
        mut env: DefaultTestEnvironment, 
        pair: &mut PlazaStablePair,
        base_bucket: Bucket,
        _quote_bucket: Bucket,
    | -> Result<(), RuntimeError> {
        let _outgoing = pair.swap(base_bucket.take(dec!(3000), &mut env)?, &mut env)?;

        let state = pair.get_state(&mut env)?;

        assert!(state.p0 == dec!(1), "Reference price shouldn't change");
        assert!(state.shortage == Shortage::QuoteShortage, "Incorrect shortage detected");
        assert!(state.target_ratio == dec!(5), "Incorrect target ratio detected");
        assert!(state.last_out_spot == dec!("0.0625"), "Incorrect outgoing spot price deteced");

        Ok(())
    })
}

#[test]
fn setup_correct_base_shortage() -> Result<(), RuntimeError> {
    publish_and_setup(|
        mut env: DefaultTestEnvironment, 
        pair: &mut PlazaStablePair,
        _base_bucket: Bucket,
        quote_bucket: Bucket,
    | -> Result<(), RuntimeError> {
        let _outgoing = pair.swap(quote_bucket.take(dec!(3000), &mut env)?, &mut env)?;

        let state = pair.get_state(&mut env)?;

        assert!(state.p0 == dec!(1), "Reference price shouldn't change");
        assert!(state.shortage == Shortage::BaseShortage, "Incorrect shortage detected");
        assert!(state.target_ratio == dec!(5), "Incorrect target ratio detected");
        assert!(state.last_out_spot == dec!(16), "Incorrect outgoing spot price deteced");

        Ok(())
    })
}

#[test]
fn gives_correct_spot_price_quote_shortage() -> Result<(), RuntimeError> {
    publish_and_setup(|
        mut env: DefaultTestEnvironment, 
        pair: &mut PlazaStablePair,
        base_bucket: Bucket,
        quote_bucket: Bucket,
    | -> Result<(), RuntimeError> {
        let _outgoing = pair.swap(base_bucket.take(dec!(3000), &mut env)?, &mut env)?;

        let input_quote_amount = dec!("0.000001");
        let (output, _) = pair.swap(quote_bucket.take(input_quote_amount, &mut env)?, &mut env)?;
        let output_base_amount = output.amount(&mut env)?.checked_round(
            12,
            RoundingMode::ToNearestMidpointAwayFromZero,
        ).unwrap();

        assert!(output_base_amount == 13 * input_quote_amount, "Incorrect spot price");

        let state = pair.get_state(&mut env)?;

        assert!(state.p0 == dec!(1), "Reference price shouldn't change");
        assert!(state.shortage == Shortage::QuoteShortage, "Incorrect shortage detected");
        assert!(state.target_ratio < dec!(5), "Too large target ratio detected");
        let target = state.target_ratio * (dec!(250) + input_quote_amount);
        assert!((target - dec!(1250)).checked_abs().unwrap() < dec!("0.000000001"), "Target should stay on the incoming curve: {}", target);
        assert!(state.last_out_spot == dec!("0.0625"), "Incorrect outgoing spot price deteced");

        Ok(())
    })
}

#[test]
fn gives_correct_spot_price_base_shortage() -> Result<(), RuntimeError> {
    publish_and_setup(|
        mut env: DefaultTestEnvironment, 
        pair: &mut PlazaStablePair,
        base_bucket: Bucket,
        quote_bucket: Bucket,
    | -> Result<(), RuntimeError> {
        let _outgoing = pair.swap(quote_bucket.take(dec!(3000), &mut env)?, &mut env)?;

        let input_quote_amount = dec!("0.000001");
        let (output, _) = pair.swap(base_bucket.take(input_quote_amount, &mut env)?, &mut env)?;
        let output_base_amount = output.amount(&mut env)?.checked_round(
            12,
            RoundingMode::ToNearestMidpointAwayFromZero,
        ).unwrap();

        assert!(output_base_amount == 13 * input_quote_amount, "Incorrect spot price");

        let state = pair.get_state(&mut env)?;

        assert!(state.p0 == dec!(1), "Reference price shouldn't change");
        assert!(state.shortage == Shortage::BaseShortage, "Incorrect shortage detected");
        assert!(state.target_ratio < dec!(5), "Too large target ratio detected");
        let target = state.target_ratio * (dec!(250) + input_quote_amount);
        assert!((target - dec!(1250)).checked_abs().unwrap() < dec!("0.000000001"), "Target should stay on the incoming curve: {}", target);
        assert!(state.last_out_spot == dec!(16), "Incorrect outgoing spot price deteced");

        Ok(())
    })
}

#[test]
fn trades_correct_amount_quote_shortage() -> Result<(), RuntimeError> {
    publish_and_setup(|
        mut env: DefaultTestEnvironment, 
        pair: &mut PlazaStablePair,
        base_bucket: Bucket,
        quote_bucket: Bucket,
    | -> Result<(), RuntimeError> {
        let _outgoing = pair.swap(base_bucket.take(dec!(3000), &mut env)?, &mut env)?;        
        let (output, _) = pair.swap(quote_bucket.take(dec!(1000), &mut env)?, &mut env)?;
 
        let state = pair.get_state(&mut env)?;

        assert!(output.amount(&mut env)? == dec!(3000), "Incorrect trade sizing");
        assert!(state.p0 == dec!(1), "Reference price shouldn't have changed");
        assert!(state.shortage == Shortage::Equilibrium, "Incorrect shortage detected");
        assert!(state.target_ratio == dec!(1), "Incorrect target ratio detected");
        assert!(state.last_out_spot == dec!(1), "Incorrect outgoing spot price deteced");

        Ok(())
    })
}

#[test]
fn trades_correct_amount_base_shortage() -> Result<(), RuntimeError> {
    publish_and_setup(|
        mut env: DefaultTestEnvironment, 
        pair: &mut PlazaStablePair,
        base_bucket: Bucket,
        quote_bucket: Bucket,
    | -> Result<(), RuntimeError> {
        let _outgoing = pair.swap(quote_bucket.take(dec!(3000), &mut env)?, &mut env)?;        
        let (output, _) = pair.swap(base_bucket.take(dec!(1000), &mut env)?, &mut env)?;

        let state = pair.get_state(&mut env)?;

        assert!(output.amount(&mut env)? == dec!(3000), "Incorrect trade sizing");
        assert!(state.p0 == dec!(1), "Reference price shouldn't have changed");
        assert!(state.shortage == Shortage::Equilibrium, "Incorrect shortage detected");
        assert!(state.target_ratio == dec!(1), "Incorrect target ratio detected");
        assert!(state.last_out_spot == dec!(1), "Incorrect outgoing spot price deteced");

        Ok(())
    })
}

#[test]
fn trades_correct_amount_accross_eq_from_quote_shortage() -> Result<(), RuntimeError> {
    publish_and_setup(|
        mut env: DefaultTestEnvironment, 
        pair: &mut PlazaStablePair,
        base_bucket: Bucket,
        quote_bucket: Bucket,
    | -> Result<(), RuntimeError> {
        let _outgoing = pair.swap(base_bucket.take(dec!(3000), &mut env)?, &mut env)?;        
        let (output, _) = pair.swap(quote_bucket.take(dec!(4000), &mut env)?, &mut env)?;
        
        assert!(output.amount(&mut env)? == dec!(3750), "Incorrect trade sizing");
 
        let state = pair.get_state(&mut env)?;

        assert!(state.p0 == dec!(1), "Reference price shouldn't have changed");
        assert!(state.shortage == Shortage::BaseShortage, "Incorrect shortage detected");
        assert!(state.target_ratio == dec!(5), "Incorrect target ratio detected");
        assert!(state.last_out_spot == dec!(16), "Incorrect outgoing spot price deteced");

        Ok(())
    })
}

#[test]
fn trades_correct_amount_accross_eq_from_base_shortage() -> Result<(), RuntimeError> {
    publish_and_setup(|
        mut env: DefaultTestEnvironment, 
        pair: &mut PlazaStablePair,
        base_bucket: Bucket,
        quote_bucket: Bucket,
    | -> Result<(), RuntimeError> {
        let _outgoing = pair.swap(quote_bucket.take(dec!(3000), &mut env)?, &mut env)?;        
        let (output, _) = pair.swap(base_bucket.take(dec!(4000), &mut env)?, &mut env)?;
        
        assert!(output.amount(&mut env)? == dec!(3750), "Incorrect trade sizing");
 
        let state = pair.get_state(&mut env)?;

        assert!(state.p0 == dec!(1), "Reference price shouldn't have changed");
        assert!(state.shortage == Shortage::QuoteShortage, "Incorrect shortage detected");
        assert!(state.target_ratio == dec!(5), "Incorrect target ratio detected");
        assert!(state.last_out_spot == dec!("0.0625"), "Incorrect outgoing spot price deteced");

        Ok(())
    })
}