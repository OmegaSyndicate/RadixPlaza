"""Backtests PlazaPair with a wide k_out / k_in ratio on crypto against USD, and draws a figure of the results.

    python wide_ratio.py [--cache FILE] [--preview DIR]

Runs k_out = 10 with a small k_in, over a grid of k_in, trading fee and filter decay, on the current and the legacy
curves (see backtest.py), on ETH, BTC and ADA against USD (Binance's USDT markets, from fetch_prices.py), from the start
of 2020 up to representative.END, with an arbitrageur as the only trader.

A run is judged by the pair's value relative to holding its initial tokens at the end. As a check that a setting does
not owe its rank to the end date, the same is recorded at the end of every year of the period.

Prints the settings that do best across the markets (by the geometric mean of their value relative to holding), and
draws wide_ratio_usd.pdf: the value relative to holding at the end per filter and fee, a row per market and a column
per engine, at k_in = SHOWN_K_IN.
"""
import argparse
import os

import matplotlib as mpl
import matplotlib.pyplot as plt
import numpy as np
import pandas as pd

import backtest as bt
import representative as rep

MARKETS = {'ETH/USD': 'Binance_ETHUSDT_1h.csv', 'BTC/USD': 'Binance_BTCUSDT_1h.csv',
           'ADA/USD': 'Binance_ADAUSDT_1h.csv'}
K_OUT = 10
K_INS = [0.02, 0.05, 0.1, 0.2]
FEES = [0.001, 0.002, 0.003, 0.005, 0.0075, 0.01, 0.0125, 0.015, 0.02]
DECAYS = [0.998, 0.999, 0.9993, 0.9995, 0.9996, 0.9997, 0.9998, 0.99995]
YEAR_ENDS = [2021, 2022, 2023, 2024, 2025]  # checkpoints besides the end of the period
SHOWN_K_IN = 0.1
RECOMMENDED = (0.1, 0.01, 0.998)  # (k_in, fee, decay) to outline in the figure, or None: the default for USD pairs


# ---- Backtests ----

def simulate():
    rows = []
    for market, file in MARKETS.items():
        prices = bt.load_prices(file, rep.START, rep.END - 1)
        hodl = bt.hodl(prices, 100)
        checkpoints = {year: np.searchsorted(prices['date'].values, np.datetime64(f'{year + 1}-01-01')) - 1
                       for year in YEAR_ENDS}

        def reduce(config, engine, df):
            relative = df['value'].values / hodl
            row = dict(market=market, k_in=config.k_in, k_out=config.k_out, fee=config.fee,
                       decay=config.decay_factor, engine=engine, end=relative[-1],
                       deep=(df['target_ratio'] >= rep.DEEP).mean(), trades=df.attrs['trades'])
            row.update({f'end_{year}': relative[i] for year, i in checkpoints.items()})
            return row

        runs = [(bt.Config(k_in, K_OUT, fee, decay), engine) for k_in in K_INS for fee in FEES for decay in DECAYS
                for engine in rep.ENGINES]
        runs += [(bt.Config(1, 1, fee, 0), 'current') for fee in FEES]
        print(f'{market}: {len(runs)} backtests', flush=True)
        rows += bt.run_many(prices, runs, reduce=reduce)
    return pd.DataFrame(rows)


def across_markets(metrics, column):
    """`column` per setting and engine: the geometric mean over the markets, and the worst market."""
    table = metrics.pivot_table(index=['engine', 'k_in', 'fee', 'decay'], columns='market', values=column)
    return np.exp(np.log(table).mean(axis=1)), table.min(axis=1), table


def best(metrics, engine, top=15):
    """The settings with the highest geometric mean over the markets of the value relative to holding at the end,
    with each market's, the worst market's, and the geometric mean at every year end."""
    m = metrics[(metrics['engine'] == engine) & (metrics['k_out'] == K_OUT)]
    mean, worst, table = across_markets(m, 'end')
    out = pd.concat([mean.rename('mean'), worst.rename('worst'), table], axis=1)
    for year in YEAR_ENDS:
        out[f'mean {year}'] = across_markets(m, f'end_{year}')[0]
    return out.droplevel('engine').sort_values('mean', ascending=False).head(top)


# ---- Figure ----

def diverging():
    """Red below holding, blue above, through the neutral grey: the reference palette's diverging pair."""
    return mpl.colors.LinearSegmentedColormap.from_list(
        'relative', ['#8e1f20', '#ec4647', '#f5b5b5', '#efefef', '#b6d5f8', '#257de0', '#0e3d7e'])


