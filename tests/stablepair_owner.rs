use defiplaza::stablepair::stablepair_test::*;
use defiplaza::types::*;
use scrypto_test::prelude::*;

const STABLE_CONFIG: PairConfig = PairConfig {
    k_in: Decimal::from_attos(I192::from_digits([1000000000000000, 0, 0])),     // 0.001
    k_out: Decimal::from_attos(I192::from_digits([2000000000000000, 0, 0])),    // 0.002
    fee: Decimal::from_attos(I192::from_digits([100000000000000, 0, 0])),       // 0.0001
    decay_factor: Decimal::from_attos(I192::from_digits([900000000000000000, 0, 0])), // 0.9
};

type StableState = (
    PairConfig,
    PairState,
    ResourceAddress,
    ResourceAddress,
    u8,
    u8,
    ComponentAddress,
    ComponentAddress,
    PauseState,
);

struct Setup {
    env: DefaultTestEnvironment,
    package: PackageAddress,
    base: Bucket,
    quote: Bucket,
    badge: Bucket,
}

fn publish_and_setup() -> Result<Setup, RuntimeError> {
    let mut env = DefaultTestEnvironment::new();
    let package = PackageFactory::compile_and_publish(this_package!(), &mut env, CompileProfile::Fast)?;

    let base: Bucket = ResourceBuilder::new_fungible(OwnerRole::None)
        .divisibility(6)
        .mint_initial_supply(20000, &mut env)?.into();
    let quote: Bucket = ResourceBuilder::new_fungible(OwnerRole::None)
        .divisibility(18)
        .mint_initial_supply(20000, &mut env)?.into();
    let badge: Bucket = ResourceBuilder::new_fungible(OwnerRole::None)
        .divisibility(0)
        .mint_initial_supply(1, &mut env)?.into();

    Ok(Setup { env, package, base, quote, badge })
}

fn badge_rule(s: &mut Setup) -> Result<AccessRule, RuntimeError> {
    Ok(rule!(require(s.badge.resource_address(&mut s.env)?)))
}

/// Instantiates the pair with the badge as `Updatable` owner (no proof needed).
fn instantiate(s: &mut Setup) -> Result<PlazaStablePair, RuntimeError> {
    let owner = OwnerRole::Updatable(badge_rule(s)?);
    let base = s.base.resource_address(&mut s.env)?;
    let quote = s.quote.resource_address(&mut s.env)?;
    PlazaStablePair::instantiate_pair(owner, base, quote, STABLE_CONFIG, s.package, &mut s.env)
}

