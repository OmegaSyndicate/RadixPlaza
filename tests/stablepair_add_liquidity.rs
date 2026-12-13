use scrypto_test::prelude::*;
use defiplaza::stablepair::stablepair_test::*;
use defiplaza::types::*;

fn instantiate() -> Result<(DefaultTestEnvironment, PlazaStablePair, Bucket, Bucket), RuntimeError> {
    let mut env = DefaultTestEnvironment::new();

    let base_bucket: Bucket = ResourceBuilder::new_fungible(OwnerRole::None) 
        .divisibility(18)
        .mint_initial_supply(20_000, &mut env)?.into();
    let quote_bucket: Bucket = ResourceBuilder::new_fungible(OwnerRole::None) 
        .divisibility(18)
        .mint_initial_supply(20_000, &mut env)?.into();

    let package_address =
        PackageFactory::compile_and_publish(this_package!(), &mut env, CompileProfile::Fast)?;

    let config = PairConfig {
        k_in: dec!("0.00667"),
        k_out: dec!("1"),
        fee: dec!("0.00"),
        decay_factor: dec!("0.995"),
    };

    let mut pair =
        PlazaStablePair::instantiate_pair(
            OwnerRole::None,
            base_bucket.resource_address(&mut env)?,
            quote_bucket.resource_address(&mut env)?,
            config,
            package_address,
            &mut env
        )?;

    let (_base_lp, _base_remainder) = pair.add_liquidity(
        base_bucket.take(dec!(1000), &mut env)?,
        None,
        &mut env
    )?;

    let (_quote_lp, _quote_remainder) = pair.add_liquidity(
        quote_bucket.take(dec!(1000), &mut env)?,
        None,
        &mut env
    )?;

    Ok((env, pair, base_bucket, quote_bucket))
}


#[test]
fn test_add_gives_correct_lp_in_equilibrium() -> Result<(), RuntimeError> {
    let (mut env, mut pair, base_bucket, quote_bucket) = instantiate()?;
    let (base_lp, _) = pair.add_liquidity(base_bucket.take(dec!(1234), &mut env)?, None, &mut env)?;
    let (quote_lp, _) = pair.add_liquidity(quote_bucket.take(dec!(5678), &mut env)?, None, &mut env)?;
    assert!(base_lp.amount(&mut env)? == dec!(1234), "Unexpected base LP amount");
    assert!(quote_lp.amount(&mut env)? == dec!(5678), "Unexpected quote LP amount");
    Ok(())
}

#[test]
fn test_correct_lp_during_base_shortage() -> Result<(), RuntimeError> {
    let (mut env, mut pair, base_bucket, quote_bucket) = instantiate()?;
    let _ = pair.swap(quote_bucket.take(dec!(1000), &mut env)?, &mut env)?;
    let (base_lp, remainder) = pair.add_liquidity(base_bucket.take(dec!(500), &mut env)?, Some(quote_bucket.take(dec!(1000), &mut env)?), &mut env)?;
    assert!(base_lp.amount(&mut env)? == dec!(1000), "Unexpected base LP amount during shortage");
    assert!(remainder.is_none(), "Expected no remainder during base shortage");
    //assert_eq!(remainder, None, "Unexpected remainder during base shortage");
    Ok(())
}

#[test]
fn test_correct_base_remainder_during_base_shortage() -> Result<(), RuntimeError> {
    let (mut env, mut pair, base_bucket, quote_bucket) = instantiate()?;
    let _ = pair.swap(quote_bucket.take(dec!(1000), &mut env)?, &mut env)?;
    let (base_lp, remainder) = pair.add_liquidity(base_bucket.take(dec!(501), &mut env)?, Some(quote_bucket.take(dec!(1000), &mut env)?), &mut env)?;
    assert!(base_lp.amount(&mut env)? == dec!(1000), "Unexpected base LP amount during shortage");
    assert!(remainder.is_some(), "Expected remainder during base shortage");
    let bucket = remainder.unwrap();
    assert!(bucket.resource_address(&mut env)? == base_bucket.resource_address(&mut env)?, "Unexpected remainder type");
    assert!(bucket.amount(&mut env)? == dec!(1), "Unexpected remainder amount");
    Ok(())
}

