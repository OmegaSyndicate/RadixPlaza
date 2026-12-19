//! Runs every manifest template in `manifests/` against the package on a `LedgerSimulator`, as one realistic
//! sequence: create the badges, instantiate both kinds of pair, add and remove liquidity, trade, and use every
//! admin control. Each template's placeholders are filled in with simulator addresses and values, and a fee lock
//! is put in front, as a wallet would do. A template that no longer compiles, or no longer matches the package,
//! fails here, and so does a template this test doesn't run.

use defiplaza::types::*;
use radix_transactions::manifest::{compile_manifest_v1, BlobProvider};
use scrypto_test::prelude::*;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

mod common;
use common::*;

struct Runner {
    ledger: DefaultLedgerSimulator,
    public_key: Secp256k1PublicKey,
    account: ComponentAddress,
    /// Values for the placeholders, as they appear in a manifest (addresses in Bech32).
    values: BTreeMap<String, String>,
    /// The templates run so far, relative to `manifests/`.
    run: BTreeSet<String>,
}

impl Runner {
    fn new() -> Self {
        let mut ledger = LedgerSimulatorBuilder::new().build();
        let (public_key, _private_key, account) = ledger.new_allocated_account();
        let mut runner = Runner { ledger, public_key, account, values: BTreeMap::new(), run: BTreeSet::new() };
        runner.set_address("account", account);
        runner
    }

    fn set(&mut self, name: &str, value: impl ToString) {
        self.values.insert(name.to_owned(), value.to_string());
    }

    fn set_address(&mut self, name: &str, address: impl Into<GlobalAddress>) {
        let encoded = AddressBech32Encoder::for_simulator().encode(address.into().as_node_id().as_bytes()).unwrap();
        self.set(name, encoded);
    }

    /// Runs the template at `path` (relative to `manifests/`), with `values` taking precedence over the stored
    /// placeholder values for this run only.
    fn run(&mut self, path: &str, values: &[(&str, &str)]) -> TransactionReceipt {
        let template = std::fs::read_to_string(manifests_dir().join(path)).expect(path);
        let mut text = String::new();
        for line in template.lines() {
            // Fill in the code, not the comment: a `#` outside a string starts one
            let mut in_string = false;
            let comment = line.char_indices()
                .find(|&(_, c)| {
                    if c == '"' {
                        in_string = !in_string;
                    }
                    c == '#' && !in_string
                })
                .map_or(line.len(), |(i, _)| i);
            let mut rest = &line[..comment];
            while let Some(start) = rest.find("${") {
                let end = start + rest[start..].find('}').expect("Unterminated placeholder");
                let name = &rest[start + 2..end];
                let value = values.iter().find(|(n, _)| *n == name).map(|(_, v)| v.to_string())
                    .or_else(|| self.values.get(name).cloned())
                    .unwrap_or_else(|| panic!("{}: no value for placeholder {}", path, name));
                text.push_str(&rest[..start]);
                text.push_str(&value);
                rest = &rest[end + 1..];
            }
            text.push_str(rest);
            text.push('\n');
        }

        // A wallet locks the fee itself; here the faucet pays
        let faucet = AddressBech32Encoder::for_simulator().encode(FAUCET.as_node_id().as_bytes()).unwrap();
        let text = format!("CALL_METHOD Address(\"{}\") \"lock_fee\" Decimal(\"5000\");\n{}", faucet, text);
        let manifest = compile_manifest_v1(&text, &NetworkDefinition::simulator(), BlobProvider::new())
            .unwrap_or_else(|e| panic!("{} does not compile: {:?}", path, e));
        self.run.insert(path.to_owned());
        self.ledger.execute_manifest(manifest, vec![NonFungibleGlobalId::from_public_key(&self.public_key)])
    }

    fn balance(&mut self, token: ResourceAddress) -> Decimal {
        self.ledger.get_component_balance(self.account, token)
    }

