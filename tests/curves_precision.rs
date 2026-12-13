// Precision and rounding direction of the curve math shared by both blueprints, against references evaluated in
// `PreciseDecimal` (36 decimals). Pure math: no ledger.
use defiplaza::curves::{calc_incoming, calc_outgoing, calc_spot, calc_target_from_spot, calc_target_ratio};
use scrypto_test::prelude::*;

fn p(value: Decimal) -> PreciseDecimal {
    PreciseDecimal::from(value)
}

/// `attos` attos, as a `PreciseDecimal`.
fn attos(attos: i64) -> PreciseDecimal {
    PreciseDecimal::from(Decimal::from_attos(I192::from(attos)))
}

/// Slack for the reference's own rounding at 36 decimals.
const REFERENCE_SLACK: PreciseDecimal = pdec!("0.000000000000000000000000000001");

/// The concentration values to check, including values right next to one.
const KS: [&str; 12] =
    ["0.0001", "0.02", "0.5", "0.99", "0.9999", "0.999999", "1", "1.000001", "1.0001", "1.5", "2", "4"];

fn ks() -> impl Iterator<Item = Decimal> {
    KS.iter().map(|k| Decimal::try_from(*k).unwrap())
}

/// Reserves, target multiples and prices to sweep, chosen so that `shortfall / actual` has no exact 18-decimal
/// representation, with inputs from one atto up to the size of the reserves.
fn sweep(k: Decimal, mut check: impl FnMut(Decimal, Decimal, Decimal, Decimal)) {
    for actual in [dec!("0.7"), dec!("777.123456789"), dec!("333333.333333333333333333"), dec!("987654321.123456789")] {
        for mult in [dec!("1.0000013"), dec!("1.13"), dec!("2.7"), dec!("13.3"), dec!("170.7"), dec!("3333.3")] {
            for price in [dec!("0.000001"), dec!("0.01"), dec!(1), dec!(100), dec!(1000000)] {
                let target = actual * mult;
                for exponent in 0..12u32 {
                    check(Decimal::from_attos(I192::from(10u64.pow(exponent))), target, actual, price);
                }
                for fraction in [dec!("0.0137"), dec!("0.37"), dec!(1)] {
                    check((target - actual) * fraction, target, actual, price);
                }
            }
        }
    }
    let _ = k;
}

// ------------------------------------------------------------------------------------------------------------------
// Outgoing leg
// ------------------------------------------------------------------------------------------------------------------

/// The outgoing integral as the textbook root of the curve's quadratic, with a separate constant-product case.
fn reference_outgoing(input: Decimal, target: Decimal, actual: Decimal, p_ref: Decimal, k_out: Decimal) -> PreciseDecimal {
    let (input, target, actual, p_ref, k) = (p(input), p(target), p(actual), p(p_ref), p(k_out));
    let one = PreciseDecimal::ONE;
    let two = one + one;
    let shortfall = target - actual;
    let s = shortfall * (actual + k * shortfall) / actual + input / p_ref;
    let new_shortfall = if k == one {
        s * target / (target + s)
    } else {
        let root = (target * target + (two * two * k - two) * target * s + s * s).checked_sqrt().unwrap();
        (target + s - root) / two / (one - k)
    };
    new_shortfall - shortfall
}

/// Never negative, never more than the exact curve pays, and within a few attos of it, for every `k_out` including
/// those right next to one.
#[test]
fn outgoing_matches_high_precision_reference() {
    for k_out in ks() {
        let mut worst = PreciseDecimal::ZERO;
        sweep(k_out, |input, target, actual, p_ref| {
            let case = format!("input {input}, target {target}, actual {actual}, p_ref {p_ref}, k_out {k_out}");
            let out = calc_outgoing(input, target, actual, p_ref, k_out);
            let reference = reference_outgoing(input, target, actual, p_ref, k_out);
            assert!(out >= Decimal::ZERO, "negative output {out}: {case}");
            assert!(p(out) <= reference + REFERENCE_SLACK, "paid {out} over the exact {reference}: {case}");
            let error = reference - p(out);
            assert!(error <= attos(4), "error {error}: {case}");
            worst = worst.max(error);
        });
        println!("k_out {k_out}: worst error {worst}");
    }
}

