//! Which tokens a pair accepts, for both blueprints: a pair only lists tokens that nobody can take out of its pools,
//! lock there or keep the pools from moving, now or later (`validate_tokens`).

use defiplaza::pair::plazapair_test::*;
use defiplaza::stablepair::stablepair_test::*;
use defiplaza::types::*;
use scrypto_test::prelude::*;

mod common;
use common::*;

const CONFIG: PairConfig = PairConfig {
    k_in: dec!(0.1),
    k_out: dec!(10),
    fee: dec!(0.01),
    decay_factor: dec!(0.998),
};

type Builder = InProgressResourceBuilder<FungibleResourceType>;

#[derive(Clone, Copy, Debug)]
enum Blueprint {
    Plaza,
    Stable,
}

const BLUEPRINTS: [Blueprint; 2] = [Blueprint::Plaza, Blueprint::Stable];

/// Instantiates a `blueprint` pair of a plain token and a token made by `roles`, which is the quote token if
/// `as_quote` and the base token otherwise.
fn instantiate_with(blueprint: Blueprint, as_quote: bool, roles: fn(Builder) -> Builder) -> Result<(), RuntimeError> {
    let mut env = DefaultTestEnvironment::new();
    let package = publish(&mut env)?;
    let plain = ResourceBuilder::new_fungible(OwnerRole::None).divisibility(18).mint_initial_supply(1000, &mut env)?;
    let tested = roles(ResourceBuilder::new_fungible(OwnerRole::None).divisibility(18))
        .mint_initial_supply(1000, &mut env)?;
    let (plain, tested) = (plain.resource_address(&mut env)?, tested.resource_address(&mut env)?);
    let (base, quote) = match as_quote {
        true => (plain, tested),
        false => (tested, plain),
    };
    instantiate(&mut env, package, blueprint, base, quote)
}

fn instantiate(
    env: &mut DefaultTestEnvironment,
    package: PackageAddress,
    blueprint: Blueprint,
    base: ResourceAddress,
    quote: ResourceAddress,
) -> Result<(), RuntimeError> {
    match blueprint {
        Blueprint::Plaza => PlazaPair::instantiate_pair(OwnerRole::None, base, quote, CONFIG, dec!(1), package, env).map(|_| ()),
        Blueprint::Stable => PlazaStablePair::instantiate_pair(OwnerRole::None, base, quote, CONFIG, package, env).map(|_| ()),
    }
}

/// Asserts that every blueprint rejects a token made by `roles` with `message`, as base and as quote token.
fn assert_rejected(roles: fn(Builder) -> Builder, message: &str) {
    for blueprint in BLUEPRINTS {
        for as_quote in [false, true] {
            println!("{:?} pair, token as {}", blueprint, if as_quote { "quote" } else { "base" });
            assert_panics_with(instantiate_with(blueprint, as_quote, roles), message);
        }
    }
}

/// Asserts that every blueprint accepts a token made by `roles`, as base and as quote token.
fn assert_accepted(roles: fn(Builder) -> Builder) -> Result<(), RuntimeError> {
    for blueprint in BLUEPRINTS {
        for as_quote in [false, true] {
            instantiate_with(blueprint, as_quote, roles)?;
        }
    }
    Ok(())
}

#[test]
fn accepts_a_token_with_default_rules() -> Result<(), RuntimeError> {
    assert_accepted(|builder| builder)
}

#[test]
fn accepts_a_token_that_its_owner_can_mint_and_burn() -> Result<(), RuntimeError> {
    assert_accepted(|builder| builder
        .mint_roles(mint_roles! { minter => rule!(allow_all); minter_updater => rule!(allow_all); })
        .burn_roles(burn_roles! { burner => rule!(allow_all); burner_updater => rule!(allow_all); }))
}

#[test]
fn accepts_recall_and_freeze_rules_locked_to_nobody() -> Result<(), RuntimeError> {
    assert_accepted(|builder| builder
        .recall_roles(recall_roles! { recaller => rule!(deny_all); recaller_updater => rule!(deny_all); })
        .freeze_roles(freeze_roles! { freezer => rule!(deny_all); freezer_updater => rule!(deny_all); }))
}

#[test]
fn accepts_xrd() -> Result<(), RuntimeError> {
    for blueprint in BLUEPRINTS {
        let mut env = DefaultTestEnvironment::new();
        let package = publish(&mut env)?;
        let token = ResourceBuilder::new_fungible(OwnerRole::None).divisibility(18).mint_initial_supply(1000, &mut env)?;
        let token = token.resource_address(&mut env)?;
        instantiate(&mut env, package, blueprint, XRD, token)?;
    }
    Ok(())
}

#[test]
fn rejects_a_recallable_token() {
    assert_rejected(
        |builder| builder.recall_roles(recall_roles! { recaller => rule!(allow_all); recaller_updater => rule!(deny_all); }),
        "Token can be recalled",
    );
}

#[test]
fn rejects_a_token_that_can_be_made_recallable() {
    assert_rejected(
        |builder| builder.recall_roles(recall_roles! { recaller => rule!(deny_all); recaller_updater => rule!(allow_all); }),
        "Token can be recalled",
    );
}

#[test]
fn rejects_a_freezable_token() {
    assert_rejected(
        |builder| builder.freeze_roles(freeze_roles! { freezer => rule!(allow_all); freezer_updater => rule!(deny_all); }),
        "Token can be frozen",
    );
}

#[test]
fn rejects_a_token_that_can_be_made_freezable() {
    assert_rejected(
        |builder| builder.freeze_roles(freeze_roles! { freezer => rule!(deny_all); freezer_updater => rule!(allow_all); }),
        "Token can be frozen",
    );
}

#[test]
fn rejects_a_token_with_restricted_withdrawals() {
    assert_rejected(
        |builder| builder.withdraw_roles(withdraw_roles! { withdrawer => rule!(deny_all); withdrawer_updater => rule!(deny_all); }),
        "Token withdrawals can be restricted",
    );
}

#[test]
fn rejects_a_token_whose_withdrawals_can_be_restricted() {
    assert_rejected(
        |builder| builder.withdraw_roles(withdraw_roles! { withdrawer => rule!(allow_all); withdrawer_updater => rule!(allow_all); }),
        "Token withdrawals can be restricted",
    );
}

#[test]
fn rejects_a_token_with_restricted_deposits() {
    assert_rejected(
        |builder| builder.deposit_roles(deposit_roles! { depositor => rule!(deny_all); depositor_updater => rule!(deny_all); }),
        "Token deposits can be restricted",
    );
}

#[test]
fn rejects_a_token_whose_deposits_can_be_restricted() {
    assert_rejected(
        |builder| builder.deposit_roles(deposit_roles! { depositor => rule!(allow_all); depositor_updater => rule!(allow_all); }),
        "Token deposits can be restricted",
    );
}