    fn pool_unit(&mut self, pool: ComponentAddress) -> ResourceAddress {
        match self.ledger.get_metadata(pool.into(), "pool_unit") {
            Some(MetadataValue::GlobalAddress(address)) => ResourceAddress::try_from(address).unwrap(),
            other => panic!("Unexpected pool_unit metadata: {:?}", other),
        }
    }

    /// Reads a pair with `read/pair_info.rtm`. Output 0 is the fee lock.
    fn pair_info(&mut self, pair: &str) -> ((ComponentAddress, ComponentAddress), PairConfig, PairState, PauseState) {
        let pair = self.values[pair].clone();
        let receipt = self.run("read/pair_info.rtm", &[("pair", &pair)]);
        let result = receipt.expect_commit_success();
        (result.output(2), result.output(3), result.output(4), result.output(5))
    }
}

fn manifests_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("manifests")
}

/// All templates: the `.rtm` files in the subfolders of `manifests/`, relative to it.
fn templates() -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    for folder in std::fs::read_dir(manifests_dir()).unwrap() {
        let folder = folder.unwrap().path();
        if !folder.is_dir() {
            continue;
        }
        for file in std::fs::read_dir(&folder).unwrap() {
            let file = file.unwrap().path();
            if file.extension().is_some_and(|e| e == "rtm") {
                found.insert(file.strip_prefix(manifests_dir()).unwrap().to_string_lossy().into_owned());
            }
        }
    }
    found
}

fn is_auth_error(e: &RuntimeError) -> bool {
    matches!(e, RuntimeError::SystemModuleError(SystemModuleError::AuthError(_)))
}

fn is_panic(message: &'static str) -> impl Fn(&RuntimeError) -> bool {
    move |e| format!("{:?}", e).contains(message)
}

