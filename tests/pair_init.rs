use defiplaza::pair::plazapair_test::*;
use defiplaza::types::*;
use scrypto_test::prelude::*;

mod common;
use common::*;

const REF_CONFIG: PairConfig = PairConfig {
    k_in: Decimal::from_attos(I192::from_digits([400000000000000022, 0, 0])),
    k_out: Decimal::from_attos(I192::from_digits([1000000000000000000, 0, 0])),
    fee: Decimal::from_attos(I192::from_digits([3000000000000000, 0, 0])),
    decay_factor: Decimal::from_attos(I192::from_digits([951200000000000045, 0, 0])),
};

// Generic setup
pub fn publish_and_setup<F>(func: F) -> Result<(), RuntimeError>
   where
    F: FnOnce(DefaultTestEnvironment, PackageAddress, Bucket, Bucket, PairConfig) -> Result<(), RuntimeError> 
{
    let mut env = DefaultTestEnvironment::new();
    let package = publish(&mut env)?;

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
        let pair = PlazaPair::instantiate_pair(
            OwnerRole::None,
            base_bucket.resource_address(&mut env)?,
            quote_bucket.resource_address(&mut env)?,
            config,
            dec!(1),
            package,
            &mut env,
        )?;

        let (config, state, base_address, quote_address, _bdiv, _qdiv, _base_pool, _quote_pool, _) = 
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
            ), _, _, _>(pair, |state, _| state.clone()).expect("Error reading state");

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

fn get_metadata(env: &mut DefaultTestEnvironment, address: GlobalAddress, key: &str) -> Option<MetadataValue> {
    env.call_module_method_typed(
        address,
        AttachedModuleId::Metadata,
        METADATA_GET_IDENT,
        &MetadataGetInput { key: key.to_owned() },
    ).expect("Metadata read failed")
}

#[test]
fn sets_lp_metadata_and_owner() -> Result<(), RuntimeError> {
    publish_and_setup(|
        mut env,
        package: PackageAddress,
        base_bucket: Bucket,
        quote_bucket: Bucket,
        config: PairConfig
    | -> Result<(), RuntimeError> {
        let pair = PlazaPair::instantiate_pair(
            OwnerRole::None,
            base_bucket.resource_address(&mut env)?,
            quote_bucket.resource_address(&mut env)?,
            config,
            dec!(1),
            package,
            &mut env,
        )?;

        let (_, _, _, _, _, _, base_pool, quote_pool, _) =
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
            ), _, _, _>(pair, |state, _| state.clone()).expect("Error reading state");

        let icon = MetadataValue::Url(UncheckedUrl::of(
            "https://defiplaza.net/assets/img/babylon/defiplaza-badge-dapp.png"
        ));
        for (pool, symbol) in [(base_pool, "BASELP"), (quote_pool, "QUOTELP")] {
            let lp_address = match get_metadata(&mut env, pool.into(), "pool_unit") {
                Some(MetadataValue::GlobalAddress(address)) => address,
                other => panic!("Unexpected pool_unit metadata: {:?}", other),
            };
            assert_eq!(get_metadata(&mut env, lp_address, "symbol"), Some(MetadataValue::String(symbol.to_owned())));
            assert_eq!(get_metadata(&mut env, lp_address, "icon_url"), Some(icon.clone()));

            // Ownership must have moved to OwnerRole::None, so the metadata can no longer be changed
            let result = env.call_module_method_typed::<_, _, ()>(
                lp_address,
                AttachedModuleId::Metadata,
                METADATA_SET_IDENT,
                &MetadataSetInput { key: "symbol".to_owned(), value: MetadataValue::String("HACK".to_owned()) },
            );
            assert!(result.is_err(), "LP metadata should not be settable after instantiation");
        }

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
        let result = PlazaPair::instantiate_pair(
            OwnerRole::None,
            base_bucket.resource_address(&mut env)?,
            quote_bucket.resource_address(&mut env)?,
            config,
            dec!(1),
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
        let result = PlazaPair::instantiate_pair(
            OwnerRole::None,
            base_bucket.resource_address(&mut env)?,
            quote_bucket.resource_address(&mut env)?,
            config,
            dec!(1),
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
        let result = PlazaPair::instantiate_pair(
            OwnerRole::None,
            base_bucket.resource_address(&mut env)?,
            quote_bucket.resource_address(&mut env)?,
            config,
            dec!(1),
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
        let result = PlazaPair::instantiate_pair(
            OwnerRole::None,
            base_bucket.resource_address(&mut env)?,
            quote_bucket.resource_address(&mut env)?,
            config,
            dec!(1),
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
        let result = PlazaPair::instantiate_pair(
            OwnerRole::None,
            base_bucket.resource_address(&mut env)?,
            quote_bucket.resource_address(&mut env)?,
            config,
            dec!(1),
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
        let result = PlazaPair::instantiate_pair(
            OwnerRole::None,
            base_bucket.resource_address(&mut env)?,
            quote_bucket.resource_address(&mut env)?,
            config,
            dec!(1),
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

        let result = PlazaPair::instantiate_pair(
            OwnerRole::None,
            bad_bucket.resource_address(&mut env)?,
            quote_bucket.resource_address(&mut env)?,
            config,
            dec!(1),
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

        let result = PlazaPair::instantiate_pair(
            OwnerRole::None,
            base_bucket.resource_address(&mut env)?,
            bad_bucket.resource_address(&mut env)?,
            config,
            dec!(1),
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
/// Instantiates a pair at `initial_price` in a fresh environment.
fn instantiate_at(initial_price: Decimal) -> Result<PairState, RuntimeError> {
    let mut result = Ok(PairState::equilibrium(Decimal::zero(), 0));
    publish_and_setup(|mut env, package, base_bucket, quote_bucket, config| {
        result = PlazaPair::instantiate_pair(
            OwnerRole::None,
            base_bucket.resource_address(&mut env)?,
            quote_bucket.resource_address(&mut env)?,
            config,
            initial_price,
            package,
            &mut env,
        ).and_then(|pair| pair.get_state(&mut env));
        Ok(())
    })?;
    result
}

#[test]
fn accepts_initial_prices_at_the_ends_of_the_range() -> Result<(), RuntimeError> {
    // MIN_PRICE and MAX_PRICE, 10^-9 and 10^9
    for price in [dec!("0.000000001"), dec!(1000000000)] {
        assert!(instantiate_at(price)?.p0 == price, "Price error");
    }
    Ok(())
}

#[test]
fn rejects_initial_prices_outside_the_range() {
    for price in [dec!(0), dec!(-1), dec!("0.000000000999999999"), dec!("1000000000.000000000000000001")] {
        assert_panics_with(instantiate_at(price), "Invalid price");
    }
}