def heatmaps(metrics, path, preview=None):
    m = metrics[(metrics['k_in'] == SHOWN_K_IN) & (metrics['k_out'] == K_OUT)]
    fig, axes = plt.subplots(len(MARKETS), len(rep.ENGINES), figsize=(rep.WIDTH, 6.6), sharex=True, sharey=True, squeeze=False,
                             gridspec_kw=dict(hspace=0.16, wspace=0.06, top=0.93, bottom=0.12, left=0.13,
                                              right=0.98))
    norm = mpl.colors.TwoSlopeNorm(vmin=0.5, vcenter=1, vmax=1.5)
    cmap = diverging()
    for r, market in enumerate(MARKETS):
        for c, engine in enumerate(['current', 'legacy']):
            ax = axes[r, c]
            d = m[(m['market'] == market) & (m['engine'] == engine)]
            grid = d.pivot_table(index='decay', columns='fee', values='end').reindex(index=DECAYS, columns=FEES)
            ax.imshow(grid.values, cmap=cmap, norm=norm, aspect='auto', interpolation='nearest')
            for i in range(len(DECAYS)):
                for j in range(len(FEES)):
                    v = grid.values[i, j]
                    ink = 'white' if v < 0.7 or v > 1.3 else rep.INK
                    ax.text(j, i, f'{v:.2f}', ha='center', va='center', fontsize=5.4, color=ink)
            if RECOMMENDED and RECOMMENDED[0] == SHOWN_K_IN:
                _, fee, decay = RECOMMENDED
                ax.add_patch(mpl.patches.Rectangle((FEES.index(fee) - 0.5, DECAYS.index(decay) - 0.5), 1, 1,
                                                   fill=False, edgecolor=rep.INK, linewidth=1.2))
            ax.grid(False)
            for side in ax.spines.values():
                side.set_visible(False)
            ax.tick_params(length=0)
            if r == 0:
                ax.set_title({'current': 'Current curves', 'legacy': 'Legacy curves'}[engine], fontsize=8, pad=6)
        axes[r, 0].text(-0.3, 0.5, market, transform=axes[r, 0].transAxes, rotation=90, ha='center', va='center',
                        fontsize=8, fontweight='bold')
    axes[0, 0].set_yticks(range(len(DECAYS)), [rep.tau(d) for d in DECAYS])
    axes[0, 0].set_xticks(range(len(FEES)), [f'{f * 100:g}%' for f in FEES])
    for ax in axes[-1]:
        ax.tick_params(axis='x', labelsize=6.3)
    for ax in axes[:, 0]:
        ax.set_ylabel('Filter τ', fontsize=7, color=rep.INK_2)
    fig.supxlabel('Trading fee', fontsize=8, x=0.555, y=0.065)

    bar = fig.add_axes([0.33, 0.025, 0.45, 0.012])
    cb = fig.colorbar(mpl.cm.ScalarMappable(norm=norm, cmap=cmap), cax=bar, orientation='horizontal', extend='both',
                      ticks=[0.5, 0.75, 1, 1.25, 1.5])
    cb.outline.set_visible(False)
    cb.ax.tick_params(labelsize=6.5, length=2)
    bar.set_title('Pair value ÷ HODL at the end', fontsize=7, pad=3)
    end = pd.Timestamp(rep.END - 1, unit='s').strftime('%-d %B %Y')
    note = f'$k_{{in}}$ = {SHOWN_K_IN:g}, $k_{{out}}$ = {K_OUT}; from 1 January 2020 to {end}.'
    if RECOMMENDED and RECOMMENDED[0] == SHOWN_K_IN:
        note += ' Outlined: the recommended setting.'
    fig.text(0.5, 0.995, note, ha='center', va='top', fontsize=7, color=rep.INK_2)
    rep.save(fig, path, preview)


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument('--cache', metavar='FILE', help='store the backtests in, or reuse them from, this file')
    parser.add_argument('--preview', metavar='DIR', help='also write a PNG preview of the figure to this folder')
    args = parser.parse_args()

    if args.cache and os.path.exists(args.cache):
        metrics = pd.read_pickle(args.cache)
    else:
        bt.build()
        metrics = simulate()
        if args.cache:
            metrics.to_pickle(args.cache)

    rep.setup_style()
    heatmaps(metrics, os.path.join(bt.HERE, 'wide_ratio_usd.pdf'), args.preview)

    with pd.option_context('display.width', 250, 'display.max_columns', 30):
        for engine in rep.ENGINES[::-1]:
            print(f'\n{engine} curves: value relative to holding at the end, best settings across the markets')
            print(best(metrics, engine).round(3))
        univ2 = metrics[metrics['k_out'] == 1].pivot_table(index='fee', columns='market', values='end')
        print('\nUniswap v2 (constant product, no filter)')
        print(univ2.round(3))


if __name__ == '__main__':
    main()
