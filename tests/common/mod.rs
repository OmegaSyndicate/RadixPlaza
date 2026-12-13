//! Fixtures shared by the integration test binaries. Each `tests/*.rs` file is its own crate and includes this module
//! with `mod common;`, so a helper one binary doesn't use is not dead code.
#![allow(dead_code)]

pub mod ledger;

use defiplaza::types::PairState;
use scrypto_test::prelude::*;
use std::sync::OnceLock;

/// The package, compiled to WASM once per test binary rather than once per test.
pub fn package_code() -> &'static (Vec<u8>, PackageDefinition) {
    static CODE: OnceLock<(Vec<u8>, PackageDefinition)> = OnceLock::new();
    CODE.get_or_init(|| PackageFactory::compile(this_package!(), CompileProfile::Fast))
}

/// Publishes the package in `env`.
pub fn publish(env: &mut DefaultTestEnvironment) -> Result<PackageAddress, RuntimeError> {
    let (code, definition) = package_code().clone();
    PackageFactory::publish_advanced(OwnerRole::None, definition, code, Default::default(), None, env)
}

/// Publishes the package on `ledger`.
pub fn publish_on_ledger(ledger: &mut DefaultLedgerSimulator) -> PackageAddress {
    ledger.publish_package(package_code().clone(), BTreeMap::new(), OwnerRole::None)
}

/// Asserts that `result` failed with an application panic whose message starts with `message`.
pub fn assert_panics_with<T>(result: Result<T, RuntimeError>, message: &str) {
    match result {
        Ok(_) => panic!("Should have failed with \"{}\"", message),
        Err(e) => assert!(
            matches!(e, RuntimeError::ApplicationError(ApplicationError::PanicMessage(ref pm)) if pm.starts_with(message)),
            "Actual error: {:?}", e
        ),
    }
}

/// A token that belongs to neither pool of a pair.
pub fn foreign_token(env: &mut DefaultTestEnvironment) -> Result<Bucket, RuntimeError> {
    Ok(ResourceBuilder::new_fungible(OwnerRole::None).divisibility(18).mint_initial_supply(1000, env)?.into())
}

/// Asserts that `what` left the pair state as it was.
pub fn assert_same_state(a: &PairState, b: &PairState, what: &str) {
    assert!(
        a.p0 == b.p0 && a.shortage == b.shortage && a.target_ratio == b.target_ratio
            && a.last_outgoing == b.last_outgoing && a.last_out_spot == b.last_out_spot,
        "{} changed the state", what
    );
}
