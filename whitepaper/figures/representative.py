"""Backtests representative PlazaPair configs on the current and the legacy curves, and draws the whitepaper figures.

    python representative.py [--cache runs.pkl]

The legacy curves are the trade logic before the outgoing curve was anchored with a virtual target (see backtest.py):
they anchored it with a virtual reference price at the real target instead. Every config runs on both, on ETH/USD and
ETH/BTC from the start of 2020 up to 14 December 2026 (hourly Binance closes: run fetch_prices.py first), with an
arbitrageur as the only trader. A config is k_in and k_out and the filter's decay factor per
minute; each also runs at a range of fees. The figures show the 1% fee unless they scan it.

Figures (PDF, sized for the paper's text width):
* rollout_eth_usd.pdf, rollout_eth_btc.pdf: the two default configs over time, 0.25 / 2.5 for correlated pairs and
  0.1 / 10 for pairs against USD (filter 8 h, fee 1%): the reference price against the market, how far the pair is out
  of balance, and its value relative to holding.
* final_value.pdf: every config's value relative to holding at the end, legacy against current curves.
* imbalance.pdf: the share of the time every config spends deep out of balance (target over actual reserves of the
  token in shortage at least 2).
* fee_eth_usd.pdf, fee_eth_btc.pdf: every config's value relative to holding at the end against its fee.

With --cache, the backtests are stored in (or reused from) the given file, so the figures can be redrawn quickly.
"""
import argparse
import math
import os
import pickle

import matplotlib as mpl
import matplotlib.pyplot as plt
import matplotlib.ticker as mticker
import numpy as np
import pandas as pd

import backtest as bt

FEE = 0.01  # the fee in every figure that does not scan it
FEES = [0.001, 0.002, 0.003, 0.005, 0.01, 0.02, 0.03, 0.05]
UNIV2_FEE = 0.003  # Uniswap v2's
KS = [(1, 2), (5, 10), (10, 20), (0.5, 2), (1, 5), (2, 10), (0.25, 2.5), (1, 10), (0.1, 10)]  # by k_out / k_in
DECAYS = [0.998, 0.9998, 0.99998]
ROLLOUT = [(0.25, 2.5, 0.998), (0.1, 10, 0.998)]  # the defaults for correlated and for USD pairs (README)
ENGINES = ['legacy', 'current']
START, END = 1577836800, 1797206400  # the evaluation period: 2020-01-01 up to 2026-12-14 (UTC), fetch_prices.END
MARKETS = {  # hourly closes on Binance, from fetch_prices.py; ETH/USD is the ETH/USDT market
    'ETH/USD': dict(file='Binance_ETHUSDT_1h.csv', unit='USD', slug='eth_usd'),
    'ETH/BTC': dict(file='Binance_ETHBTC_1h.csv', unit='BTC', slug='eth_btc'),
}
DEEP = 2  # target over actual reserves from which a pair counts as deep out of balance
DAY = 24  # rows per day

# Colours: the validated categorical slots 1-3 of the dataviz reference palette, and text inks
CURRENT, LEGACY, UNIV2 = '#257de0', '#f47230', '#00b894'
INK, INK_2, RULE, GRID = '#191919', '#666666', '#b3b3b3', '#e8e8e8'
STYLE = {'current': dict(color=CURRENT, linestyle='-', label='Current curves'),
         'legacy': dict(color=LEGACY, linestyle=(0, (4, 1.6)), label='Legacy curves')}
WIDTH = 6.1  # inches: the paper's text width


