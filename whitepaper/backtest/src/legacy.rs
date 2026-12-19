//! PlazaPair's trade logic as it was before its outgoing curve was anchored with a virtual target (the parent of
//! commit 485a5eb, "Anchor PlazaPair's outgoing curve with a virtual target"): the outgoing curve was fitted through
//! the filtered spot price by solving for a virtual reference price at the real target. This is the logic the
//! original whitepaper scripts modelled in Python.
//!
//! The curve functions and `quote` are copied unchanged from that commit (`git show 485a5eb^:src/curves.rs`,
//! `git show 485a5eb^:src/pair.rs`), with their doc comments shortened. The only changes are mechanical, because the
//! blueprint read the ledger: the pools' reserves and the clock are passed in, `pool == &self.base_pool` becomes a
//! flag, and the fee donation `swap` made after applying the quote is folded into the returned state.

use defiplaza::trade::PoolReserves;
use defiplaza::types::*;
use scrypto::prelude::*;

const ZERO: Decimal = Decimal::zero();
const ONE: Decimal = Decimal::one();
const TWO: Decimal = dec!(2);
const FOUR: Decimal = dec!(4);
const MIN_K: Decimal = dec!(0.0001);

// ---- src/curves.rs at 485a5eb^ ----

pub fn calc_target_ratio(p0: Decimal, actual: Decimal, surplus: Decimal, k: Decimal) -> Decimal {
    assert!(p0 > ZERO, "Invalid p0");
    assert!(actual > ZERO, "Invalid actual reserves");
    assert!(surplus >= ZERO, "Invalid surplus amount");
    assert!(k >= MIN_K, "Invalid k");

    let radicand = ONE + FOUR * k * surplus / p0 / actual;
    let num = TWO * k - ONE + radicand.checked_sqrt().unwrap();
    num / k / TWO
}

pub fn calc_spot(p0: Decimal, target_ratio: Decimal, k: Decimal) -> Decimal {
    assert!(p0 > ZERO, "Invalid p0");
    assert!(target_ratio >= ONE, "Invalid target ratio");
    assert!(k >= MIN_K, "Invalid k");

    let ratio2 = target_ratio * target_ratio;
    (ONE + k * (ratio2 - ONE)) * p0
}

pub fn calc_p0_from_spot(p_spot: Decimal, target_ratio: Decimal, k: Decimal) -> Decimal {
    assert!(p_spot > ZERO, "Invalid p_spot");
    assert!(target_ratio >= ONE, "Invalid target ratio");
    assert!(k >= MIN_K, "Invalid k");

    let ratio2 = target_ratio * target_ratio;
    p_spot / (ONE + k * (ratio2 - ONE))
}

pub fn calc_p0_from_curve(shortfall: Decimal, surplus: Decimal, target_ratio: Decimal, k: Decimal) -> Decimal {
    assert!(shortfall > ZERO, "Invalid shortfall");
    assert!(surplus > ZERO, "Invalid surplus");
    assert!(target_ratio >= ONE, "Invalid target ratio");
    assert!(k >= MIN_K, "Invalid k");

    surplus / shortfall / (ONE + k * (target_ratio - ONE))
}

pub fn calc_incoming(input_amount: Decimal, target: Decimal, actual: Decimal, p0: Decimal, k_in: Decimal) -> Decimal {
    assert!(input_amount > ZERO, "Invalid input amount");
    assert!(target > actual, "Invalid target reserves");
    assert!(actual > ZERO, "Invalid actual reserves");
    assert!(p0 > ZERO, "Invalid reference price");
    assert!(k_in >= MIN_K, "Invalid k_in");
    assert!(actual + input_amount <= target, "Infeasible combination");

    let actual_after = actual + input_amount;
    let surplus_before = (target - actual) * p0 * (ONE + k_in * (target - actual) / actual);
    let surplus_after = (target - actual_after) * p0 * (ONE + k_in * (target - actual_after) / actual_after);
    surplus_before - surplus_after
}

