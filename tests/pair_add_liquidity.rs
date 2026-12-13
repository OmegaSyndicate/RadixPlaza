use defiplaza::pair::plazapair_test::*;
use defiplaza::types::PairConfig;
use scrypto_test::prelude::*;

mod common;
use common::*;

// Generic setup
pub fn publish_and_setup<F>(func: F) -> Result<(), RuntimeError>
   where
    F: FnOnce(DefaultTestEnvironment, &mut PlazaPair, Bucket, Bucket) -> Result<(), RuntimeError> 
{
    let mut env = DefaultTestEnvironment::new();
    let package = publish(&mut env)?;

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

#[test]
fn unused_co_liquidity_is_returned() -> Result<(), RuntimeError> {
    publish_and_setup(|
        mut env: DefaultTestEnvironment,
        pair: &mut PlazaPair,
        base_bucket: Bucket,
        quote_bucket: Bucket,
    | -> Result<(), RuntimeError> {
        // An empty pool and a pool at equilibrium need no co-liquidity: if some is passed anyway, e.g. because a
        // shortage cleared between preview and execution, the whole input is added and the co-liquidity returned
        for (amount, co_amount) in [(dec!(1000), dec!(10)), (dec!(100), dec!(5))] {
            let co = quote_bucket.take(co_amount, &mut env)?;
            let (lp, change) = pair.add_liquidity(base_bucket.take(amount, &mut env)?, Some(co), &mut env)?;
            assert!(lp.amount(&mut env)? == amount, "LP for {}: {}", amount, lp.amount(&mut env)?);
            let change = change.expect("co-liquidity should come back");
            assert!(
                change.resource_address(&mut env)? == quote_bucket.resource_address(&mut env)?
                    && change.amount(&mut env)? == co_amount,
                "change for {}: {}", amount, change.amount(&mut env)?
            );
            if amount == dec!(1000) {
                let _ = pair.add_liquidity(quote_bucket.take(dec!(1000), &mut env)?, None, &mut env)?;
            }
        }
        Ok(())
    })
}
