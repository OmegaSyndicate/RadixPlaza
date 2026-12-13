use scrypto_test::prelude::*;
use defiplaza::stablepair::stablepair_test::*;
use defiplaza::types::*;

const REF_CONFIG: PairConfig = PairConfig {
    k_in: dec!(0.00667),
    k_out: dec!(0.02),
    fee: dec!(0.00),
    decay_factor: dec!(0.995),
};

// Generic setup
pub fn publish_and_setup<F>(func: F) -> Result<(), RuntimeError>
   where
    F: FnOnce(DefaultTestEnvironment, PackageAddress, Bucket, Bucket, PairConfig) -> Result<(), RuntimeError> 
{
    let mut env = DefaultTestEnvironment::new();
    let package = PackageFactory::compile_and_publish(this_package!(), &mut env, CompileProfile::Fast)?;

    let base_bucket: Bucket = ResourceBuilder::new_fungible(OwnerRole::None) 
        .divisibility(18)
        .mint_initial_supply(20000, &mut env)?.into();
    let quote_bucket: Bucket = ResourceBuilder::new_fungible(OwnerRole::None) 
        .divisibility(18)
        .mint_initial_supply(20000, &mut env)?.into();

    Ok(func(env, package, base_bucket, quote_bucket, REF_CONFIG)?)
}


// Individual tests
#[test]
fn deploys_healthy() -> Result<(), RuntimeError> {
    publish_and_setup(|
        mut env, 
        package: PackageAddress,
        base_bucket: Bucket,
        quote_bucket: Bucket,
        config: PairConfig
    | -> Result<(), RuntimeError> {
        let pair = PlazaStablePair::instantiate_pair(
            OwnerRole::None,
            base_bucket.resource_address(&mut env)?,
            quote_bucket.resource_address(&mut env)?,
            config,
            package,
            &mut env,
        )?;

        let config = pair.get_config(&mut env)?;
        let state = pair.get_state(&mut env)?;
        let (base_address, quote_address) = pair.get_tokens(&mut env)?;

        assert!(config == REF_CONFIG, "Config error");
        assert!(state.p0 == dec!(1), "Price error");
        assert!(state.shortage == Shortage::Equilibrium, "Shortage error");
        assert!(state.target_ratio == dec!(1), "Target ratio error");
        assert!(state.last_out_spot == dec!(1), "Last spot price error");        
        assert!(base_address == base_bucket.resource_address(&mut env)?, "base address error");
        assert!(quote_address == quote_bucket.resource_address(&mut env)?, "quote address error");

        Ok(())
    })
}

#[test]
fn fails_on_low_k_in() -> Result<(), RuntimeError> {
    let _ = publish_and_setup(|
        mut env, 
        package: PackageAddress,
        base_bucket: Bucket,
        quote_bucket: Bucket,
        mut config: PairConfig
    | {
        config.k_in = dec!(0);
        let result = PlazaStablePair::instantiate_pair(
            OwnerRole::None,
            base_bucket.resource_address(&mut env)?,
            quote_bucket.resource_address(&mut env)?,
            config,
            package,
            &mut env,
        );
        match result {
            Ok(_) => panic!("Should've thrown an error!"),
            Err(e) => {
                assert!(
                    matches!(e, RuntimeError::ApplicationError(ApplicationError::PanicMessage(ref pm)) 
                        if pm.starts_with("Invalid k_in value")),
                    "Actual error thrown: {:?}", e);
                Ok(())
            }
        }
    })?;
    Ok(())
}

#[test]
fn fails_if_k_out_lt_k_in() -> Result<(), RuntimeError> {
    let _ = publish_and_setup(|
        mut env, 
        package: PackageAddress,
        base_bucket: Bucket,
        quote_bucket: Bucket,
        mut config: PairConfig
    | {
        config.k_out = dec!(0);
        let result = PlazaStablePair::instantiate_pair(
            OwnerRole::None,
            base_bucket.resource_address(&mut env)?,
            quote_bucket.resource_address(&mut env)?,
            config,
            package,
            &mut env,
        );
        match result {
            Ok(_) => panic!("Should've thrown an error!"),
            Err(e) => {
                assert!(
                    matches!(e, RuntimeError::ApplicationError(ApplicationError::PanicMessage(ref pm)) 
                        if pm.starts_with("k_out should be larger than k_in")),
                    "Actual error thrown: {:?}", e);
                Ok(())
            }
        }
    })?;
    Ok(())
}

/// The outgoing curve math holds its precision for every `k_out`, so values right next to one are accepted and trade
/// in both directions, across equilibrium.
#[test]
fn accepts_k_out_next_to_one() -> Result<(), RuntimeError> {
    publish_and_setup(|
        mut env,
        package: PackageAddress,
        base_bucket: Bucket,
        quote_bucket: Bucket,
        mut config: PairConfig
    | -> Result<(), RuntimeError> {
        for k_out in [dec!("0.9999"), dec!("1.0001")] {
            config.k_out = k_out;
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
            let (out, _) = pair.swap(base_bucket.take(dec!(300), &mut env)?, &mut env)?;
            assert!(out.amount(&mut env)? > dec!(0), "No output for k_out {}", k_out);
            let (back, _) = pair.swap(quote_bucket.take(dec!(400), &mut env)?, &mut env)?;
            assert!(back.amount(&mut env)? > dec!(0), "No output for k_out {}", k_out);
        }
        Ok(())
    })
}

