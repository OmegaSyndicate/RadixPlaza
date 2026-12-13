use scrypto::prelude::*;
use crate::constants::*;
use crate::curves::*;
use crate::events::*;
use crate::helpers::*;
use crate::types::*;

#[blueprint]
#[events(SwapEvent, AddLiquidityEvent, RemoveLiquidityEvent, FeeUpdatedEvent, PauseUpdatedEvent)]
mod plazapair {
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
            get_pause_state => PUBLIC;
            update_fee => restrict_to: [OWNER];
            pause_swaps => restrict_to: [guardian, OWNER];
            pause_deposits => restrict_to: [guardian, OWNER];
            unpause_swaps => restrict_to: [OWNER];
            unpause_deposits => restrict_to: [OWNER];
        }
    }

    /// `PlazaPair` struct represents a liquidity pair with a fixed curve configuration
    ///
    /// ## Description
    ///
    /// The pair is a generalization of the Dodo liquidity pool. It allows users to trade between a BASE token
    /// and a QUOTE token, as well as supply liquidity to it. It keeps track of BASE and QUOTE liquidity separately,
    /// always pushing the pool back towards equilibrium. The key mechanism that it uses to achieve this is by varying
    /// the degree of liquidity concentration on trades depending on their direction wrt equilibrium.
    ///
    /// This struct also stores configuration and state information for this pair.
    struct PlazaPair {
        /// Pool configuration details like fee and other operational parameters.
        config: PairConfig,
        /// Contains dynamic values like the reference price and target ratio.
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

    impl PlazaPair {
        /// Instantiates a new PlazaPair.
        /// 
        /// The function sets the state of the newly created PlazaPair and creates two `TwoResourcePool`s (base and 
        /// quote). It asserts a series of conditions relating to the input parameters to ensure they are within
        /// acceptable ranges. It also creates two Vaults for the minimal liquidity. This is used in `add_liquidity`
        /// operations if the pool is empty. The pair will be initialised without liquidity, so liquidity needs
        /// to be added before any trades can take place.
        ///
        /// # Arguments
        ///
        /// * `owner_role` - the owner of PlazaPair.
        /// * `base_bucket` - The bucket for the base token.
        /// * `quote_bucket` - The bucket for the quote token.
        /// * `config` - A `PairConfig` instance containing the configuration for the PlazaPair.
        /// * `initial_price` - The initial price of the currency pair.
        ///
        /// # Panics
        ///
        /// This function will panic if constraints on the parameters are not met (such as invalid base amount,
        /// quote amount, dissolve delay, fee level or decay factor).
        ///
        /// # Returns
        ///
        /// * A `Global<PlazaPair>` instance.
        pub fn instantiate_pair(
            owner_role: OwnerRole,
            base_address: ResourceAddress,
            quote_address: ResourceAddress,
            config: PairConfig,
            initial_price: Decimal,
        ) -> Global<PlazaPair> {
            validate_config(&config, MIN_K_IN);
            assert!(initial_price > ZERO, "Invalid price");

            // Reserve the address, whose global caller badge will manage the pools
            let (address_reservation, component_address) =
                Runtime::allocate_component_address(PlazaPair::blueprint_id());

            let (base_divisibility, quote_divisibility) = token_divisibilities(base_address, quote_address);
            let (base_pool, quote_pool) = create_pools(component_address, base_address, quote_address, &owner_role);

            // Instantiate a PlazaPair component
            let now = Clock::current_time_rounded_to_minutes().seconds_since_unix_epoch;
            Self {
                config,
                state: PairState::equilibrium(initial_price, now),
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
            .metadata(pair_metadata(base_address, quote_address, "Pair", "DefiPlaza trading pair"))
            .with_address(address_reservation)
            .globalize()
        }

        /// Adds liquidity to the appropriate pool in return for LP tokens.
        ///
        /// This function takes an `input_bucket` representing the amount of liquidity to be added to the pool. 
        /// The `is_quote` boolean determines whether the liquidity is added to the quote pool (true) or the 
        /// base pool (false). Depending on the state of the selected pool and if it's in shortage, the function
        /// performs various calculations to ensure the correct amount of LP tokens are minted and returned.
        ///
        /// # Arguments
        ///
        /// * `input_bucket`: A `Bucket` object representing the amount of liquidity being added to the pool.
        /// * `co_liquidity_bucket`: An optional bucket that is contains the counter liquidity tokens in case the
        ///   token that is being added is currently in shortage.
        ///
        /// # Returns
        ///
        /// * A `Bucket` object representing the amount of LP tokens received in exchange for the added liquidity.
        /// * An `Option<Bucket>` object representing the remainder if there is any.
        ///
        /// # Panics
        ///
        /// * This function may panic if it cannot find the remainder bucket from the pool's `contribute`
        ///   call when the pool is not in shortage.
        ///
        /// # Events
        ///
        /// * An `AddLiquidityEvent` is emitted after the liquidity has been successfully added to the pool.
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

        /// The function `remove_liquidity` is designed to process the withdrawal of liquidity from a specified
        /// pool component. It takes in a Bucket called `lp_bucket` which contains the liquidity pair to be redeemed
        /// and a boolean `is_quote` to flag whether the LP tokens represent the base or quote pool within the pair.
        ///
        /// # Arguments
        ///
        /// * `lp_bucket` - A Bucket instance that holds the liquidity pair to be removed from the pool.
        /// * `is_quote` - A boolean flag indicating the pool type. If true, refers to the quote_pool. If false, refers to the base_pool.
        ///
        /// This function retrieves and redeems the liquidity from the relevant pool which results in two buckets 
        /// (main and other bucket), representing the rest of the liquidity after the redemption. It also emits a 
        /// RemoveLiquidityEvent with the necessary details.
        ///
        /// # Returns
        ///
        /// * `(Bucket, Bucket)` - A tuple containing two Buckets which represent the remaining main_bucket and other_bucket 
        ///   after the liquidity redemption process.
        pub fn remove_liquidity(&mut self, lp_bucket: Bucket, is_quote: bool) -> (Bucket, Bucket) {
            let pool = match is_quote {
                true => &mut self.quote_pool,
                false => &mut self.base_pool,
            };
            remove_liquidity_from_pool(pool, lp_bucket, is_quote)
        }

        /// Executes a token swap operation using the 'input_bucket', adjusting the state of the liquidity pair and 
        /// managing the liquidity pools accordingly. It calculates the tokens received from the swap operation, 
        /// emits a 'SwapEvent' for logging, and processes any fee applied. In the absence of sufficient liquidity 
        /// in the pool or if the 'input_bucket' is not fully spent, it returns the remaining unspent tokens as 
        ///  'remainder'.
        ///
        /// # Arguments
        /// * `input_bucket: Bucket` - The mutable bucket carrying the tokens set for the swap. A precondition 
        /// for the operation is that the 'input_bucket' should not be empty, as it will cause the function to panic.
        ///
        /// # Returns
        /// The function returns a tuple:
        /// * `output_bucket: Bucket` - The bucket representing the tokens gained from the swap.
        /// * `remainder: Option<Bucket>` - Contains the unspent tokens after the swap operation. In case there is 
        ///   nothing left unspent, None is returned.
        ///
        /// # Panics
        /// The function will raise a panic if:
        ///  * The 'input_bucket' is found empty.
        ///  * The calculated output token amount is not equal to the actual token amount in the 'output_bucket'.
        pub fn swap(&mut self, mut input_bucket: Bucket) -> (Bucket, Option<Bucket>) {
            assert_swaps_open(&self.paused);

            // Ensure the input bucket isn't empty
            assert!(input_bucket.amount() > ZERO, "Empty input bucket");

            // Calculate the amount of output tokens and pair impact variables
            let input_amount = input_bucket.amount();
            let input_is_quote = input_bucket.resource_address() == self.quote_address;
            let (output_amount, _remainder, fee, allocation, new_state) = self.quote(input_amount, input_is_quote);
            emit_swap_event(input_amount, output_amount, input_is_quote);

            // Process the pool allocations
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
                self.donate_to_pool(output_bucket.take(fee), !input_is_quote);
            }
            assert!(output_bucket.amount() == output_amount, "Something doesn't add up");

            (output_bucket, non_empty(input_bucket))
        }

        /// Processes a token donation and deposits it into the appropriate liquidity pool. The function handles 
        /// both types of tokens, Quote and Base, with the help of a boolean flag. If the donated token is of the
        /// type that is currently in shortage, it recalculates the target ratio for the corresponding pool. 
        /// The token type of the `donation_bucket` must match that of the pool it's being donated to.
        ///
        /// # Arguments
        /// * `donation_bucket: Bucket` - The bucket containing the donated tokens.
        /// * `donation_is_quote: bool` - Specifies whether the tokens in the donation_bucket are of Quote type. 
        ///   If it's 'false', the tokens are considered of Base type.
        ///
        /// # Panics
        /// This function will panic if the token type in the `donation_bucket` does not match the token type to 
        /// which it's intended to be donated (Quote/Base as signaled by the `donation_is_quote` flag).
        fn donate_to_pool(
            &mut self,
            donation_bucket: Bucket,
            donation_is_quote: bool
        ) {
            let (address, mut pool) = match donation_is_quote {
                true => (self.quote_address, self.quote_pool),
                false => (self.base_address, self.base_pool),
            };
            donate_to_own_pool(&mut self.state, &mut pool, address, donation_bucket, donation_is_quote);
        }

        /// Generates a quotation from the AMM for a token swap operation considering the amount of the input tokens 
        /// and whether the type of those tokens is Quote or Base. Calculates and returns the possible outcome 
        /// amount after trade, any remaining amount from the input tokens after the trade, the transaction fee 
        /// applied, allocated changes to liquidity pools, and the updated state of the pair. The function ensures
        /// that the input amount is greater than zero and that the traded amount doesn't exceed the input amount.
        ///
        /// # Arguments
        /// * `input_amount: Decimal` - Denotes the volume of tokens to be traded.
        /// * `input_is_quote: bool` - Indicates if the input token type is quote, 'false' for base tokens.
        ///
        /// # Returns
        /// Returns a tuple comprising:
        /// * `output_amount: Decimal` - The resultant amount of tokens possible to gain from the trade.
        /// * `remainder: Decimal` - Any unspent portion of the input after the trade. If the trade would pay nothing
        ///   out net of the fee, this is the whole input, with no fee, allocation or state change.
        /// * `fee: Decimal` - The fee incurred from the trade.
        /// * `allocation: TradeAllocation` - Denotes the adjustments in the liquidity pools following the trade.
        /// * `new_state: PairState` - The updated state of the trading pair after the trade.
        ///
        /// # Panics
        /// The function will panic if:
        /// * The `input_amount` is zero or less.
        pub fn quote(
            &self,
            input_amount: Decimal,
            input_is_quote: bool
        ) -> (Decimal, Decimal, Decimal, TradeAllocation, PairState) {
            assert!(input_amount > ZERO, "Invalid input amount");
            let mut new_state = self.state;

            // Check which pool we're workings with and extract relevant values
            let (mut pool, old_pref, incoming) = self.select_pool(&new_state, input_is_quote);
            let (mut actual, surplus) = pool_reserves(pool);
            let shortfall = new_state.target_ratio * actual - actual;

            // Compute time since previous trade and resulting decay factor for the filter
            let t = Clock::current_time_rounded_to_minutes().seconds_since_unix_epoch;
            let factor = filter_factor(self.config.decay_factor, new_state.last_outgoing, t);

            // Caculate the filtered reference price. The steady-state estimate `surplus / shortfall` is only as good
            // as the recorded shortfall, which is derived from `target_ratio` and so truncated to 1e-18 of the
            // reserves: an outgoing trade below that resolution is forgotten while its input stays in the pool as
            // surplus. Two guards keep such unmatched surplus from moving the reference price:
            // * below a shortfall of `MIN_FIT_SHORTFALL` of the reserves the estimate is not refitted, which bounds
            //   the relative error a single lost atto of ratio can cause to 1e-9;
            // * the estimate is clamped to the prices the pool actually traded at since it left equilibrium, from
            //   the stored reference price up to the last outgoing spot price. Honest trades always fit inside it.
            let last_spot = match pool == &self.base_pool {
                true => new_state.last_out_spot,
                false => ONE / new_state.last_out_spot,
            };
            let mut p_ref_ss = match shortfall > ZERO && new_state.target_ratio - ONE > MIN_FIT_SHORTFALL {
                true => calc_p0_from_curve(shortfall, surplus, new_state.target_ratio, self.config.k_in)
                    .min(last_spot)
                    .max(old_pref),
                false => old_pref,
            };
            let mut p_ref = factor * old_pref + (ONE - factor) * p_ref_ss;

            // Define running counters
            let mut amount_traded = ZERO;
            let mut output_amount = ZERO;
            let (mut base_base, mut base_quote, mut quote_base, mut quote_quote) = (ZERO, ZERO, ZERO, ZERO);

            // Handle the incoming case (trading towards equilibrium). We project the current reserves on the
            // incoming curve by calculating a adjusted target value to reach equilibrium and spend all surplus
            // counter tokens. If we go past equilibrium, we update state accordingly. Note that we ignore the
            // stored target value to elegantly deal with the excess tokens from earlier from the sparser
            // liquidity on the curve trading away from equilibrium.
            if incoming {
                let adjusted_target = match actual > ZERO {
                    true => calc_target_ratio(p_ref, actual, surplus, self.config.k_in) * actual,
                    false => ZERO,
                };
                let adjusted_shortfall = adjusted_target - actual;

                // If we add more than required to reach equilibrium, we reset to equilibrium and continue the
                // trade on the outgoing curve below.
                if input_amount < adjusted_shortfall {
                    // If we stay in the same shortage situation, we calculate according to the incoming curve.
                    output_amount = calc_incoming(
                        input_amount,
                        adjusted_target,
                        actual,
                        p_ref,
                        self.config.k_in,
                    );
                    amount_traded = input_amount;

                    // Update target ratio (mop up excess surplus tokens into target)
                    let new_actual = actual + input_amount;
                    let new_surplus = surplus - output_amount;
                    new_state.target_ratio = calc_target_ratio(p_ref_ss, new_actual, new_surplus, self.config.k_in);
                } else {
                    // Set to equilibrium (at the reference price, which the state keeps base in quote) and switch pools
                    let (next_pool, p0) = match pool == &self.base_pool {
                        true => (&self.quote_pool, p_ref),
                        false => (&self.base_pool, ONE / p_ref),
                    };
                    new_state = PairState::equilibrium(p0, new_state.last_outgoing);
                    pool = next_pool;
                    actual = pool_reserves(pool).0;

                    // Update running parameters for possible outgoing leg
                    output_amount = surplus;
                    amount_traded = adjusted_shortfall;
                    p_ref = ONE / p_ref;
                    p_ref_ss = p_ref;
                }
            }

            // Allocate pool changes
            match input_is_quote {
                true => {
                    quote_base = round_out(output_amount, self.base_divisibility);
                    quote_quote = round_in(amount_traded, self.quote_divisibility);
                    output_amount = quote_base;
                    amount_traded = quote_quote;
                },
                false => {
                    base_base = round_in(amount_traded, self.base_divisibility);
                    base_quote = round_out(output_amount, self.quote_divisibility);
                    amount_traded = base_base;
                    output_amount = base_quote;
                }
            };

            // Handle the trading away from equilbrium case
            if amount_traded < input_amount && actual > ZERO {
                let last_outgoing_spot = match pool == &self.base_pool {
                    true => new_state.last_out_spot,
                    false => ONE / new_state.last_out_spot,
                };

                // Anchor the outgoing curve at the filtered spot price by finding its virtual target at the filtered
                // reference price. Mathematically the filtered spot is never below `p_ref`: both are blended with the
                // same factor, the last outgoing spot sits on a curve anchored at the stored `p0`, and the incoming
                // spot is at least `p_ref_ss`. The clamp only absorbs Decimal rounding, e.g. right after crossing
                // equilibrium, where `factor * p_ref + (1 - factor) * p_ref` can come out an atto below `p_ref`.
                let incoming_spot = calc_spot(p_ref_ss, new_state.target_ratio, self.config.k_in);
                let outgoing_spot = factor * last_outgoing_spot + (ONE - factor) * incoming_spot;
                let virtual_target = calc_target_from_spot(
                    outgoing_spot.max(p_ref),
                    p_ref,
                    actual,
                    self.config.k_out,
                );

                // Calculate output amount based on outgoing curve
                let outgoing_amount = calc_outgoing(
                    input_amount - amount_traded,
                    virtual_target,
                    actual,
                    p_ref,
                    self.config.k_out,
                );

                // Calculate new values and allocate pool changes
                let new_actual = actual - outgoing_amount;
                match input_is_quote {
                    true => {
                        base_base = round_out(outgoing_amount, self.base_divisibility);
                        base_quote = input_amount - amount_traded;
                        output_amount += base_base;
                    },
                    false => {
                        quote_base = input_amount - amount_traded;
                        quote_quote = round_out(outgoing_amount, self.quote_divisibility);
                        output_amount += quote_quote;
                    }
                };
                amount_traded = input_amount;

                // Update pair state variables. The real target stays the same, so its ratio grows. This is what lets
                // the reference price drift: the sparser outgoing curve leaves more surplus than the incoming curve
                // would for this target, so refitting the incoming curve on the next trade yields a shifted
                // `p_ref_ss`. (Refitting the target at `p_ref` instead, as `PlazaStablePair` does, would freeze p0.)
                // The virtual target only serves to record the spot price reached on the outgoing curve.
                let target = actual * new_state.target_ratio;
                let new_out_spot = calc_spot(p_ref, virtual_target / new_actual, self.config.k_out);
                new_state.last_outgoing = t;
                new_state.target_ratio = target / new_actual;
                (new_state.shortage, new_state.last_out_spot, new_state.p0) = match pool == &self.base_pool {
                    true => (Shortage::BaseShortage, new_out_spot, p_ref),
                    false => (Shortage::QuoteShortage, ONE / new_out_spot, ONE / p_ref),
                };
            }

            // No liquidity in outgoing direction, reset to equilibrium
            if amount_traded < input_amount {
                new_state = PairState::equilibrium(new_state.p0, t);
            }

            // Calculate output variables
            let fee_divisibility = if input_is_quote { self.base_divisibility } else { self.quote_divisibility };
            let fee = round_in(self.config.fee * output_amount, fee_divisibility);
            let remainder = input_amount - amount_traded;
            let allocation = TradeAllocation{base_base, base_quote, quote_base, quote_quote};

            refund_without_output(input_amount, self.state, (output_amount - fee, remainder, fee, allocation, new_state))
        }

        /// Returns the current state struct describing the pair state to the caller
        ///
        /// # Returns
        /// * `state: PairState` - The current state parameters of the pair.
        pub fn get_state(&self) -> PairState {
            self.state
        }

        /// Returns the configuration of the pair.
        pub fn get_config(&self) -> PairConfig {
            self.config
        }

        /// Returns the pool components holding the base and quote liquidity
        ///
        /// # Returns
        /// * `base_address: ResourceAddress` - Address of the base token.
        /// * `quote_address: ResourceAddress` - Address of the quote token.
        pub fn get_tokens(&self) -> (ResourceAddress, ResourceAddress) {
            (self.base_address, self.quote_address)
        }

        /// Returns the pool components holding the base and quote liquidity
        ///
        /// # Returns
        /// * `base_pool: Global<TwoResourcePool>` - Pool containing base LP liquidity.
        /// * `quote_pool: Global<TwoResourcePool>` - Pool containing quote LP liquidity.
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

        /// Determines the liquidity pool to be used and its affiliated target ratio based on the current pair state 
        /// and whether the input token type is Quote or Base. Additionally, it identifies if there is a need to 
        /// invert the operational mode of the pool based on the token type and its corresponding shortage.
        ///
        /// # Arguments
        /// * `state: &PairState` - Reference to the current Pair State.
        /// * `input_is_quote: bool` - Flag indicating if the input token type is quote ('false' for base tokens).
        ///
        /// # Returns
        /// A tuple consisting of:
        /// * `&Global<TwoResourcePool>` - The chosen liquidity pool reference.
        /// * `Decimal` - The target ratio associated with the selected pool.
        /// * `bool` - A boolean value indicating whether the resource pool's inputs require inversion.
        fn select_pool(&self, state: &PairState, input_is_quote: bool) -> (&Global<TwoResourcePool>, Decimal, bool) {
            let p_ref = state.p0;
            let p_ref_inv = ONE / p_ref;
            match (state.shortage, input_is_quote) {
                (Shortage::BaseShortage, true) => (&self.base_pool, p_ref, false),
                (Shortage::BaseShortage, false) => (&self.base_pool, p_ref, true),
                (Shortage::Equilibrium, true) => (&self.base_pool, p_ref, false),
                (Shortage::Equilibrium, false) => (&self.quote_pool, p_ref_inv, false),
                (Shortage::QuoteShortage, true) => (&self.quote_pool, p_ref_inv, true),
                (Shortage::QuoteShortage, false) => (&self.quote_pool, p_ref_inv, false),
            }
        }
    }
}
