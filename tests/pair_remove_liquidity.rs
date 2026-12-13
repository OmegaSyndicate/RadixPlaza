use defiplaza::pair::plazapair_test::*;
use defiplaza::types::*;
use scrypto_test::prelude::*;


// Generic setup
pub fn publish_and_setup<F>(func: F) -> Result<(), RuntimeError>
   where
    F: FnOnce(DefaultTestEnvironment, &mut PlazaPair, Bucket, Bucket, Bucket, Bucket) -> Result<(), RuntimeError> 
{
    let mut env = DefaultTestEnvironment::new();
    let package = PackageFactory::compile_and_publish(this_package!(), &mut env, CompileProfile::Fast)?;

    let base_bucket: Bucket = ResourceBuilder::new_fungible(OwnerRole::None) 
        .divisibility(18)
        .mint_initial_supply(50000, &mut env)?.into();
    let quote_bucket: Bucket = ResourceBuilder::new_fungible(OwnerRole::None) 
        .divisibility(18)
        .mint_initial_supply(50000, &mut env)?.into();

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

    let (base_lp_tokens, _) = pair.add_liquidity(base_bucket.take(dec!(10000), &mut env)?, None, &mut env)?;
    let (quote_lp_tokens, _) = pair.add_liquidity(quote_bucket.take(dec!(10000), &mut env)?, None, &mut env)?;

    Ok(func(env, &mut pair, base_lp_tokens, quote_lp_tokens, base_bucket, quote_bucket)?)
}


// Individual tests
#[test]
fn removes_part_of_liquidity_when_not_in_shortage() -> Result<(), RuntimeError> {
    publish_and_setup(|
        mut env: DefaultTestEnvironment, 
        pair: &mut PlazaPair,
        base_lp: Bucket,
        quote_lp: Bucket,
        _base_bucket: Bucket,
        _quote_bucket: Bucket,
    | -> Result<(), RuntimeError> {
        let (primary1, secondary1) = pair.remove_liquidity(base_lp.take(dec!(50), &mut env)?, &mut env)?;
        let (primary2, secondary2) = pair.remove_liquidity(quote_lp.take(dec!(50), &mut env)?, &mut env)?;

        assert!(primary1.amount(&mut env)? == dec!(50), "Incorrect primary base amount");
        assert!(secondary1.amount(&mut env)? == dec!(0), "Incorrect secondary base amount");
        assert!(primary2.amount(&mut env)? == dec!(50), "Incorrect primary base amount");
        assert!(secondary2.amount(&mut env)? == dec!(0), "Incorrect secondary base amount");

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
        assert!(state.shortage == Shortage::Equilibrium, "Incorrect shortage detected");
        assert!(state.target_ratio == dec!(1), "Incorrect target ratio detected");
        assert!(state.last_out_spot == dec!(1), "Incorrect outgoing spot price deteced");

        Ok(())
    })
}

#[test]
fn removes_all_liquidity_when_not_in_shortage() -> Result<(), RuntimeError> {
    publish_and_setup(|
        mut env: DefaultTestEnvironment, 
        pair: &mut PlazaPair,
        base_lp: Bucket,
        quote_lp: Bucket,
        _base_bucket: Bucket,
        _quote_bucket: Bucket,
    | -> Result<(), RuntimeError> {
        let (primary1, secondary1) = pair.remove_liquidity(base_lp, &mut env)?;
        let (primary2, secondary2) = pair.remove_liquidity(quote_lp, &mut env)?;

        assert!(primary1.amount(&mut env)? == dec!(10000), "Incorrect primary base amount");
        assert!(secondary1.amount(&mut env)? == dec!(0), "Incorrect secondary base amount");
        assert!(primary2.amount(&mut env)? == dec!(10000), "Incorrect primary base amount");
        assert!(secondary2.amount(&mut env)? == dec!(0), "Incorrect secondary base amount");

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
        assert!(state.shortage == Shortage::Equilibrium, "Incorrect shortage detected");
        assert!(state.target_ratio == dec!(1), "Incorrect target ratio detected");
        assert!(state.last_out_spot == dec!(1), "Incorrect outgoing spot price deteced");

        Ok(())
    })
}