pub fn calc_outgoing(input_amount: Decimal, target: Decimal, actual: Decimal, p_ref: Decimal, k_out: Decimal) -> Decimal {
    assert!(input_amount > ZERO, "Invalid input amount");
    assert!(target >= actual, "Invalid target reserves");
    assert!(actual > ZERO, "Invalid actual reserves");
    assert!(p_ref > ZERO, "Invalid reference price");
    assert!(k_out >= MIN_K, "Invalid k_in");

    let shortfall = target - actual;
    let surplus = shortfall / actual * (actual + k_out * shortfall) * p_ref;
    let scaled_new_surplus = (surplus + input_amount) / p_ref;

    if k_out == ONE {
        let new_shortfall = scaled_new_surplus * target / (target + scaled_new_surplus);
        new_shortfall - shortfall
    } else {
        let new_shortfall = (target + scaled_new_surplus
            - (target * target
                + (FOUR * k_out - TWO) * target * scaled_new_surplus
                + scaled_new_surplus * scaled_new_surplus)
                .checked_sqrt()
                .unwrap())
            / TWO
            / (ONE - k_out);
        new_shortfall - shortfall
    }
}

// ---- src/helpers.rs at 485a5eb^ ----

fn round_in(amount: Decimal, divisibility: u8) -> Decimal {
    amount.checked_round(divisibility, RoundingMode::AwayFromZero).unwrap()
}

fn round_out(amount: Decimal, divisibility: u8) -> Decimal {
    amount.checked_round(divisibility, RoundingMode::ToZero).unwrap()
}

fn filter_factor(decay_factor: Decimal, last_outgoing: i64, now: i64) -> Decimal {
    let minutes = (now - last_outgoing).max(0) / 60;
    Decimal::checked_powi(&decay_factor, minutes).unwrap()
}

// ---- PlazaPair::select_pool and PlazaPair::quote in src/pair.rs at 485a5eb^ ----

/// Which pool a trade starts in (`true` for the quote pool), its stored reference price, and whether it starts
/// with an incoming leg.
fn select_pool(state: &PairState, input_is_quote: bool) -> (bool, Decimal, bool) {
    let p_ref = state.p0;
    let p_ref_inv = ONE / p_ref;
    match (state.shortage, input_is_quote) {
        (Shortage::BaseShortage, true) => (false, p_ref, false),
        (Shortage::BaseShortage, false) => (false, p_ref, true),
        (Shortage::Equilibrium, true) => (false, p_ref, false),
        (Shortage::Equilibrium, false) => (true, p_ref_inv, false),
        (Shortage::QuoteShortage, true) => (true, p_ref_inv, true),
        (Shortage::QuoteShortage, false) => (true, p_ref_inv, false),
    }
}

