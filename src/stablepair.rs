use scrypto::prelude::*;
use crate::constants::*;
use crate::events::*;
use crate::helpers::*;
use crate::trade::*;
use crate::types::*;

/// The equilibrium price of a stable pair, base in quote. Unlike in a `PlazaPair` the reference price never moves:
/// `p0` and the spot price at equilibrium are always `PEG`. Base and quote are pegged one to one, but the pricing
/// works for any peg (see `tests/stablepair_peg.rs`, whose expectations are all relative to `p0`).
const PEG: Decimal = ONE;

/// The pair state at equilibrium: no shortage and the spot price back at the peg.
fn equilibrium_state(last_outgoing: i64) -> PairState {
    PairState::equilibrium(PEG, last_outgoing)
}

#[blueprint]
#[events(PairCreatedEvent, SwapEvent, AddLiquidityEvent, RemoveLiquidityEvent, FeeUpdatedEvent, PauseUpdatedEvent)]
mod stablepair {
    enable_package_royalties! {
        instantiate_pair => Free;
        add_liquidity => Free;
        remove_liquidity => Free;
        quote => Free;
        get_state => Free;
        get_config => Free;
        get_tokens => Free;
        get_pools => Free;
        swap => _SWAP_ROYALTY;
        donate_to_pool => Free;
        get_pause_state => Free;
        update_fee => Free;
        pause_swaps => Free;
        pause_deposits => Free;
        unpause_swaps => Free;
        unpause_deposits => Free;
    }

    enable_method_auth! {
        roles {
            guardian => updatable_by: [OWNER];
        },
        methods {
            add_liquidity => PUBLIC;
            remove_liquidity => PUBLIC;
            quote => PUBLIC;
            get_state => PUBLIC;
            get_config => PUBLIC;
            get_tokens => PUBLIC;
            get_pools => PUBLIC;
            swap => PUBLIC;
            donate_to_pool => PUBLIC;
            get_pause_state => PUBLIC;
            update_fee => restrict_to: [OWNER];
            pause_swaps => restrict_to: [guardian, OWNER];
            pause_deposits => restrict_to: [guardian, OWNER];
            unpause_swaps => restrict_to: [OWNER];
            unpause_deposits => restrict_to: [OWNER];
        }
    }

    /// `PlazaStablePair` is a `PlazaPair` for two tokens that are pegged one to one.
    ///
    /// ## Description
    ///
    /// The trading model is that of `PlazaPair`, with two differences that follow from the peg:
    ///
    /// * The equilibrium price `p0` is fixed at `PEG`. It is never re-estimated from the reserves, so there is no
    ///   filtered reference price either: only the spot price after an outgoing trade is filtered.
    /// * Both pairs anchor the outgoing (away from equilibrium) curve by deriving a virtual target for which it
    ///   passes through the filtered spot price, at the reference price: `PEG` here, the filtered `p_ref` in
    ///   `PlazaPair`. They differ in what they store afterwards. `PlazaPair` keeps its real target, which is what
    ///   lets its reference price drift; this pair stores the target ratio that puts the reserves on the incoming
    ///   curve at `PEG`.
    ///
    /// The rest is unchanged: base and quote liquidity are tracked in two separate pools, the fee is taken from the
    /// output and donated back to the pool, and `quote` computes the whole trade so that `swap` only applies it.
    struct PlazaStablePair {
        /// Pool configuration details like fee and other operational parameters.
        config: PairConfig,
        /// Contains dynamic values like the target ratio. `p0` is always `PEG`.
        state: PairState,
        /// ResourceAddress for the base token in the pair.
        base_address: ResourceAddress,
        /// ResourceAddress for the quote token in the pair.
        quote_address: ResourceAddress,
        /// Divisibility of the base token.
        base_divisibility: u8,
        /// Divisibility of the quote token.
        quote_divisibility: u8,
        /// Represents a pool that primarily holds base tokens plus potentially some quote tokens held in their place.
        base_pool: Global<TwoResourcePool>,
        /// Represents a pool that primarily holds quote tokens plus potentially some base tokens held in their place.
        quote_pool: Global<TwoResourcePool>,
        /// Which user actions are currently paused.
        paused: PauseState,
    }

