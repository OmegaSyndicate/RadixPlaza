use scrypto_test::prelude::*;
use defiplaza::stablepair::stablepair_test::*;
use defiplaza::types::*;

macro_rules! assert_approx_eq {
    ($a:expr, $b:expr, $epsilon:expr, $($msg:tt)+) => {{
        let (a, b, epsilon) = ($a, $b, $epsilon);
        let diff = if a > b { a - b } else { b - a };
        assert!(diff <= epsilon, "{}: expected {} ≈ {} (diff {}, epsilon {})", format!($($msg)+), a, b, diff, epsilon);
    }};
}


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
        k_in: dec!("0.00667"),
        k_out: dec!("0.02"),
        fee: dec!(0),
        decay_factor: dec!("0.9995"),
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
fn swaps_base_to_quote() -> Result<(), RuntimeError> {
    publish_and_setup(|
        mut env: DefaultTestEnvironment, 
        pair: &mut PlazaStablePair,
        base_bucket: Bucket,
        _quote_bucket: Bucket,
    | -> Result<(), RuntimeError> {
        let (output, _) = pair.swap(base_bucket.take(dec!(510), &mut env)?, &mut env)?;

        let state = pair.get_state(&mut env)?;
        let expected_ratio = dec!(2.013);
        let actual_ratio = state.target_ratio;

        assert!(output.amount(&mut env)? == dec!(500), "Incorrect output amount");
        assert_approx_eq!(actual_ratio, expected_ratio, dec!(0.001), "Target ratio mismatch");
        assert!(state.p0 == dec!(1), "Reference price shouldn't change");
        assert!(state.shortage == Shortage::QuoteShortage, "Incorrect shortage detected");
        assert!(state.last_out_spot == dec!(1) / dec!(1.06), "Incorrect outgoing spot price deteced: {}", state.last_out_spot);

        Ok(())
    })
}

#[test]
fn swaps_quote_to_base() -> Result<(), RuntimeError> {
    publish_and_setup(|
        mut env: DefaultTestEnvironment, 
        pair: &mut PlazaStablePair,
        _base_bucket: Bucket,
        quote_bucket: Bucket,
    | -> Result<(), RuntimeError> {
        let (ouput, _) = pair.swap(quote_bucket.take(dec!(510), &mut env)?, &mut env)?;

        let state = pair.get_state(&mut env)?;
        let expected_ratio = dec!(2.013);
        let actual_ratio = state.target_ratio;

        assert!(ouput.amount(&mut env)? == dec!(500), "Incorrect output amount");
        assert_approx_eq!(actual_ratio, expected_ratio, dec!(0.001), "Target ratio mismatch");
        assert!(state.p0 == dec!(1), "Reference price shouldn't change");
        assert!(state.shortage == Shortage::BaseShortage, "Incorrect shortage detected");
        assert!(state.last_out_spot == dec!(1.06), "Incorrect outgoing spot price deteced");

        Ok(())
    })
}

#[test]
fn double_swaps_base_to_correct_amount() -> Result<(), RuntimeError> {
    publish_and_setup(|
        mut env: DefaultTestEnvironment, 
        pair: &mut PlazaStablePair,
        base_bucket: Bucket,
        _quote_bucket: Bucket,
    | -> Result<(), RuntimeError> {
        let (swap1, _) = pair.swap(base_bucket.take(dec!(300), &mut env)?, &mut env)?;
        let (swap2, _) = pair.swap(base_bucket.take(dec!(210), &mut env)?, &mut env)?;
        let total_amount = swap1.amount(&mut env)? + swap2.amount(&mut env)?;
        assert_approx_eq!(total_amount, dec!(500), dec!(0.00001), "Incorrect output amount: {}", total_amount);
        Ok(())
    })
}

#[test]
fn double_swaps_quote_to_correct_amount() -> Result<(), RuntimeError> {
    publish_and_setup(|
        mut env: DefaultTestEnvironment, 
        pair: &mut PlazaStablePair,
        _base_bucket: Bucket,
        quote_bucket: Bucket,
    | -> Result<(), RuntimeError> {
        let (swap1, _) = pair.swap(quote_bucket.take(dec!(300), &mut env)?, &mut env)?;
        let (swap2, _) = pair.swap(quote_bucket.take(dec!(210), &mut env)?, &mut env)?;
        let total_amount = swap1.amount(&mut env)? + swap2.amount(&mut env)?;
        assert_approx_eq!(total_amount, dec!(500), dec!(0.00001), "Incorrect output amount: {}", total_amount);
        Ok(())
    })
}
#[test]
fn dust_swaps_after_outgoing_trades_succeed() -> Result<(), RuntimeError> {
    publish_and_setup(|
        mut env: DefaultTestEnvironment,
        pair: &mut PlazaStablePair,
        base_bucket: Bucket,
        _quote_bucket: Bucket,
    | -> Result<(), RuntimeError> {
        // Each trade leaves `shortfall / actual` without an exact 18-decimal representation; the dust trades after it
        // then quote an output smaller than the rounding in the outgoing curve.
        for size in [dec!("0.0013"), dec!("0.7"), dec!("33.3")] {
            let _ = pair.swap(base_bucket.take(size, &mut env)?, &mut env)?;
            for exponent in 0..7u32 {
                let dust = Decimal::from_attos(I192::from(10u64.pow(exponent)));
                let (output, _) = pair.swap(base_bucket.take(dust, &mut env)?, &mut env)?;
                assert!(output.amount(&mut env)? >= dec!(0), "Negative output");
            }
        }
        Ok(())
    })
}

#[test]
fn rejects_a_token_not_in_the_pair() -> Result<(), RuntimeError> {
    publish_and_setup(|
        mut env: DefaultTestEnvironment,
        pair: &mut PlazaStablePair,
        _base_bucket: Bucket,
        _quote_bucket: Bucket,
    | -> Result<(), RuntimeError> {
        let foreign = foreign_token(&mut env)?;
        assert_panics_with(pair.swap(foreign, &mut env), "Token not in pair");
        Ok(())
    })
}

/// Asserts that `result` failed with an application panic whose message starts with `message`.
fn assert_panics_with<T>(result: Result<T, RuntimeError>, message: &str) {
    match result {
        Ok(_) => panic!("Should have failed with \"{}\"", message),
        Err(e) => assert!(
            matches!(e, RuntimeError::ApplicationError(ApplicationError::PanicMessage(ref pm)) if pm.starts_with(message)),
            "Actual error: {:?}", e
        ),
    }
}

/// A token that belongs to neither pool of the pair.
fn foreign_token(env: &mut DefaultTestEnvironment) -> Result<Bucket, RuntimeError> {
    Ok(ResourceBuilder::new_fungible(OwnerRole::None).divisibility(18).mint_initial_supply(1000, env)?.into())
}
