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
- **Fees go to liquidity providers**: taken from the output and donated straight back into the pool.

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
`0.9`, ≈ 23 hours for `0.9995`); `decay_factor = 0` closes it after one minute.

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
| Donations | — | Public `donate_to_pool` |
| Extra events | — | `PairCreatedEvent` on instantiation |

## Blueprints

| Blueprint | Source | Use for |
|---|---|---|
| `PlazaPair` | [`src/pair.rs`](src/pair.rs) | Any two tokens, e.g. XRD / a project token |
| `PlazaStablePair` | [`src/stablepair.rs`](src/stablepair.rs) | Two tokens pegged 1:1, e.g. two USD stablecoins |

There is no router or registry component: each pair is instantiated and called directly, and multi-hop
routes are composed in the transaction manifest (see [Multi-hop swap](#multi-hop-swap)). A new pair holds
no liquidity until LPs add it.

## Configuration

Both blueprints take a `PairConfig`, fixed at instantiation except for the fee, which the owner can
change with `update_fee`:

| Field | Meaning | Constraint |
|---|---|---|
| `k_in` | Concentration for trades towards equilibrium | `PlazaPair`: ≥ 0.001 · `PlazaStablePair`: ≥ 0.0001 |
| `k_out` | Concentration for trades away from equilibrium | `> k_in` |
| `fee` | Fraction of the output paid to LPs | `0 ≤ fee < 0.1` |
| `decay_factor` | Per-minute decay of the price filter | `0 ≤ decay_factor < 1` |

Both tokens must have a divisibility of at least 6, and `PlazaPair` needs an `initial_price > 0`.

Example parameters:

| Pair type | `k_in` | `k_out` | Notes |
|---|---|---|---|
| Volatile pair (DefiPlaza default) | 1 | 2 | Constant-product depth towards equilibrium, sparser away from it |
| Stable pair | 0.001 | 0.002 | Highly concentrated around the peg |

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
| `pause_deposits()` | guardian or owner | Pauses `add_liquidity` and `donate_to_pool`. |
| `unpause_swaps()` | owner | Resumes `swap`. |
| `unpause_deposits()` | owner | Resumes deposits. |

`PlazaStablePair` only:

| Method | Access | Description |
|---|---|---|
| `donate_to_pool(donation: Bucket)` | public | Gives tokens to the LPs of their own pool. |

All other methods are public. **Adding liquidity to a pool in shortage** requires `co_liquidity`: counter
tokens in the pool's current ratio, since the pool holds both. Adding to a complete pool is single-sided;
pass `None`. Co-liquidity passed when none is needed (for example because the shortage cleared between
preview and execution) is returned as change.

### Roles and pausing

Both blueprints have the same two roles:

- **Owner**: the `owner_role` passed at instantiation. Changes the fee, unpauses, assigns the guardian and
  manages the component metadata (`name`, `description`, `tags`, `info_url` and `icon_url` are set at
  instantiation and updatable; add `dapp_definition` per network).
- **Guardian**: can pause, and nothing else. Meant for a hot key that can react quickly without holding the
  owner badge. It starts as `deny_all`: the owner assigns it with `SET_ROLE` (see
  [Assign the guardian](#assign-the-guardian)) and can change or revoke it the same way.

Swaps and deposits are paused independently. A paused `swap`, `add_liquidity` or `donate_to_pool` fails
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

The examples use `${…}` placeholders. Replace them with addresses for the network you target
(`_rdx` on mainnet, `_tdx_2_` on Stokenet).

### Instantiate a pair

```rtm
CALL_METHOD Address("${account}") "lock_fee" Decimal("50");
CALL_FUNCTION
    Address("${package}")
    "PlazaPair"
    "instantiate_pair"
    Enum<OwnerRole::Updatable>(
        Enum<AccessRule::Protected>(
            Enum<CompositeRequirement::BasicRequirement>(
                Enum<BasicRequirement::Require>(
                    Enum<ResourceOrNonFungible::Resource>(Address("${owner_badge}"))
                )
            )
        )
    )
    Address("${base_token}")
    Address("${quote_token}")
    Tuple(
        Decimal("1"),        # k_in
        Decimal("2"),        # k_out
        Decimal("0.003"),    # fee
        Decimal("0.9995")    # decay_factor
    )
    Decimal("0.05")          # initial price: quote tokens per base token
;
```

For a `PlazaStablePair`, use blueprint `"PlazaStablePair"` and leave out the initial price. The owner
badge doesn't have to be presented to instantiate.

### Add liquidity

```rtm
CALL_METHOD Address("${account}") "lock_fee" Decimal("10");
CALL_METHOD Address("${account}") "withdraw" Address("${base_token}") Decimal("100000");
TAKE_ALL_FROM_WORKTOP Address("${base_token}") Bucket("base");
CALL_METHOD Address("${pair}") "add_liquidity" Bucket("base") None;
CALL_METHOD Address("${account}") "try_deposit_batch_or_abort" Expression("ENTIRE_WORKTOP") None;
```

If the base pool is in shortage, also withdraw quote tokens and pass `Some(Bucket("quote"))` as the second
argument; whatever isn't needed comes back.

### Swap with slippage protection

```rtm
CALL_METHOD Address("${account}") "lock_fee" Decimal("10");
CALL_METHOD Address("${account}") "withdraw" Address("${quote_token}") Decimal("100");
TAKE_ALL_FROM_WORKTOP Address("${quote_token}") Bucket("input");
CALL_METHOD Address("${pair}") "swap" Bucket("input");
ASSERT_WORKTOP_CONTAINS Address("${base_token}") Decimal("1900");   # minimum acceptable output
CALL_METHOD Address("${account}") "try_deposit_batch_or_abort" Expression("ENTIRE_WORKTOP") None;
```

Against the example pair above with 100,000 base tokens of liquidity, this swap returns about 1,918.7
base tokens; the assertion aborts the transaction if the output falls below 1,900. The final deposit also
returns any untraded remainder.

### Multi-hop swap

```rtm
CALL_METHOD Address("${account}") "lock_fee" Decimal("10");
CALL_METHOD Address("${account}") "withdraw" Address("${token_a}") Decimal("100");
TAKE_ALL_FROM_WORKTOP Address("${token_a}") Bucket("a");
CALL_METHOD Address("${pair_a_b}") "swap" Bucket("a");
TAKE_ALL_FROM_WORKTOP Address("${token_b}") Bucket("b");
CALL_METHOD Address("${pair_b_c}") "swap" Bucket("b");
ASSERT_WORKTOP_CONTAINS Address("${token_c}") Decimal("${min_out}");
CALL_METHOD Address("${account}") "try_deposit_batch_or_abort" Expression("ENTIRE_WORKTOP") None;
```

### Remove liquidity

```rtm
CALL_METHOD Address("${account}") "lock_fee" Decimal("10");
CALL_METHOD Address("${account}") "withdraw" Address("${base_lp_token}") Decimal("500");
TAKE_ALL_FROM_WORKTOP Address("${base_lp_token}") Bucket("lp");
CALL_METHOD Address("${pair}") "remove_liquidity" Bucket("lp");
CALL_METHOD Address("${account}") "try_deposit_batch_or_abort" Expression("ENTIRE_WORKTOP") None;
```

### Assign the guardian

The owner sets the guardian role to require a badge (here a fungible one):

```rtm
CALL_METHOD Address("${account}") "lock_fee" Decimal("10");
CALL_METHOD Address("${account}") "create_proof_of_amount" Address("${owner_badge}") Decimal("1");
SET_ROLE
    Address("${pair}")
    Enum<0u8>()                 # the main module
    "guardian"
    Enum<2u8>(Enum<0u8>(Enum<0u8>(Enum<1u8>(Address("${guardian_badge}")))));   # require(guardian_badge)
```

## Integration notes

- **`quote` is an exact preview.** All trade logic lives in `quote`; `swap` only applies its result and
  asserts the output matches. Calling `quote` in a transaction preview gives exactly what a swap would
  return *in the same minute*. Prices can move between minutes (other trades, the decaying filter), so
  always guard swaps with `ASSERT_WORKTOP_CONTAINS`.
- **Rounding favours the pool.** Amounts entering a pool are rounded up and amounts leaving it rounded
  down, at the divisibility of the token concerned. `quote` accepts any `Decimal`, but trades only whole
  units of the input token: anything finer is returned in the remainder.
- **Partial fills.** The outgoing curve never fully drains a pool, but if the output token has no
  liquidity on the outgoing side (e.g. nobody has added any yet), `swap` trades what it can and returns
  the rest of the input as the second bucket.
- **Paused pairs.** `quote` answers while swaps are paused; check `get_pause_state` (or watch
  `PauseUpdatedEvent`) to tell a price from an executable route.
- **Time resolution.** The filter works in whole minutes of ledger time; trades within the same minute
  see no decay.
- **Off-chain math.** The crate also builds as a Rust library: `defiplaza::curves` (the pure curve
  functions) and `defiplaza::types` are public.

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
manifests/         Example and operational transaction manifests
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
  `k_out = 1` and differ slightly otherwise, so parameter fits with `k_out ≠ 1` should be redone.
- **Rounding at very low `k`.** With 18-decimal tokens, zero fee and very low `k` (around 0.001 or
  less), the spread of a tiny round trip can fall below the truncation error of the curve math, so an
  immediate round trip occasionally returns ~10⁻¹⁵ more than it put in (growing roughly with liquidity).
  Any non-zero fee or tokens with fewer decimals remove this, and it is far below the swap royalty.
- **Manifests.** The files in [`manifests/`](manifests) contain hardcoded addresses from earlier
  deployments and mix mainnet and Stokenet. Check every address before reusing one.

## License

[MIT](LICENSE) © 2023–2025 Jazzer9F