/// Deterministic xorshift, so the sweep below is reproducible.
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    /// A Decimal in `[lo, hi)` with all 18 decimals in use.
    fn between(&mut self, lo: u64, hi: u64) -> Decimal {
        let range = (hi - lo) as u128 * 1_000_000_000_000_000_000;
        Decimal::from(lo) + Decimal::from_attos(I192::from((self.next() as u128 * 0x9e37_79b9) % range))
    }
}

/// Splitting an outgoing trade in two, within the same minute, must not pay out more than the whole trade. As in
/// `quote`, the second part does not reuse the virtual target: it recovers it from the spot price stored after the
/// first part, so the rounding of `calc_spot` and `calc_target_from_spot` counts as well as that of `calc_outgoing`.
/// Exactly, both pay the same; every call rounds toward the pool, but by different amounts, so the split may come
/// out ahead by at most one call's rounding (see `outgoing_matches_high_precision_reference`).
#[test]
fn split_outgoing_trade_never_pays_more() {
    for k_out in ks() {
        let mut rng = Rng(42);
        for _ in 0..2000 {
            let actual = rng.between(500, 1500);
            let p_ref = rng.between(1, 3) / dec!(2);
            let spot = p_ref * (Decimal::ONE + rng.between(0, 1) / dec!(2));
            let (first, second) = (rng.between(1, 100), rng.between(1, 100));

            let target = calc_target_from_spot(spot, p_ref, actual, k_out);
            let whole = calc_outgoing(first + second, target, actual, p_ref, k_out);
            let out_first = calc_outgoing(first, target, actual, p_ref, k_out);
            let new_actual = actual - out_first;
            let new_spot = calc_spot(p_ref, target / new_actual, k_out);
            let new_target = calc_target_from_spot(new_spot, p_ref, new_actual, k_out);
            let split = out_first + calc_outgoing(second, new_target, new_actual, p_ref, k_out);
            assert!(
                p(split) <= p(whole) + attos(4),
                "split paid {split} over {whole}: k_out {k_out}, actual {actual}, p_ref {p_ref}, spot {spot}, parts {first} + {second}"
            );
        }
    }
}

/// The virtual target is never below the exact one (a lower target would pay the trader more on the outgoing curve),
/// and above it by at most a few attos per unit of reserves.
#[test]
fn target_from_spot_rounds_up() {
    for k in ks() {
        let mut rng = Rng(7);
        for _ in 0..2000 {
            let actual = rng.between(1, 1_000_000);
            let p0 = rng.between(1, 1000) / dec!(1000);
            let spot = p0 * (Decimal::ONE + rng.between(0, 3));
            let case = format!("spot {spot}, p0 {p0}, actual {actual}, k {k}");
            let target = p(calc_target_from_spot(spot, p0, actual, k));
            let exact = ((p(spot) + p(p0) * (p(k) - PreciseDecimal::ONE)) / (p(p0) * p(k))).checked_sqrt().unwrap()
                * p(actual);
            assert!(target + REFERENCE_SLACK >= exact, "target {target} below the exact {exact}: {case}");
            assert!(target - exact <= attos(4) * (p(actual) + PreciseDecimal::ONE), "target {target} vs {exact}: {case}");
        }
    }
}

// ------------------------------------------------------------------------------------------------------------------
// Incoming leg
// ------------------------------------------------------------------------------------------------------------------

/// The incoming integral at 36 decimals, in closed form: with shortfalls x and y before and after the trade,
/// input * (1 + k_in * (target * (x + y) - x * y) / (actual * actual_after)) * p0. Subtracting the surplus the curve
/// holds after the trade from the surplus before is the definition, but at 36 decimals it is itself only accurate to
/// about 1e-36 of those surpluses; `incoming_closed_form_is_the_surplus_difference` checks that the two agree.
fn reference_incoming(input: Decimal, target: Decimal, actual: Decimal, p0: Decimal, k_in: Decimal) -> PreciseDecimal {
    let (input, target, actual, p0, k) = (p(input), p(target), p(actual), p(p0), p(k_in));
    let actual_after = actual + input;
    let (x, y) = (target - actual, target - actual_after);
    input * (PreciseDecimal::ONE + k * (target * (x + y) - x * y) / (actual * actual_after)) * p0
}

