//! Admin features of both pair blueprints: fee updates, pausing, the guardian role and component metadata.
//!
//! These run real manifests on a `LedgerSimulator`, so badge proofs come from an account as they would on ledger,
//! and a failed transaction doesn't end the test: each test instantiates a `PlazaPair` and a `PlazaStablePair` in
//! one simulator and checks both.

use defiplaza::types::*;
use scrypto_test::prelude::*;

#[derive(Clone, Copy, Debug)]
enum Kind {
    Plaza,
    Stable,
}

#[derive(Clone, Copy)]
struct Pair {
    kind: Kind,
    address: ComponentAddress,
}

struct Setup {
    ledger: DefaultLedgerSimulator,
    public_key: Secp256k1PublicKey,
    account: ComponentAddress,
    owner_badge: ResourceAddress,
    guardian_badge: ResourceAddress,
    base: ResourceAddress,
    quote: ResourceAddress,
    pairs: [Pair; 2],
}

impl Setup {
    fn new() -> Self {
        let mut ledger = LedgerSimulatorBuilder::new().build();
        let (public_key, _private_key, account) = ledger.new_allocated_account();
        let package = ledger.compile_and_publish(this_package!());
        let owner_badge = ledger.create_fungible_resource(dec!(1), 0, account);
        let guardian_badge = ledger.create_fungible_resource(dec!(1), 0, account);

        let mut s = Setup {
            ledger,
            public_key,
            account,
            owner_badge,
            guardian_badge,
            base: XRD,
            quote: XRD,
            pairs: [Pair { kind: Kind::Plaza, address: FAUCET }, Pair { kind: Kind::Stable, address: FAUCET }],
        };
        s.base = s.create_token("BASE");
        s.quote = s.create_token("QUOTE");

        let owner = OwnerRole::Updatable(rule!(require(owner_badge)));
        let (base, quote) = (s.base, s.quote);
        let plaza_config = (dec!(0.4), dec!(0.9), dec!(0.003), dec!(0.9));
        let stable_config = (dec!(0.001), dec!(0.002), dec!(0.0001), dec!(0.9));
        let plaza = s.instantiate("PlazaPair", package, manifest_args!(owner.clone(), base, quote, plaza_config, dec!(1)));
        let stable = s.instantiate("PlazaStablePair", package, manifest_args!(owner, base, quote, stable_config));
        s.pairs = [Pair { kind: Kind::Plaza, address: plaza }, Pair { kind: Kind::Stable, address: stable }];

        for pair in s.pairs {
            s.add_liquidity(pair, base, dec!(1000)).expect_commit_success();
            s.add_liquidity(pair, quote, dec!(1000)).expect_commit_success();
        }
        s
    }

    fn create_token(&mut self, symbol: &str) -> ResourceAddress {
        let manifest = ManifestBuilder::new()
            .lock_fee_from_faucet()
            .create_fungible_resource(
                OwnerRole::None,
                true,
                18,
                FungibleResourceRoles::default(),
                metadata! { init { "symbol" => symbol.to_owned(), locked; } },
                Some(dec!(1000000)),
            )
            .try_deposit_entire_worktop_or_abort(self.account, None)
            .build();
        let receipt = self.execute(manifest);
        receipt.expect_commit_success().new_resource_addresses()[0]
    }

    fn instantiate(&mut self, blueprint: &str, package: PackageAddress, args: ManifestArgs) -> ComponentAddress {
        let manifest = ManifestBuilder::new()
            .lock_fee_from_faucet()
            .call_function(package, blueprint, "instantiate_pair", args)
            .build();
        let receipt = self.execute(manifest);
        receipt.expect_commit_success().new_component_addresses()[0]
    }

    fn execute(&mut self, manifest: TransactionManifestV1) -> TransactionReceipt {
        self.ledger.execute_manifest(manifest, vec![NonFungibleGlobalId::from_public_key(&self.public_key)])
    }

    /// Calls `method` on `pair` with a proof of each badge in `badges` on the auth zone.
    fn call(&mut self, pair: Pair, badges: &[ResourceAddress], method: &str, args: ManifestArgs) -> TransactionReceipt {
        let mut builder = ManifestBuilder::new().lock_fee_from_faucet();
        for badge in badges {
            builder = builder.create_proof_from_account_of_amount(self.account, *badge, dec!(1));
        }
        let manifest = builder
            .call_method(pair.address, method, args)
            .try_deposit_entire_worktop_or_abort(self.account, None)
            .build();
        self.execute(manifest)
    }

