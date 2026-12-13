use scrypto::prelude::*;
use scrypto::types::RoyaltyAmount::Usd;

pub const ZERO: Decimal = Decimal::zero();                          // zero
pub const ONE_TENTH: Decimal = dec!(0.1);                           // 10^-1
pub const ONE: Decimal = Decimal::one();                            // one
pub const TWO: Decimal = dec!(2);                                   // two
pub const FOUR: Decimal = dec!(4);                                  // four
pub const MIN_K: Decimal = dec!(0.0001);                            // 10^-4, smallest k the curve math accepts
pub const MIN_K_IN: Decimal = dec!(0.001);                          // 10^-3, smallest k_in of a PlazaPair
pub const MIN_K_IN_STABLE: Decimal = MIN_K;                         // 10^-4, smallest k_in of a PlazaStablePair
pub const MIN_FIT_SHORTFALL: Decimal = dec!(0.000000001);           // 10^-9, relative shortfall below which p0 is not refitted
pub const CLIP_K_OUT_1: Decimal = dec!(0.999);                      // 0.999
pub const CLIP_K_OUT_2: Decimal = dec!(1.001);                      // 1.001
pub const _SWAP_ROYALTY: RoyaltyAmount = Usd(dec!(0.05));           // $0.05
pub const LP_ICON_URL: &str = "https://defiplaza.net/assets/img/babylon/defiplaza-badge-dapp.png";
pub const PAIR_INFO_URL: &str = "https://defiplaza.net";
pub const GUARDIAN_ROLE: &str = "guardian";                         // may pause, but not unpause