def setup_style():
    mpl.rcParams.update({
        'font.family': 'sans-serif', 'font.sans-serif': ['Helvetica', 'Arial', 'DejaVu Sans'],
        'font.size': 8, 'axes.titlesize': 8, 'axes.labelsize': 8, 'xtick.labelsize': 7, 'ytick.labelsize': 7,
        'legend.fontsize': 7.5, 'mathtext.fontset': 'custom', 'mathtext.rm': 'Arial', 'mathtext.it': 'Arial:italic',
        'mathtext.bf': 'Arial:bold', 'font.weight': 'normal', 'axes.titleweight': 'normal',
        'text.color': INK, 'axes.labelcolor': INK, 'xtick.color': INK_2, 'ytick.color': INK_2,
        'axes.edgecolor': INK_2, 'axes.linewidth': 0.6, 'xtick.major.width': 0.6, 'ytick.major.width': 0.6,
        'xtick.minor.width': 0.4, 'ytick.minor.width': 0.4, 'xtick.major.size': 3, 'ytick.major.size': 3,
        'xtick.minor.size': 1.6, 'ytick.minor.size': 1.6,
        'axes.spines.top': False, 'axes.spines.right': False,
        'axes.grid': True, 'grid.color': GRID, 'grid.linewidth': 0.5, 'axes.axisbelow': True,
        'lines.linewidth': 1.0, 'lines.solid_capstyle': 'round', 'lines.dash_capstyle': 'round',
        'legend.frameon': False, 'pdf.fonttype': 42, 'savefig.bbox': 'tight', 'savefig.pad_inches': 0.02,
    })


def tau(decay):
    """The filter's time constant, in readable units."""
    minutes = -1 / math.log(decay)
    hours = minutes / 60
    return f'{hours:.0f} h' if hours < 48 else f'{hours / 24:.1f} d' if hours < 24 * 10 else f'{hours / 24:.0f} d'


def k_label(k_in, k_out):
    return f'{k_in:g} / {k_out:g}'


# ---- Backtests ----

def simulate():
    """Runs every config at every fee on both curves and markets, and Uniswap v2 at every fee. Returns per-run
    metrics, and daily trajectories of the runs at FEE (Uniswap v2's at UNIV2_FEE), keyed by market, k_in, k_out,
    decay and engine."""
    rows, daily = [], {}
    for market, spec in MARKETS.items():
        prices = bt.load_prices(spec['file'], START, END - 1)
        hodl = bt.hodl(prices, 100, every=1)

        def reduce(config, engine, df):
            df['relative'] = df['value'] / hodl
            row = dict(market=market, k_in=config.k_in, k_out=config.k_out, decay=config.decay_factor,
                       fee=config.fee, engine=engine, relative=df['relative'].iloc[-1],
                       deep=(df['target_ratio'] >= DEEP).mean(),
                       p0_lag=np.median(np.abs(np.log(df['p0'] / df['close']))), **df.attrs)
            univ2 = config.k_out == 1
            keep = config.fee == (UNIV2_FEE if univ2 else FEE)
            return row, df[['date', 'close', 'p0', 'target_ratio', 'relative']].iloc[::DAY].reset_index(drop=True) \
                if keep else None

        runs = [(bt.Config(k_in, k_out, fee, d), e) for fee in FEES for k_in, k_out in KS for d in DECAYS
                for e in ENGINES]
        runs += [(bt.Config(1, 1, fee, 0), 'current') for fee in sorted(set(FEES) | {UNIV2_FEE})]
        print(f'{market}: {len(runs)} backtests', flush=True)
        for row, trajectory in bt.run_many(prices, runs, reduce=reduce):
            rows.append(row)
            if trajectory is not None:
                daily[(market, row['k_in'], row['k_out'], row['decay'], row['engine'])] = trajectory
    return pd.DataFrame(rows), daily


# ---- Figures ----

def log_axis(ax, axis='y', ticks=None):
    """A log scale with plain-number ticks."""
    getattr(ax, f'set_{axis}scale')('log')
    target = ax.yaxis if axis == 'y' else ax.xaxis
    if ticks is not None:
        target.set_major_locator(mticker.FixedLocator(ticks))
    target.set_major_formatter(mticker.FuncFormatter(lambda v, _: f'{v:g}'))
    target.set_minor_formatter(mticker.NullFormatter())


def panel_letter(ax, letter):
    ax.text(-0.02, 1.04, letter, transform=ax.transAxes, fontweight='bold', fontsize=8.5, ha='right', va='bottom')