#[test]
fn removes_part_of_liquidity_when_in_quote_shortage() -> Result<(), RuntimeError> {
    publish_and_setup(|
        mut env: DefaultTestEnvironment, 
        pair: &mut PlazaPair,
        base_lp: Bucket,
        quote_lp: Bucket,
        base_bucket: Bucket,
        _quote_bucket: Bucket,
    | -> Result<(), RuntimeError> {
        let _swap = pair.swap(base_bucket.take(dec!(10_000), &mut env)?, &mut env)?;
        let (primary1, secondary1) = pair.remove_liquidity(base_lp.take(dec!(5_000), &mut env)?, &mut env)?;
        let (primary2, secondary2) = pair.remove_liquidity(quote_lp.take(dec!(5_000), &mut env)?, &mut env)?;

        assert!(primary1.amount(&mut env)? == dec!(5_000), "Incorrect primary base amount");
        assert!(secondary1.amount(&mut env)? == dec!(0), "Incorrect secondary base amount");
        assert!(primary2.amount(&mut env)? == dec!(2_500), "Incorrect primary base amount");
        assert!(secondary2.amount(&mut env)? == dec!(5_000), "Incorrect secondary base amount");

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
fn removes_part_of_liquidity_when_in_base_shortage() -> Result<(), RuntimeError> {
    publish_and_setup(|
        mut env: DefaultTestEnvironment, 
        pair: &mut PlazaPair,
        base_lp: Bucket,
        quote_lp: Bucket,
        _base_bucket: Bucket,
        quote_bucket: Bucket,
    | -> Result<(), RuntimeError> {
        let _swap = pair.swap(quote_bucket.take(dec!(10000), &mut env)?, &mut env)?;
        let (primary1, secondary1) = pair.remove_liquidity(base_lp.take(dec!(5000), &mut env)?, &mut env)?;
        let (primary2, secondary2) = pair.remove_liquidity(quote_lp.take(dec!(5000), &mut env)?, &mut env)?;

        //println!("{}", format!("{}", primary1.amount(&mut env)?));
        assert!(primary1.amount(&mut env)? == dec!(2500), "Incorrect primary base amount");
        assert!(secondary1.amount(&mut env)? == dec!(5000), "Incorrect secondary base amount");
        assert!(primary2.amount(&mut env)? == dec!(5000), "Incorrect primary base amount");
        assert!(secondary2.amount(&mut env)? == dec!(0), "Incorrect secondary base amount");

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
fn removes_all_liquidity_when_in_quote_shortage() -> Result<(), RuntimeError> {
    publish_and_setup(|
        mut env: DefaultTestEnvironment, 
        pair: &mut PlazaPair,
        base_lp: Bucket,
        quote_lp: Bucket,
        base_bucket: Bucket,
        _quote_bucket: Bucket,
    | -> Result<(), RuntimeError> {
        let _swap = pair.swap(base_bucket.take(dec!(10000), &mut env)?, &mut env)?;
        let (primary1, secondary1) = pair.remove_liquidity(base_lp, &mut env)?;
        let (primary2, secondary2) = pair.remove_liquidity(quote_lp, &mut env)?;

        assert!(primary1.amount(&mut env)? == dec!(10000), "Incorrect primary base amount");
        assert!(secondary1.amount(&mut env)? == dec!(0), "Incorrect secondary base amount");
        assert!(primary2.amount(&mut env)? == dec!(5000), "Incorrect primary base amount");
        assert!(secondary2.amount(&mut env)? == dec!(10000), "Incorrect secondary base amount");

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
fn removes_all_liquidity_when_in_base_shortage() -> Result<(), RuntimeError> {
    publish_and_setup(|
        mut env: DefaultTestEnvironment, 
        pair: &mut PlazaPair,
        base_lp: Bucket,
        quote_lp: Bucket,
        _base_bucket: Bucket,
        quote_bucket: Bucket,
    | -> Result<(), RuntimeError> {
        let _swap = pair.swap(quote_bucket.take(dec!(10000), &mut env)?, &mut env)?;
        let (primary1, secondary1) = pair.remove_liquidity(base_lp, &mut env)?;
        let (primary2, secondary2) = pair.remove_liquidity(quote_lp, &mut env)?;

        //println!("{}", format!("{}", primary1.amount(&mut env)?));
        assert!(primary1.amount(&mut env)? == dec!(5000), "Incorrect primary base amount");
        assert!(secondary1.amount(&mut env)? == dec!(10000), "Incorrect secondary base amount");
        assert!(primary2.amount(&mut env)? == dec!(10000), "Incorrect primary base amount");
        assert!(secondary2.amount(&mut env)? == dec!(0), "Incorrect secondary base amount");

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
fn swaps_properly_after_emptied_in_quote_shortage() -> Result<(), RuntimeError> {
    publish_and_setup(|
        mut env: DefaultTestEnvironment, 
        pair: &mut PlazaPair,
        _base_lp: Bucket,
        quote_lp: Bucket,
        base_bucket: Bucket,
        quote_bucket: Bucket,
    | -> Result<(), RuntimeError> {
        let _swap = pair.swap(base_bucket.take(dec!(10000), &mut env)?, &mut env)?;
        let (_primary2, _secondary2) = pair.remove_liquidity(quote_lp, &mut env)?;
        let (_output, _remainder) = pair.swap(quote_bucket.take(dec!(10000), &mut env)?, &mut env)?;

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
fn swaps_properly_after_emptied_in_base_shortage() -> Result<(), RuntimeError> {
    publish_and_setup(|
        mut env: DefaultTestEnvironment, 
        pair: &mut PlazaPair,
        base_lp: Bucket,
        _quote_lp: Bucket,
        base_bucket: Bucket,
        quote_bucket: Bucket,
    | -> Result<(), RuntimeError> {
        let _swap = pair.swap(quote_bucket.take(dec!(10000), &mut env)?, &mut env)?;
        let (_primary1, _secondary1) = pair.remove_liquidity(base_lp, &mut env)?;
        let (_output, _remainder) = pair.swap(base_bucket.take(dec!(10000), &mut env)?, &mut env)?;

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
fn rejects_a_token_that_is_not_its_lp_token() -> Result<(), RuntimeError> {
    publish_and_setup(|
        mut env: DefaultTestEnvironment,
        pair: &mut PlazaPair,
        _base_lp: Bucket,
        _quote_lp: Bucket,
        base_bucket: Bucket,
        _quote_bucket: Bucket,
    | -> Result<(), RuntimeError> {
        // Not even one of the pair's own tokens is accepted as an LP token
        let not_lp = base_bucket.take(dec!(1), &mut env)?;
        assert_panics_with(pair.remove_liquidity(not_lp, &mut env), "Not an LP token of this pair");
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
