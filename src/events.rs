use scrypto::prelude::*;
use crate::types::PairConfig;

#[derive(ScryptoSbor, ScryptoEvent)]
pub struct AddLiquidityEvent {
    pub is_quote: bool,
    pub token_amount: Decimal,
    pub lp_amount: Decimal,
}

#[derive(ScryptoSbor, ScryptoEvent)]
pub struct RemoveLiquidityEvent {
    pub is_quote: bool,
    pub main_amount: Decimal,
    pub other_amount: Decimal,
    pub lp_amount: Decimal,
}

#[derive(ScryptoSbor, ScryptoEvent)]
pub struct SwapEvent {
    pub base_amount: Decimal,
    pub quote_amount: Decimal,
}

#[derive(ScryptoSbor, ScryptoEvent)]
pub struct PairCreatedEvent {
    pub base_address: ResourceAddress,
    pub quote_address: ResourceAddress,
    pub config: PairConfig,
}

/// Emitted when the owner changes the trading fee.
#[derive(ScryptoSbor, ScryptoEvent)]
pub struct FeeUpdatedEvent {
    pub old_fee: Decimal,
    pub new_fee: Decimal,
}

/// Emitted whenever the owner or the guardian pauses or unpauses an action, with the resulting pause state.
#[derive(ScryptoSbor, ScryptoEvent)]
pub struct PauseUpdatedEvent {
    pub swaps_paused: bool,
    pub deposits_paused: bool,
}
