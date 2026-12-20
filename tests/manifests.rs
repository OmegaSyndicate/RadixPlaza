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
        self.set(name, encode(address));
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

/// An address as it appears in a manifest on the simulator, in Bech32.
fn encode(address: impl Into<GlobalAddress>) -> String {
    AddressBech32Encoder::for_simulator().encode(address.into().as_node_id().as_bytes()).unwrap()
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

    // Seed both pairs. A new pool mints one LP token per token added.
    let pair_str = r.values["pair"].clone();
    let stable_pair_str = r.values["stable_pair"].clone();
    let base_str = r.values["base_token"].clone();
    let ((base_pool, quote_pool), _, _, _) = r.pair_info("pair");
    let ((stable_base_pool, stable_quote_pool), _, _, _) = r.pair_info("stable_pair");
    let seeds = [(&pair_str, &base_str, base_pool), (&pair_str, &quote_str, quote_pool),
        (&stable_pair_str, &quote_str, stable_base_pool), (&stable_pair_str, &stable_token_str, stable_quote_pool)];
    for (p, token, pool) in seeds {
        let lp = encode(r.pool_unit(pool));
        let seed = [("pair", p.as_str()), ("token", token), ("amount", "10000"), ("lp_token", &lp), ("min_lp_amount", "10000")];
        r.run("liquidity/add_liquidity.rtm", &seed).expect_commit_success();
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
    let quote_lp_str = r.values["quote_lp_token"].clone();
    let single_sided = [("token", quote_str.as_str()), ("amount", "100"), ("lp_token", &quote_lp_str), ("min_lp_amount", "0")];
    r.run("liquidity/add_liquidity.rtm", &single_sided).expect_specific_failure(is_panic("co-liquidity required"));
    let base_before = r.balance(base);
    let shortage = [("token", quote_str.as_str()), ("amount", "100"), ("counter_token", base_str.as_str()), ("co_amount", "1000"),
        ("lp_token", &quote_lp_str), ("min_lp_amount", "100"), ("min_co_change", "990")];
    r.run("liquidity/add_liquidity_in_shortage.rtm", &shortage).expect_commit_success();
    let co_spent = base_before - r.balance(base);
    assert!(co_spent > dec!(0) && co_spent < dec!(10), "co-liquidity spent: {}", co_spent);
    assert!(r.balance(quote_lp) > dec!(10100), "quote LP tokens: {}", r.balance(quote_lp));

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

/// A `PlazaPair` of two 18-decimal tokens with the defaults for a token against USD, 10,000 of each, and quote in
/// shortage after a sale of 1,000 base. The placeholders of `add_liquidity_in_shortage.rtm` are set for a deposit
/// of 100 quote with up to `co_amount` base as co-liquidity; the pool's ratio needs about 11.
struct ShortageDeposit {
    r: Runner,
    base: ResourceAddress,
    quote: ResourceAddress,
    quote_lp: ResourceAddress,
    co_amount: Decimal,
}

impl ShortageDeposit {
    fn new(co_amount: Decimal) -> Self {
        let mut r = Runner::new();
        let account = r.account;
        let receipt = r.run("deploy/create_owner_badge.rtm", &[("badge_name", "Owner")]);
        r.set_address("owner_badge", receipt.expect_commit_success().new_resource_addresses()[0]);
        let package = publish_on_ledger(&mut r.ledger);
        r.set_address("package", package);
        let [base, quote] = [(); 2].map(|_| r.ledger.create_fungible_resource(dec!(1000000), 18, account));
        r.set_address("base_token", base);
        r.set_address("quote_token", quote);

        let config = [("k_in", "0.1"), ("k_out", "10"), ("fee", "0.01"), ("decay_factor", "0.998"), ("initial_price", "1")];
        let receipt = r.run("deploy/instantiate_pair.rtm", &config);
        r.set_address("pair", receipt.expect_commit_success().new_component_addresses()[0]);
        let ((base_pool, quote_pool), _, _, _) = r.pair_info("pair");
        let (base_lp, quote_lp) = (r.pool_unit(base_pool), r.pool_unit(quote_pool));
        for (token, lp) in [(base, base_lp), (quote, quote_lp)] {
            let (token, lp) = (encode(token), encode(lp));
            let seed = [("token", token.as_str()), ("amount", "10000"), ("lp_token", &lp), ("min_lp_amount", "10000")];
            r.run("liquidity/add_liquidity.rtm", &seed).expect_commit_success();
        }

        let mut setup = ShortageDeposit { r, base, quote, quote_lp, co_amount };
        setup.swap(base, quote, dec!(1000));
        assert!(setup.r.pair_info("pair").2.shortage == Shortage::QuoteShortage);

        setup.r.set_address("token", quote);
        setup.r.set_address("counter_token", base);
        setup.r.set_address("lp_token", quote_lp);
        setup.r.set("amount", "100");
        setup.r.set("co_amount", co_amount);
        setup
    }

    fn swap(&mut self, input: ResourceAddress, output: ResourceAddress, amount: Decimal) {
        let (input, output, amount) = (encode(input), encode(output), amount.to_string());
        let swap = [("input_token", input.as_str()), ("amount", &amount), ("output_token", &output), ("min_output", "0")];
        self.r.run("trade/swap.rtm", &swap).expect_commit_success();
    }

    /// Makes the deposit with the given minimums. Returns the receipt, the LP tokens received and the co-liquidity
    /// that came back.
    fn deposit(&mut self, min_lp_amount: Decimal, min_co_change: Decimal) -> (TransactionReceipt, Decimal, Decimal) {
        let (lp_before, base_before) = (self.r.balance(self.quote_lp), self.r.balance(self.base));
        let (min_lp, min_co) = (min_lp_amount.to_string(), min_co_change.to_string());
        let receipt = self.r.run("liquidity/add_liquidity_in_shortage.rtm", &[("min_lp_amount", &min_lp), ("min_co_change", &min_co)]);
        let lp = self.r.balance(self.quote_lp) - lp_before;
        let co_change = self.co_amount - (base_before - self.r.balance(self.base));
        (receipt, lp, co_change)
    }

    /// The minimums a depositor would set: 0.1% below what a deposit without minimums returns. That deposit stands in
    /// for the preview, and leaves the pool's ratio and its reserves per LP token as they were.
    fn minimums(&mut self) -> (Decimal, Decimal) {
        let (receipt, lp, co_change) = self.deposit(dec!(0), dec!(0));
        receipt.expect_commit_success();
        assert!(lp > dec!(0) && co_change > dec!(0), "LP tokens {}, co-liquidity change {}", lp, co_change);
        (lp * dec!(0.999), co_change * dec!(0.999))
    }
}

/// Whether `e` is a failed `ASSERT_WORKTOP_CONTAINS` on `resource`.
fn is_assertion_on(resource: ResourceAddress) -> impl Fn(&RuntimeError) -> bool {
    move |e| matches!(e,
        RuntimeError::ApplicationError(ApplicationError::WorktopError(WorktopError::AssertionFailed(
            ResourceConstraintsError::ResourceConstraintFailed { resource_address, .. }
        ))) if *resource_address == resource)
}

#[test]
fn shortage_deposit_passes_its_minimums_when_the_pool_is_unchanged() {
    let mut s = ShortageDeposit::new(dec!(12));
    let (min_lp, min_co) = s.minimums();
    let (receipt, lp, co_change) = s.deposit(min_lp, min_co);
    receipt.expect_commit_success();
    assert!(lp >= min_lp && co_change >= min_co);
}

/// Buying quote from the quote pool raises the base it holds per quote token, so the deposit needs more co-liquidity.
#[test]
fn shortage_deposit_aborts_after_a_purchase_of_its_token() {
    // With ample co-liquidity, the quote added still sets the LP tokens: there are more of them, because the pool
    // holds less quote, so only the smaller co-liquidity change shows that the pool moved
    let mut s = ShortageDeposit::new(dec!(100));
    let (min_lp, min_co) = s.minimums();
    s.swap(s.base, s.quote, dec!(300));
    let (receipt, _, _) = s.deposit(min_lp, min_co);
    receipt.expect_specific_failure(is_assertion_on(s.base));
    let (receipt, lp, co_change) = s.deposit(dec!(0), dec!(0));
    receipt.expect_commit_success();
    assert!(lp > min_lp && co_change < min_co, "LP tokens {} (minimum {}), co-liquidity change {} (minimum {})", lp, min_lp, co_change, min_co);

    // With about 10% spare, the co-liquidity runs out first and sets the LP tokens, so fewer are minted
    let mut s = ShortageDeposit::new(dec!(12));
    let (min_lp, min_co) = s.minimums();
    s.swap(s.base, s.quote, dec!(300));
    let (receipt, _, _) = s.deposit(min_lp, min_co);
    receipt.expect_specific_failure(is_assertion_on(s.quote_lp));
    let (receipt, lp, co_change) = s.deposit(dec!(0), dec!(0));
    receipt.expect_commit_success();
    assert!(lp < min_lp && co_change == dec!(0), "LP tokens {} (minimum {}), co-liquidity change {}", lp, min_lp, co_change);
}

/// Selling quote to the quote pool, toward equilibrium, adds quote per LP token, so 100 quote mints fewer of them.
#[test]
fn shortage_deposit_aborts_after_a_sale_of_its_token() {
    let mut s = ShortageDeposit::new(dec!(12));
    let (min_lp, min_co) = s.minimums();
    s.swap(s.quote, s.base, dec!(300));
    assert!(s.r.pair_info("pair").2.shortage == Shortage::QuoteShortage);
    let (receipt, _, _) = s.deposit(min_lp, min_co);
    receipt.expect_specific_failure(is_assertion_on(s.quote_lp));
    let (receipt, lp, _) = s.deposit(dec!(0), dec!(0));
    receipt.expect_commit_success();
    assert!(lp < min_lp, "LP tokens {} against a minimum of {}", lp, min_lp);
}