    impl PlazaStablePair {
        /// Instantiates a new PlazaStablePair, at equilibrium and without liquidity.
        ///
        /// # Arguments
        ///
        /// * `owner_role` - The owner of the pair, its pools and their LP tokens. When instantiating from a
        ///   manifest with a badge owner, pass it as `OwnerRole::Updatable` (see `finalize_pool`).
        /// * `base_address` - The base token.
        /// * `quote_address` - The quote token.
        /// * `config` - A `PairConfig` instance containing the configuration for the pair.
        ///
        /// # Panics
        ///
        /// This function will panic if the configuration is out of range, or if either token has a divisibility
        /// below 6.
        ///
        /// # Events
        ///
        /// * A `PairCreatedEvent` is emitted.
        pub fn instantiate_pair(
            owner_role: OwnerRole,
            base_address: ResourceAddress,
            quote_address: ResourceAddress,
            config: PairConfig,
        ) -> Global<PlazaStablePair> {
            validate_config(&config, MIN_K_IN_STABLE);

            // Reserve the address, whose global caller badge will manage the pools
            let (address_reservation, component_address) =
                Runtime::allocate_component_address(PlazaStablePair::blueprint_id());

            let (base_divisibility, quote_divisibility) = token_divisibilities(base_address, quote_address);
            let (base_pool, quote_pool) = create_pools(component_address, base_address, quote_address, &owner_role);

            Runtime::emit_event(PairCreatedEvent{base_address, quote_address, config});

            let now = Clock::current_time_rounded_to_minutes().seconds_since_unix_epoch;
            Self {
                config,
                state: equilibrium_state(now),
                base_address,
                quote_address,
                base_divisibility,
                quote_divisibility,
                base_pool,
                quote_pool,
                paused: PauseState::default(),
            }
            .instantiate()
            .prepare_to_globalize(owner_role)
            .roles(pair_roles())
            .metadata(pair_metadata(
                base_address,
                quote_address,
                "Stable Pair",
                "DefiPlaza trading pair for two tokens pegged one to one",
            ))
            .with_address(address_reservation)
            .globalize()
        }

        /// Adds liquidity to the pool of the token in `input_bucket`, in return for that pool's LP tokens.
        ///
        /// If that token is in shortage, its pool also holds counter tokens, and the liquidity has to be added in
        /// the same ratio: `co_liquidity_bucket` must then hold the counter tokens. If the pool is empty instead,
        /// the shortage is void and the pair is reset to equilibrium.
        ///
        /// # Arguments
        ///
        /// * `input_bucket`: The tokens to add.
        /// * `co_liquidity_bucket`: The counter tokens, required if the token being added is in shortage.
        ///
        /// # Returns
        ///
        /// * The LP tokens.
        /// * The part of the input that was not needed, if any.
        ///
        /// # Panics
        ///
        /// * If `input_bucket` holds neither the base nor the quote token.
        ///
        /// # Events
        ///
        /// * An `AddLiquidityEvent` is emitted.
        pub fn add_liquidity(
            &mut self,
            input_bucket: Bucket,
            co_liquidity_bucket: Option<Bucket>,
        ) -> (Bucket, Option<Bucket>) {
            assert_deposits_open(&self.paused);
            let is_quote = token_is_quote(input_bucket.resource_address(), self.base_address, self.quote_address);
            let (mut pool, counter_address) = match is_quote {
                true => (self.quote_pool, self.base_address),
                false => (self.base_pool, self.quote_address),
            };
            add_liquidity_to_pool(&mut self.state, &mut pool, input_bucket, co_liquidity_bucket, counter_address, is_quote)
        }

        /// Redeems LP tokens of the base pool or of the quote pool, whichever `lp_bucket` holds.
        ///
        /// # Returns
        ///
        /// * The pool's own tokens.
        /// * The counter tokens the pool held in their place.
        ///
        /// # Panics
        ///
        /// * If `lp_bucket` holds neither pool's LP tokens.
        ///
        /// # Events
        ///
        /// * A `RemoveLiquidityEvent` is emitted.
        pub fn remove_liquidity(&mut self, lp_bucket: Bucket) -> (Bucket, Bucket) {
            let is_quote = lp_is_quote(lp_bucket.resource_address(), &self.base_pool, &self.quote_pool);
            let pool = match is_quote {
                true => &mut self.quote_pool,
                false => &mut self.base_pool,
            };
            remove_liquidity_from_pool(pool, lp_bucket, is_quote)
        }

        /// Swaps the tokens in `input_bucket` for the other token of the pair. All amounts are computed by `quote`:
        /// this only moves them between the pools and stores the new state.
        ///
        /// # Returns
        /// * The output tokens, net of the fee.
        /// * The part of the input that could not be traded for lack of liquidity, if any.
        ///
        /// # Panics
        /// * If `input_bucket` is empty.
        /// * If `input_bucket` holds neither the base nor the quote token.
        /// * If the output doesn't match the quote (a rounding inconsistency in `quote`).
        ///
        /// # Events
        ///
        /// * A `SwapEvent` is emitted.
        pub fn swap(&mut self, mut input_bucket: Bucket) -> (Bucket, Option<Bucket>) {
            assert_swaps_open(&self.paused);
            assert!(input_bucket.amount() > ZERO, "Empty input bucket");

            let input_amount = input_bucket.amount();
            let input_is_quote = token_is_quote(input_bucket.resource_address(), self.base_address, self.quote_address);
            let quote = self.quote(input_amount, input_is_quote);
            emit_swap_event(input_amount - quote.remainder, quote.output, input_is_quote);

            // Carry out the quote: pool allocations, the fee and the new state
            let output_address = if input_is_quote { self.base_address } else { self.quote_address };
            let output_bucket = apply_quote(
                &mut self.state,
                &mut self.base_pool,
                &mut self.quote_pool,
                &mut input_bucket,
                &quote,
                input_is_quote,
                output_address,
            );

            (output_bucket, non_empty(input_bucket))
        }

