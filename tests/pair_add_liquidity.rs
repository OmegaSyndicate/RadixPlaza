use defiplaza::pair::plazapair_test::*;
use defiplaza::types::PairConfig;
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
        .mint_initial_supply(50_000, &mut env)?.into();
    let quote_bucket: Bucket = ResourceBuilder::new_fungible(OwnerRole::None) 
        .divisibility(18)
        .mint_initial_supply(50_000, &mut env)?.into();

    let config = PairConfig {
        k_in: dec!("0.5"),
        k_out: dec!("1"),
        fee: dec!(0),
        decay_factor: dec!(0),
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

    Ok(func(env, &mut pair, base_bucket, quote_bucket)?)
}


// Individual tests
#[test]
fn initial_add_gives_correct_lp() -> Result<(), RuntimeError> {
    publish_and_setup(|
        mut env: DefaultTestEnvironment, 
        pair: &mut PlazaPair,
        base_bucket: Bucket,
        quote_bucket: Bucket,
    | -> Result<(), RuntimeError> {
        let (add_base, _) = pair.add_liquidity(base_bucket.take(dec!(10_000), &mut env)?, None, &mut env)?;
        let (add_quote, _) = pair.add_liquidity(quote_bucket.take(dec!(10_000), &mut env)?, None, &mut env)?;
        assert!(add_base.amount(&mut env)? == dec!(10_000), "Unexpected LP amount");
        assert!(add_quote.amount(&mut env)? == dec!(10_000), "Unexpected LP amount");
        Ok(())
    })
}

#[test]
fn second_add_goes_in_ratio() -> Result<(), RuntimeError> {
    publish_and_setup(|
        mut env: DefaultTestEnvironment, 
        pair: &mut PlazaPair,
        base_bucket: Bucket,
        quote_bucket: Bucket,
    | -> Result<(), RuntimeError> {
        let _ = pair.add_liquidity(base_bucket.take(dec!(10_000), &mut env)?, None, &mut env)?;
        let _ = pair.add_liquidity(quote_bucket.take(dec!(10_000), &mut env)?, None, &mut env)?;
        let (add_base, _) = pair.add_liquidity(base_bucket.take(dec!(1000), &mut env)?, None, &mut env)?;
        let (add_quote, _) = pair.add_liquidity(quote_bucket.take(dec!(1000), &mut env)?, None, &mut env)?;
        assert!(add_base.amount(&mut env)? == dec!(1000), "Unexpected LP amount: {}", add_base.amount(&mut env)?);
        assert!(add_quote.amount(&mut env)? == dec!(1000), "Unexpected LP amount: {}", add_quote.amount(&mut env)?);
        Ok(())
    })
}

#[test]
fn correct_add_during_base_shortage() -> Result<(), RuntimeError> {
    publish_and_setup(|
        mut env: DefaultTestEnvironment, 
        pair: &mut PlazaPair,
        base_bucket: Bucket,
        quote_bucket: Bucket,
    | -> Result<(), RuntimeError> {
        let (initial, _) = pair.add_liquidity(base_bucket.take(dec!(10_000), &mut env)?, None, &mut env)?;
        let _swap = pair.swap(quote_bucket.take(dec!(10_000), &mut env)?, &mut env)?;
        let (add_base, _) = pair.add_liquidity(base_bucket.take(dec!(5000), &mut env)?, Some(quote_bucket.take(dec!(10_000), &mut env)?), &mut env)?;

        let _initial_amount = initial.amount(&mut env)?;
        let new_amount = add_base.amount(&mut env)?;

        let rounded = new_amount.checked_round(
            12,
            RoundingMode::ToNearestMidpointAwayFromZero
        ).unwrap();
        assert!(rounded == dec!(10_000), "Unexpected LP amount: {}", rounded);

        Ok(())
    })
}

#[test]
fn correct_add_during_quote_shortage() -> Result<(), RuntimeError> {
    publish_and_setup(|
        mut env: DefaultTestEnvironment, 
        pair: &mut PlazaPair,
        base_bucket: Bucket,
        quote_bucket: Bucket,
    | -> Result<(), RuntimeError> {
        let (initial, _) = pair.add_liquidity(quote_bucket.take(dec!(10_000), &mut env)?, None, &mut env)?;
        let _swap = pair.swap(base_bucket.take(dec!(10_000), &mut env)?, &mut env)?;
        let (add_quote, _) = pair.add_liquidity(quote_bucket.take(dec!(5000), &mut env)?, Some(base_bucket.take(dec!(10_000), &mut env)?), &mut env)?;

        let _initial_amount = initial.amount(&mut env)?;
        let new_amount = add_quote.amount(&mut env)?;

        assert!(new_amount.checked_round(
            12,
            RoundingMode::ToNearestMidpointAwayFromZero
        ).unwrap() == dec!(10_000), "Unexpected LP amount");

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
        assert_panics_with(pair.add_liquidity(foreign, None, &mut env), "Token not in pair");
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
