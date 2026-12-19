//! The only trader in the backtest: an arbitrageur who trades the pair to the market price whenever that pays.
//!
//! It sees the pair only through `quote`, as a trader on ledger would. The price it gets at the margin of a trade of
//! `x` input tokens is the derivative of the gross output (output plus fee) with respect to `x`, taken numerically
//! from two quotes. Its rules are those of the original whitepaper scripts (`historic.py`), with the market price
//! `m` of one input token in output tokens:
//! * it trades if the first unit of input pays more than `m * (1 + margin) / (1 - fee)` gross;
//! * on a leg toward equilibrium (the input token is in shortage), it stops where the marginal gross price falls to
//!   `m / (1 - fee)`: there the last unit, net of the fee, pays exactly the market price;
//! * if the pair reaches equilibrium first, it carries on away from equilibrium in the other pool, and on such a leg
//!   it stops where the marginal gross price falls to `m * (1 + fee)`.

use defiplaza::types::Shortage;
use scrypto::prelude::*;

use crate::sim::SimPair;

/// Relative step of the numerical derivative, as a fraction of the pair's holdings of the input token.
const STEP: Decimal = dec!(0.0000001);
/// Relative precision of the trade size, as a fraction of the pair's holdings of the input token.
const TOLERANCE: Decimal = dec!(0.000000000000001);

/// A trade the arbitrageur made.
pub struct Trade {
    pub input_is_quote: bool,
    pub input: Decimal,
    pub output: Decimal,
    pub fee: Decimal,
    /// Whether the trade went through equilibrium, from a shortage of one token to a shortage of the other.
    pub crossed: bool,
}

pub struct Arbitrageur {
    pub margin: Decimal,
}

/// The pair as seen by a trader of `input_is_quote` tokens at time `now`.
struct Market<'a> {
    pair: &'a SimPair,
    input_is_quote: bool,
    now: i64,
    step: Decimal,
}

impl Market<'_> {
    /// The gross output (output plus fee) of a trade of `x` input tokens.
    fn gross(&self, x: Decimal) -> Decimal {
        if x <= Decimal::ZERO {
            return Decimal::ZERO;
        }
        let quote = self.pair.quote(x, self.input_is_quote, self.now);
        assert!(quote.remainder == Decimal::ZERO, "Trade not filled");
        quote.output + quote.fee
    }

    /// The marginal gross price after `x` input tokens, in output tokens per input token.
    fn marginal(&self, x: Decimal) -> Decimal {
        let h = self.step;
        match x > h {
            true => (self.gross(x + h) - self.gross(x - h)) / (h * dec!(2)),
            false => (self.gross(x + h) - self.gross(x)) / h,
        }
    }

    /// The trade size in `[lo, hi)` at which the marginal gross price falls to `price`, given that it is above
    /// `price` at `lo`; `hi` is widened until the marginal price there is below it.
    fn solve(&self, mut lo: Decimal, mut hi: Decimal, price: Decimal, tolerance: Decimal) -> Decimal {
        while self.marginal(hi) > price {
            lo = hi;
            hi = hi * dec!(2);
        }
        while hi - lo > tolerance {
            let mid = (lo + hi) / dec!(2);
            // Bounds one atto apart: the tolerance is finer than a Decimal resolves (tiny holdings)
            if mid == lo || mid == hi {
                break;
            }
            match self.marginal(mid) > price {
                true => lo = mid,
                false => hi = mid,
            }
        }
        (lo + hi) / dec!(2)
    }
}

impl Arbitrageur {
    /// Trades `pair` toward the market `price` (base in quote) at time `now`, if that pays.
    pub fn step(&self, pair: &mut SimPair, price: Decimal, now: i64) -> Option<Trade> {
        let fee = pair.config.fee;
        let (base, quote) = pair.holdings();
        for input_is_quote in [false, true] {
            let m = match input_is_quote {
                true => Decimal::ONE / price,
                false => price,
            };
            let holdings = if input_is_quote { quote } else { base };
            let market = Market { pair, input_is_quote, now, step: holdings * STEP };
            let tolerance = holdings * TOLERANCE;

            if market.marginal(Decimal::ZERO) <= m * (Decimal::ONE + self.margin) / (Decimal::ONE - fee) {
                continue;
            }

            // A leg toward equilibrium ends where a trade of any size crosses it: its input to the input token's
            // pool is then the whole shortfall
            let incoming = pair.state.in_shortage(input_is_quote);
            let crossing = match incoming {
                true => {
                    let all = pair.quote(holdings * dec!(1000), input_is_quote, now).allocation;
                    if input_is_quote { all.quote_quote } else { all.base_base }
                }
                false => Decimal::ZERO,
            };

            let size = match crossing > Decimal::ZERO && market.marginal(crossing) <= m / (Decimal::ONE - fee) {
                // Stops short of equilibrium
                true => market.solve(Decimal::ZERO, crossing, m / (Decimal::ONE - fee), tolerance),
                // Away from equilibrium, possibly after reaching it
                false => market.solve(crossing, crossing + holdings * dec!(0.001), m * (Decimal::ONE + fee), tolerance),
            };

            let quote = pair.quote(size, input_is_quote, now);
            let output = pair.apply(&quote, input_is_quote);
            let crossed = incoming && pair.state.shortage != Shortage::Equilibrium && !pair.state.in_shortage(input_is_quote);
            return Some(Trade { input_is_quote, input: size, output, fee: quote.fee, crossed });
        }
        None
    }
}
