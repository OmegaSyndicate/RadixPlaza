"""Downloads the hourly price data for the backtests: Binance spot klines from data.binance.vision.

    python fetch_prices.py [--end YYYY-MM-DD] [--cache DIR] [SYMBOL ...]

Writes Binance_<symbol>_1h.csv in this folder for every symbol in PAIRS, every hour from the pair's listing up to END
(UTC, exclusive), in the layout `backtest.load_prices` reads: a source line, then unix (the hour's open, in seconds),
date (UTC), symbol, open, high, low, close and volume. Whole months come from Binance's monthly archives; the month of
END, and any month whose archive is not published yet, from the daily ones. Each archive is checked against its
published SHA-256 before use. With --cache, the archives are kept in (and reused from) the given folder.
"""
import argparse
import csv
import datetime as dt
import hashlib
import io
import os
import tempfile
import urllib.error
import urllib.request
import zipfile

HERE = os.path.dirname(os.path.abspath(__file__))
URL = 'https://data.binance.vision/data/spot/{period}/klines/{symbol}/1h/{name}'
PAIRS = {'ETHUSDT': 'ETH/USDT', 'ETHBTC': 'ETH/BTC', 'BTCUSDT': 'BTC/USDT', 'ADAUSDT': 'ADA/USDT'}
FIRST = dt.date(2017, 1, 1)  # before either pair was listed
END = dt.date(2026, 12, 14)  # the default end of the data: representative.py evaluates up to here


def fetch(url):
    with urllib.request.urlopen(url, timeout=60) as response:
        return response.read()


def archive(symbol, period, stamp, cache):
    """The zip of one month (`period` 'monthly', `stamp` YYYY-MM) or day ('daily', YYYY-MM-DD), verified, or None if
    Binance has not published it."""
    name = f'{symbol}-1h-{stamp}.zip'
    path = os.path.join(cache, name)
    if not os.path.exists(path):
        try:
            data = fetch(URL.format(period=period, symbol=symbol, name=name))
        except urllib.error.HTTPError as e:
            if e.code == 404:
                return None
            raise
        with open(path, 'wb') as f:
            f.write(data)
    with open(path, 'rb') as f:
        data = f.read()
    expected = fetch(URL.format(period=period, symbol=symbol, name=name + '.CHECKSUM')).split()[0].decode()
    if hashlib.sha256(data).hexdigest() != expected:
        os.remove(path)
        raise ValueError(f'{name}: checksum mismatch')
    return data


def klines(data):
    """(unix seconds, [open, high, low, close, volume]) for every row of an archive."""
    with zipfile.ZipFile(io.BytesIO(data)) as z:
        for name in z.namelist():
            for row in csv.reader(io.TextIOWrapper(z.open(name))):
                if not row or not row[0].isdigit():
                    continue  # a header
                t = int(row[0])
                yield (t // 1_000_000 if t > 10**14 else t // 1000), row[1:6]  # microseconds from 2025 on


def months(first, end):
    """The first day of every month from `first`'s up to and including `end`'s."""
    month = first.replace(day=1)
    while month <= end:
        yield month
        month = (month + dt.timedelta(days=32)).replace(day=1)


def write(symbol, end, cache):
    rows, missing = {}, []
    for month in months(FIRST, end):
        next_month = (month + dt.timedelta(days=32)).replace(day=1)
        data = archive(symbol, 'monthly', month.strftime('%Y-%m'), cache) if next_month <= end else None
        if data is not None:
            rows.update(klines(data))
            continue
        for day in range((min(next_month, end) - month).days):  # not a whole month, or not published yet
            date = month + dt.timedelta(days=day)
            data = archive(symbol, 'daily', date.isoformat(), cache)
            if data is not None:
                rows.update(klines(data))
            elif rows:  # listed already: a day that should be there
                missing.append(date.isoformat())
    cutoff = dt.datetime.combine(end, dt.time(), dt.timezone.utc).timestamp()
    rows = {t: r for t, r in rows.items() if t < cutoff}
    path = os.path.join(HERE, f'Binance_{symbol}_1h.csv')
    with open(path, 'w', newline='') as f:
        f.write(f'Binance spot hourly klines from data.binance.vision ({symbol})\n')
        out = csv.writer(f)
        out.writerow(['unix', 'date', 'symbol', 'open', 'high', 'low', 'close', 'volume'])
        for t in sorted(rows):
            date = dt.datetime.fromtimestamp(t, dt.timezone.utc).strftime('%Y-%m-%d %H:%M:%S')
            out.writerow([t, date, PAIRS[symbol]] + rows[t])
    print(f'{os.path.basename(path)}: {len(rows)} hours up to {end}' +
          (f'; no archive for {", ".join(missing)}' if missing else ''))


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument('--end', type=dt.date.fromisoformat, default=END,
                        help=f'the first day not to include (default {END})')
    parser.add_argument('--cache', metavar='DIR', help='keep the archives in, or reuse them from, this folder')
    parser.add_argument('symbols', nargs='*', metavar='SYMBOL', help=f'only these, of {", ".join(PAIRS)} (default: all)')
    args = parser.parse_args()
    unknown = set(args.symbols) - set(PAIRS)
    if unknown:
        parser.error(f'unknown symbol: {", ".join(sorted(unknown))}')
    with tempfile.TemporaryDirectory() as tmp:
        cache = args.cache or tmp
        os.makedirs(cache, exist_ok=True)
        for symbol in args.symbols or PAIRS:
            write(symbol, args.end, cache)


if __name__ == '__main__':
    main()