#[test]
fn test_correct_quote_remainder_during_base_shortage() -> Result<(), RuntimeError> {
    let (mut env, mut pair, base_bucket, quote_bucket) = instantiate()?;
    let _ = pair.swap(quote_bucket.take(dec!(1000), &mut env)?, &mut env)?;
    let (base_lp, remainder) = pair.add_liquidity(base_bucket.take(dec!(500), &mut env)?, Some(quote_bucket.take(dec!(1001), &mut env)?), &mut env)?;
    assert!(base_lp.amount(&mut env)? == dec!(1000), "Unexpected base LP amount during shortage");
    assert!(remainder.is_some(), "Expected remainder during base shortage");
    let bucket = remainder.unwrap();
    assert!(bucket.resource_address(&mut env)? == quote_bucket.resource_address(&mut env)?, "Unexpected remainder type");
    assert!(bucket.amount(&mut env)? == dec!(1), "Unexpected remainder amount");
    Ok(())
}

#[test]
fn test_correct_lp_during_quote_shortage() -> Result<(), RuntimeError> {
    let (mut env, mut pair, base_bucket, quote_bucket) = instantiate()?;
    let _ = pair.swap(base_bucket.take(dec!(1000), &mut env)?, &mut env)?;
    let (quote_lp, remainder) = pair.add_liquidity(quote_bucket.take(dec!(500), &mut env)?, Some(base_bucket.take(dec!(1000), &mut env)?), &mut env)?;
    assert!(quote_lp.amount(&mut env)? == dec!(1000), "Unexpected quote LP amount during shortage");
    assert!(remainder.is_none(), "Expected no remainder during quote shortage");
    //assert_eq!(remainder, None, "Unexpected remainder during quote shortage");
    Ok(())
}

#[test]
fn test_correct_quote_remainder_during_quote_shortage() -> Result<(), RuntimeError> {
    let (mut env, mut pair, base_bucket, quote_bucket) = instantiate()?;
    let _ = pair.swap(base_bucket.take(dec!(1000), &mut env)?, &mut env)?;
    let (quote_lp, remainder) = pair.add_liquidity(quote_bucket.take(dec!(501), &mut env)?, Some(base_bucket.take(dec!(1000), &mut env)?), &mut env)?;
    assert!(quote_lp.amount(&mut env)? == dec!(1000), "Unexpected quote LP amount during shortage");
    assert!(remainder.is_some(), "Expected remainder during quote shortage");
    let bucket = remainder.unwrap();
    assert!(bucket.resource_address(&mut env)? == quote_bucket.resource_address(&mut env)?, "Unexpected remainder type");
    assert!(bucket.amount(&mut env)? == dec!(1), "Unexpected remainder amount");
    Ok(())
}

#[test]
fn test_correct_base_remainder_during_quote_shortage() -> Result<(), RuntimeError> {
    let (mut env, mut pair, base_bucket, quote_bucket) = instantiate()?;
    let _ = pair.swap(base_bucket.take(dec!(1000), &mut env)?, &mut env)?;
    let (quote_lp, remainder) = pair.add_liquidity(quote_bucket.take(dec!(500), &mut env)?, Some(base_bucket.take(dec!(1001), &mut env)?), &mut env)?;
    assert!(quote_lp.amount(&mut env)? == dec!(1000), "Unexpected quote LP amount during shortage");
    assert!(remainder.is_some(), "Expected remainder during quote shortage");
    let bucket = remainder.unwrap();
    assert!(bucket.resource_address(&mut env)? == base_bucket.resource_address(&mut env)?, "Unexpected remainder type");
    assert!(bucket.amount(&mut env)? == dec!(1), "Unexpected remainder amount");
    Ok(())
}

#[test]
fn rejects_a_token_not_in_the_pair() -> Result<(), RuntimeError> {
    let (mut env, mut pair, _base_bucket, _quote_bucket) = instantiate()?;
    let foreign = foreign_token(&mut env)?;
    assert_panics_with(pair.add_liquidity(foreign, None, &mut env), "Token not in pair");
    Ok(())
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
