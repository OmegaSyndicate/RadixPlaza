// Precision of `calc_outgoing`, the outgoing-leg integral shared by both blueprints. Pure math: no ledger.
use defiplaza::curves::{calc_outgoing, calc_spot, calc_target_from_spot};
use scrypto_test::prelude::*;

/// `calc_outgoing` evaluated in `PreciseDecimal` (36 decimals), as a reference.
fn reference_outgoing(input: Decimal, target: Decimal, actual: Decimal, p_ref: Decimal, k_out: Decimal) -> PreciseDecimal {
    let (input, target, actual, p_ref, k) = (
        PreciseDecimal::from(input),
        PreciseDecimal::from(target),
        PreciseDecimal::from(actual),
        PreciseDecimal::from(p_ref),
        PreciseDecimal::from(k_out),
    );
    let one = PreciseDecimal::ONE;
    let two = one + one;
    let shortfall = target - actual;
    let surplus = shortfall * (actual + k * shortfall) * p_ref / actual;
    let s = (surplus + input) / p_ref;
    let new_shortfall = if k == one {
        s * target / (target + s)
    } else {
        let root = (target * target + (two * two * k - two) * target * s + s * s).checked_sqrt().unwrap();
        (target + s - root) / two / (one - k)
    };
    new_shortfall - shortfall
}

/// The last step of `calc_outgoing` divides by `1 - k_out`, which magnifies its final atto of rounding when `k_out`
/// is near one.
fn magnification(k_out: Decimal) -> Decimal {
    if k_out == Decimal::ONE {
        Decimal::ONE
    } else {
        (Decimal::ONE / (Decimal::ONE - k_out).checked_abs().unwrap()).max(Decimal::ONE)
    }
}

/// Reserves, target multiples, prices and `k_out` values to sweep, chosen so that `shortfall / actual` has no exact
/// 18-decimal representation.
fn sweep(mut check: impl FnMut(Decimal, Decimal, Decimal, Decimal, Decimal)) {
    for actual in [dec!("0.7"), dec!("777.123456789"), dec!("333333.333333333333333333"), dec!("987654321.123456789")] {
        for mult in [dec!("1.0000013"), dec!("1.13"), dec!("2.7"), dec!("13.3"), dec!("170.7"), dec!("3333.3")] {
            for p_ref in [dec!("0.000001"), dec!("0.01"), dec!(1), dec!(100), dec!(1000000)] {
                for k_out in [dec!("0.5"), dec!("0.99"), dec!(1), dec!("1.5"), dec!(2), dec!(4)] {
                    for exponent in 0..12u32 {
                        let input = Decimal::from_attos(I192::from(10u64.pow(exponent)));
                        check(input, actual * mult, actual, p_ref, k_out);
                    }
                }
            }
        }
    }
}

#[test]
fn outgoing_is_never_negative() {
    sweep(|input, target, actual, p_ref, k_out| {
        let out = calc_outgoing(input, target, actual, p_ref, k_out);
        assert!(
            out >= Decimal::ZERO,
            "negative output {out}: input {input}, target {target}, actual {actual}, p_ref {p_ref}, k_out {k_out}"
        );
    });
}

#[test]
fn outgoing_matches_high_precision_reference() {
    let mut worst = PreciseDecimal::ZERO;
    let mut worst_case = String::new();
    sweep(|input, target, actual, p_ref, k_out| {
        let out = PreciseDecimal::from(calc_outgoing(input, target, actual, p_ref, k_out));
        let reference = reference_outgoing(input, target, actual, p_ref, k_out);
        // Rounding may only ever favour the pool: never more than the exact curve pays (to the reference's 36 decimals)
        assert!(
            out <= reference + pdec!("0.000000000000000000000000000001"),
            "paid {out} over the exact {reference}: input {input}, target {target}, actual {actual}, p_ref {p_ref}, k_out {k_out}"
        );
        let error = (out - reference).checked_abs().unwrap() / PreciseDecimal::from(magnification(k_out));
        if error > worst {
            worst = error;
            worst_case = format!("input {input}, target {target}, actual {actual}, p_ref {p_ref}, k_out {k_out}");
        }
    });
    println!("worst error per unit of magnification {worst}: {worst_case}");
    assert!(worst <= pdec!("0.000000000000000004"), "error {worst}: {worst_case}");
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
    for k_out in [dec!("0.02"), dec!("0.5"), dec!("0.99"), dec!(1), dec!("1.5"), dec!(2), dec!(4)] {
        let tolerance = Decimal::from_attos(I192::from(4)) * magnification(k_out);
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
                split <= whole + tolerance,
                "split paid {split} over {whole}: k_out {k_out}, actual {actual}, p_ref {p_ref}, spot {spot}, parts {first} + {second}"
            );
        }
    }
}
