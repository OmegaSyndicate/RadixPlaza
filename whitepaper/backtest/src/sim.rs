//! A PlazaPair off ledger: its state and its two pools' reserves as plain values, quoted by the pair's own trade
//! engine and updated exactly as `swap` updates the ledger.

use defiplaza::trade::{quote_trade, PairView, PoolReserves, PriceModel};
use defiplaza::types::*;
use scrypto::prelude::*;

use crate::legacy;

/// Divisibility of both simulated tokens.
pub const DIVISIBILITY: u8 = 18;

/// Which version of the pair's trade logic quotes the trades.
#[derive(Copy, Clone, PartialEq, Debug)]
pub enum Engine {
    /// `quote_trade` in `src/trade.rs` as it is now: the outgoing curve is anchored with a virtual target.
    Current,
    /// The logic before the outgoing curve was anchored with a virtual target (`legacy.rs`): it was anchored with a
    /// virtual reference price instead.
    Legacy,
}

/// The reserves of the base pool (base, quote) and of the quote pool (quote, base), each with its own token first.
#[derive(Copy, Clone, Debug)]
pub struct Pools {
    pub base_pool: (Decimal, Decimal),
    pub quote_pool: (Decimal, Decimal),
}

impl PoolReserves for Pools {
    fn reserves(&self, is_quote: bool) -> (Decimal, Decimal) {
        match is_quote {
            true => self.quote_pool,
            false => self.base_pool,
        }
    }
}

impl Engine {
    /// Whether `instantiate_pair` of this version would accept `config` (its `validate_config`, with PlazaPair's
    /// smallest `k_in`). The legacy curves lost their precision for `k_out` next to one, so that version refused it.
    pub fn accepts(&self, config: &PairConfig) -> bool {
        let valid = config.k_in >= dec!(0.001)
            && config.k_out > config.k_in
            && config.fee >= Decimal::ZERO
            && config.fee < dec!(0.1)
            && config.decay_factor >= Decimal::ZERO
            && config.decay_factor < Decimal::ONE;
        match self {
            Engine::Current => valid,
            Engine::Legacy => {
                valid && (config.k_out < dec!(0.999) || config.k_out == Decimal::ONE || config.k_out > dec!(1.001))
            }
        }
    }
}

#[derive(Clone)]
pub struct SimPair {
    pub engine: Engine,
    pub config: PairConfig,
    pub state: PairState,
    pub pools: Pools,
}

impl SimPair {
    /// A pair holding `base` in its base pool and `quote` in its quote pool, at equilibrium at `price` (base in
    /// quote) at time `now`, as `instantiate_pair` and a first deposit into each pool leave it.
    pub fn new(engine: Engine, config: PairConfig, base: Decimal, quote: Decimal, price: Decimal, now: i64) -> Self {
        SimPair {
            engine,
            config,
            state: PairState::equilibrium(price, now),
            pools: Pools { base_pool: (base, Decimal::ZERO), quote_pool: (quote, Decimal::ZERO) },
        }
    }

    /// The pair's `quote` at time `now`.
    pub fn quote(&self, input_amount: Decimal, input_is_quote: bool, now: i64) -> Quote {
        match self.engine {
            Engine::Current => {
                let view = PairView {
                    model: PriceModel::Drifting,
                    config: &self.config,
                    state: self.state,
                    pools: self.pools,
                    base_divisibility: DIVISIBILITY,
                    quote_divisibility: DIVISIBILITY,
                };
                quote_trade(&view, input_amount, input_is_quote, now)
            }
            Engine::Legacy => legacy::quote(
                &self.config,
                self.state,
                &self.pools,
                DIVISIBILITY,
                DIVISIBILITY,
                input_amount,
                input_is_quote,
                now,
            ),
        }
    }

    /// Carries out `quote` as `apply_quote` does: each pool takes its share of the input and pays out its share of the
    /// output, the fee goes into the output token's pool, and the quoted state is stored. Returns the output.
    pub fn apply(&mut self, quote: &Quote, input_is_quote: bool) -> Decimal {
        let a = &quote.allocation;
        let (b, q) = (&mut self.pools.base_pool, &mut self.pools.quote_pool);
        let paid_out = match input_is_quote {
            true => {
                b.1 += a.base_quote;
                q.0 += a.quote_quote;
                b.0 -= a.base_base;
                q.1 -= a.quote_base;
                b.0 += quote.fee;
                a.base_base + a.quote_base
            }
            false => {
                b.0 += a.base_base;
                q.1 += a.quote_base;
                b.1 -= a.base_quote;
                q.0 -= a.quote_quote;
                q.0 += quote.fee;
                a.base_quote + a.quote_quote
            }
        };
        assert!(paid_out - quote.fee == quote.output, "Something doesn't add up");
        for amount in [b.0, b.1, q.0, q.1] {
            assert!(amount >= Decimal::ZERO, "Negative reserves");
        }
        self.state = quote.state;
        quote.output
    }

    /// The pair's total holdings of (base, quote) over both pools.
    pub fn holdings(&self) -> (Decimal, Decimal) {
        (self.pools.base_pool.0 + self.pools.quote_pool.1, self.pools.quote_pool.0 + self.pools.base_pool.1)
    }
}
