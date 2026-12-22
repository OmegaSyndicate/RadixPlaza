//! The trade engine shared by both blueprints: everything `quote` computes.
//!
//! A trade runs on up to two curves. If the input token is in shortage it first trades toward equilibrium on the
//! incoming curve of the input token's pool, and if it reaches equilibrium the rest continues away from it on the
//! outgoing curve of the output token's pool. The blueprints differ only in how they price those curves
//! (`PriceModel`): everything else, from the legs and their rounding to the allocation, the fee and the refund of
//! trades that would pay out nothing, is this one function.
//!
//! Prices in `PairState` are always base in quote; on a pool's curves they are in that pool's own orientation, the
//! price of its primary token in its counter token (`oriented`).

use scrypto::prelude::*;
use crate::constants::*;
use crate::curves::*;
use crate::helpers::*;
use crate::types::*;

/// How a pair prices its curves.
#[derive(Copy, Clone, PartialEq)]
pub enum PriceModel {
    /// The reference price drifts with the market (`PlazaPair`): it is refitted from the reserves of the pool in
    /// shortage, filtered over time, and the real target is kept through outgoing trades so that the refit moves.
    Drifting,
    /// The reference price is the stored `p0`, the peg (`PlazaStablePair`), and after an outgoing trade the target
    /// is refitted to the reserves at that price.
    Pegged,
}

/// Where the engine reads a pair's reserves. On ledger these are its two pools (`LedgerPools`); the engine itself
/// never touches the ledger, so that it can also be run natively, e.g. to backtest a pair against market data.
pub trait PoolReserves {
    /// The reserves of the quote (`is_quote`) or base token's pool: its own, primary token first and the counter
    /// token (its surplus) second, as `pool_reserves` reads them.
    fn reserves(&self, is_quote: bool) -> (Decimal, Decimal);
}

/// A pair's two pools on ledger.
pub struct LedgerPools<'a> {
    pub base_pool: &'a Global<TwoResourcePool>,
    pub quote_pool: &'a Global<TwoResourcePool>,
}

impl PoolReserves for LedgerPools<'_> {
    fn reserves(&self, is_quote: bool) -> (Decimal, Decimal) {
        match is_quote {
            true => pool_reserves(self.quote_pool),
            false => pool_reserves(self.base_pool),
        }
    }
}

/// What the engine reads of a pair to quote a trade on it.
pub struct PairView<'a, R: PoolReserves> {
    pub model: PriceModel,
    pub config: &'a PairConfig,
    pub state: PairState,
    pub pools: R,
    pub base_divisibility: u8,
    pub quote_divisibility: u8,
}

impl<R: PoolReserves> PairView<'_, R> {
    fn divisibility(&self, is_quote: bool) -> u8 {
        match is_quote {
            true => self.quote_divisibility,
            false => self.base_divisibility,
        }
    }

    /// The reference prices for the curves of the pool of the quote (`is_quote`) or base token, in that pool's
    /// orientation: `p_ref`, the filtered price both curves are drawn at, and `p_fit`, the price the incoming curve
    /// is refitted at after a trade on it.
    ///
    /// For a drifting pair, `p_fit` is the steady-state estimate `surplus / shortfall`. It is only as good as the
    /// recorded shortfall, which is derived from `target_ratio` and so truncated to 1e-18 of the reserves: an
    /// outgoing trade below that resolution is forgotten while its input stays in the pool as surplus. Two guards
    /// keep such unmatched surplus from moving the reference price:
    /// * below a shortfall of `MIN_FIT_SHORTFALL` of the reserves the estimate is not refitted, which bounds the
    ///   relative error a single lost atto of ratio can cause to 1e-9;
    /// * the estimate is clamped to the prices the pool actually traded at since it left equilibrium, from the
    ///   stored reference price up to the last outgoing spot price. Honest trades always fit inside it.
    ///
    /// Without surplus there is nothing to fit, and the stored price is kept. Both prices are kept within
    /// `MIN_PRICE..=MAX_PRICE` (`in_price_range`), as is the initial price, so the stored reference price never leaves
    /// that range.
    ///
    /// `p_ref` blends the stored reference price toward `p_fit` by `factor`, the weight of the old value.
    fn reference_prices(&self, is_quote: bool, factor: Decimal) -> (Decimal, Decimal) {
        let state = &self.state;
        let stored = oriented(state.p0, is_quote);
        match self.model {
            PriceModel::Pegged => (stored, stored),
            PriceModel::Drifting => {
                let (actual, surplus) = self.pools.reserves(is_quote);
                let shortfall = state.target_ratio * actual - actual;
                let last_spot = oriented(state.last_out_spot, is_quote);
                let fits = shortfall > ZERO && surplus > ZERO && state.target_ratio - ONE > MIN_FIT_SHORTFALL;
                let p_fit = match fits {
                    true => calc_p0_from_curve(shortfall, surplus, state.target_ratio, self.config.k_in)
                        .min(last_spot)
                        .max(stored),
                    false => stored,
                };
                let p_fit = in_price_range(p_fit);
                (in_price_range(factor * stored + (ONE - factor) * p_fit), p_fit)
            }
        }
    }
}

