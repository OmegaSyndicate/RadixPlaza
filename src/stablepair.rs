use scrypto::prelude::*;
use crate::constants::*;
use crate::curves::*;
use crate::events::*;
use crate::helpers::*;
use crate::types::*;

/// The equilibrium price of a stable pair, base in quote. Unlike in a `PlazaPair` the reference price never moves:
/// `p0` and the spot price at equilibrium are always `PEG`. Base and quote are pegged one to one, but the pricing
/// works for any peg (see `tests/stablepair_peg.rs`, whose expectations are all relative to `p0`).
const PEG: Decimal = ONE;

/// The equilibrium price of a pool's own token in its counter token, which is what the curves work with: `PEG` for
/// the base pool and its inverse for the quote pool.
fn pool_peg(is_quote: bool) -> Decimal {
    match is_quote {
        true => ONE / PEG,
        false => PEG,
    }
}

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
        /// # Events
        ///
        /// * An `AddLiquidityEvent` is emitted.
        pub fn add_liquidity(
            &mut self,
            input_bucket: Bucket,
            co_liquidity_bucket: Option<Bucket>,
        ) -> (Bucket, Option<Bucket>) {
            assert_deposits_open(&self.paused);
            let is_quote = input_bucket.resource_address() == self.quote_address;
            let (mut pool, counter_address) = match is_quote {
                true => (self.quote_pool, self.base_address),
                false => (self.base_pool, self.quote_address),
            };
            add_liquidity_to_pool(&mut self.state, &mut pool, input_bucket, co_liquidity_bucket, counter_address, is_quote)
        }

        /// Redeems LP tokens of the base pool (`is_quote` false) or the quote pool (`is_quote` true).
        ///
        /// # Returns
        ///
        /// * The pool's own tokens.
        /// * The counter tokens the pool held in their place.
        ///
        /// # Events
        ///
        /// * A `RemoveLiquidityEvent` is emitted.
        pub fn remove_liquidity(&mut self, lp_bucket: Bucket, is_quote: bool) -> (Bucket, Bucket) {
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
        /// * If the output doesn't match the quote (a rounding inconsistency in `quote`).
        ///
        /// # Events
        ///
        /// * A `SwapEvent` is emitted.
        pub fn swap(&mut self, mut input_bucket: Bucket) -> (Bucket, Option<Bucket>) {
            assert_swaps_open(&self.paused);
            assert!(input_bucket.amount() > ZERO, "Empty input bucket");

            let input_amount = input_bucket.amount();
            let input_is_quote = input_bucket.resource_address() == self.quote_address;
            let (output_amount, _remainder, fee, allocation, new_state) = self.quote(input_amount, input_is_quote);
            emit_swap_event(input_amount, output_amount, input_is_quote);

            let output_address = if input_is_quote { self.base_address } else { self.quote_address };
            let mut output_bucket = apply_allocation(
                &mut self.base_pool,
                &mut self.quote_pool,
                &mut input_bucket,
                &allocation,
                input_is_quote,
                output_address,
            );

            // Adjust pair state and donate the fee
            self.state = new_state;
            if fee > ZERO {
                self.donate(output_bucket.take(fee), !input_is_quote);
            }
            assert!(output_bucket.amount() == output_amount, "Something doesn't add up");

            (output_bucket, non_empty(input_bucket))
        }

        /// Donates tokens to the pool of their own kind, to the benefit of its liquidity providers. If that token is
        /// in shortage, the target ratio is updated so that the donation adds to the target as well as the actual
        /// reserves.
        ///
        /// # Arguments
        /// * `donation_bucket` - The donated tokens.
        /// * `donation_is_quote` - Whether these are quote (true) or base (false) tokens.
        ///
        /// # Panics
        /// * If the tokens in `donation_bucket` don't match `donation_is_quote`.
        /// * If deposits are paused.
        pub fn donate_to_pool(&mut self, donation_bucket: Bucket, donation_is_quote: bool) {
            assert_deposits_open(&self.paused);
            self.donate(donation_bucket, donation_is_quote);
        }

        /// Donates to the pool of the donated token, unconditionally: `donate_to_pool` for donors and `swap` for the
        /// fee, which keeps swapping possible while deposits are paused.
        fn donate(&mut self, donation_bucket: Bucket, donation_is_quote: bool) {
            let (address, mut pool) = match donation_is_quote {
                true => (self.quote_address, self.quote_pool),
                false => (self.base_address, self.base_pool),
            };
            donate_to_own_pool(&mut self.state, &mut pool, address, donation_bucket, donation_is_quote);
        }

        /// Computes a swap of `input_amount` tokens without executing it. This is where all trade logic lives:
        /// `swap` applies the result as is.
        ///
        /// A trade consists of up to two legs:
        ///
        /// * The incoming leg, if the input token is in shortage: trading towards equilibrium along the `k_in` curve
        ///   in the input token's pool, which receives the input and pays out its surplus counter tokens. If the input
        ///   suffices to reach equilibrium, the pair is reset to equilibrium and the rest of the input continues on
        ///   the outgoing leg.
        /// * The outgoing leg: trading away from equilibrium along the `k_out` curve in the output token's pool. Its
        ///   curve is anchored at the filtered spot price, which decays from the spot price after the last outgoing
        ///   trade towards the spot price of the incoming curve.
        ///
        /// Amounts entering a pool are rounded up and amounts leaving it are rounded down, at the divisibility of
        /// the token concerned.
        ///
        /// # Arguments
        /// * `input_amount` - The amount of input tokens.
        /// * `input_is_quote` - Whether the input tokens are quote (true) or base (false) tokens.
        ///
        /// # Returns
        /// * `output_amount: Decimal` - The output, net of the fee.
        /// * `remainder: Decimal` - The part of the input that can't be traded for lack of liquidity. If the trade would
        ///   pay nothing out net of the fee, this is the whole input, with no fee, allocation or state change.
        /// * `fee: Decimal` - The fee, in output tokens.
        /// * `allocation: TradeAllocation` - The amounts each pool receives and pays out.
        /// * `new_state: PairState` - The state of the pair after the trade.
        ///
        /// # Panics
        /// If `input_amount` is not positive.
        pub fn quote(
            &self,
            input_amount: Decimal,
            input_is_quote: bool
        ) -> (Decimal, Decimal, Decimal, TradeAllocation, PairState) {
            assert!(input_amount > ZERO, "Invalid input amount");
            let config = &self.config;
            let mut state = self.state;

            let (input_pool, output_pool) = match input_is_quote {
                true => (&self.quote_pool, &self.base_pool),
                false => (&self.base_pool, &self.quote_pool),
            };
            let (input_divisibility, output_divisibility) = match input_is_quote {
                true => (self.quote_divisibility, self.base_divisibility),
                false => (self.base_divisibility, self.quote_divisibility),
            };
            let (input_peg, output_peg) = (pool_peg(input_is_quote), pool_peg(!input_is_quote));
            let input_in_shortage = state.in_shortage(input_is_quote);

            // Decay of the spot price filter since the last outgoing trade, per whole minute
            let t = Clock::current_time_rounded_to_minutes().seconds_since_unix_epoch;
            let factor = filter_factor(config.decay_factor, state.last_outgoing, t);

            // Incoming leg. The target is recomputed from the reserves rather than taken from the state, which puts
            // the reserves on the incoming curve and so mops up the excess surplus left by the sparser outgoing curve.
            let (mut incoming_in, mut incoming_out) = (ZERO, ZERO);
            if input_in_shortage {
                let (actual, surplus) = pool_reserves(input_pool);
                let target = match actual > ZERO {
                    true => calc_target_ratio(input_peg, actual, surplus, config.k_in) * actual,
                    false => ZERO,
                };
                let shortfall = target - actual;

                if input_amount < shortfall {
                    incoming_in = input_amount;
                    incoming_out = calc_incoming(input_amount, target, actual, input_peg, config.k_in);
                    state.target_ratio = calc_target_ratio(input_peg, actual + incoming_in, surplus - incoming_out, config.k_in);
                } else {
                    // Equilibrium is reached: the whole surplus is paid out for the shortfall
                    incoming_in = shortfall;
                    incoming_out = surplus;
                    state = equilibrium_state(state.last_outgoing);
                }
                incoming_in = round_in(incoming_in, input_divisibility);
                incoming_out = round_out(incoming_out, output_divisibility);
            }

            // Outgoing leg, for whatever input is left. At this point the output token is either in shortage or
            // at equilibrium, so the state's target ratio and last outgoing spot price are the output pool's.
            let (mut outgoing_in, mut outgoing_out) = (ZERO, ZERO);
            let (actual, surplus) = match incoming_in < input_amount {
                true => pool_reserves(output_pool),
                false => (ZERO, ZERO),
            };
            if actual > ZERO {
                // Having just reached equilibrium, any surplus dust left in the output pool is disregarded.
                let surplus = if input_in_shortage { ZERO } else { surplus };

                // The state's spot price is always base in quote; the output pool's is in its own token.
                let last_out_spot = match input_is_quote {
                    true => state.last_out_spot,
                    false => ONE / state.last_out_spot,
                };

                // Anchor the outgoing curve at the filtered spot price by finding its virtual target
                let incoming_spot = calc_spot(output_peg, state.target_ratio, config.k_in);
                let spot = factor * last_out_spot + (ONE - factor) * incoming_spot;
                let virtual_target = calc_target_from_spot(spot, output_peg, actual, config.k_out);

                outgoing_in = input_amount - incoming_in;
                let amount_out = calc_outgoing(outgoing_in, virtual_target, actual, output_peg, config.k_out);
                outgoing_out = round_out(amount_out, output_divisibility);

                // Store the target ratio of the incoming curve and the spot price on the outgoing curve
                let new_actual = actual - amount_out;
                let new_spot = calc_spot(output_peg, virtual_target / new_actual, config.k_out);
                state.target_ratio = calc_target_ratio(output_peg, new_actual, surplus + outgoing_in, config.k_in);
                (state.shortage, state.last_out_spot) = match input_is_quote {
                    true => (Shortage::BaseShortage, new_spot),
                    false => (Shortage::QuoteShortage, ONE / new_spot),
                };
                state.last_outgoing = t;
            }

            // Without liquidity in the outgoing direction, the input is only partially traded
            let amount_traded = incoming_in + outgoing_in;
            if amount_traded < input_amount {
                state = equilibrium_state(t);
            }

            let output_amount = incoming_out + outgoing_out;
            let fee = round_in(config.fee * output_amount, output_divisibility);
            let allocation = match input_is_quote {
                true => TradeAllocation {
                    quote_quote: incoming_in,
                    quote_base: incoming_out,
                    base_quote: outgoing_in,
                    base_base: outgoing_out,
                },
                false => TradeAllocation {
                    base_base: incoming_in,
                    base_quote: incoming_out,
                    quote_base: outgoing_in,
                    quote_quote: outgoing_out,
                },
            };

            let quote = (output_amount - fee, input_amount - amount_traded, fee, allocation, state);
            refund_without_output(input_amount, self.state, quote)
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
