use defiplaza::pair::plazapair_test::*;
use defiplaza::types::*;
use scrypto_test::prelude::*;


// Generic setup
pub fn publish_and_setup<F>(func: F) -> Result<(), RuntimeError>
   where
    F: FnOnce(DefaultTestEnvironment, &mut PlazaPair, Bucket, Bucket) -> Result<(), RuntimeError> 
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

    let mut pair = PlazaPair::instantiate_pair(
        OwnerRole::None,
        base_bucket.resource_address(&mut env)?,
        quote_bucket.resource_address(&mut env)?,
        config,
        dec!(1),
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
        pair: &mut PlazaPair,
        base_bucket: Bucket,
        _quote_bucket: Bucket,
    | -> Result<(), RuntimeError> {
        let _swap = pair.swap(base_bucket.take(dec!(1000), &mut env)?, &mut env)?;

        let (_config, state, _base_address, _quote_address, _bdiv, _qdiv, _base_pool, _quote_pool, _) = 
            env.with_component_state::<(
                PairConfig,
                PairState,
                ResourceAddress,
                ResourceAddress,
                u8,
                u8,
                ComponentAddress,
                ComponentAddress,
                PauseState,
            ), _, _, _>(*pair, |state, _| state.clone()).expect("Error reading state");

        assert!(state.p0 == dec!(1), "Reference price shouldn't change");
        assert!(state.shortage == Shortage::QuoteShortage, "Incorrect shortage detected");
        assert!(state.target_ratio == dec!(2), "Incorrect target ratio detected");
        assert!(state.last_out_spot == dec!("0.25"), "Incorrect outgoing spot price deteced");

        Ok(())
    })
}

#[test]
fn swaps_quote_to_base() -> Result<(), RuntimeError> {
    publish_and_setup(|
        mut env: DefaultTestEnvironment, 
        pair: &mut PlazaPair,
        _base_bucket: Bucket,
        quote_bucket: Bucket,
    | -> Result<(), RuntimeError> {
        let _swap = pair.swap(quote_bucket.take(dec!(1000), &mut env)?, &mut env)?;

        let (_config, state, _base_address, _quote_address, _bdiv, _qdiv, _base_pool, _quote_pool, _) = 
            env.with_component_state::<(
                PairConfig,
                PairState,
                ResourceAddress,
                ResourceAddress,
                u8,
                u8,
                ComponentAddress,
                ComponentAddress,
                PauseState,
            ), _, _, _>(*pair, |state, _| state.clone()).expect("Error reading state");

        assert!(state.p0 == dec!(1), "Reference price shouldn't change");
        assert!(state.shortage == Shortage::BaseShortage, "Incorrect shortage detected");
        assert!(state.target_ratio == dec!(2), "Incorrect target ratio detected");
        assert!(state.last_out_spot == dec!(4), "Incorrect outgoing spot price deteced");

        Ok(())
    })
}

#[test]
fn single_swaps_base_to_correct_amount() -> Result<(), RuntimeError> {
    publish_and_setup(|
        mut env: DefaultTestEnvironment, 
        pair: &mut PlazaPair,
        base_bucket: Bucket,
        _quote_bucket: Bucket,
    | -> Result<(), RuntimeError> {
        let (swap, _) = pair.swap(base_bucket.take(dec!(3000), &mut env)?, &mut env)?;
        assert!(swap.amount(&mut env)? == dec!(750), "Incorrect return amount");
        Ok(())
    })
}

#[test]
fn double_swaps_base_to_correct_amount() -> Result<(), RuntimeError> {
    publish_and_setup(|
        mut env: DefaultTestEnvironment, 
        pair: &mut PlazaPair,
        base_bucket: Bucket,
        _quote_bucket: Bucket,
    | -> Result<(), RuntimeError> {
        let (swap1, _) = pair.swap(base_bucket.take(dec!(1000), &mut env)?, &mut env)?;
        let (swap2, _) = pair.swap(base_bucket.take(dec!(2000), &mut env)?, &mut env)?;
        let total_amount = swap1.amount(&mut env)? + swap2.amount(&mut env)?;
        assert!(total_amount == dec!(750), "Incorrect return amount");
        Ok(())
    })
}

#[test]
fn single_swaps_quote_to_correct_amount() -> Result<(), RuntimeError> {
    publish_and_setup(|
        mut env: DefaultTestEnvironment, 
        pair: &mut PlazaPair,
        _base_bucket: Bucket,
        quote_bucket: Bucket,
    | -> Result<(), RuntimeError> {
        let (swap, _) = pair.swap(quote_bucket.take(dec!(3000), &mut env)?, &mut env)?;
        assert!(swap.amount(&mut env)? == dec!(750), "Incorrect return amount");
        Ok(())
    })
}

#[test]
fn double_swaps_quote_to_correct_amount() -> Result<(), RuntimeError> {
    publish_and_setup(|
        mut env: DefaultTestEnvironment, 
        pair: &mut PlazaPair,
        _base_bucket: Bucket,
        quote_bucket: Bucket,
    | -> Result<(), RuntimeError> {
        let (swap1, _) = pair.swap(quote_bucket.take(dec!(1000), &mut env)?, &mut env)?;
        let (swap2, _) = pair.swap(quote_bucket.take(dec!(2000), &mut env)?, &mut env)?;
        let total_amount = swap1.amount(&mut env)? + swap2.amount(&mut env)?;
        assert!(total_amount == dec!(750), "Incorrect return amount");
        Ok(())
    })
}
#[test]
fn dust_swaps_after_outgoing_trades_succeed() -> Result<(), RuntimeError> {
    publish_and_setup(|
        mut env: DefaultTestEnvironment,
        pair: &mut PlazaPair,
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
        pair: &mut PlazaPair,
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
