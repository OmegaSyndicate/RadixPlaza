use scrypto::prelude::*;
use scrypto::types::RoyaltyAmount::Usd;

pub const ZERO: Decimal = Decimal::zero();                          // zero
pub const ONE_TENTH: Decimal = dec!(0.1);                           // 10^-1
pub const ONE: Decimal = Decimal::one();                            // one
pub const MIN_K: Decimal = dec!(0.0001);                            // 10^-4, smallest k the curve math accepts
pub const MIN_K_IN: Decimal = dec!(0.001);                          // 10^-3, smallest k_in of a PlazaPair
pub const MIN_K_IN_STABLE: Decimal = MIN_K;                         // 10^-4, smallest k_in of a PlazaStablePair
pub const MIN_FIT_SHORTFALL: Decimal = dec!(0.000000001);           // 10^-9, relative shortfall below which p0 is not refitted
pub const MIN_PRICE: Decimal = dec!(0.000000001);                   // 10^-9, lowest reference price of a PlazaPair
pub const MAX_PRICE: Decimal = dec!(1000000000);                    // 10^9, highest reference price of a PlazaPair
pub const MIN_LP_MINT: Decimal = dec!(0.000000001);                 // 10^-9, fewest LP units a deposit may mint
pub const _SWAP_ROYALTY: RoyaltyAmount = Usd(dec!(0.05));           // $0.05
pub const LP_ICON_URL: &str = "https://defiplaza.net/assets/img/babylon/defiplaza-badge-dapp.png";
pub const PAIR_INFO_URL: &str = "https://defiplaza.net";
pub const GUARDIAN_ROLE: &str = "guardian";                         // may pause, but not unpause