def thin_log_ticks(ticks, lo, hi, most=8):
    """`ticks` without those closer than 1/`most` of the axis (in log terms) to a kept one, working outwards from the
    tick nearest to 1, so that the labels of a dense set do not run together."""
    gap = math.log(hi / lo) / most
    start = min(range(len(ticks)), key=lambda i: abs(math.log(ticks[i])))
    kept = [ticks[start]]
    for side in (ticks[start + 1:], ticks[:start][::-1]):
        last = ticks[start]
        for t in side:
            if abs(math.log(t / last)) >= gap:
                kept.append(t)
                last = t
    return sorted(kept)


def nice_log_ticks(lo, hi):
    """Ticks for a log axis from `lo` to `hi`: the coarsest set of round numbers that gives at least three."""
    for mantissas in [(1,), (1, 2, 5), (1, 1.5, 2, 3, 5, 7), (1, 1.1, 1.2, 1.3, 1.5, 1.7, 2, 2.5, 3, 4, 5, 6, 7, 8, 9)]:
        ticks = [round(m * 10.0**e, 10) for e in range(-6, 7) for m in mantissas]
        ticks = [t for t in ticks if lo <= t <= hi]
        if len(ticks) >= 3:
            return thin_log_ticks(ticks, lo, hi)
    for step in [0.05, 0.02, 0.01, 0.005, 0.002, 0.001]:  # a narrow range: evenly spaced round numbers
        ticks = [round(i * step, 10) for i in range(math.ceil(lo / step), math.floor(hi / step) + 1)]
        if len(ticks) >= 3:
            return ticks
    return [lo, hi]


def end_labels(ax, items, x_pad=4, gap=8):
    """Direct labels just right of the plot at the lines' end values: (y, text), spread to at least `gap` points
    apart around where the lines end. Call once the axis limits are final."""
    to_points = 72 / ax.figure.dpi
    items = sorted(items, key=lambda i: i[0])
    natural = [ax.transData.transform((0, y))[1] * to_points for y, _ in items]
    at = list(natural)
    for _ in range(50):  # push overlapping neighbours apart, keeping each cluster centred on its lines
        moved = False
        for i in range(1, len(at)):
            overlap = gap - (at[i] - at[i - 1])
            if overlap > 0.01:
                at[i - 1] -= overlap / 2
                at[i] += overlap / 2
                moved = True
        if not moved:
            break
    for (y, text), n, a in zip(items, natural, at):
        ax.annotate(text, xy=(1, y), xycoords=('axes fraction', 'data'), xytext=(x_pad, a - n),
                    textcoords='offset points', color=INK, fontsize=7, va='center', ha='left', annotation_clip=False)


def save(fig, path, preview):
    fig.savefig(path)
    if preview:
        fig.savefig(os.path.join(preview, os.path.basename(path).replace('.pdf', '.png')), dpi=220)
    plt.close(fig)


