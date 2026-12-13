//! The swap and liquidity events of both pair blueprints report what actually moved, checked against the account's
//! balance changes: tokens that come back to the caller (an untraded remainder, a refund, deposit change) are not
//! counted.

use scrypto_test::prelude::*;

mod common;
use common::ledger::*;

/// Swaps `amount` of `token` on `pair` and checks the `SwapEvent` against the account's balance changes: the input
/// actually spent and the output received, signed from the pair's point of view. A swap that trades nothing emits
/// no event. Returns the input spent.
fn swap_and_check(s: &mut Setup, pair: Pair, token: ResourceAddress, amount: Decimal) -> Decimal {
    let (base_before, quote_before) = (s.balance(s.base), s.balance(s.quote));
    let receipt = s.swap(pair, token, amount);
    let events: Vec<(Decimal, Decimal)> = s.events(&receipt, "SwapEvent");
    let base_delta = base_before - s.balance(s.base);
    let quote_delta = quote_before - s.balance(s.quote);
    let spent = if token == s.base { base_delta } else { quote_delta };

    match spent == dec!(0) {
        true => assert!(events.is_empty(), "{:?}: a swap of {} that traded nothing emitted {:?}", pair.kind, amount, events),
        false => assert_eq!(events, vec![(base_delta, quote_delta)], "{:?}: swap of {}", pair.kind, amount),
    }
    spent
}

/// Adds `amount` of `token` to `pair`, with `co_amount` of the other token if given, and checks the
/// `AddLiquidityEvent` against the account's balance changes. Returns the amount of `token` spent.
fn deposit_and_check(s: &mut Setup, pair: Pair, token: ResourceAddress, amount: Decimal, co_amount: Option<Decimal>) -> Decimal {
    let is_quote = token == s.quote;
    let lp = s.lp_token(pair, is_quote);
    let (token_before, lp_before) = (s.balance(token), s.balance(lp));
    let receipt = s.deposit(pair, token, amount, co_amount);
    let events: Vec<(bool, Decimal, Decimal)> = s.events(&receipt, "AddLiquidityEvent");
    let spent = token_before - s.balance(token);
    let minted = s.balance(lp) - lp_before;
    assert_eq!(events, vec![(is_quote, spent, minted)], "{:?}: deposit of {} with {:?}", pair.kind, amount, co_amount);
    spent
}

#[test]
fn swap_event_reports_only_the_input_traded() {
    let mut s = Setup::new();
    for pair in s.pairs {
        let (base, quote) = (s.base, s.quote);

        // A full fill
        assert_eq!(swap_and_check(&mut s, pair, quote, dec!(10)), dec!(10));

        // A swap whose output rounds to nothing is refunded, and reports nothing
        assert_eq!(swap_and_check(&mut s, pair, quote, dec!("0.000000000000000001")), dec!(0));

        // A partial fill: sell base, so quote is in shortage, and empty the base pool. Buying base back then
        // crosses equilibrium with nothing on the other side, and the rest of the input is returned.
        swap_and_check(&mut s, pair, base, dec!(500));
        let base_lp = s.lp_token(pair, false);
        let all = s.balance(base_lp);
        s.remove_liquidity(pair, false, all).expect_commit_success();
        let spent = swap_and_check(&mut s, pair, quote, dec!(2000));
        assert!(spent > dec!(0) && spent < dec!(2000), "{:?}: not a partial fill: {}", pair.kind, spent);
    }
}

#[test]
fn deposit_event_reports_only_the_tokens_added() {
    let mut s = Setup::new();
    for pair in s.pairs {
        let (base, quote) = (s.base, s.quote);

        // Without shortage the whole input is added
        assert_eq!(deposit_and_check(&mut s, pair, base, dec!(100), None), dec!(100));

        // Buy base: base is in shortage, so base liquidity needs quote co-liquidity in the pool's ratio
        swap_and_check(&mut s, pair, quote, dec!(500));

        // Too little co-liquidity: part of the base input comes back as change
        let spent = deposit_and_check(&mut s, pair, base, dec!(600), Some(dec!(100)));
        assert!(spent > dec!(0) && spent < dec!(600), "{:?}: no base change: {}", pair.kind, spent);

        // Too much co-liquidity: the whole base input is added and quote comes back
        assert_eq!(deposit_and_check(&mut s, pair, base, dec!(10), Some(dec!(1000))), dec!(10));
    }
}
