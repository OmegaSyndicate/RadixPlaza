"""Backtests of PlazaPair against historic prices, for the whitepaper figures.

The simulation itself is the Rust crate in `whitepaper/backtest`, which runs the pair's own trade engine natively
(`quote_trade` in `src/trade.rs`, or with `engine='legacy'` the engine as it was before the outgoing curve was anchored
with a virtual target). This module loads and cleans the price data and runs that binary.
"""
import os
import re
import subprocess
import tempfile
from dataclasses import dataclass

import numpy as np
import pandas as pd

HERE = os.path.dirname(os.path.abspath(__file__))
CRATE = os.path.join(HERE, '..', 'backtest')
BINARY = os.path.join(CRATE, 'target', 'release', 'backtest')
TIMEOUT = 600  # seconds for one backtest, which takes about 10 at most: longer means it hangs


@dataclass(frozen=True)
class Config:
    k_in: float
    k_out: float
    fee: float
    decay_factor: float


UNIV2 = Config(1, 1, 0.003, 0)  # constant product in each pool, Uniswap v2's 0.3% fee, no filter


def build():
    """Builds the backtest binary (a no-op when it is up to date)."""
    subprocess.run(['cargo', 'build', '--release', '--quiet', '--manifest-path', os.path.join(CRATE, 'Cargo.toml')],
                   check=True)


def load_prices(filename, start=None, end=None):
    """Hourly closes from a CryptoDataDownload CSV in this folder, oldest first, between unix times `start` and `end`.

    Timestamps in milliseconds are converted to seconds. Rows whose close is more than double the previous one are
    data errors and are removed, repeatedly, until none are left."""
    data = pd.read_csv(os.path.join(HERE, filename), skiprows=1).dropna().sort_values(by='unix')
    unix = data['unix'].astype('int64')
    data['unix'] = np.where(unix > 10**11, unix // 1000, unix)
    if start is not None:
        data = data[data['unix'] >= start]
    if end is not None:
        data = data[data['unix'] <= end]
    prev_len = 0
    while prev_len != len(data):
        prev_len = len(data)
        data = data[~(data['close'] > 2 * data['close'].shift(1))]
    data = data.reset_index(drop=True)
    data['date'] = pd.to_datetime(data['date'])
    return data


def _num(x):
    """`x` as a decimal without exponent, the form the backtest reads, as precise as a float allows."""
    return np.format_float_positional(float(x), trim='-')


def _write_prices(prices, path):
    pd.DataFrame({'unix': prices['unix'], 'close': prices['close'].map(_num)}).to_csv(path, index=False)


def _holdings(prices, value):
    """Base and quote worth `value` / 2 each in quote at the first price."""
    return value / 2 / prices['close'].iloc[0], value / 2


def run(prices, config, value=100, engine='current'):
    """Runs one backtest of a pair starting at equilibrium with `value` in quote, half in each token.

    Returns `prices` with the pair's holdings (`base`, `quote`), its value in quote (`value`) and its state after
    every row. `attrs` holds the run's totals: `trades`, `crossings` (trades through equilibrium), and the volume and
    fees in each token (`volume_base`, `volume_quote`, `fees_base`, `fees_quote`)."""
    base, quote = _holdings(prices, value)
    with tempfile.TemporaryDirectory() as tmp:
        prices_path, out_path = os.path.join(tmp, 'prices.csv'), os.path.join(tmp, 'out.csv')
        _write_prices(prices, prices_path)
        completed = subprocess.run([BINARY, '--prices', prices_path, '--engine', engine, '--k-in', _num(config.k_in),
                                    '--k-out', _num(config.k_out), '--fee', _num(config.fee),
                                    '--decay', _num(config.decay_factor), '--base', _num(base),
                                    '--quote', _num(quote), '--out', out_path],
                                   check=True, capture_output=True, text=True, timeout=TIMEOUT)
        result = pd.read_csv(out_path)
    summary = re.search(r'trades (\S+) crossings (\S+) volume \(base (\S+), quote (\S+)\).* fees \(base (\S+), '
                        r'quote (\S+)\)', completed.stdout)
    out = prices.copy()
    for column in ['base', 'quote', 'p0', 'shortage', 'target_ratio', 'last_out_spot']:
        out[column] = result[column].values
    out['value'] = out['quote'] + out['base'] * out['close']
    names = ['trades', 'crossings', 'volume_base', 'volume_quote', 'fees_base', 'fees_quote']
    out.attrs = {name: float(v) for name, v in zip(names, summary.groups())}
    return out


def run_many(prices, runs, value=100, reduce=None):
    """`run` for each (config, engine) in `runs`, in parallel. Returns the results in the same order, each passed
    through `reduce(config, engine, result)` if given, so that a large batch need not keep every full result."""
    from concurrent.futures import ThreadPoolExecutor
    reduce = reduce or (lambda config, engine, result: result)
    with ThreadPoolExecutor(os.cpu_count()) as pool:
        return list(pool.map(lambda r: reduce(r[0], r[1], run(prices, r[0], value, r[1])), runs))


def hodl(prices, value=100, every=1):
    """The value of holding the pair's initial tokens, after every `every`-th price row."""
    base, quote = _holdings(prices, value)
    return (quote + base * prices['close'].values)[::every]