def rollout(daily, market, path, preview=None):
    spec = MARKETS[market]
    fig, axes = plt.subplots(3, 2, figsize=(WIDTH, 5.6), sharex=True, sharey='row',
                             gridspec_kw=dict(height_ratios=[1.25, 0.9, 1.1], hspace=0.16, wspace=0.26,
                                             top=0.9, bottom=0.07))
    letters = iter('abcdef')
    labels = []
    for col, (k_in, k_out, decay) in enumerate(ROLLOUT):
        runs = {e: daily[(market, k_in, k_out, decay, e)] for e in ENGINES}
        univ2 = daily[(market, 1, 1, 0, 'current')]
        price_ax, ratio_ax, value_ax = axes[:, col]
        dates = runs['current']['date']

        price_ax.plot(dates, runs['current']['close'], color=INK, linewidth=0.6, alpha=0.55, label='Market price')
        for e in ENGINES:
            price_ax.plot(dates, runs[e]['p0'], linewidth=1.0, **STYLE[e])
        log_axis(price_ax)
        price_ax.set_title(f'$k_{{in}}$ = {k_in:g},  $k_{{out}}$ = {k_out:g}  (ratio {k_out / k_in:g})', pad=8)

        ratio_ax.axhline(DEEP, color=RULE, linewidth=0.6, linestyle=(0, (2, 2)), zorder=1)
        for e in ENGINES:
            ratio_ax.plot(dates, runs[e]['target_ratio'], linewidth=0.8, **STYLE[e])
        log_axis(ratio_ax)

        value_ax.axhline(1, color=INK, linewidth=0.6, zorder=1)
        value_ax.plot(dates, univ2['relative'], color=UNIV2, linewidth=0.8, label='Uniswap v2 (0.3% fee)')
        for e in ENGINES:
            value_ax.plot(dates, runs[e]['relative'], linewidth=1.0, **STYLE[e])
        log_axis(value_ax)
        labels.append((value_ax, [(runs['current']['relative'].iloc[-1], 'Current'),
                                  (runs['legacy']['relative'].iloc[-1], 'Legacy'),
                                  (univ2['relative'].iloc[-1], 'Uni v2')]))
        value_ax.xaxis.set_major_locator(mpl.dates.YearLocator())
        value_ax.xaxis.set_major_formatter(mpl.dates.DateFormatter('%Y'))
        value_ax.set_xlim(dates.iloc[0], dates.iloc[-1])
        for ax in (price_ax, ratio_ax, value_ax):
            ax.grid(axis='x', visible=False)
            panel_letter(ax, next(letters))

    axes[0, 0].set_ylabel(f'ETH price ({spec["unit"]})')
    axes[1, 0].set_ylabel('Imbalance\n(target ÷ actual reserves)')
    axes[2, 0].set_ylabel('Pair value ÷ HODL')
    # Ticks that fit each row's range
    for row in range(3):
        lo, hi = axes[row, 0].get_ylim()
        axes[row, 0].set_ylim(lo, hi)
        log_axis(axes[row, 0], ticks=nice_log_ticks(lo, hi))
    for ax, items in labels:
        end_labels(ax, items)

    handles = [mpl.lines.Line2D([], [], linewidth=1.4, **STYLE['current']),
               mpl.lines.Line2D([], [], linewidth=1.4, **STYLE['legacy']),
               mpl.lines.Line2D([], [], color=INK, alpha=0.55, linewidth=1.0, label='Market price'),
               mpl.lines.Line2D([], [], color=UNIV2, linewidth=1.4, label='Uniswap v2, 0.3% fee')]
    fig.legend(handles=handles, loc='lower center', bbox_to_anchor=(0.5, 0.945), ncol=4, handlelength=2.6,
               columnspacing=1.6)
    fig.text(0.5, 0.0, f'{market}, 1% fee, filter decay {ROLLOUT[0][2]} per minute (τ ≈ {tau(ROLLOUT[0][2])}). '
             'In (a, d) the coloured lines are the pairs\' reference price $p_0$.',
             ha='center', fontsize=7, color=INK_2)
    save(fig, path, preview)


