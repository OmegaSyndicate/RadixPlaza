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
        .mint_initial_supply(50000, &mut env)?.into();
    let quote_bucket: Bucket = ResourceBuilder::new_fungible(OwnerRole::None) 
        .divisibility(18)
        .mint_initial_supply(50000, &mut env)?.into();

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

    let _ = pair.add_liquidity(base_bucket.take(dec!(5_000), &mut env)?, None, &mut env)?;
    let _ = pair.add_liquidity(quote_bucket.take(dec!(5_000), &mut env)?, None, &mut env)?;

    Ok(func(env, &mut pair, base_bucket, quote_bucket)?)
}


// Individual tests
#[test]
fn applies_fee_to_swap() -> Result<(), RuntimeError> {
    publish_and_setup(|
        mut env: DefaultTestEnvironment, 
        pair: &mut PlazaStablePair,
        base_bucket: Bucket,
        _quote_bucket: Bucket,
    | -> Result<(), RuntimeError> {
        let (output, _) = pair.swap(base_bucket.take(dec!(5_000), &mut env)?, &mut env)?;
        let output_amount = output.amount(&mut env)?;
        assert!(output_amount == dec!(2450), "Incorrect output amount");

        let state = pair.get_state(&mut env)?;
        let expected_ratio = dec!(2.211);
        let actual_ratio = state.target_ratio;

        assert_approx_eq!(actual_ratio, expected_ratio, dec!(0.001), "Target ratio mismatch");
        assert!(state.p0 == dec!(1), "Reference price shouldn't change");
        assert!(state.shortage == Shortage::QuoteShortage, "Incorrect shortage detected");
        assert!(state.last_out_spot == dec!("0.25"), "Incorrect outgoing spot price deteced");

        Ok(())
    })
}

#[test]
fn can_change_fee() -> Result<(), RuntimeError> {
    publish_and_setup(|
        mut env: DefaultTestEnvironment, 
        pair: &mut PlazaStablePair,
        base_bucket: Bucket,
        _quote_bucket: Bucket,
    | -> Result<(), RuntimeError> {
        // `update_fee` is owner-only (see stablepair_owner.rs); this pair has no owner, so bypass auth
        let new_fee = dec!(0.05);
        env.disable_auth_module();
        pair.update_fee(new_fee, &mut env)?;
        env.enable_auth_module();

        let (output, _) = pair.swap(base_bucket.take(dec!(5_000), &mut env)?, &mut env)?;
        let output_amount = output.amount(&mut env)?;
        assert!(output_amount == dec!(2375), "Incorrect output amount after fee change");

        let config = pair.get_config(&mut env)?;
        assert!(config.fee == new_fee, "Fee was not updated correctly");

        Ok(())
    })
}