        /// Donates tokens to the pool of their own kind, to the benefit of its liquidity providers. If that token is
        /// in shortage, the target ratio is updated so that the donation adds to the target as well as the actual
        /// reserves.
        ///
        /// # Arguments
        /// * `donation_bucket` - The donated tokens, base or quote.
        ///
        /// # Panics
        /// * If the tokens in `donation_bucket` are neither the base nor the quote token.
        /// * If deposits are paused.
        pub fn donate_to_pool(&mut self, donation_bucket: Bucket) {
            assert_deposits_open(&self.paused);
            let is_quote = token_is_quote(donation_bucket.resource_address(), self.base_address, self.quote_address);
            let mut pool = match is_quote {
                true => self.quote_pool,
                false => self.base_pool,
            };
            donate_to_own_pool(&mut self.state, &mut pool, donation_bucket, is_quote);
        }

        /// Previews a swap of `input_amount` quote (`input_is_quote`) or base tokens without executing it: the output
        /// net of the fee, the untraded remainder, the fee, the per-pool allocation and the pair's state afterwards,
        /// fee included. `swap` does exactly this. If the trade would pay nothing out net of the fee, the whole input
        /// is the remainder, with no fee, allocation or state change.
        ///
        /// The trade logic is shared with the other pair blueprint (`quote_trade` in `trade.rs`); this pair's
        /// reference price is fixed at the peg.
        ///
        /// # Panics
        /// If `input_amount` is not positive.
        pub fn quote(
            &self,
            input_amount: Decimal,
            input_is_quote: bool
        ) -> Quote {
            let now = Clock::current_time_rounded_to_minutes().seconds_since_unix_epoch;
            quote_trade(&self.view(), input_amount, input_is_quote, now)
        }

        /// What the trade engine reads of this pair.
        fn view(&self) -> PairView<'_, LedgerPools<'_>> {
            PairView {
                model: PriceModel::Pegged,
                config: &self.config,
                state: self.state,
                pools: LedgerPools { base_pool: &self.base_pool, quote_pool: &self.quote_pool },
                base_divisibility: self.base_divisibility,
                quote_divisibility: self.quote_divisibility,
            }
        }

        /// Returns the current state of the pair.
        pub fn get_state(&self) -> PairState {
            self.state
        }

        /// Returns the configuration of the pair.
        pub fn get_config(&self) -> PairConfig {
            self.config
        }

        /// Returns the addresses of the base and quote tokens.
        pub fn get_tokens(&self) -> (ResourceAddress, ResourceAddress) {
            (self.base_address, self.quote_address)
        }

        /// Returns the pools holding the base and quote liquidity.
        pub fn get_pools(&self) -> (Global<TwoResourcePool>, Global<TwoResourcePool>) {
            (self.base_pool, self.quote_pool)
        }

        /// Returns the pause state of the pair.
        pub fn get_pause_state(&self) -> PauseState {
            self.paused
        }

        /// Updates the trading fee. Restricted to the owner.
        ///
        /// # Panics
        /// If `new_fee` is negative or not below `ONE_TENTH`.
        ///
        /// # Events
        /// * A `FeeUpdatedEvent` is emitted.
        pub fn update_fee(&mut self, new_fee: Decimal) {
            update_fee(&mut self.config, new_fee);
        }

        /// Pauses `swap`. Allowed to the guardian and the owner; only the owner can unpause.
        ///
        /// # Events
        /// * A `PauseUpdatedEvent` is emitted.
        pub fn pause_swaps(&mut self) {
            self.paused.swaps = true;
            emit_pause_event(&self.paused);
        }

        /// Pauses deposits (see `PauseState`). Allowed to the guardian and the owner; only the owner can unpause.
        /// Removing liquidity is never paused.
        ///
        /// # Events
        /// * A `PauseUpdatedEvent` is emitted.
        pub fn pause_deposits(&mut self) {
            self.paused.deposits = true;
            emit_pause_event(&self.paused);
        }

        /// Resumes `swap`. Restricted to the owner.
        ///
        /// # Events
        /// * A `PauseUpdatedEvent` is emitted.
        pub fn unpause_swaps(&mut self) {
            self.paused.swaps = false;
            emit_pause_event(&self.paused);
        }

        /// Resumes deposits. Restricted to the owner.
        ///
        /// # Events
        /// * A `PauseUpdatedEvent` is emitted.
        pub fn unpause_deposits(&mut self) {
            self.paused.deposits = false;
            emit_pause_event(&self.paused);
        }
    }
}
