//! The trade engine on pool reserves that trading alone doesn't produce, and at the edges of the price range. These
//! run `quote_trade` natively, on reserves set by the test, as the backtest does.
//!
//! A pair only lists tokens that can't be taken out of its pools (`tests/pair_token_rules.rs`), so a pool in shortage
//! never loses its surplus or its own reserve on ledger. The engine still copes with both: it must neither fail nor
//! pay out a pool's surplus for nothing.

use defiplaza::trade::*;
use defiplaza::types::*;
use scrypto_test::prelude::*;

// As in `src/constants.rs`, which is private to the crate
const MIN_PRICE: Decimal = dec!(0.000000001);
const MAX_PRICE: Decimal = dec!(1000000000);
const ZERO: Decimal = Decimal::zero();
const ONE: Decimal = Decimal::one();

const CONFIG: PairConfig = PairConfig {
    k_in: dec!(0.1),
    k_out: dec!(10),
    fee: dec!(0.01),
    decay_factor: dec!(0.998),
};

/// Time of the last outgoing trade in every state here, and a time long enough after it for the price filter to
/// have forgotten the stored reference price.
const THEN: i64 = 1_700_000_000;
const MUCH_LATER: i64 = THEN + 1_000_000 * 60;

/// Reserves of the base and quote pools, each its own token first.
struct Pools {
    base: (Decimal, Decimal),
    quote: (Decimal, Decimal),
}

impl PoolReserves for Pools {
    fn reserves(&self, is_quote: bool) -> (Decimal, Decimal) {
        match is_quote {
            true => self.quote,
            false => self.base,
        }
    }
}

fn quote(model: PriceModel, state: PairState, pools: Pools, input: Decimal, input_is_quote: bool, now: i64) -> Quote {
    let view = PairView { model, config: &CONFIG, state, pools, base_divisibility: 18, quote_divisibility: 18 };
    quote_trade(&view, input, input_is_quote, now)
}

/// A state with the base token in shortage at reference price `p0` and target ratio `target_ratio`, after an
/// outgoing trade that ended at spot price `last_out_spot`.
fn base_shortage(p0: Decimal, target_ratio: Decimal, last_out_spot: Decimal) -> PairState {
    PairState { p0, shortage: Shortage::BaseShortage, target_ratio, last_outgoing: THEN, last_out_spot }
}

fn quote_shortage(p0: Decimal, target_ratio: Decimal, last_out_spot: Decimal) -> PairState {
    PairState { p0, shortage: Shortage::QuoteShortage, target_ratio, last_outgoing: THEN, last_out_spot }
}

fn assert_refunded(quote: &Quote, input: Decimal, state: &PairState) {
    assert_eq!(quote.output, ZERO, "Paid out");
    assert_eq!(quote.remainder, input, "Kept input");
    assert_eq!(quote.fee, ZERO, "Charged a fee");
    assert!(quote.state.p0 == state.p0 && quote.state.shortage == state.shortage
        && quote.state.target_ratio == state.target_ratio && quote.state.last_out_spot == state.last_out_spot,
        "Changed the state");
}

#[test]
fn pool_in_shortage_without_surplus_keeps_its_reference_price() {
    // The base pool is in shortage by its target ratio, but holds no quote tokens to refit its price from
    let state = base_shortage(dec!(2), dec!("1.5"), dec!(3));
    let pools = || Pools { base: (dec!(1000), ZERO), quote: (dec!(1000), ZERO) };

    // A sale of base tokens: the shortage has nothing left to pay out, so the trade continues on the quote pool
    let sale = quote(PriceModel::Drifting, state, pools(), dec!(10), false, MUCH_LATER);
    assert!(sale.output > ZERO, "Sale didn't trade");
    assert_eq!(sale.state.p0, dec!(2), "Reference price moved");
    assert!(sale.state.shortage == Shortage::QuoteShortage, "Sale didn't cross to the quote pool");

    // A purchase of base tokens, which trades further away from equilibrium on the base pool
    let purchase = quote(PriceModel::Drifting, state, pools(), dec!(10), true, MUCH_LATER);
    assert!(purchase.output > ZERO, "Purchase didn't trade");
    assert_eq!(purchase.state.p0, dec!(2), "Reference price moved");
    assert!(purchase.state.shortage == Shortage::BaseShortage, "Purchase left the base shortage");
}

#[test]
fn trade_into_a_pool_without_its_own_tokens_is_refunded() {
    // The base pool is in shortage and holds quote tokens, but none of its own base tokens. Its incoming curve can't
    // price that, and the trade must not pay out the whole surplus for the shortfall.
    for (model, p0) in [(PriceModel::Drifting, dec!(2)), (PriceModel::Pegged, dec!(1))] {
        let state = base_shortage(p0, dec!("1.5"), dec!(3));
        let pools = Pools { base: (ZERO, dec!(500)), quote: (dec!(1000), ZERO) };
        let input = dec!(1);
        assert_refunded(&quote(model, state, pools, input, false, MUCH_LATER), input, &state);
    }
}

#[test]
fn refit_keeps_the_reference_price_at_most_max_price() {
    // The base pool holds a surplus that fits a price ten times MAX_PRICE, and its last outgoing trade went above
    // that. A sale of base tokens that covers the shortfall leaves the pair at equilibrium at the filtered price.
    let state = base_shortage(MAX_PRICE, dec!(2), dec!(100) * MAX_PRICE);
    let shortfall = dec!(1000);
    let surplus = dec!(10) * MAX_PRICE * shortfall * (ONE + CONFIG.k_in);
    let pools = Pools { base: (shortfall, surplus), quote: (dec!(1000), ZERO) };

    let sale = quote(PriceModel::Drifting, state, pools, dec!(2000), false, MUCH_LATER);
    assert!(sale.output > ZERO, "Sale didn't trade");
    assert_eq!(sale.state.p0, MAX_PRICE, "Reference price left the range");
}

#[test]
fn refit_keeps_the_reference_price_at_least_min_price() {
    // The same for the quote pool, whose prices are the inverse: a fit at ten times its own MAX_PRICE is a base
    // price a tenth of MIN_PRICE
    let state = quote_shortage(MIN_PRICE, dec!(2), MIN_PRICE / dec!(100));
    let shortfall = dec!(1000);
    let surplus = dec!(10) * MAX_PRICE * shortfall * (ONE + CONFIG.k_in);
    let pools = Pools { base: (dec!(1000), ZERO), quote: (shortfall, surplus) };

    let sale = quote(PriceModel::Drifting, state, pools, dec!(2000), true, MUCH_LATER);
    assert!(sale.output > ZERO, "Sale didn't trade");
    assert_eq!(sale.state.p0, MIN_PRICE, "Reference price left the range");
}

#[test]
fn refit_inside_the_range_is_not_clamped() {
    // The same surplus as above, scaled to a price well inside the range: the pair follows it
    let state = base_shortage(dec!(1), dec!(2), dec!(100));
    let shortfall = dec!(1000);
    let surplus = dec!(10) * shortfall * (ONE + CONFIG.k_in);
    let pools = Pools { base: (shortfall, surplus), quote: (dec!(1000), ZERO) };

    let sale = quote(PriceModel::Drifting, state, pools, dec!(2000), false, MUCH_LATER);
    assert_eq!(sale.state.p0, dec!(10), "Reference price didn't follow the fit");
}