#[test]
fn fails_for_negative_fee() -> Result<(), RuntimeError> {
    let _ = publish_and_setup(|
        mut env, 
        package: PackageAddress,
        base_bucket: Bucket,
        quote_bucket: Bucket,
        mut config: PairConfig
    | {
        config.fee = dec!("-0.1");
        let result = PlazaStablePair::instantiate_pair(
            OwnerRole::None,
            base_bucket.resource_address(&mut env)?,
            quote_bucket.resource_address(&mut env)?,
            config,
            package,
            &mut env,
        );
        match result {
            Ok(_) => panic!("Should've thrown an error!"),
            Err(e) => {
                assert!(
                    matches!(e, RuntimeError::ApplicationError(ApplicationError::PanicMessage(ref pm)) 
                        if pm.starts_with("Invalid fee level")),
                    "Actual error thrown: {:?}", e);
                Ok(())
            }
        }
    })?;
    Ok(())
}

#[test]
fn fails_for_fee_gte_one() -> Result<(), RuntimeError> {
    let _ = publish_and_setup(|
        mut env, 
        package: PackageAddress,
        base_bucket: Bucket,
        quote_bucket: Bucket,
        mut config: PairConfig
    | {
        config.fee = dec!(1);
        let result = PlazaStablePair::instantiate_pair(
            OwnerRole::None,
            base_bucket.resource_address(&mut env)?,
            quote_bucket.resource_address(&mut env)?,
            config,
            package,
            &mut env,
        );
        match result {
            Ok(_) => panic!("Should've thrown an error!"),
            Err(e) => {
                assert!(
                    matches!(e, RuntimeError::ApplicationError(ApplicationError::PanicMessage(ref pm)) 
                        if pm.starts_with("Invalid fee level")),
                    "Actual error thrown: {:?}", e);
                Ok(())
            }
        }
    })?;
    Ok(())
}

#[test]
fn fails_for_negative_decay_factor() -> Result<(), RuntimeError> {
    let _ = publish_and_setup(|
        mut env, 
        package: PackageAddress,
        base_bucket: Bucket,
        quote_bucket: Bucket,
        mut config: PairConfig
    | {
        config.decay_factor = dec!("-0.5");
        let result = PlazaStablePair::instantiate_pair(
            OwnerRole::None,
            base_bucket.resource_address(&mut env)?,
            quote_bucket.resource_address(&mut env)?,
            config,
            package,
            &mut env,
        );
        match result {
            Ok(_) => panic!("Should've thrown an error!"),
            Err(e) => {
                assert!(
                    matches!(e, RuntimeError::ApplicationError(ApplicationError::PanicMessage(ref pm)) 
                        if pm.starts_with("Invalid decay factor")),
                    "Actual error thrown: {:?}", e);
                Ok(())
            }
        }
    })?;
    Ok(())
}

#[test]
fn fails_decay_factor_gte_one() -> Result<(), RuntimeError> {
    let _ = publish_and_setup(|
        mut env, 
        package: PackageAddress,
        base_bucket: Bucket,
        quote_bucket: Bucket,
        mut config: PairConfig
    | {
        config.decay_factor = dec!(1);
        let result = PlazaStablePair::instantiate_pair(
            OwnerRole::None,
            base_bucket.resource_address(&mut env)?,
            quote_bucket.resource_address(&mut env)?,
            config,
            package,
            &mut env,
        );
        match result {
            Ok(_) => panic!("Should've thrown an error!"),
            Err(e) => {
                assert!(
                    matches!(e, RuntimeError::ApplicationError(ApplicationError::PanicMessage(ref pm)) 
                        if pm.starts_with("Invalid decay factor")),
                    "Actual error thrown: {:?}", e);
                Ok(())
            }
        }
    })?;
    Ok(())
}

#[test]
fn rejects_base_divisibility_lt_6() -> Result<(), RuntimeError> {
    let _ = publish_and_setup(|
        mut env, 
        package: PackageAddress,
        _base_bucket: Bucket,
        quote_bucket: Bucket,
        config: PairConfig
    | {
        let bad_bucket: Bucket = ResourceBuilder::new_fungible(OwnerRole::None) 
        .divisibility(5)
        .mint_initial_supply(20000, &mut env)?.into();

        let result = PlazaStablePair::instantiate_pair(
            OwnerRole::None,
            bad_bucket.resource_address(&mut env)?,
            quote_bucket.resource_address(&mut env)?,
            config,
            package,
            &mut env,
        );
        match result {
            Ok(_) => panic!("Should've thrown an error!"),
            Err(e) => {
                assert!(
                    matches!(e, RuntimeError::ApplicationError(ApplicationError::PanicMessage(ref pm)) 
                        if pm.starts_with("Bad base divisibility")),
                    "Actual error thrown: {:?}", e);
                Ok(())
            }
        }
    })?;
    Ok(())
}

#[test]
fn rejects_quote_divisibility_lt_6() -> Result<(), RuntimeError> {
    let _ = publish_and_setup(|
        mut env, 
        package: PackageAddress,
        base_bucket: Bucket,
        _quote_bucket: Bucket,
        config: PairConfig
    | {
        let bad_bucket: Bucket = ResourceBuilder::new_fungible(OwnerRole::None) 
        .divisibility(5)
        .mint_initial_supply(20000, &mut env)?.into();

        let result = PlazaStablePair::instantiate_pair(
            OwnerRole::None,
            base_bucket.resource_address(&mut env)?,
            bad_bucket.resource_address(&mut env)?,
            config,
            package,
            &mut env,
        );
        match result {
            Ok(_) => panic!("Should've thrown an error!"),
            Err(e) => {
                assert!(
                    matches!(e, RuntimeError::ApplicationError(ApplicationError::PanicMessage(ref pm)) 
                        if pm.starts_with("Bad quote divisibility")),
                    "Actual error thrown: {:?}", e);
                Ok(())
            }
        }
    })?;
    Ok(())
}