#[test]
fn every_template_runs_against_the_package() {
    let mut r = Runner::new();

    // Badges. The owner badge also owns the package, to claim royalties.
    r.set("badge_name", "DefiPlaza Owner");
    let receipt = r.run("deploy/create_owner_badge.rtm", &[]);
    let owner_badge = receipt.expect_commit_success().new_resource_addresses()[0];
    r.set_address("owner_badge", owner_badge);
    r.set_address("package_owner_badge", owner_badge);
    r.set("owner_badge_id", "#1#");
    r.set("package_owner_badge_id", "#1#");
    let receipt = r.run("deploy/create_guardian_badge.rtm", &[("badge_name", "DefiPlaza Guardian"), ("guardian_supply", "3")]);
    let guardian_badge = receipt.expect_commit_success().new_resource_addresses()[0];
    assert_eq!(r.balance(guardian_badge), dec!(3));
    r.set_address("guardian_badge", guardian_badge);

    let package = r.ledger.publish_package(package_code().clone(), BTreeMap::new(), OwnerRole::Fixed(rule!(require(owner_badge))));
    r.set_address("package", package);
    let account = r.account;
    let [base, quote, stable] = [(); 3].map(|_| r.ledger.create_fungible_resource(dec!(1000000), 18, account));
    r.set_address("base_token", base);
    r.set_address("quote_token", quote);

    // A volatile pair of base and quote with the defaults for a token against USD, and a stable pair of quote and a
    // third token
    let config = [("k_in", "0.1"), ("k_out", "10"), ("fee", "0.01"), ("decay_factor", "0.998"), ("initial_price", "1")];
    let receipt = r.run("deploy/instantiate_pair.rtm", &config);
    let pair = receipt.expect_commit_success().new_component_addresses()[0];
    r.set_address("pair", pair);
    let (quote_str, stable_token_str) = (r.values["quote_token"].clone(), {
        r.set_address("stable_token", stable);
        r.values["stable_token"].clone()
    });
    let stable_config = [("k_in", "0.001"), ("k_out", "0.002"), ("fee", "0.0005"), ("decay_factor", "0.99"),
        ("base_token", quote_str.as_str()), ("quote_token", stable_token_str.as_str())];
    let receipt = r.run("deploy/instantiate_stable_pair.rtm", &stable_config);
    let stable_pair = receipt.expect_commit_success().new_component_addresses()[0];
    r.set_address("stable_pair", stable_pair);

    // Seed both pairs
    let pair_str = r.values["pair"].clone();
    let stable_pair_str = r.values["stable_pair"].clone();
    let base_str = r.values["base_token"].clone();
    for (p, token) in [(&pair_str, &base_str), (&pair_str, &quote_str), (&stable_pair_str, &quote_str), (&stable_pair_str, &stable_token_str)] {
        r.run("liquidity/add_liquidity.rtm", &[("pair", p), ("token", token), ("amount", "10000")]).expect_commit_success();
    }
    let ((base_pool, quote_pool), config, state, paused) = r.pair_info("pair");
    assert!(config.fee == dec!(0.01) && state.shortage == Shortage::Equilibrium && paused == PauseState::default());
    let (base_lp, quote_lp) = (r.pool_unit(base_pool), r.pool_unit(quote_pool));
    assert_eq!((r.balance(base_lp), r.balance(quote_lp)), (dec!(10000), dec!(10000)));
    r.set_address("base_pool", base_pool);
    r.set_address("quote_pool", quote_pool);
    r.set_address("base_lp_token", base_lp);
    r.set_address("quote_lp_token", quote_lp);

    // Quote a trade, then make it with the quoted output as the minimum: in the same minute it is exact
    let receipt = r.run("read/quote.rtm", &[("amount", "100"), ("input_is_quote", "false")]);
    let quoted: Quote = receipt.expect_commit_success().output(1);
    assert!(quoted.output > dec!(0) && quoted.remainder == dec!(0));
    let quote_before = r.balance(quote);
    let min_output = quoted.output.to_string();
    let swap = [("input_token", base_str.as_str()), ("amount", "100"), ("output_token", quote_str.as_str()), ("min_output", min_output.as_str())];
    r.run("trade/swap.rtm", &swap).expect_commit_success();
    assert_eq!(r.balance(quote) - quote_before, quoted.output);
    // Asking for more than the quote aborts
    let too_much = (quoted.output + dec!(1)).to_string();
    let swap_more = [("input_token", base_str.as_str()), ("amount", "100"), ("output_token", quote_str.as_str()), ("min_output", too_much.as_str())];
    r.run("trade/swap.rtm", &swap_more).expect_commit_failure();

    // Base, through quote, to the stable token
    let stable_before = r.balance(stable);
    let hop = [("input_token", base_str.as_str()), ("amount", "50"), ("pair_1", pair_str.as_str()), ("intermediate_token", quote_str.as_str()),
        ("pair_2", stable_pair_str.as_str()), ("output_token", stable_token_str.as_str()), ("min_output", "40")];
    r.run("trade/multi_hop_swap.rtm", &hop).expect_commit_success();
    assert!(r.balance(stable) - stable_before > dec!(40));

    // Selling base left quote in shortage: quote liquidity now needs base as co-liquidity, and the excess
    // co-liquidity comes back
    assert!(r.pair_info("pair").2.shortage == Shortage::QuoteShortage);
    r.run("liquidity/add_liquidity.rtm", &[("token", &quote_str), ("amount", "100")]).expect_specific_failure(is_panic("co-liquidity required"));
    let base_before = r.balance(base);
    let shortage = [("token", quote_str.as_str()), ("amount", "100"), ("counter_token", base_str.as_str()), ("co_amount", "1000")];
    r.run("liquidity/add_liquidity_in_shortage.rtm", &shortage).expect_commit_success();
    let co_spent = base_before - r.balance(base);
    assert!(co_spent > dec!(0) && co_spent < dec!(1000), "co-liquidity spent: {}", co_spent);

    // Remove some base liquidity
    let base_lp_str = r.values["base_lp_token"].clone();
    let base_before = r.balance(base);
    r.run("liquidity/remove_liquidity.rtm", &[("lp_token", &base_lp_str), ("amount", "1000")]).expect_commit_success();
    assert!(r.balance(base) > base_before);
    assert_eq!(r.balance(base_lp), dec!(9000));

    // Donate to the stable pair's quote pool
    r.run("liquidity/donate_to_pool.rtm", &[("pair", &stable_pair_str), ("token", &stable_token_str), ("amount", "10")]).expect_commit_success();

    // Fee
    r.run("admin/update_fee.rtm", &[("new_fee", "0.005")]).expect_commit_success();
    assert_eq!(r.pair_info("pair").1.fee, dec!(0.005));

    // Guardian and pausing. Before set_guardian, the guardian badge can't pause.
    r.run("admin/pause_swaps.rtm", &[]).expect_specific_failure(is_auth_error);
    r.run("admin/set_guardian.rtm", &[]).expect_commit_success();
    r.run("admin/pause_swaps.rtm", &[]).expect_commit_success();
    assert_eq!(r.pair_info("pair").3, PauseState { swaps: true, deposits: false });
    let small_swap = [("input_token", base_str.as_str()), ("amount", "1"), ("output_token", quote_str.as_str()), ("min_output", "0")];
    r.run("trade/swap.rtm", &small_swap).expect_specific_failure(is_panic("Swaps are paused"));
    r.run("admin/pause_deposits.rtm", &[]).expect_commit_success();
    assert_eq!(r.pair_info("pair").3, PauseState { swaps: true, deposits: true });
    r.run("admin/unpause_swaps.rtm", &[]).expect_commit_success();
    r.run("admin/unpause_deposits.rtm", &[]).expect_commit_success();
    assert_eq!(r.pair_info("pair").3, PauseState::default());
    r.run("admin/pause_all.rtm", &[]).expect_commit_success();
    assert_eq!(r.pair_info("pair").3, PauseState { swaps: true, deposits: true });
    r.run("admin/unpause_swaps.rtm", &[]).expect_commit_success();
    r.run("admin/unpause_deposits.rtm", &[]).expect_commit_success();
    r.run("admin/revoke_guardian.rtm", &[]).expect_commit_success();
    r.run("admin/pause_swaps.rtm", &[]).expect_specific_failure(is_auth_error);

    // Metadata and the dApp definition, here the account itself
    let metadata = [("name", "DefiPlaza BASE/QUOTE"), ("description", "A test pair"),
        ("info_url", "https://defiplaza.net"), ("icon_url", "https://defiplaza.net/icon.png")];
    r.run("admin/set_metadata.rtm", &metadata).expect_commit_success();
    assert_eq!(r.ledger.get_metadata(pair.into(), "name"), Some(MetadataValue::String("DefiPlaza BASE/QUOTE".to_owned())));
    r.set_address("dapp_definition", account);
    r.run("admin/set_dapp_definition.rtm", &[]).expect_commit_success();
    r.run("admin/claim_dapp_entities.rtm", &[]).expect_commit_success();
    assert_eq!(r.ledger.get_metadata(base_lp.into(), "dapp_definitions"), Some(MetadataValue::GlobalAddressArray(vec![account.into()])));

    // Royalties from the swaps above
    let xrd_before = r.balance(XRD);
    r.run("admin/claim_royalties.rtm", &[]).expect_commit_success();
    assert!(r.balance(XRD) > xrd_before, "no royalties claimed");

    // Hand the pair to a new owner badge: the old one can no longer change the fee
    let receipt = r.run("deploy/create_owner_badge.rtm", &[("badge_name", "DefiPlaza Owner 2")]);
    let new_owner_badge = receipt.expect_commit_success().new_resource_addresses()[0];
    r.set_address("new_owner_badge", new_owner_badge);
    r.run("admin/transfer_ownership.rtm", &[]).expect_commit_success();
    r.run("admin/update_fee.rtm", &[("new_fee", "0.004")]).expect_specific_failure(is_auth_error);
    let new_owner = r.values["new_owner_badge"].clone();
    r.run("admin/update_fee.rtm", &[("new_fee", "0.004"), ("owner_badge", &new_owner)]).expect_commit_success();

    let missed: Vec<_> = templates().difference(&r.run).cloned().collect();
    assert!(missed.is_empty(), "templates not covered by this test: {:?}", missed);
}