def dumbbells(metrics, column, path, xlabel, log, reference=None, percent=False, preview=None):
    """Legacy against current curves per config: rows of configs, a row of panels per market, a column per decay.
    With `log`, each market has its own log x scale; otherwise they share a linear one."""
    fig, axes = plt.subplots(len(MARKETS), len(DECAYS), figsize=(WIDTH, 5.0), sharey=True,
                             sharex='row' if log else True,
                             gridspec_kw=dict(hspace=0.32, wspace=0.08 if log else 0.13, top=0.86, bottom=0.1))
    ys = np.arange(len(KS))[::-1]
    for r, market in enumerate(MARKETS):
        m = metrics[metrics['market'] == market]
        univ2 = m[(m['k_in'] == 1) & (m['k_out'] == 1)][column].iloc[0]
        shown = list(m[column]) + ([reference] if reference is not None else [])
        for c, decay in enumerate(DECAYS):
            ax = axes[r, c]
            d = m[m['decay'] == decay]
            values = {e: [d[(d.k_in == ki) & (d.k_out == ko) & (d.engine == e)][column].iloc[0] for ki, ko in KS]
                      for e in ENGINES}
            if reference is not None:
                ax.axvline(reference, color=INK, linewidth=0.7, zorder=1)
            ax.axvline(univ2, color=UNIV2, linewidth=1.0, linestyle=(0, (1, 1.5)), zorder=1)
            for y, a, b in zip(ys, values['legacy'], values['current']):
                ax.plot([a, b], [y, y], color=RULE, linewidth=1.6, solid_capstyle='butt', zorder=2)
            ax.scatter(values['legacy'], ys, s=24, color=LEGACY, edgecolor='white', linewidth=0.8, zorder=3,
                       marker='D')
            ax.scatter(values['current'], ys, s=28, color=CURRENT, edgecolor='white', linewidth=0.8, zorder=4)
            ax.grid(axis='y', visible=False)
            ax.set_ylim(-0.7, len(KS) - 0.3)
            ax.tick_params(axis='y', length=0)
            ax.spines['left'].set_visible(False)
            if r == 0:
                ax.set_title(f'Filter τ ≈ {tau(decay)}  (decay {decay})', fontsize=7.5, pad=14)
        if log:
            lo, hi = min(shown), max(shown)
            pad = (hi / lo) ** 0.04
            axes[r, 0].set_xlim(lo / pad, hi * pad)
            log_axis(axes[r, 0], 'x', nice_log_ticks(lo / pad, hi * pad))
        else:
            axes[r, 0].set_xlim(-0.03, 1.03)
            axes[r, 0].xaxis.set_major_locator(mticker.FixedLocator([0, 0.5, 1]))
            axes[r, 0].xaxis.set_minor_locator(mticker.FixedLocator([0.25, 0.75]))
            for ax in axes[r]:
                ax.grid(axis='x', which='minor', color=GRID, linewidth=0.5)
            if percent:
                axes[r, 0].xaxis.set_major_formatter(mticker.PercentFormatter(1, decimals=0))
        axes[r, 0].set_yticks(ys, [k_label(*k) for k in KS])
        axes[r, 0].set_ylabel('$k_{in}$ / $k_{out}$', color=INK_2, fontsize=7)
        axes[r, 0].text(-0.42, 1.04, market, transform=axes[r, 0].transAxes, ha='left', va='bottom',
                        fontsize=8, fontweight='bold')
    fig.supxlabel(xlabel, fontsize=8, y=0.015)
    handles = [mpl.lines.Line2D([], [], marker='o', linestyle='', markersize=5, color=CURRENT, label='Current curves'),
               mpl.lines.Line2D([], [], marker='D', linestyle='', markersize=4.5, color=LEGACY, label='Legacy curves'),
               mpl.lines.Line2D([], [], color=UNIV2, linewidth=1.0, linestyle=(0, (1, 1.5)),
                                label='Uniswap v2, 0.3% fee')]
    if reference is not None:
        handles.append(mpl.lines.Line2D([], [], color=INK, linewidth=0.8, label='HODL'))
    fig.legend(handles=handles, loc='lower center', bbox_to_anchor=(0.5, 0.93), ncol=len(handles),
               columnspacing=1.6)
    save(fig, path, preview)


