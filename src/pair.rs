use scrypto::prelude::*;
use crate::constants::*;
use crate::events::*;
use crate::helpers::*;
use crate::trade::*;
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
            let quote = self.quote(input_amount, input_is_quote);
            emit_swap_event(input_amount, quote.output, input_is_quote);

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

        /// Previews a swap of `input_amount` quote (`input_is_quote`) or base tokens without executing it: the output
        /// net of the fee, the untraded remainder, the fee, the per-pool allocation and the pair's state afterwards,
        /// fee included. `swap` does exactly this. If the trade would pay nothing out net of the fee, the whole input
        /// is the remainder, with no fee, allocation or state change.
        ///
        /// The trade logic is shared with the other pair blueprint (`quote_trade` in `trade.rs`); this pair's
        /// reference price drifts with the market: it is refitted from the reserves and filtered over time.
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
        fn view(&self) -> PairView<'_> {
            PairView {
                model: PriceModel::Drifting,
                config: &self.config,
                state: self.state,
                base_pool: &self.base_pool,
                quote_pool: &self.quote_pool,
                base_divisibility: self.base_divisibility,
                quote_divisibility: self.quote_divisibility,
            }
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

    }
}