    /// Withdraws `amount` of `token` from the account and passes it to `method` of `pair` with the extra arguments
    /// that `method` takes after the bucket.
    fn call_with_tokens(&mut self, pair: Pair, method: &str, token: ResourceAddress, amount: Decimal) -> TransactionReceipt {
        let is_quote = token == self.quote;
        let manifest = ManifestBuilder::new()
            .lock_fee_from_faucet()
            .withdraw_from_account(self.account, token, amount)
            .take_all_from_worktop(token, "tokens")
            .with_bucket("tokens", |builder, bucket| match method {
                "add_liquidity" => builder.call_method(pair.address, method, manifest_args!(bucket, None::<ManifestBucket>)),
                "swap" => builder.call_method(pair.address, method, manifest_args!(bucket)),
                "donate_to_pool" => builder.call_method(pair.address, method, manifest_args!(bucket, is_quote)),
                "remove_liquidity" => builder.call_method(pair.address, method, manifest_args!(bucket, is_quote)),
                _ => panic!("Unexpected method {}", method),
            })
            .try_deposit_entire_worktop_or_abort(self.account, None)
            .build();
        self.execute(manifest)
    }

    fn add_liquidity(&mut self, pair: Pair, token: ResourceAddress, amount: Decimal) -> TransactionReceipt {
        self.call_with_tokens(pair, "add_liquidity", token, amount)
    }

    fn swap(&mut self, pair: Pair, token: ResourceAddress, amount: Decimal) -> TransactionReceipt {
        self.call_with_tokens(pair, "swap", token, amount)
    }

    /// Redeems `amount` of the base LP tokens of `pair`.
    fn remove_base_liquidity(&mut self, pair: Pair, amount: Decimal) -> TransactionReceipt {
        let receipt = self.call(pair, &[], "get_pools", manifest_args!());
        let (base_pool, _): (ComponentAddress, ComponentAddress) = receipt.expect_commit_success().output(1);
        let lp = match self.ledger.get_metadata(base_pool.into(), "pool_unit") {
            Some(MetadataValue::GlobalAddress(address)) => ResourceAddress::try_from(address).unwrap(),
            other => panic!("Unexpected pool_unit metadata: {:?}", other),
        };
        let manifest = ManifestBuilder::new()
            .lock_fee_from_faucet()
            .withdraw_from_account(self.account, lp, amount)
            .take_all_from_worktop(lp, "lp")
            .with_bucket("lp", |builder, bucket| {
                builder.call_method(pair.address, "remove_liquidity", manifest_args!(bucket, false))
            })
            .try_deposit_entire_worktop_or_abort(self.account, None)
            .build();
        self.execute(manifest)
    }

    fn set_guardian(&mut self, pair: Pair, badges: &[ResourceAddress], guardian: ResourceAddress) -> TransactionReceipt {
        let mut builder = ManifestBuilder::new().lock_fee_from_faucet();
        for badge in badges {
            builder = builder.create_proof_from_account_of_amount(self.account, *badge, dec!(1));
        }
        let manifest = builder.set_role(pair.address, ModuleId::Main, "guardian", rule!(require(guardian))).build();
        self.execute(manifest)
    }

    fn pause_state(&mut self, pair: Pair) -> PauseState {
        let receipt = self.call(pair, &[], "get_pause_state", manifest_args!());
        receipt.expect_commit_success().output(1)
    }

    fn fee(&mut self, pair: Pair) -> Decimal {
        let receipt = self.call(pair, &[], "get_config", manifest_args!());
        let config: PairConfig = receipt.expect_commit_success().output(1);
        config.fee
    }

    /// The payloads of the events named `name` in `receipt`, decoded as `T`.
    fn events<T: ScryptoDecode>(&self, receipt: &TransactionReceipt, name: &str) -> Vec<T> {
        receipt
            .expect_commit_success()
            .application_events
            .iter()
            .filter(|(id, _)| self.ledger.event_name(id) == name)
            .map(|(_, data)| scrypto_decode::<T>(data).unwrap())
            .collect()
    }
}