/// The legacy `quote`, returning a `Quote` whose state includes the fee donation that the legacy `swap` applied.
pub fn quote<R: PoolReserves>(
    config: &PairConfig,
    state: PairState,
    pools: &R,
    base_divisibility: u8,
    quote_divisibility: u8,
    input_amount: Decimal,
    input_is_quote: bool,
    t: i64,
) -> Quote {
    assert!(input_amount > ZERO, "Invalid input amount");
    let mut new_state = state;

    // Check which pool we're workings with and extract relevant values
    let (mut pool_is_quote, old_pref, incoming) = select_pool(&new_state, input_is_quote);
    let (mut actual, surplus) = pools.reserves(pool_is_quote);
    let shortfall = new_state.target_ratio * actual - actual;

    // Compute time since previous trade and resulting decay factor for the filter
    let factor = filter_factor(config.decay_factor, new_state.last_outgoing, t);

    // Caculate the filtered reference price
    let mut p_ref_ss = match shortfall > ZERO {
        true => calc_p0_from_curve(shortfall, surplus, new_state.target_ratio, config.k_in),
        false => old_pref,
    };
    let mut p_ref = factor * old_pref + (ONE - factor) * p_ref_ss;

    // Define running counters
    let mut amount_traded = ZERO;
    let mut output_amount = ZERO;
    let (mut base_base, mut base_quote, mut quote_base, mut quote_quote) = (ZERO, ZERO, ZERO, ZERO);

    if incoming {
        let adjusted_target = match actual > ZERO {
            true => calc_target_ratio(p_ref, actual, surplus, config.k_in) * actual,
            false => ZERO,
        };
        let adjusted_shortfall = adjusted_target - actual;

        if input_amount < adjusted_shortfall {
            output_amount = calc_incoming(input_amount, adjusted_target, actual, p_ref, config.k_in);
            amount_traded = input_amount;

            // Update target ratio (mop up excess surplus tokens into target)
            let new_actual = actual + input_amount;
            let new_surplus = surplus - output_amount;
            new_state.target_ratio = calc_target_ratio(p_ref_ss, new_actual, new_surplus, config.k_in);
        } else {
            // Set to equilibrium (at the reference price, which the state keeps base in quote) and switch pools
            let (next_pool_is_quote, p0) = match pool_is_quote {
                false => (true, p_ref),
                true => (false, ONE / p_ref),
            };
            new_state = PairState::equilibrium(p0, new_state.last_outgoing);
            pool_is_quote = next_pool_is_quote;
            actual = pools.reserves(pool_is_quote).0;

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
            quote_base = round_out(output_amount, base_divisibility);
            quote_quote = round_in(amount_traded, quote_divisibility);
            output_amount = quote_base;
            amount_traded = quote_quote;
        }
        false => {
            base_base = round_in(amount_traded, base_divisibility);
            base_quote = round_out(output_amount, quote_divisibility);
            amount_traded = base_base;
            output_amount = base_quote;
        }
    };

    // Handle the trading away from equilbrium case
    if amount_traded < input_amount && actual > ZERO {
        let last_outgoing_spot = match pool_is_quote {
            false => new_state.last_out_spot,
            true => ONE / new_state.last_out_spot,
        };

        // Calibrate outgoing price curve to filtered spot price.
        let incoming_spot = calc_spot(p_ref_ss, new_state.target_ratio, config.k_in);
        let outgoing_spot = factor * last_outgoing_spot + (ONE - factor) * incoming_spot;
        let virtual_p_ref = calc_p0_from_spot(outgoing_spot, new_state.target_ratio, config.k_out);

        // Calculate output amount based on outgoing curve
        let target = actual * new_state.target_ratio;
        let outgoing_amount = calc_outgoing(input_amount - amount_traded, target, actual, virtual_p_ref, config.k_out);

        // Calculate new values and allocate pool changes
        let new_actual = actual - outgoing_amount;
        match input_is_quote {
            true => {
                base_base = round_out(outgoing_amount, base_divisibility);
                base_quote = input_amount - amount_traded;
                output_amount += base_base;
            }
            false => {
                quote_base = input_amount - amount_traded;
                quote_quote = round_out(outgoing_amount, quote_divisibility);
                output_amount += quote_quote;
            }
        };
        amount_traded = input_amount;

        // Update pair state variables. Target stays the same, but ratio needs to be updated.
        new_state.last_outgoing = t;
        new_state.target_ratio = target / new_actual;
        (new_state.shortage, new_state.last_out_spot, new_state.p0) = match pool_is_quote {
            false => (
                Shortage::BaseShortage,
                calc_spot(virtual_p_ref, new_state.target_ratio, config.k_out),
                p_ref,
            ),
            true => (
                Shortage::QuoteShortage,
                ONE / calc_spot(virtual_p_ref, new_state.target_ratio, config.k_out),
                ONE / p_ref,
            ),
        };
    }

    // No liquidity in outgoing direction, reset to equilibrium
    if amount_traded < input_amount {
        new_state = PairState::equilibrium(new_state.p0, t);
    }

    // Calculate output variables
    let fee_divisibility = if input_is_quote { base_divisibility } else { quote_divisibility };
    let fee = round_in(config.fee * output_amount, fee_divisibility);
    let remainder = input_amount - amount_traded;
    let allocation = TradeAllocation { base_base, base_quote, quote_base, quote_quote };

    // What the legacy `swap` did next: `donate_to_own_pool` with the fee, on the output token's pool after the
    // allocation was applied
    let donation_is_quote = !input_is_quote;
    if fee > ZERO && new_state.in_shortage(donation_is_quote) {
        let paid_out = if donation_is_quote { allocation.quote_quote } else { allocation.base_base };
        let actual = pools.reserves(donation_is_quote).0 - paid_out;
        let new_target = new_state.target_ratio * actual + fee;
        new_state.target_ratio = new_target / (actual + fee);
    }

    Quote { output: output_amount - fee, remainder, fee, allocation, state: new_state }
}
