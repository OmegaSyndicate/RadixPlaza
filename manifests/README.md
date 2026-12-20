# Transaction manifest templates

Templates for every operation on DefiPlaza pairs: deploying, providing liquidity, trading, reading and
administering. Each file starts with a comment that says what it does, who may run it and which
placeholders it uses.

Every template is run against the package by [`tests/manifests.rs`](../tests/manifests.rs), in one
sequence that exercises them all on a simulated ledger. A template that stops matching the blueprints
fails that test, and so does a new template the test doesn't run.

## Using a template

1. Replace each `${placeholder}` with a value for the network you target. Addresses carry the network
   in their prefix: `account_rdx1…` on mainnet, `account_tdx_2_1…` on Stokenet. For example:

   ```sh
   sed -e 's/${pair}/component_rdx1…/g' -e 's/${amount}/100/g' … trade/swap.rtm > swap.rtm
   ```

2. Submit it. The templates leave out the fee lock, because the Radix Wallet adds its own and rejects a
   manifest that already has one: paste them as they are into the
   [Developer Console](https://console.radixdlt.com/transaction-manifest). For tools that don't lock the
   fee themselves (`resim`, scripts using the Radix Engine Toolkit), start the manifest with
   `CALL_METHOD Address("${account}") "lock_fee" Decimal("10");` (more to instantiate a pair).

The templates that only read (`read/`) are meant to be previewed, not submitted: the preview's receipt
holds their outputs.

## Templates

### `deploy/` — setting up

| Template | Signed by | Does |
|---|---|---|
| [`create_owner_badge.rtm`](deploy/create_owner_badge.rtm) | any account | Mints a non-fungible owner badge, `#1#` |
| [`create_guardian_badge.rtm`](deploy/create_guardian_badge.rtm) | any account | Mints fungible guardian badges |
| [`instantiate_pair.rtm`](deploy/instantiate_pair.rtm) | any account | Instantiates a `PlazaPair` |
| [`instantiate_stable_pair.rtm`](deploy/instantiate_stable_pair.rtm) | any account | Instantiates a `PlazaStablePair` |

Publishing the package itself is done with `scrypto build` and the Developer Console's deploy page (see
the [main README](../README.md#deploying)); choose the owner badge as the package owner to claim
royalties.

### `liquidity/` — liquidity providers

| Template | Does |
|---|---|
| [`add_liquidity.rtm`](liquidity/add_liquidity.rtm) | Adds one token to its pool, single-sided (no shortage), with a minimum of LP tokens |
| [`add_liquidity_in_shortage.rtm`](liquidity/add_liquidity_in_shortage.rtm) | Adds a token in shortage, with the other token as co-liquidity, and minimums for the LP tokens and the co-liquidity change |

The assertions in the two deposit templates abort a deposit into a pool that changed between preview and
execution. They don't check the price the pair trades the deposit at: compare it with the market before
depositing, especially for an empty pool (see [Adding liquidity](../README.md#adding-liquidity)).
| [`remove_liquidity.rtm`](liquidity/remove_liquidity.rtm) | Redeems LP tokens of either pool |
| [`donate_to_pool.rtm`](liquidity/donate_to_pool.rtm) | Gives tokens to a stable pair pool's LPs |

### `trade/` — traders

| Template | Does |
|---|---|
| [`swap.rtm`](trade/swap.rtm) | Swaps on one pair, with a minimum output |
| [`multi_hop_swap.rtm`](trade/multi_hop_swap.rtm) | Swaps through two pairs, with a minimum output |

### `read/` — previews

| Template | Does |
|---|---|
| [`quote.rtm`](read/quote.rtm) | Previews a swap: output, fee, remainder and the state after |
| [`pair_info.rtm`](read/pair_info.rtm) | Tokens, pools, configuration, state and pause state of a pair |

### `admin/` — owner and guardian

| Template | Badge | Does |
|---|---|---|
| [`update_fee.rtm`](admin/update_fee.rtm) | owner | Changes the trading fee |
| [`set_guardian.rtm`](admin/set_guardian.rtm) | owner | Makes a badge the pair's guardian |
| [`revoke_guardian.rtm`](admin/revoke_guardian.rtm) | owner | Removes the guardian |
| [`pause_swaps.rtm`](admin/pause_swaps.rtm) | guardian or owner | Pauses `swap` |
| [`pause_deposits.rtm`](admin/pause_deposits.rtm) | guardian or owner | Pauses `add_liquidity` and `donate_to_pool` |
| [`pause_all.rtm`](admin/pause_all.rtm) | guardian or owner | Emergency stop: pauses both |
| [`unpause_swaps.rtm`](admin/unpause_swaps.rtm) | owner | Resumes `swap` |
| [`unpause_deposits.rtm`](admin/unpause_deposits.rtm) | owner | Resumes deposits |
| [`set_metadata.rtm`](admin/set_metadata.rtm) | owner | Updates the pair's name, description, URLs and tags |
| [`set_dapp_definition.rtm`](admin/set_dapp_definition.rtm) | owner | Links the pair, pools and LP tokens to the dApp definition |
| [`claim_dapp_entities.rtm`](admin/claim_dapp_entities.rtm) | dApp definition account | Claims them back, completing the link |
| [`claim_royalties.rtm`](admin/claim_royalties.rtm) | package owner | Claims the swap royalties |
| [`transfer_ownership.rtm`](admin/transfer_ownership.rtm) | owner | Moves the pair, pools and LP tokens to a new owner badge |

`remove_liquidity` can never be paused, and `quote` keeps answering while swaps are paused.

## Placeholders

| Placeholder | Value |
|---|---|
| `${account}` | The account that signs, pays and receives |
| `${package}` | The DefiPlaza package |
| `${pair}` | A `PlazaPair` or `PlazaStablePair` component |
| `${pair_1}`, `${pair_2}` | The pairs of a multi-hop route, in order |
| `${base_token}`, `${quote_token}` | A pair's base and quote tokens, as passed at instantiation |
| `${token}`, `${counter_token}` | The token being added or donated, and the pair's other token |
| `${input_token}`, `${intermediate_token}`, `${output_token}` | The tokens along a swap route |
| `${base_pool}`, `${quote_pool}` | A pair's pools (`get_pools`) |
| `${lp_token}`, `${base_lp_token}`, `${quote_lp_token}` | LP tokens (each pool's `pool_unit` metadata) |
| `${owner_badge}`, `${owner_badge_id}` | The pairs' owner badge and its non-fungible ID, e.g. `#1#` |
| `${package_owner_badge}`, `${package_owner_badge_id}` | The package owner badge and its ID |
| `${new_owner_badge}` | The badge taking over ownership |
| `${guardian_badge}` | The fungible guardian badge |
| `${dapp_definition}` | The dApp definition account |
| `${amount}`, `${co_amount}` | Token amounts, as decimals (`"100"`, `"0.5"`) |
| `${min_output}` | The least output a swap may return without aborting |
| `${min_lp_amount}` | The fewest LP tokens a deposit may return without aborting |
| `${min_co_change}` | The least unused co-liquidity a deposit in shortage may return without aborting |
| `${input_is_quote}` | `true` to quote quote tokens in, `false` for base tokens |
| `${k_in}`, `${k_out}`, `${fee}`, `${decay_factor}`, `${initial_price}` | Pair configuration (see [Configuration](../README.md#configuration)) |
| `${new_fee}` | The new trading fee |
| `${badge_name}`, `${guardian_supply}` | Name and number of badges to create |
| `${name}`, `${description}`, `${info_url}`, `${icon_url}` | Pair metadata |