/// `price` clamped to `MIN_PRICE..=MAX_PRICE`. The range is the same in either orientation (`MIN_PRICE` is the
/// inverse of `MAX_PRICE`), and keeps at least 9 significant digits in a price and in its inverse.
fn in_price_range(price: Decimal) -> Decimal {
    price.max(MIN_PRICE).min(MAX_PRICE)
}

/// A price as the pool of the quote (`is_quote`) or base token sees it: the state keeps prices base in quote, which
/// is the base pool's orientation, and the quote pool's is its inverse. The same conversion takes a pool's price
/// back to the state's orientation.
pub fn oriented(price: Decimal, is_quote: bool) -> Decimal {
    match is_quote {
        true => ONE / price,
        false => price,
    }
}

/// Computes a swap of `input_amount` quote (`input_is_quote`) or base tokens on `pair` at time `now`, without
/// executing it: the output, untraded remainder, fee, pool allocation and the pair's state afterwards. `swap` carries
/// out exactly this (`apply_quote`).
///
/// * Incoming leg, if the input token is in shortage. The target is recomputed from the reserves at `p_ref` rather
///   than taken from the state, which puts the reserves on the incoming curve and so mops up the excess surplus left
///   by the sparser outgoing curve. If the input covers the shortfall, the pool's whole surplus is paid out, the pair
///   is at equilibrium at `p_ref` and the rest of the input moves on to the output token's pool.
/// * Outgoing leg, for whatever input is left, if the output token's pool holds any. The curve is anchored at the
///   filtered spot price, which decays from the spot price after the last outgoing trade toward the spot price of
///   the incoming curve, by solving for its virtual target at `p_ref`. The state records the spot price reached.
///   A drifting pair keeps its real target, so the target ratio grows: the sparser outgoing curve leaves more
///   surplus than the incoming curve would for this target, so the next refit shifts the reference price. A pegged
///   pair refits its target to the reserves instead, disregarding any surplus dust left in the output pool right
///   after crossing equilibrium.
/// * Without liquidity in the outgoing direction the input is only partly traded, and the pair is reset to
///   equilibrium.
/// * A pool in shortage that holds counter tokens but none of its own has no incoming curve to trade on, so a trade
///   into it is refunded in full. Trading can't empty a pool's own reserve while it holds counter tokens, and the
///   pair only accepts tokens that can't be taken out of its pools (`validate_tokens`).
///
/// Only whole units of the input token are traded: an `input_amount` finer than its divisibility, which no bucket
/// can hold but this public preview accepts, is rounded down and the excess is part of the remainder. Amounts
/// entering a pool are rounded up and amounts leaving it are rounded down, at the divisibility of the token
/// concerned. The fee is a fraction of the output, rounded up, and goes to the output token's pool. A trade that
/// would pay nothing out net of the fee is replaced by a full refund (`refund_without_output`).
///
/// # Panics
/// If `input_amount` is not positive.
pub fn quote_trade<R: PoolReserves>(pair: &PairView<R>, input_amount: Decimal, input_is_quote: bool, now: i64) -> Quote {
    assert!(input_amount > ZERO, "Invalid input amount");
    let config = pair.config;
    let output_is_quote = !input_is_quote;
    let (input_divisibility, output_divisibility) = (pair.divisibility(input_is_quote), pair.divisibility(output_is_quote));
    let mut state = pair.state;

    // Trade whole units only, so that no leg can allocate more than was offered
    let tradable = input_amount.checked_round(input_divisibility, RoundingMode::ToZero).unwrap();
    if tradable == ZERO {
        return no_trade(input_amount, pair.state);
    }

    // The trade starts on the curves of the pool in shortage, or of the output token's pool at equilibrium
    let factor = filter_factor(config.decay_factor, state.last_outgoing, now);
    let input_in_shortage = state.in_shortage(input_is_quote);
    let starts_on_input_pool = input_in_shortage;
    let (mut p_ref, mut p_fit) = pair.reference_prices(
        if starts_on_input_pool { input_is_quote } else { output_is_quote },
        factor,
    );

    // Incoming leg, on the input token's pool
    let (mut incoming_in, mut incoming_out) = (ZERO, ZERO);
    if input_in_shortage {
        let (actual, surplus) = pair.pools.reserves(input_is_quote);
        if actual == ZERO && surplus > ZERO {
            return no_trade(input_amount, pair.state);
        }
        let target = match actual > ZERO {
            true => calc_target_ratio(p_ref, actual, surplus, config.k_in) * actual,
            false => ZERO,
        };
        let shortfall = target - actual;

        if tradable < shortfall {
            incoming_in = tradable;
            incoming_out = calc_incoming(tradable, target, actual, p_ref, config.k_in);
            state.target_ratio = calc_target_ratio(p_fit, actual + incoming_in, surplus - incoming_out, config.k_in);
        } else {
            // Equilibrium is reached: the whole surplus is paid out for the shortfall, and the rest of the trade
            // continues on the output token's pool, at the same price seen from that side
            incoming_in = shortfall;
            incoming_out = surplus;
            state = PairState::equilibrium(oriented(p_ref, input_is_quote), state.last_outgoing);
            p_ref = ONE / p_ref;
            p_fit = p_ref;
        }
        incoming_in = round_in(incoming_in, input_divisibility);
        incoming_out = round_out(incoming_out, output_divisibility);
    }

    // Outgoing leg, on the output token's pool. At this point the output token is either in shortage or at
    // equilibrium, so the state's target ratio and last outgoing spot price are the output pool's.
    let (mut outgoing_in, mut outgoing_out) = (ZERO, ZERO);
    let (actual, surplus) = match incoming_in < tradable {
        true => pair.pools.reserves(output_is_quote),
        false => (ZERO, ZERO),
    };
    if actual > ZERO {
        // Anchor the outgoing curve at the filtered spot price by finding its virtual target at `p_ref`.
        // Mathematically the filtered spot is never below `p_ref`; the clamp only absorbs Decimal rounding, e.g.
        // right after crossing equilibrium, where `factor * p_ref + (1 - factor) * p_ref` can come out an atto low.
        let last_spot = oriented(state.last_out_spot, output_is_quote);
        let incoming_spot = calc_spot(p_fit, state.target_ratio, config.k_in);
        let spot = factor * last_spot + (ONE - factor) * incoming_spot;
        let virtual_target = calc_target_from_spot(spot.max(p_ref), p_ref, actual, config.k_out);

        outgoing_in = tradable - incoming_in;
        let amount_out = calc_outgoing(outgoing_in, virtual_target, actual, p_ref, config.k_out);
        outgoing_out = round_out(amount_out, output_divisibility);

        // Record the spot price reached and the target ratio the pool is left with
        let new_actual = actual - amount_out;
        let new_spot = calc_spot(p_ref, virtual_target / new_actual, config.k_out);
        state.target_ratio = match pair.model {
            PriceModel::Drifting => actual * state.target_ratio / new_actual,
            PriceModel::Pegged => {
                let surplus = if input_in_shortage { ZERO } else { surplus };
                calc_target_ratio(p_ref, new_actual, surplus + outgoing_in, config.k_in)
            }
        };
        state.shortage = match output_is_quote {
            true => Shortage::QuoteShortage,
            false => Shortage::BaseShortage,
        };
        state.last_out_spot = oriented(new_spot, output_is_quote);
        state.p0 = oriented(p_ref, output_is_quote);
        state.last_outgoing = now;
    }

    // Without liquidity in the outgoing direction, the input is only partially traded
    let amount_traded = incoming_in + outgoing_in;
    if amount_traded < tradable {
        state = PairState::equilibrium(state.p0, now);
    }

    // The input pool receives the incoming leg's input and pays its output; the output pool the outgoing leg's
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
    let output_amount = incoming_out + outgoing_out;
    let fee = round_in(config.fee * output_amount, output_divisibility);
    let state = state_after_fee(state, &pair.pools, &allocation, input_is_quote, fee);

    let quote = Quote { output: output_amount - fee, remainder: input_amount - amount_traded, fee, allocation, state };
    refund_without_output(input_amount, pair.state, quote)
}

