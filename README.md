# RadixPlaza

**DefiPlaza on Radix** — Scrypto blueprints for trading pairs built on **CALM**, the
*Concentration-Asymmetric Liquidity Model*: a generalisation of the DODO proactive market maker that
treats trades which increase impermanent loss differently from trades that reduce it.

- Two blueprints: **`PlazaPair`** for any token pair, and **`PlazaStablePair`** for two tokens pegged 1:1.
- **True single-sided liquidity**: base and quote liquidity live in separate pools with their own
  fungible LP tokens, so impermanent loss stays on the side that actually went into shortage.
- **Asymmetric concentration**: dense liquidity for trades back towards equilibrium, sparser liquidity
  for trades away from it, which keeps pushing the pair back into balance.
- **Internal price oracle**: `PlazaPair`'s equilibrium price drifts with the market — no external feed.
- **Built-in anti-sandwich spread**: a bid-ask spread opens after a trade away from equilibrium and
  closes gradually, minute by minute.
- **Fees go to liquidity providers**: taken from the output and paid straight into the output token's pool.

Built against **Scrypto 1.4.0**. The design and its mathematics are described in the
[white paper](whitepaper/whitepaper.pdf).

## Contents

- [How it works](#how-it-works)
- [Blueprints](#blueprints)
- [Configuration](#configuration)
- [API reference](#api-reference)
- [Transaction manifests](#transaction-manifests)
- [Integration notes](#integration-notes)
- [Building and testing](#building-and-testing)
- [Repository layout](#repository-layout)
- [Further reading](#further-reading)
- [Known limitations](#known-limitations)
- [License](#license)

## How it works

### One pair, two pools

Every pair owns two native Radix `TwoResourcePool` components, each with its own LP token:

```mermaid
flowchart LR
    T([Trader]) -- swap --> P[PlazaPair / PlazaStablePair]
    LB([Base LPs]) -- add / remove --> P
    LQ([Quote LPs]) -- add / remove --> P
    P -- manages --> B["base pool<br/>(base, quote)<br/>LP: BASELP"]
    P -- manages --> Q["quote pool<br/>(quote, base)<br/>LP: QUOTELP"]
    LB -. redeem directly .-> B
    LQ -. redeem directly .-> Q
```

The **base pool** holds base tokens provided by base LPs. When traders buy base tokens out of it, it
holds the quote tokens they paid *in place of* the base tokens it is short. The **quote pool** mirrors
this for quote tokens. At any time at most one of the two is in **shortage**; the other is complete.
LPs of the complete side carry no impermanent loss at all.

The pools are managed by the pair: their pool-manager role requires the pair component's global caller
badge, so only the pair can contribute to them or move tokens in and out. Liquidity is therefore always
**added through the pair** (`add_liquidity`), which also enforces co-liquidity for a pool in shortage
and corrects the native pool's rounding on contributions. LP tokens can be **redeemed either through the
pair** (`remove_liquidity`) **or directly on the pool**, because a native pool's `redeem` is public; both
return exactly the same tokens.

### The price curve

The pool in shortage prices its own token along a DODO-style curve. With `A` the actual reserves,
`T` the **target** (the reserves the pool should hold at equilibrium), `p0` the **reference price** and
`k` the concentration parameter, the marginal price is

$$p = p_0 \left( 1 + k \left( \frac{T^2}{A^2} - 1 \right) \right)$$

and the counter tokens the pool holds in place of the missing `T − A` are

$$\Delta Q = p_0 (T - A) \left( 1 + k \frac{T - A}{A} \right)$$

`k = 1` behaves like a constant-product pool; `k → 0` approaches constant-sum (all liquidity concentrated
at `p0`). `k > 1` spreads liquidity even more thinly than constant product.

### Asymmetric concentration

Each pair uses two values of `k`:

- **`k_in`** for trades *towards* equilibrium (they reduce impermanent loss): dense liquidity, tight
  prices.
- **`k_out`** for trades *away from* equilibrium (they increase impermanent loss): `k_out > k_in`, so
  liquidity is sparser and the price moves faster.

A single trade can do both: if it brings more than the shortfall, it runs an *incoming* leg up to
equilibrium, the pair resets to `Equilibrium`, and the rest continues as an *outgoing* leg in the
other pool.

### Reference price and the filter

The sparser outgoing curve leaves the pool holding more counter tokens than the incoming curve would
for the same target. On the next trade, `PlazaPair` refits the incoming curve to the actual reserves and
the reference price shifts in the direction the market traded — the pair's internal oracle. LPs are not
made worse off by this: the shift is paid for by the extra tokens.

To stop that from being gamed, prices are filtered over time. After every outgoing trade the spot price
it reached (`last_out_spot`) is remembered, and on later trades

$$\text{factor} = d^{m}$$

where `d` is the configured `decay_factor` and `m` the number of whole minutes since the last outgoing
trade. This factor blends the old values with the current ones: both the reference price
(`factor · p0 + (1 − factor) · p_fit`) and the spot price the outgoing curve starts from
(`factor · last_out_spot + (1 − factor) · incoming spot`). An outgoing trade therefore opens a bid-ask
spread that closes gradually instead of instantly — a sandwich attacker would have to buy back at the
widened price. The half-life of the spread is `ln 0.5 / ln decay_factor` minutes (e.g. ≈ 6.6 minutes for
`0.9`, ≈ 5.8 hours for the default `0.998`, ≈ 23 hours for `0.9995`); `decay_factor = 0` closes it after one
minute.

The refit is the steady-state estimate `p_fit = surplus / shortfall / (1 + k_in · (target_ratio − 1))`, from
the counter tokens the pool in shortage holds and the shortfall its stored target ratio implies. That ratio
is stored to 18 decimals, so a shortfall below that resolution is lost while its counter tokens stay in the
pool. Three bounds keep the estimate meaningful:

- **It stays within the prices the pool traded at.** `p_fit` is clamped between the stored `p0` and the spot
  price of the last outgoing trade (`last_out_spot`). Trades at market prices always fit inside that range.
- **It needs a real shortfall.** Below a shortfall of 10⁻⁹ of the reserves (`MIN_FIT_SHORTFALL`), or without
  any surplus, the pair keeps its stored `p0`. One lost step of the target ratio then moves the estimate by
  at most 10⁻⁹ of its value.
- **It stays within 10⁻⁹ to 10⁹.** The reference price, base in quote, never leaves the range that
  `initial_price` must be in (see [Configuration](#configuration)). The range is the same from either
  pool's side, and keeps at least 9 significant digits in a price and in its inverse.

### Anchoring the outgoing curve

The outgoing (`k_out`) curve has to pass through that filtered spot price. With the reserves and `k_out`
given, the curve still has two free parameters — reference price and target — so both blueprints hold
the reference price and solve for a **virtual target** that makes the curve pass through the spot price,
then trade on that curve. `PlazaPair` uses the virtual target for that trade only and keeps the real
target in its state, which is what lets its reference price drift.

### Fees

The fee is a fraction of the **output**. It is taken from the output bucket and deposited into the pool
of the **output token** (the pool whose primary token is the one bought), so its LPs earn it without any
LP tokens being minted. If that token is in shortage, the deposit raises the pool's target as well.

This holds even when the output did not come from that pool. A trade toward equilibrium is paid out of
the surplus of the other pool, the one in shortage, and its fee still goes to the output token's pool,
whose LPs are in balance. That is deliberate: it rewards LPs on both sides, so that liquidity is in
place for when the pair is back at equilibrium. A pool without LPs collects fees all the same, and the
first LP to deposit into it receives them.

### Stable pairs

`PlazaStablePair` uses the same two-pool design and trading model for two tokens pegged 1:1, with these
differences:

| | `PlazaPair` | `PlazaStablePair` |
|---|---|---|
| Reference price `p0` | Set at instantiation, then drifts with the market | Fixed at the peg (1), never re-estimated |
| Filtered values | Reference price and outgoing spot price | Outgoing spot price only |
| Outgoing curve anchored at | Filtered reference price | The peg |
| Minimum `k_in` | 0.001 | 0.0001 |
| Extra events | — | `PairCreatedEvent` on instantiation |

## Blueprints

| Blueprint | Source | Use for |
|---|---|---|
| `PlazaPair` | [`src/pair.rs`](src/pair.rs) | Any two tokens, e.g. XRD / a project token |
| `PlazaStablePair` | [`src/stablepair.rs`](src/stablepair.rs) | Two tokens pegged 1:1, e.g. two USD stablecoins |

There is no router or registry component: each pair is instantiated and called directly, and multi-hop
routes are composed in the transaction manifest (see
[`manifests/trade/multi_hop_swap.rtm`](manifests/trade/multi_hop_swap.rtm)). A new pair holds no
liquidity until LPs add it.

## Configuration

Both blueprints take a `PairConfig`, fixed at instantiation except for the fee, which the owner can
change with `update_fee`:

| Field | Meaning | Constraint |
|---|---|---|
| `k_in` | Concentration for trades towards equilibrium | `PlazaPair`: ≥ 0.001 · `PlazaStablePair`: ≥ 0.0001 |
| `k_out` | Concentration for trades away from equilibrium | `> k_in` |
| `fee` | Fraction of the output paid to LPs | `0 ≤ fee < 0.1` |
| `decay_factor` | Per-minute decay of the price filter | `0 ≤ decay_factor < 1` |

`PlazaPair` also takes an `initial_price`, base in quote, from 10⁻⁹ to 10⁹.

Both tokens must have a divisibility of at least 6, and must stay movable by the pair's pools for good:
nobody may be able to recall or freeze them, deposits and withdrawals must be open to everyone, and none
of these rules may be changeable later (their updater roles must be `deny_all`). Instantiation fails
otherwise ("Token can be recalled", "Token can be frozen", "Token withdrawals can be restricted", "Token
deposits can be restricted"). The pair's accounting assumes that its pools change only through its own
trades and deposits. Minting and burning by the issuer are allowed, and XRD qualifies.

DefiPlaza's defaults:

| Pair type | Blueprint | `k_in` | `k_out` | `fee` | `decay_factor` |
|---|---|---|---|---|---|
| A token against USD (e.g. ETH / USD) | `PlazaPair` | 0.1 | 10 | 0.01 | 0.998 |
| Correlated tokens (e.g. ETH / BTC) | `PlazaPair` | 0.25 | 2.5 | 0.01 | 0.998 |
| Two tokens pegged 1:1 (example) | `PlazaStablePair` | 0.001 | 0.002 | — | — |

A `decay_factor` of 0.998 is a filter time constant of about 8 hours (`−1 / ln decay_factor` minutes). The
volatile defaults come from backtests of the pair's own trade logic against hourly Binance prices from 2020 to
December 2026, with an arbitrageur as the only trader ([`whitepaper/backtest/`](whitepaper/backtest),
[`whitepaper/figures/`](whitepaper/figures)):

- **A wide `k_out / k_in` ratio for tokens against USD.** Over ETH, BTC and ADA against USD, 0.1 / 10 ended
  1.26× the value of holding the deposit (geometric mean; ETH 1.21, BTC 1.10, ADA 1.51), against 0.72–1.38
  for a constant-product pool at the same fee. Any `k_in` from 0.02 to 0.2 does about as well.
- **A narrower ratio for correlated tokens.** On ETH / BTC, 0.25 / 2.5 ended 1.13× holding (about 1.8% a
  year), against 1.07 for a constant-product pool at the same fee.
- **The filter.** Filters of about 5 to 11 hours did about equally well; below about 5 hours the pairs
  went deep out of balance and lost value. 8 hours sits in the middle of that range, and a slower filter
  keeps the spread open longer, which protects better against sandwiching (not modelled in the backtests).
- **The fee.** With arbitrage as the only flow, a higher fee never costs volume, so the backtests cannot
  choose it: value rises with the fee until the pair gets stuck out of balance (from about 2%, or 2.5–3% for
  ETH / BTC). 1% is a judgement of what traders will pay; the owner can change it (`update_fee`).

These are single price histories with no trading flow beyond arbitrage, so they rank settings rather than
predict returns. The stable pair's parameters are only an example; no defaults have been fitted for it.

## API reference

### Instantiation

```rust
// PlazaPair
fn instantiate_pair(
    owner_role: OwnerRole,
    base_address: ResourceAddress,
    quote_address: ResourceAddress,
    config: PairConfig,
    initial_price: Decimal,          // price of one base token, in quote tokens
) -> Global<PlazaPair>

// PlazaStablePair
fn instantiate_pair(
    owner_role: OwnerRole,
    base_address: ResourceAddress,
    quote_address: ResourceAddress,
    config: PairConfig,
) -> Global<PlazaStablePair>
```

`owner_role` becomes the owner of the pair component, both pools and both LP tokens (whose `symbol` is
set to `BASELP` / `QUOTELP`). When instantiating directly from a manifest with a badge owner, pass it as
**`OwnerRole::Updatable`**: `OwnerRole::Fixed` locks the pools' owner role, which requires the badge to be
present inside the blueprint function, and a manifest's proofs are not visible there (see
[`tests/stablepair_owner.rs`](tests/stablepair_owner.rs)). `OwnerRole::None` leaves the pools and LP
tokens without any owner.

### Methods

Both blueprints:

| Method | Returns | Description |
|---|---|---|
| `swap(input: Bucket)` | `(Bucket, Option<Bucket>)` | Trades base for quote or quote for base, depending on the input. Returns the output (net of fee) and any input that could not be traded for lack of liquidity. A trade that would pay out nothing net of the fee returns the whole input instead. |
| `quote(input_amount: Decimal, input_is_quote: bool)` | `Quote` | Read-only preview of a swap, which the swap matches exactly: output (net of fee), untraded remainder, fee, the per-pool allocation, and the state after the trade, fee included. If the output net of the fee is zero, the whole input is the remainder and nothing changes. |
| `add_liquidity(input: Bucket, co_liquidity: Option<Bucket>)` | `(Bucket, Option<Bucket>)` | Adds base or quote tokens to their own pool. Returns LP tokens and any change: unused input or co-liquidity. The only way to add liquidity: the pools accept contributions from the pair alone. |
| `remove_liquidity(lp: Bucket)` | `(Bucket, Bucket)` | Redeems base-pool or quote-pool LP tokens, whichever `lp` holds. Returns the pool's own tokens and the counter tokens it held in their place. Calling `redeem` on the pool directly gives the same result, without the pair's `RemoveLiquidityEvent`. |
| `get_state()` | `PairState` | Current trading state. |
| `get_config()` | `PairConfig` | Current configuration, including the current fee. |
| `get_pause_state()` | `PauseState` | Which actions are paused. |
| `get_tokens()` | `(ResourceAddress, ResourceAddress)` | Base and quote token addresses. |
| `get_pools()` | `(Global<TwoResourcePool>, Global<TwoResourcePool>)` | Base and quote pools (their `pool_unit` metadata holds the LP token address). |

Admin methods, on both blueprints (see [Roles and pausing](#roles-and-pausing)):

| Method | Access | Description |
|---|---|---|
| `update_fee(new_fee: Decimal)` | owner | Changes the trading fee (`0 ≤ fee < 0.1`). Emits `FeeUpdatedEvent`. |
| `pause_swaps()` | guardian or owner | Pauses `swap`. |
| `pause_deposits()` | guardian or owner | Pauses `add_liquidity`. |
| `unpause_swaps()` | owner | Resumes `swap`. |
| `unpause_deposits()` | owner | Resumes deposits. |

All other methods are public. **Adding liquidity to a pool in shortage** requires `co_liquidity`: counter
tokens in the pool's current ratio, since the pool holds both. Adding to a complete pool is single-sided;
pass `None`. Co-liquidity passed when none is needed (for example because the shortage cleared between
preview and execution) is returned as change. See [Adding liquidity](#adding-liquidity) for how to guard a
deposit.

### Roles and pausing

Both blueprints have the same two roles:

- **Owner**: the `owner_role` passed at instantiation. Changes the fee, unpauses, assigns the guardian and
  manages the component metadata (`name`, `description`, `tags`, `info_url` and `icon_url` are set at
  instantiation and updatable; add `dapp_definition` per network).
- **Guardian**: can pause, and nothing else. Meant for a hot key that can react quickly without holding the
  owner badge. It starts as `deny_all`: the owner assigns it with `SET_ROLE`
  ([`manifests/admin/set_guardian.rtm`](manifests/admin/set_guardian.rtm)) and can change or revoke it the
  same way.

Swaps and deposits are paused independently. A paused `swap` or `add_liquidity` fails
with "Swaps are paused" or "Deposits are paused". Pausing and unpausing are idempotent, and each emits a
`PauseUpdatedEvent` with the resulting state. What stays available:

- `remove_liquidity` can never be paused, so LPs can always withdraw.
- `quote` keeps working while swaps are paused, so **a paused pair still returns prices it will not
  execute**. Check `get_pause_state` before routing through a pair.
- Swaps keep working while deposits are paused: their fees are paid into the pools regardless.

### Types

`PairState` — the dynamic state of a pair:

| Field | Type | Meaning |
|---|---|---|
| `p0` | `Decimal` | Reference (equilibrium) price, always the price of base in quote |
| `shortage` | `Shortage` | `BaseShortage`, `Equilibrium` or `QuoteShortage` |
| `target_ratio` | `Decimal` | Target ÷ actual reserves of the token in shortage (≥ 1) |
| `last_outgoing` | `i64` | Unix time (rounded to the minute) of the last trade away from equilibrium |
| `last_out_spot` | `Decimal` | Spot price reached by that trade, base in quote |

`PauseState` — what `get_pause_state` returns: `swaps` and `deposits`, each `true` while paused.

`TradeAllocation` — the amounts a swap moves: `base_base`, `base_quote` (base pool) and `quote_base`,
`quote_quote` (quote pool), before the fee.

`Quote` — what `quote` returns: `output` (net of fee), `remainder`, `fee` (deposited into the output
token's pool), `allocation` and `state` (after the trade, fee included).

### Events

| Event | Fields | Emitted by |
|---|---|---|
| `SwapEvent` | `base_amount`, `quote_amount` — signed from the pair's point of view: positive flows into the pair (the input traded, without any remainder returned), negative out (net of fee) | `swap`, unless it traded nothing |
| `AddLiquidityEvent` | `is_quote`, `token_amount` (added, without change returned), `lp_amount` | `add_liquidity` |
| `RemoveLiquidityEvent` | `is_quote`, `main_amount`, `other_amount`, `lp_amount` | `remove_liquidity` |
| `PairCreatedEvent` | `base_address`, `quote_address`, `config` | `PlazaStablePair::instantiate_pair` |
| `FeeUpdatedEvent` | `old_fee`, `new_fee` | `update_fee` |
| `PauseUpdatedEvent` | `swaps_paused`, `deposits_paused` — the state after the change | the pause and unpause methods |

### Royalties

The package charges a royalty of **USD 0.05 on every `swap`** (paid in XRD). All other functions and
methods are free. Royalties accrue to the package and are claimed by its owner with
`CLAIM_PACKAGE_ROYALTIES`.

## Transaction manifests

[`manifests/`](manifests) holds a template for every operation, each documented in its header comment:

- **`deploy/`**: owner and guardian badges, and instantiating either kind of pair.
- **`liquidity/`**: adding liquidity, single-sided or with co-liquidity for a pool in shortage, with
  minimums on what comes back, and removing it.
- **`trade/`**: a swap with a minimum output, and a multi-hop swap through two pairs.
- **`read/`**: previews of a quote and of everything about a pair.
- **`admin/`**: the fee, the guardian, pausing, metadata and the dApp definition, royalties and handing
  over ownership.

Placeholders are written `${…}`; [`manifests/README.md`](manifests/README.md) lists them and explains how
to submit a template. [`tests/manifests.rs`](tests/manifests.rs) runs every template against the package,
so they always match the current blueprints.

A swap, for example, guards its output with an assertion, which aborts the transaction if prices moved:

```rtm
CALL_METHOD Address("${account}") "withdraw" Address("${input_token}") Decimal("${amount}");
TAKE_ALL_FROM_WORKTOP Address("${input_token}") Bucket("input");
CALL_METHOD Address("${pair}") "swap" Bucket("input");
ASSERT_WORKTOP_CONTAINS Address("${output_token}") Decimal("${min_output}");
CALL_METHOD Address("${account}") "try_deposit_batch_or_abort" Expression("ENTIRE_WORKTOP") None;
```

## Integration notes

- **`quote` is an exact preview.** All trade logic lives in `quote`; `swap` only applies its result and
  asserts the output matches. Calling `quote` in a transaction preview gives exactly what a swap would
  return *in the same minute*. Prices can move between minutes (other trades, the decaying filter), so
  always guard swaps with `ASSERT_WORKTOP_CONTAINS`.
- **Rounding favours the pool.** Amounts entering a pool are rounded up and amounts leaving it rounded
  down, at the divisibility of the token concerned. `quote` accepts any `Decimal`, but trades only whole
  units of the input token: anything finer is returned in the remainder.
- **Deposits mint at least 10⁻⁹ LP tokens.** The native pool truncates the LP tokens it mints to 18
  decimals, so a depositor loses less than 10⁻¹⁸ of an LP token. `add_liquidity` rejects a deposit that
  would mint fewer than 10⁻⁹ ("Deposit too small for this pool"), which keeps that loss below 10⁻⁹ of
  the deposit. In a pool with many LPs this only rules out dust deposits.
- **Partial fills.** The outgoing curve never fully drains a pool, but if the output token has no
  liquidity on the outgoing side (e.g. nobody has added any yet), `swap` trades what it can and returns
  the rest of the input as the second bucket.
- **Paused pairs.** `quote` answers while swaps are paused; check `get_pause_state` (or watch
  `PauseUpdatedEvent`) to tell a price from an executable route.
- **Time resolution.** The filter works in whole minutes of ledger time; trades within the same minute
  see no decay.
- **Off-chain math.** The crate also builds as a Rust library: `defiplaza::curves` (the pure curve
  functions) and `defiplaza::types` are public.

### Adding liquidity

A deposit can go wrong in two ways, and each needs its own guard.

- **The pool changes between preview and execution.** A deposit into a pool in shortage joins it at the
  pool's ratio of its two tokens, and a trade that lands just before the deposit moves that ratio. Guard
  the deposit with `ASSERT_WORKTOP_CONTAINS` on the LP tokens and on the unused co-liquidity, each a
  little below what the preview returns. A trade that bought the token from the pool leaves less
  co-liquidity change (or, once the co-liquidity runs out, fewer LP tokens); one that sold the token to
  the pool leaves fewer LP tokens. A minimum on the LP tokens alone misses the first case when the
  co-liquidity is ample, because the deposit then mints *more* LP tokens. A deposit into a pool that isn't
  in shortage is single-sided: a trade that puts its token in shortage in the meantime makes it fail
  ("co-liquidity required"), and a minimum on the LP tokens catches other changes to the pool. The
  deposit templates in [`manifests/liquidity/`](manifests/liquidity) include these assertions.
- **The pair's price is off to begin with.** The deposited tokens are traded at the pair's prices, and
  the assertions don't look at prices: a price that is already off when the deposit is previewed passes
  them. This matters most for an empty pool, whose tokens start trading at or near the reference price
  `p0` (`get_state`, base in quote). That is a new pair's `initial_price`, or, for a pool whose LPs have
  all withdrawn, the price where the pair last stood, which can be far from today's market. If the token
  of an empty pool was in shortage, the deposit resets the pair to equilibrium at `p0`. Compare `p0` with
  the market before depositing into an empty pool.

## Building and testing

### Toolchain

- Rust **1.92.0**, pinned in [`rust-toolchain.toml`](rust-toolchain.toml) together with `rust-src` and
  the `wasm32-unknown-unknown` target (Scrypto 1.4 builds the WASM with `-Ctarget-cpu=mvp` and
  `-Zbuild-std`).
- Radix CLI tools: `cargo install --locked radix-clis@1.4.0`.

### Commands

```sh
scrypto build                 # WASM + .rpd schema in target/wasm32-unknown-unknown/release/
cargo check --lib             # fast type-check of the blueprints
cargo test                    # full integration suite
cargo test --test pair_swap_p0                                     # one test binary
cargo test --test pair_swap_p0 -- swaps_base_to_quote --nocapture  # one test, with output
```

Each file in [`tests/`](tests) is a separate integration binary using `scrypto-test`, sharing the fixtures
in [`tests/common/`](tests/common). Each binary compiles the package to WASM once. Files are prefixed by
blueprint (`pair_*.rs`, `stablepair_*.rs`); `curves_*.rs` test the curve math without a ledger.
[`tests/pair_anchoring.rs`](tests/pair_anchoring.rs) checks `PlazaPair` against an independent
high-precision model and fuzzes long random trade sequences. Test builds optimise the dependencies, so the
Radix engine runs at full speed: the first build takes a few minutes, after which the suite runs in under
two minutes.

### Deploying

Publish `target/wasm32-unknown-unknown/release/defiplaza.wasm` and `defiplaza.rpd` (for example through
the Radix Developer Console), then instantiate pairs from the resulting package address.

## Repository layout

```
src/
  pair.rs          PlazaPair blueprint
  stablepair.rs    PlazaStablePair blueprint
  trade.rs         The trade engine behind both blueprints' quote and swap
  curves.rs        Pure curve mathematics (no ledger access)
  math.rs          Exact wide-integer arithmetic, rounded in a chosen direction
  helpers.rs       Code shared by both blueprints: pools, liquidity, applying a quote, rounding
  types.rs         PairConfig, PairState, Shortage, TradeAllocation, Quote
  events.rs        Emitted events
  constants.rs     Parameter bounds and the swap royalty
tests/             Integration tests (scrypto-test)
manifests/         Transaction manifest templates for every operation (tested by tests/manifests.rs)
whitepaper/        White paper (LaTeX + PDF) and the parameter-fitting scripts
docs/              Mathematical verification report
```

## Further reading

- [White paper](whitepaper/whitepaper.pdf) — *Keep CALM and carry on: sustainable DeFi on Radix*: the
  model, its derivation, and parameter fits against historical price data
  ([`whitepaper/figures/`](whitepaper/figures)).
- [Mathematical verification](docs/251125_radixplaza_mathematical-verification.pdf) — a limited review
  (November 2025) of the curve mathematics and state transitions against the white paper, at commit
  `8902049`. It predates `PlazaStablePair`, the shared helpers and the virtual-target anchoring, and is
  explicitly not a comprehensive audit.

## Known limitations

- **The white paper's anchoring is out of date.** It describes anchoring the outgoing curve with a
  virtual *reference price*; `PlazaPair` now uses a virtual *target*. The two are identical for
  `k_out = 1` and differ otherwise. Its parameter fits were redone for the current curves in
  [`whitepaper/figures/`](whitepaper/figures) (see [Configuration](#configuration)), but the paper's text
  and figures have not been updated yet.
- **Rounding at very low `k`.** With 18-decimal tokens, zero fee and very low `k` (around 0.001 or
  less), the spread of a tiny round trip can fall below the truncation error of the curve math, so an
  immediate round trip occasionally returns ~10⁻¹⁵ more than it put in (growing roughly with liquidity).
  Any non-zero fee or tokens with fewer decimals remove this, and it is far below the swap royalty.
- **Prices beyond 10⁻⁹ and 10⁹.** The reference price stops at the edge of its range. If the market moves
  past it, the pair keeps quoting from the edge: its outgoing curve still steepens as the pool runs down,
  but the pool sells below the market until its spot price catches up. Route such pairs through a token
  in between.
- **A pool's only LP can close it to new deposits.** By redeeming all but a tiny amount of their LP
  tokens and letting swap fees build up behind what is left, the only LP of a pool can make each LP token
  worth so much that any affordable deposit mints fewer than 10⁻⁹ LP tokens and is rejected. It
  costs depositors nothing, and the pool opens again once the LP redeems the rest.

## License

[MIT](LICENSE) © 2023–2025 Jazzer9F
