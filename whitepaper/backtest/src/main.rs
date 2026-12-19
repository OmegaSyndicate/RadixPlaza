//! Backtests a PlazaPair against an hourly price series, with an arbitrageur as its only trader.
//!
//! ```text
//! backtest --prices prices.csv --engine current|legacy --k-in 0.15 --k-out 20 --fee 0.01 --decay 0.998 \
//!          --base 6.2 --quote 50 [--margin 0.003] [--out trajectory.csv]
//! ```
//!
//! `prices.csv` has a header and rows of `unix,close` (seconds, base price in quote), in time order. The pair starts
//! at equilibrium at the first price, holding `base` and `quote`.
//!
//! It writes the pair after every row to `--out`: `unix,close,base,quote,p0,shortage,target_ratio,last_out_spot`, and
//! prints a summary: trades, crossings of equilibrium, volume and fees in each token, and the final holdings. A config
//! that `instantiate_pair` would refuse still runs, with a note, e.g. `k_in = k_out = 1` for a constant product
//! benchmark.

mod arb;
mod legacy;
mod sim;

use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::str::FromStr;
use std::time::Instant;

use defiplaza::types::*;
use scrypto::prelude::*;

use arb::Arbitrageur;
use sim::{Engine, SimPair};

struct Run {
    engine: Engine,
    config: PairConfig,
}

struct Outcome {
    /// After every price row: the pair's holdings and state.
    rows: Vec<(Decimal, Decimal, PairState)>,
    trades: usize,
    crossings: usize,
    /// Input and output volume, in (base, quote)
    volume: (Decimal, Decimal),
    fees: (Decimal, Decimal),
}

fn dec(text: &str) -> Decimal {
    Decimal::from_str(text.trim()).unwrap_or_else(|_| panic!("Not a decimal: {text}"))
}

fn engine(text: &str) -> Engine {
    match text.trim() {
        "current" => Engine::Current,
        "legacy" => Engine::Legacy,
        other => panic!("Unknown engine {other}"),
    }
}

fn read_prices(path: &str) -> Vec<(i64, Decimal)> {
    fs::read_to_string(path)
        .expect("Cannot read prices")
        .lines()
        .skip(1)
        .filter(|line| !line.trim().is_empty())
        .map(|line| {
            let (unix, close) = line.split_once(',').expect("Expected unix,close");
            (unix.trim().parse::<f64>().unwrap() as i64, dec(close))
        })
        .collect()
}

fn backtest(run: &Run, prices: &[(i64, Decimal)], base: Decimal, quote: Decimal, margin: Decimal) -> Outcome {
    let (t0, p0) = prices[0];
    let mut pair = SimPair::new(run.engine, run.config, base, quote, p0, t0);
    let arbitrageur = Arbitrageur { margin };
    let mut outcome = Outcome { rows: Vec::with_capacity(prices.len()), trades: 0, crossings: 0, volume: (Decimal::ZERO, Decimal::ZERO), fees: (Decimal::ZERO, Decimal::ZERO) };
    for &(now, price) in prices {
        if let Some(trade) = arbitrageur.step(&mut pair, price, now) {
            outcome.trades += 1;
            outcome.crossings += trade.crossed as usize;
            match trade.input_is_quote {
                true => {
                    outcome.fees.0 += trade.fee;
                    outcome.volume.0 += trade.output;
                    outcome.volume.1 += trade.input;
                }
                false => {
                    outcome.fees.1 += trade.fee;
                    outcome.volume.0 += trade.input;
                    outcome.volume.1 += trade.output;
                }
            }
        }
        let (base, quote) = pair.holdings();
        outcome.rows.push((base, quote, pair.state));
    }
    outcome
}

fn shortage(state: &PairState) -> &'static str {
    match state.shortage {
        Shortage::BaseShortage => "BaseShortage",
        Shortage::Equilibrium => "Equilibrium",
        Shortage::QuoteShortage => "QuoteShortage",
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut options = HashMap::new();
    for pair in args.chunks(2) {
        let key = pair[0].strip_prefix("--").unwrap_or_else(|| panic!("Unexpected argument {}", pair[0]));
        options.insert(key.to_string(), pair.get(1).cloned().unwrap_or_default());
    }
    let get = |key: &str| options.get(key).unwrap_or_else(|| panic!("Missing --{key}")).as_str();

    let prices = read_prices(get("prices"));
    let base = dec(get("base"));
    let quote = dec(get("quote"));
    let margin = options.get("margin").map(|m| dec(m)).unwrap_or(dec!(0.003));

    let config = PairConfig {
        k_in: dec(get("k-in")),
        k_out: dec(get("k-out")),
        fee: dec(get("fee")),
        decay_factor: dec(get("decay")),
    };
    let run = Run { engine: engine(get("engine")), config };
    if !run.engine.accepts(&run.config) {
        eprintln!("Note: instantiate_pair would refuse this config; running it anyway");
    }
    let start = Instant::now();
    let outcome = backtest(&run, &prices, base, quote, margin);
    let elapsed = start.elapsed();

    if let Some(path) = options.get("out") {
        let mut out = std::io::BufWriter::new(fs::File::create(path).expect("Cannot write output"));
        writeln!(out, "unix,close,base,quote,p0,shortage,target_ratio,last_out_spot").unwrap();
        for ((b, q, s), (t, p)) in outcome.rows.iter().zip(&prices) {
            writeln!(out, "{t},{p},{b},{q},{},{},{},{}", s.p0, shortage(s), s.target_ratio, s.last_out_spot).unwrap();
        }
    }
    let (b, q, _) = outcome.rows.last().unwrap();
    let p = prices.last().unwrap().1;
    println!(
        "rows {} trades {} crossings {} volume (base {}, quote {}) final base {} quote {} value {} fees (base {}, quote {}) in {:.2?}",
        prices.len(),
        outcome.trades,
        outcome.crossings,
        outcome.volume.0,
        outcome.volume.1,
        b,
        q,
        *q + *b * p,
        outcome.fees.0,
        outcome.fees.1,
        elapsed
    );
}
