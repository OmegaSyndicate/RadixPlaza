//! A `LedgerSimulator` with one `PlazaPair` and one `PlazaStablePair` on the same two tokens, driven by real manifests
//! from one account. Badge proofs come from that account as they would on ledger, events and balances can be read
//! from receipts, and a failed transaction doesn't end the test.

use scrypto_test::prelude::*;

use super::publish_on_ledger;

#[derive(Clone, Copy, Debug)]
pub enum Kind {
    Plaza,
    Stable,
}

#[derive(Clone, Copy)]
pub struct Pair {
    pub kind: Kind,
    pub address: ComponentAddress,
}

pub struct Setup {
    pub ledger: DefaultLedgerSimulator,
    pub public_key: Secp256k1PublicKey,
    pub account: ComponentAddress,
    pub owner_badge: ResourceAddress,
    pub guardian_badge: ResourceAddress,
    pub base: ResourceAddress,
    pub quote: ResourceAddress,
    pub pairs: [Pair; 2],
}

impl Setup {
    /// Both pairs, owned by `owner_badge`, each with 1000 base and 1000 quote tokens of liquidity. The tokens have 18
    /// decimals and the account holds the rest of their supply of a million.
    pub fn new() -> Self {
        let mut ledger = LedgerSimulatorBuilder::new().build();
        let (public_key, _private_key, account) = ledger.new_allocated_account();
        let package = publish_on_ledger(&mut ledger);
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

    pub fn execute(&mut self, manifest: TransactionManifestV1) -> TransactionReceipt {
        self.ledger.execute_manifest(manifest, vec![NonFungibleGlobalId::from_public_key(&self.public_key)])
    }

    /// Calls `method` on `pair` with a proof of each badge in `badges` on the auth zone.
    pub fn call(&mut self, pair: Pair, badges: &[ResourceAddress], method: &str, args: ManifestArgs) -> TransactionReceipt {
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

    /// Withdraws `amount` of `token` from the account and passes it to `method` of `pair`, which takes the bucket as
    /// its only argument (`add_liquidity` gets no co-liquidity). Whatever comes back goes to the account.
    pub fn call_with_tokens(&mut self, pair: Pair, method: &str, token: ResourceAddress, amount: Decimal) -> TransactionReceipt {
        match method {
            "add_liquidity" => self.deposit(pair, token, amount, None),
            "swap" | "donate_to_pool" | "remove_liquidity" => {
                let manifest = ManifestBuilder::new()
                    .lock_fee_from_faucet()
                    .withdraw_from_account(self.account, token, amount)
                    .take_all_from_worktop(token, "tokens")
                    .with_bucket("tokens", |builder, bucket| builder.call_method(pair.address, method, manifest_args!(bucket)))
                    .try_deposit_entire_worktop_or_abort(self.account, None)
                    .build();
                self.execute(manifest)
            }
            _ => panic!("Unexpected method {}", method),
        }
    }

    pub fn add_liquidity(&mut self, pair: Pair, token: ResourceAddress, amount: Decimal) -> TransactionReceipt {
        self.deposit(pair, token, amount, None)
    }

    /// Adds `amount` of `token` to `pair`, with `co_amount` of the other token as co-liquidity if given.
    pub fn deposit(&mut self, pair: Pair, token: ResourceAddress, amount: Decimal, co_amount: Option<Decimal>) -> TransactionReceipt {
        let counter = if token == self.base { self.quote } else { self.base };
        let mut builder = ManifestBuilder::new()
            .lock_fee_from_faucet()
            .withdraw_from_account(self.account, token, amount)
            .take_all_from_worktop(token, "tokens");
        if let Some(co_amount) = co_amount {
            builder = builder
                .withdraw_from_account(self.account, counter, co_amount)
                .take_all_from_worktop(counter, "co");
        }
        let manifest = builder
            .with_name_lookup(|builder, lookup| {
                let co = co_amount.map(|_| lookup.bucket("co"));
                builder.call_method(pair.address, "add_liquidity", manifest_args!(lookup.bucket("tokens"), co))
            })
            .try_deposit_entire_worktop_or_abort(self.account, None)
            .build();
        self.execute(manifest)
    }

    pub fn swap(&mut self, pair: Pair, token: ResourceAddress, amount: Decimal) -> TransactionReceipt {
        self.call_with_tokens(pair, "swap", token, amount)
    }

    /// The LP token of the quote pool (`is_quote`) or the base pool of `pair`.
    pub fn lp_token(&mut self, pair: Pair, is_quote: bool) -> ResourceAddress {
        let receipt = self.call(pair, &[], "get_pools", manifest_args!());
        let (base_pool, quote_pool): (ComponentAddress, ComponentAddress) = receipt.expect_commit_success().output(1);
        let pool = if is_quote { quote_pool } else { base_pool };
        match self.ledger.get_metadata(pool.into(), "pool_unit") {
            Some(MetadataValue::GlobalAddress(address)) => ResourceAddress::try_from(address).unwrap(),
            other => panic!("Unexpected pool_unit metadata: {:?}", other),
        }
    }

    /// Redeems `amount` of the LP tokens of the quote pool (`is_quote`) or the base pool of `pair`.
    pub fn remove_liquidity(&mut self, pair: Pair, is_quote: bool, amount: Decimal) -> TransactionReceipt {
        let lp = self.lp_token(pair, is_quote);
        self.call_with_tokens(pair, "remove_liquidity", lp, amount)
    }

    /// The account's balance of `token`.
    pub fn balance(&mut self, token: ResourceAddress) -> Decimal {
        self.ledger.get_component_balance(self.account, token)
    }

    /// The payloads of the events named `name` in `receipt`, decoded as `T`.
    pub fn events<T: ScryptoDecode>(&self, receipt: &TransactionReceipt, name: &str) -> Vec<T> {
        receipt
            .expect_commit_success()
            .application_events
            .iter()
            .filter(|(id, _)| self.ledger.event_name(id) == name)
            .map(|(_, data)| scrypto_decode::<T>(data).unwrap())
            .collect()
    }
}