fn is_auth_error(e: &RuntimeError) -> bool {
    matches!(e, RuntimeError::SystemModuleError(SystemModuleError::AuthError(_)))
}

fn is_panic(message: &'static str) -> impl Fn(&RuntimeError) -> bool {
    move |e| format!("{:?}", e).contains(message)
}

#[test]
fn owner_updates_fee() {
    let mut s = Setup::new();
    for pair in s.pairs {
        let receipt = s.call(pair, &[s.owner_badge], "update_fee", manifest_args!(dec!(0.005)));
        let events: Vec<(Decimal, Decimal)> = s.events(&receipt, "FeeUpdatedEvent");
        let old_fee = match pair.kind {
            Kind::Plaza => dec!(0.003),
            Kind::Stable => dec!(0.0001),
        };
        assert_eq!(events, vec![(old_fee, dec!(0.005))], "{:?}", pair.kind);
        assert_eq!(s.fee(pair), dec!(0.005));

        // The fee is capped below 10%
        s.call(pair, &[s.owner_badge], "update_fee", manifest_args!(dec!(0.1)))
            .expect_specific_failure(is_panic("Invalid fee level"));
        s.call(pair, &[s.owner_badge], "update_fee", manifest_args!(dec!(-0.001)))
            .expect_specific_failure(is_panic("Invalid fee level"));
        assert_eq!(s.fee(pair), dec!(0.005));
    }
}

#[test]
fn fee_update_requires_owner() {
    let mut s = Setup::new();
    for pair in s.pairs {
        s.set_guardian(pair, &[s.owner_badge], s.guardian_badge).expect_commit_success();
        s.call(pair, &[], "update_fee", manifest_args!(dec!(0.005))).expect_specific_failure(is_auth_error);
        s.call(pair, &[s.guardian_badge], "update_fee", manifest_args!(dec!(0.005)))
            .expect_specific_failure(is_auth_error);
    }
}

#[test]
fn paused_swaps_still_allow_quotes_deposits_and_withdrawals() {
    let mut s = Setup::new();
    let (base, quote) = (s.base, s.quote);
    for pair in s.pairs {
        let receipt = s.call(pair, &[s.owner_badge], "pause_swaps", manifest_args!());
        let events: Vec<(bool, bool)> = s.events(&receipt, "PauseUpdatedEvent");
        assert_eq!(events, vec![(true, false)]);
        assert_eq!(s.pause_state(pair), PauseState { swaps: true, deposits: false });

        s.swap(pair, base, dec!(10)).expect_specific_failure(is_panic("Swaps are paused"));
        s.call(pair, &[], "quote", manifest_args!(dec!(10), false)).expect_commit_success();
        s.add_liquidity(pair, quote, dec!(10)).expect_commit_success();
        s.remove_base_liquidity(pair, dec!(10)).expect_commit_success();

        // Pausing is idempotent
        s.call(pair, &[s.owner_badge], "pause_swaps", manifest_args!()).expect_commit_success();

        s.call(pair, &[s.owner_badge], "unpause_swaps", manifest_args!()).expect_commit_success();
        assert_eq!(s.pause_state(pair), PauseState::default());
        s.swap(pair, base, dec!(10)).expect_commit_success();
    }
}

#[test]
fn paused_deposits_still_allow_swaps_and_withdrawals() {
    let mut s = Setup::new();
    let (base, quote) = (s.base, s.quote);
    for pair in s.pairs {
        let receipt = s.call(pair, &[s.owner_badge], "pause_deposits", manifest_args!());
        let events: Vec<(bool, bool)> = s.events(&receipt, "PauseUpdatedEvent");
        assert_eq!(events, vec![(false, true)]);

        s.add_liquidity(pair, base, dec!(10)).expect_specific_failure(is_panic("Deposits are paused"));
        // Swaps donate their fee to the pool, which must not count as a (paused) deposit
        s.swap(pair, base, dec!(10)).expect_commit_success();
        s.swap(pair, quote, dec!(10)).expect_commit_success();
        s.remove_base_liquidity(pair, dec!(10)).expect_commit_success();
        if let Kind::Stable = pair.kind {
            s.call_with_tokens(pair, "donate_to_pool", base, dec!(1))
                .expect_specific_failure(is_panic("Deposits are paused"));
        }

        s.call(pair, &[s.owner_badge], "unpause_deposits", manifest_args!()).expect_commit_success();
        // The swaps may have left either token in shortage, which can only be added with co-liquidity
        let receipt = s.call(pair, &[], "get_state", manifest_args!());
        let state: PairState = receipt.expect_commit_success().output(1);
        let token = if state.in_shortage(false) { quote } else { base };
        s.add_liquidity(pair, token, dec!(10)).expect_commit_success();
        if let Kind::Stable = pair.kind {
            s.call_with_tokens(pair, "donate_to_pool", base, dec!(1)).expect_commit_success();
        }
    }
}

