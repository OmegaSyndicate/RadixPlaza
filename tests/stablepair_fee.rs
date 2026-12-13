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
/// The state a quote returns is the state the swap leaves behind, fee included: the fee goes to the output token's
/// pool, and when that token is in shortage it raises the pool's target ratio. Covers outgoing trades, trades toward
/// equilibrium and trades across it, in both directions.
#[test]
fn quoted_state_includes_fee() -> Result<(), RuntimeError> {
    publish_and_setup(|
        mut env: DefaultTestEnvironment,
        pair: &mut PlazaStablePair,
        base_bucket: Bucket,
        quote_bucket: Bucket,
    | -> Result<(), RuntimeError> {
        let trades = [
            (false, dec!(1000)), (false, dec!(500)), (true, dec!(300)), (true, dec!(3000)),
            (true, dec!(100)), (false, dec!(50)), (false, dec!(2500)),
        ];
        for (input_is_quote, amount) in trades {
            let quoted = pair.quote(amount, input_is_quote, &mut env)?.state;
            let input = match input_is_quote {
                true => quote_bucket.take(amount, &mut env)?,
                false => base_bucket.take(amount, &mut env)?,
            };
            let _ = pair.swap(input, &mut env)?;
            let s = pair.get_state(&mut env)?;
            assert!(
                s.p0 == quoted.p0 && s.shortage == quoted.shortage && s.target_ratio == quoted.target_ratio
                    && s.last_outgoing == quoted.last_outgoing && s.last_out_spot == quoted.last_out_spot,
                "{} {}: state after swap (ratio {}, shortage {}) differs from quoted (ratio {}, shortage {})",
                if input_is_quote { "quote" } else { "base" }, amount,
                s.target_ratio, s.shortage, quoted.target_ratio, quoted.shortage
            );
        }
        Ok(())
    })
}