#[test]
fn incoming_closed_form_is_the_surplus_difference() {
    for k_in in ks() {
        sweep(k_in, |input, target, actual, p0| {
            let (t, a, a2, price, k) = (p(target), p(actual), p(actual + input), p(p0), p(k_in));
            let surplus = |a: PreciseDecimal| (t - a) * price * (PreciseDecimal::ONE + k * (t - a) / a);
            let difference = surplus(a) - surplus(a2);
            let closed = reference_incoming(input, target, actual, p0, k_in);
            let slack = pdec!("0.000000000000000000000000000001") * (surplus(a) + price + PreciseDecimal::ONE);
            assert!(
                (difference - closed).checked_abs().unwrap() <= slack,
                "closed form {closed} vs difference {difference}: input {input}, target {target}, actual {actual}, p0 {p0}, k_in {k_in}"
            );
        });
    }
}

/// Never negative, never more than the exact curve pays, and off by at most a few attos of the input token's
/// worth (relative to the output for large trades).
#[test]
fn incoming_matches_high_precision_reference() {
    for k_in in ks() {
        let mut worst = PreciseDecimal::ZERO;
        sweep(k_in, |input, target, actual, p0| {
            let case = format!("input {input}, target {target}, actual {actual}, p0 {p0}, k_in {k_in}");
            let out = calc_incoming(input, target, actual, p0, k_in);
            let reference = reference_incoming(input, target, actual, p0, k_in);
            assert!(out >= Decimal::ZERO, "negative output {out}: {case}");
            assert!(p(out) <= reference + REFERENCE_SLACK, "paid {out} over the exact {reference}: {case}");
            let error = reference - p(out);
            let tolerance = attos(4) * (reference + p(p0) + PreciseDecimal::ONE);
            assert!(error <= tolerance, "error {error} over {tolerance}: {case}");
            worst = worst.max(error / (reference + p(p0) + PreciseDecimal::ONE));
        });
        println!("k_in {k_in}: worst error per unit of output and price {worst}");
    }
}

// ------------------------------------------------------------------------------------------------------------------
// Target ratio
// ------------------------------------------------------------------------------------------------------------------

/// The target ratio whose incoming curve through `actual` holds `surplus`, never above the exact value (a higher
/// ratio raises the price an incoming trade receives) and within a few attos per unit of ratio, also for `k` near
/// `MIN_K`.
#[test]
fn target_ratio_matches_high_precision_reference() {
    for k in ks() {
        for actual in [dec!("0.7"), dec!("777.123456789"), dec!("333333.333333333333333333"), dec!("987654321.123456789")] {
            for fraction in [dec!("0.000000000001"), dec!("0.000000001"), dec!("0.0013"), dec!("0.37"), dec!(3), dec!(170)] {
                for p0 in [dec!("0.000001"), dec!("0.01"), dec!(1), dec!(100), dec!(1000000)] {
                    let surplus = actual * fraction * p0;
                    let case = format!("p0 {p0}, actual {actual}, surplus {surplus}, k {k}");
                    let ratio = p(calc_target_ratio(p0, actual, surplus, k));
                    // (2k - 1 + sqrt(1 + 4kq)) / 2k, with q = surplus / (p0 * actual)
                    let one = PreciseDecimal::ONE;
                    let (two, four) = (one + one, one + one + one + one);
                    let q = p(surplus) / (p(p0) * p(actual));
                    let exact = (two * p(k) - one + (one + four * p(k) * q).checked_sqrt().unwrap()) / (two * p(k));
                    assert!(ratio <= exact + REFERENCE_SLACK, "ratio {ratio} over the exact {exact}: {case}");
                    assert!(exact - ratio <= attos(4) * exact, "ratio {ratio} vs {exact}: {case}");
                }
            }
        }
    }
}
