//! Exact arithmetic on `Decimal`s, for formulas that must round once and in a chosen direction.
//!
//! A formula is evaluated as a fraction of integer attos, widened to `I384` so that products of several amounts
//! cannot overflow, and only the final division or square root is rounded. `Decimal`'s own operators round every
//! intermediate result toward zero, which loses precision and cannot be steered toward the pool.

use scrypto::prelude::*;

/// The attos of `value`, widened so that products of several amounts cannot overflow.
pub fn wide(value: Decimal) -> I384 {
    I384::from(value.attos())
}

/// One, in attos.
pub const SCALE: I384 = I384::from_digits([1_000_000_000_000_000_000, 0, 0, 0, 0, 0]);
/// Two and four, for the coefficients of the quadratic formulas.
pub const TWO_WIDE: I384 = I384::from_digits([2, 0, 0, 0, 0, 0]);
pub const FOUR_WIDE: I384 = I384::from_digits([4, 0, 0, 0, 0, 0]);

/// The Decimal whose attos are `numerator / denominator`, rounded down. Both must be positive, or the numerator zero.
pub fn floor_div(numerator: I384, denominator: I384) -> Decimal {
    assert!(numerator >= I384::ZERO && denominator > I384::ZERO, "Invalid division");
    decimal_from_attos(numerator / denominator)
}

/// The Decimal whose attos are `numerator / denominator`, rounded up. Both must be positive, or the numerator zero.
pub fn ceil_div(numerator: I384, denominator: I384) -> Decimal {
    decimal_from_attos(ceil_wide(numerator, denominator))
}

/// `numerator / denominator`, rounded up, for a non-negative numerator and a positive denominator.
pub fn ceil_wide(numerator: I384, denominator: I384) -> I384 {
    assert!(numerator >= I384::ZERO && denominator > I384::ZERO, "Invalid division");
    let quotient = numerator / denominator;
    if quotient * denominator < numerator { quotient + I384::ONE } else { quotient }
}

/// The integer square root of a non-negative `value`, rounded up.
pub fn isqrt_up(value: I384) -> I384 {
    assert!(value >= I384::ZERO, "Negative radicand");
    let root = value.sqrt();
    if root * root < value { root + I384::ONE } else { root }
}

/// The square root of a non-negative `value`, rounded up to the next atto.
pub fn sqrt_up(value: Decimal) -> Decimal {
    decimal_from_attos(isqrt_up(wide(value) * SCALE))
}

/// `a * b` for non-negative `a` and `b`, rounded up to the next atto.
pub fn mul_up(a: Decimal, b: Decimal) -> Decimal {
    ceil_div(wide(a) * wide(b), SCALE)
}

/// The Decimal with `attos` attos.
pub fn decimal_from_attos(attos: I384) -> Decimal {
    Decimal::from_attos(I192::try_from(attos).expect("Overflow"))
}