/// The state after a trade's `fee` is deposited into the output token's pool: `state` is the state after the trade
/// itself, and `allocation` what the trade pays out of each pool, so the pool's reserves are read as they will be
/// once the trade is applied.
///
/// If the output token is in shortage, the fee adds to the pool's target as well as to its actual reserves, which
/// brings the target ratio closer to one; otherwise the state doesn't change.
fn state_after_fee<R: PoolReserves>(
    state: PairState,
    pools: &R,
    allocation: &TradeAllocation,
    input_is_quote: bool,
    fee: Decimal,
) -> PairState {
    let paid_out = match input_is_quote {
        true => allocation.base_base,
        false => allocation.quote_quote,
    };
    let actual = pools.reserves(!input_is_quote).0 - paid_out;
    let mut state = state;
    if fee > ZERO && state.in_shortage(!input_is_quote) {
        let new_target = state.target_ratio * actual + fee;
        state.target_ratio = new_target / (actual + fee);
    }
    state
}

/// Applied to the result of a quote: if the trade would take input but pay nothing out, net of the fee, it is
/// replaced by a full refund. The whole input comes back as remainder, without fee or allocation, and the pair keeps
/// `state`, its state before the quote. Without this a dust input whose output rounds to zero (or to the fee) would
/// be kept by the pools. A quote that traded nothing, for lack of liquidity in the outgoing direction, is returned
/// unchanged.
fn refund_without_output(input_amount: Decimal, state: PairState, quote: Quote) -> Quote {
    match quote.output == ZERO && quote.remainder < input_amount {
        true => no_trade(input_amount, state),
        false => quote,
    }
}

/// A quote that returns the whole `input_amount` and leaves the pair in `state`.
fn no_trade(input_amount: Decimal, state: PairState) -> Quote {
    Quote {
        output: ZERO,
        remainder: input_amount,
        fee: ZERO,
        allocation: TradeAllocation { base_base: ZERO, base_quote: ZERO, quote_base: ZERO, quote_quote: ZERO },
        state,
    }
}