fn state(s: &mut Setup, pair: PlazaStablePair) -> StableState {
    s.env.with_component_state::<StableState, _, _, _>(pair, |state, _| state.clone())
        .expect("Error reading state")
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
fn deploys_with_lp_metadata_and_badge_owner() -> Result<(), RuntimeError> {
    let mut s = publish_and_setup()?;
    let pair = instantiate(&mut s)?;
    let (config, st, _, _, bdiv, qdiv, base_pool, quote_pool, _) = state(&mut s, pair);

    assert!(config == STABLE_CONFIG);
    assert!(st.shortage == Shortage::Equilibrium && st.p0 == dec!(1) && st.target_ratio == dec!(1));
    assert_eq!((bdiv, qdiv), (6, 18));

    let owner_rule = badge_rule(&mut s)?;
    for (pool, symbol) in [(base_pool, "BASELP"), (quote_pool, "QUOTELP")] {
        let lp_address = match get_metadata(&mut s.env, pool.into(), "pool_unit") {
            Some(MetadataValue::GlobalAddress(address)) => address,
            other => panic!("Unexpected pool_unit metadata: {:?}", other),
        };
        assert_eq!(get_metadata(&mut s.env, lp_address, "symbol"), Some(MetadataValue::String(symbol.to_owned())));

        // Ownership of pool and LP token has moved to the badge (updatable, like `OwnerRole::Updatable`)
        let lp_resource = ResourceAddress::try_from(lp_address).unwrap();
        for global in [GlobalAddress::from(pool), GlobalAddress::from(lp_resource)] {
            let owner: OwnerRoleEntry = s.env.call_module_method_typed(
                global,
                AttachedModuleId::RoleAssignment,
                ROLE_ASSIGNMENT_GET_OWNER_ROLE_IDENT,
                &RoleAssignmentGetOwnerRoleInput,
            )?;
            assert_eq!(owner.rule, owner_rule);
            assert_eq!(owner.updater, OwnerRoleUpdater::Owner);
        }
    }
    Ok(())
}

#[test]
fn fixed_badge_owner_cannot_be_locked_from_a_function_call() -> Result<(), RuntimeError> {
    // `finalize_pool` locks the owner role of the pools/LP tokens for `OwnerRole::Fixed`, which requires the new
    // owner rule to be met *in the blueprint function's own frame*. A badge proof in the caller's auth zone is not
    // visible there (only global-caller badges are, which is why a component caller works), so this always fails.
    let mut s = publish_and_setup()?;
    let owner = OwnerRole::Fixed(badge_rule(&mut s)?);
    let proof = s.badge.create_proof_of_all(&mut s.env)?;
    LocalAuthZone::push(proof, &mut s.env)?;
    let base = s.base.resource_address(&mut s.env)?;
    let quote = s.quote.resource_address(&mut s.env)?;
    let result = PlazaStablePair::instantiate_pair(owner, base, quote, STABLE_CONFIG, s.package, &mut s.env);
    assert!(result.is_err(), "Fixed badge owner unexpectedly succeeded");
    Ok(())
}

#[test]
fn add_swap_remove_round_trip() -> Result<(), RuntimeError> {
    let mut s = publish_and_setup()?;
    let mut pair = instantiate(&mut s)?;

    let base_in = s.base.take(dec!(1000), &mut s.env)?;
    let quote_in = s.quote.take(dec!(1000), &mut s.env)?;
    let (base_lp, base_rem) = pair.add_liquidity(base_in, None, &mut s.env)?;
    let (quote_lp, quote_rem) = pair.add_liquidity(quote_in, None, &mut s.env)?;
    assert!(base_rem.is_none() || base_rem.unwrap().is_empty(&mut s.env)?);
    assert!(quote_rem.is_none() || quote_rem.unwrap().is_empty(&mut s.env)?);
    assert_eq!(base_lp.amount(&mut s.env)?, dec!(1000));
    assert_eq!(quote_lp.amount(&mut s.env)?, dec!(1000));

    // Sell quote for base: pushes the pair into base shortage
    let quote_amount = dec!(100);
    let expected_out = pair.quote(quote_amount, true, &mut s.env)?.output;
    let input = s.quote.take(quote_amount, &mut s.env)?;
    let (output, remainder) = pair.swap(input, &mut s.env)?;
    assert!(remainder.is_none());
    assert_eq!(output.resource_address(&mut s.env)?, s.base.resource_address(&mut s.env)?);
    assert_eq!(output.amount(&mut s.env)?, expected_out);
    assert!(expected_out > dec!(99) && expected_out < dec!(100), "stable curve output: {}", expected_out);
    assert!(state(&mut s, pair).1.shortage == Shortage::BaseShortage);

    // Redeem base LP: gets base plus quote surplus
    let (main, other) = pair.remove_liquidity(base_lp, &mut s.env)?;
    assert_eq!(main.resource_address(&mut s.env)?, s.base.resource_address(&mut s.env)?);
    assert_eq!(other.resource_address(&mut s.env)?, s.quote.resource_address(&mut s.env)?);
    assert!(other.amount(&mut s.env)? > dec!(99));
    Ok(())
}

#[test]
fn public_donation_lowers_target_ratio_in_shortage() -> Result<(), RuntimeError> {
    let mut s = publish_and_setup()?;
    let mut pair = instantiate(&mut s)?;
    for bucket in [s.base.take(dec!(1000), &mut s.env)?, s.quote.take(dec!(1000), &mut s.env)?] {
        let _ = pair.add_liquidity(bucket, None, &mut s.env)?;
    }
    let input = s.quote.take(dec!(100), &mut s.env)?;
    let _ = pair.swap(input, &mut s.env)?;
    let before = state(&mut s, pair).1;
    assert!(before.shortage == Shortage::BaseShortage && before.target_ratio > dec!(1));

    let donation = s.base.take(dec!(10), &mut s.env)?;
    pair.donate_to_pool(donation, &mut s.env)?;
    let after = state(&mut s, pair).1;
    assert!(after.target_ratio < before.target_ratio && after.target_ratio >= dec!(1));
    Ok(())
}

// Note: the env is not usable after a call returns an error, so every expected failure ends its test.

#[test]
fn donation_of_a_token_not_in_the_pair_is_rejected() -> Result<(), RuntimeError> {
    let mut s = publish_and_setup()?;
    let mut pair = instantiate(&mut s)?;
    let foreign: Bucket = ResourceBuilder::new_fungible(OwnerRole::None)
        .divisibility(18)
        .mint_initial_supply(1, &mut s.env)?.into();
    let result = pair.donate_to_pool(foreign, &mut s.env);
    assert!(
        matches!(result, Err(RuntimeError::ApplicationError(ApplicationError::PanicMessage(ref m))) if m.starts_with("Token not in pair")),
        "Actual result: {:?}", result
    );
    Ok(())
}

#[test]
fn update_fee_is_owner_only() -> Result<(), RuntimeError> {
    let mut s = publish_and_setup()?;
    let mut pair = instantiate(&mut s)?;

    let proof = s.badge.create_proof_of_all(&mut s.env)?;
    LocalAuthZone::push(proof, &mut s.env)?;
    pair.update_fee(dec!(0.002), &mut s.env)?;
    assert_eq!(state(&mut s, pair).0.fee, dec!(0.002));
    assert!(pair.update_fee(dec!(0.1), &mut s.env).is_err(), "Fee of 10% should be rejected");
    Ok(())
}

#[test]
fn update_fee_rejects_non_owner() -> Result<(), RuntimeError> {
    let mut s = publish_and_setup()?;
    let mut pair = instantiate(&mut s)?;
    assert!(pair.update_fee(dec!(0.002), &mut s.env).is_err(), "Fee update without owner proof should fail");
    Ok(())
}

/// Instantiates through a real manifest (as `manifests/instantiate_pair.rtm` does), with the owner badge proof
/// on the transaction's auth zone.
fn instantiate_via_manifest(fixed: bool) -> TransactionReceipt {
    let mut ledger = LedgerSimulatorBuilder::new().build();
    let (public_key, _private_key, account) = ledger.new_allocated_account();
    let package = ledger.compile_and_publish(this_package!());
    let badge = ledger.create_fungible_resource(dec!(1), 0, account);
    let base = ledger.create_fungible_resource(dec!(1000), 6, account);
    let quote = ledger.create_fungible_resource(dec!(1000), 18, account);

    let rule = rule!(require(badge));
    let owner = if fixed { OwnerRole::Fixed(rule) } else { OwnerRole::Updatable(rule) };
    let config = (dec!(0.001), dec!(0.002), dec!(0.0001), dec!(0.9));
    let manifest = ManifestBuilder::new()
        .lock_fee_from_faucet()
        .create_proof_from_account_of_amount(account, badge, dec!(1))
        .call_function(package, "PlazaStablePair", "instantiate_pair", manifest_args!(owner, base, quote, config))
        .build();
    ledger.execute_manifest(manifest, vec![NonFungibleGlobalId::from_public_key(&public_key)])
}

#[test]
fn manifest_instantiation_with_updatable_badge_owner_succeeds() {
    instantiate_via_manifest(false).expect_commit_success();
}

#[test]
fn manifest_instantiation_with_fixed_badge_owner_fails() {
    // `finalize_pool` locks the pools'/LP tokens' owner role for `OwnerRole::Fixed`, which needs the badge rule to
    // be met in the blueprint function's own frame. The manifest's proof is not visible there.
    instantiate_via_manifest(true).expect_specific_failure(|e| matches!(
        e,
        RuntimeError::SystemModuleError(SystemModuleError::AuthError(_))
    ));
}