#[test]
fn guardian_can_pause_but_not_unpause() {
    let mut s = Setup::new();
    let base = s.base;
    for pair in s.pairs {
        // There is no guardian until the owner assigns one
        s.call(pair, &[s.guardian_badge], "pause_swaps", manifest_args!()).expect_specific_failure(is_auth_error);
        s.call(pair, &[], "pause_swaps", manifest_args!()).expect_specific_failure(is_auth_error);

        // Only the owner can assign the guardian
        s.set_guardian(pair, &[], s.guardian_badge).expect_specific_failure(is_auth_error);
        s.set_guardian(pair, &[s.owner_badge], s.guardian_badge).expect_commit_success();
        s.set_guardian(pair, &[s.guardian_badge], s.guardian_badge).expect_specific_failure(is_auth_error);

        s.call(pair, &[s.guardian_badge], "pause_swaps", manifest_args!()).expect_commit_success();
        s.call(pair, &[s.guardian_badge], "pause_deposits", manifest_args!()).expect_commit_success();
        assert_eq!(s.pause_state(pair), PauseState { swaps: true, deposits: true });

        s.call(pair, &[s.guardian_badge], "unpause_swaps", manifest_args!()).expect_specific_failure(is_auth_error);
        s.call(pair, &[s.guardian_badge], "unpause_deposits", manifest_args!())
            .expect_specific_failure(is_auth_error);
        s.call(pair, &[], "unpause_swaps", manifest_args!()).expect_specific_failure(is_auth_error);

        // Fully paused, liquidity can still be withdrawn
        s.remove_base_liquidity(pair, dec!(10)).expect_commit_success();

        s.call(pair, &[s.owner_badge], "unpause_swaps", manifest_args!()).expect_commit_success();
        s.call(pair, &[s.owner_badge], "unpause_deposits", manifest_args!()).expect_commit_success();
        s.swap(pair, base, dec!(10)).expect_commit_success();
    }
}

#[test]
fn pair_metadata_is_set_and_owner_updatable() {
    let mut s = Setup::new();
    for pair in s.pairs {
        let name = match pair.kind {
            Kind::Plaza => "DefiPlaza BASE/QUOTE Pair",
            Kind::Stable => "DefiPlaza BASE/QUOTE Stable Pair",
        };
        let address: GlobalAddress = pair.address.into();
        assert_eq!(s.ledger.get_metadata(address, "name"), Some(MetadataValue::String(name.to_owned())));
        assert_eq!(
            s.ledger.get_metadata(address, "info_url"),
            Some(MetadataValue::Url(UncheckedUrl::of("https://defiplaza.net")))
        );
        assert!(matches!(s.ledger.get_metadata(address, "description"), Some(MetadataValue::String(_))));
        assert!(matches!(s.ledger.get_metadata(address, "tags"), Some(MetadataValue::StringArray(_))));
        assert_eq!(s.ledger.get_metadata(address, "dapp_definition"), None);

        let dapp_definition = GlobalAddress::from(s.account);
        let set_dapp_definition = |s: &mut Setup, badges: &[ResourceAddress]| {
            let mut builder = ManifestBuilder::new().lock_fee_from_faucet();
            for badge in badges {
                builder = builder.create_proof_from_account_of_amount(s.account, *badge, dec!(1));
            }
            s.execute(builder.set_metadata(pair.address, "dapp_definition", dapp_definition).build())
        };
        set_dapp_definition(&mut s, &[]).expect_specific_failure(is_auth_error);
        let owner_badge = s.owner_badge;
        set_dapp_definition(&mut s, &[owner_badge]).expect_commit_success();
        assert_eq!(
            s.ledger.get_metadata(address, "dapp_definition"),
            Some(MetadataValue::GlobalAddress(dapp_definition))
        );
    }
}