def fee_scan(scan, market, path, preview=None):
    """Value relative to holding at the end against the fee: a row of panels per config, a column per decay, both
    curves, and a constant-product pair (Uniswap v2) at the same fee for reference. Each row has its own y scale."""
    m = scan[scan['market'] == market]
    univ2 = m[(m['k_out'] == 1) & m['fee'].isin(FEES)].sort_values('fee')
    fig, axes = plt.subplots(len(KS), len(DECAYS), figsize=(WIDTH, 8.4), sharex=True, sharey='row',
                             gridspec_kw=dict(hspace=0.22, wspace=0.08, top=0.93, bottom=0.065))
    marker = {'current': dict(marker='o', markersize=2.6), 'legacy': dict(marker='D', markersize=2.2)}
    for r, (k_in, k_out) in enumerate(KS):
        shown = [1]
        for c, decay in enumerate(DECAYS):
            ax = axes[r, c]
            d = m[(m['k_in'] == k_in) & (m['k_out'] == k_out) & (m['decay'] == decay)].sort_values('fee')
            ax.axhline(1, color=INK, linewidth=0.6, zorder=1)
            ax.plot(univ2['fee'], univ2['relative'], color=UNIV2, linewidth=0.9, linestyle=(0, (1, 1.5)), zorder=2)
            for e in ENGINES:
                run = d[d['engine'] == e]
                ax.plot(run['fee'], run['relative'], linewidth=1.0, markeredgewidth=0,
                        zorder=4 if e == 'current' else 3, **marker[e], **STYLE[e])
                shown += list(run['relative'])
            ax.grid(axis='x', visible=False)
            if r == 0:
                ax.set_title(f'Filter τ ≈ {tau(decay)}  (decay {decay})', fontsize=7.5, pad=6)
        shown += list(univ2['relative'])
        lo, hi = min(shown), max(shown)
        pad = (hi / lo) ** 0.08
        axes[r, 0].set_ylim(lo / pad, hi * pad)
        log_axis(axes[r, 0], 'y', nice_log_ticks(lo / pad, hi * pad))
        axes[r, 0].set_ylabel(f'{k_label(k_in, k_out)}', fontsize=7.5, rotation=0, ha='right', va='center',
                              labelpad=6)
    log_axis(axes[0, 0], 'x', [0.001, 0.003, 0.01, 0.03])
    axes[0, 0].xaxis.set_major_formatter(mticker.FuncFormatter(lambda v, _: f'{v * 100:g}%'))
    axes[0, 0].set_xlim(FEES[0] / 1.25, FEES[-1] * 1.25)
    axes[0, 0].annotate('$k_{in}$ / $k_{out}$', xy=(0, 1), xycoords='axes fraction', xytext=(-6 - 18, 14),
                        textcoords='offset points', ha='right', va='bottom', fontsize=7.5, color=INK_2)
    fig.supxlabel('Trading fee', fontsize=8, y=0.022)
    handles = [mpl.lines.Line2D([], [], linewidth=1.4, markeredgewidth=0, **marker['current'], **STYLE['current']),
               mpl.lines.Line2D([], [], linewidth=1.4, markeredgewidth=0, **marker['legacy'], **STYLE['legacy']),
               mpl.lines.Line2D([], [], color=UNIV2, linewidth=1.0, linestyle=(0, (1, 1.5)),
                                label='Uniswap v2 at the same fee'),
               mpl.lines.Line2D([], [], color=INK, linewidth=0.8, label='HODL')]
    fig.legend(handles=handles, loc='lower center', bbox_to_anchor=(0.5, 0.955), ncol=4, handlelength=2.6,
               columnspacing=1.6)
    fig.text(0.5, 0.0, f'{market}: pair value ÷ HODL at the end of the backtest, on a log scale of its own per row.',
             ha='center', fontsize=7, color=INK_2)
    save(fig, path, preview)

def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument('--cache', metavar='FILE', help='store the backtests in, or reuse them from, this file')
    parser.add_argument('--preview', metavar='DIR', help='also write PNG previews of the figures to this folder')
    args = parser.parse_args()

    if args.cache and os.path.exists(args.cache):
        with open(args.cache, 'rb') as f:
            metrics, daily = pickle.load(f)
    else:
        bt.build()
        metrics, daily = simulate()
        if args.cache:
            with open(args.cache, 'wb') as f:
                pickle.dump((metrics, daily), f)

    setup_style()
    scan = metrics
    metrics = scan[(scan['fee'] == FEE) | ((scan['k_out'] == 1) & (scan['fee'] == UNIV2_FEE))]
    for market, spec in MARKETS.items():
        rollout(daily, market, os.path.join(bt.HERE, f'rollout_{spec["slug"]}.pdf'), args.preview)
    dumbbells(metrics, 'relative', os.path.join(bt.HERE, 'final_value.pdf'),
              'Pair value ÷ HODL at the end', log=True, reference=1, preview=args.preview)
    dumbbells(metrics, 'deep', os.path.join(bt.HERE, 'imbalance.pdf'),
              f'Share of the time with target ÷ actual reserves ≥ {DEEP}', log=False, percent=True,
              preview=args.preview)

    for market, spec in MARKETS.items():
        fee_scan(scan, market, os.path.join(bt.HERE, f'fee_{spec["slug"]}.pdf'), args.preview)

    table = metrics.pivot_table(index=['market', 'k_in', 'k_out', 'decay'], columns='engine',
                                values=['relative', 'deep', 'p0_lag'])
    with pd.option_context('display.width', 200, 'display.max_rows', 200):
        print(table.round(3))


if __name__ == '__main__':
    main()
