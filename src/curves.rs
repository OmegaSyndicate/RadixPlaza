use scrypto::prelude::*;
use crate::constants::*;

/// This function determines the target ratio of tokens in a liquidity pool at equilibrium: the ratio of target to
/// actual reserves for which the curve through `actual` holds `surplus`.
///
/// ### Parameters
/// * `p0`: The initial token price. Must be a positive Decimal or the function will panic.
/// * `actual`: The current reserves of tokens. Must be a positive Decimal or the function will panic.
/// * `surplus`: The surplus of tokens. Must be a Decimal greater than or equal to ZERO or the function will panic.
/// * `k`: The pool's curvature rate. Must be at least `MIN_K`, or the function will panic.
///
/// ### Function equation
/// With q = surplus / (p0 * actual), the ratio solves k * (r - 1)^2 + (r - 1) = q, whose root is usually written as
/// (2k - 1 + sqrt(1 + 4kq)) / 2k. That form divides by k and subtracts nearly equal numbers when k is small, so this
/// function uses the equivalent
/// target_ratio = 1 + 2q / (1 + sqrt(1 + 4kq)),
/// which keeps full precision for every k. The result is rounded down: a higher ratio raises the price an incoming
/// trade receives.
///
/// ### Returns
/// The function returns a `Decimal` value representing the target ratio of tokens at equilibrium state.
///
/// ### Panics
/// The function can cause a panic if any of the input assertions fail, or if the result overflows `Decimal`.
pub fn calc_target_ratio(p0: Decimal, actual: Decimal, surplus: Decimal, k: Decimal) -> Decimal {
    assert!(p0 > ZERO, "Invalid p0");
    assert!(actual > ZERO, "Invalid actual reserves");
    assert!(surplus >= ZERO, "Invalid surplus amount");
    assert!(k >= MIN_K, "Invalid k");

    let q = floor_div(wide(surplus) * SCALE * SCALE, wide(p0) * wide(actual));
    let radicand = ONE + ceil_div(FOUR_WIDE * wide(k) * wide(q), SCALE);
    ONE + floor_div(TWO_WIDE * wide(q) * SCALE, wide(ONE + sqrt_up(radicand)))
}

/// Computes the target amount of tokens at equilibrium for which the Dodo price curve through the given actual
/// reserves has the given spot price. This is the inverse of `calc_spot` with respect to the target, and is how both
/// blueprints anchor their outgoing curve: at a given reference price, through the given spot price.
///
/// ### Parameters
/// * `p_spot`: The spot price of the token. Must be at least `p0`, or the function will panic.
/// * `p0`: The reference token price. Must be a positive Decimal value or else the function will panic.
/// * `actual`: The actual reserves of tokens. Must be a positive Decimal value, or else the function will panic.
/// * `k`: The liquidity concentration parameter. This value should be a Decimal equal or larger than `MIN_K`.
///
/// ### Function Equation
/// The target amount is calculated using the formula:
/// target = sqrt(1 + (p_spot - p0) / (p0 * k)) * actual,
/// rounded up: a higher target means a higher spot price on the outgoing curve, which favours the pool.
///
/// ### Returns
/// This function returns a `Decimal` representing the computed target amount of tokens at equilibrium.
///
/// ### Panics
/// The function will panic if any of the input assertions fail.
pub fn calc_target_from_spot(p_spot: Decimal, p0: Decimal, actual: Decimal, k: Decimal) -> Decimal {
    assert!(p0 > ZERO, "Invalid p0");
    assert!(p_spot >= p0, "Invalid p_spot");
    assert!(actual > ZERO, "Invalid actual reserves");
    assert!(k >= MIN_K, "Invalid k");

    let radicand = ONE + ceil_div(wide(p_spot - p0) * SCALE * SCALE, wide(p0) * wide(k));
    ceil_div(wide(sqrt_up(radicand)) * wide(actual), SCALE)
}

/// Determines the spot price for tokens, excluding transaction fees, by applying the Dodo price curve equation.
///
/// ### Parameters
/// * `p0`: The reference token price. Must be a positive Decimal value or else the function will raise a panic.
/// * `target_ratio`: The target token ratio. Values should be a Decimal greater than or equal to ONE or else the
///    function will panic.
/// * `k`: The degree of concentration. Must be a Decimal within the range from MIN_K to ONE permitting both
///    boundaries, otherwise, the function can raise a panic. Lower values of k represent higher concentration.
///
/// ### Function Equation
/// The spot price is calculated using the formula:
/// spot_price = (1 + k * (target_ratio ^ 2 - 1)) * p0.
///
/// ### Returns
/// This function returns a `Decimal` pointing the computed spot price of tokens.
///
/// ### Panics
/// Panics can take place if a violating value is provided as input, i.e. if input assertions fail, or if the
/// function encounters potential overflow due to unrealistic inputs.
pub fn calc_spot(p0: Decimal, target_ratio: Decimal, k: Decimal) -> Decimal {
    assert!(p0 > ZERO, "Invalid p0");
    assert!(target_ratio >= ONE, "Invalid target ratio");
    assert!(k >= MIN_K, "Invalid k");

    // Rounded up throughout: the spot price anchors the outgoing curve, where a higher price favours the pool.
    let ratio2 = mul_up(target_ratio, target_ratio);
    mul_up(ONE + mul_up(k, ratio2 - ONE), p0)
}

/// Computes the initial token price using other parameters of the trading curve, 
/// by means of rearranging the equation derived from the integrated Dodo spot price curve.
///
/// ### Parameters
/// * `shortfall`: The shortfall of primary tokens. Must be a Decimal greater than ZERO or the function will panic.
/// * `surplus`: The amount of secondary tokens in the pool. Must be a Decimal greater than ZERO.
/// * `target_ratio`: The ratio between the target amount and the actual amount of primary tokens in the pool.
///    Must be a Decimal greater than or equal to ONE or the function will panic.
/// * `k`: The liquidity concentration parameter. This value should be a Decimal in the range MIN_K to ONE
///    inclusively, otherwise, the function will panic. Lower values of k represent higher concentration.
///
/// ### Function Equation
/// The equilibrium price is calculated with this formula:
/// p0 (price at equilibrium) = surplus / shortfall / (1 + k * (target_ratio - 1)).
///
/// ### Returns
/// This function returns a `Decimal` stating the calculated initial token price.
///
/// ### Panics
/// The function will panic if any of the input assertions fail. There's a potential to overflow due for extreme
/// values of (unrealistic) input parameters.
pub fn calc_p0_from_curve(shortfall: Decimal, surplus: Decimal, target_ratio: Decimal, k: Decimal) -> Decimal {
    assert!(shortfall > ZERO, "Invalid shortfall");
    assert!(surplus > ZERO, "Invalid surplus");
    assert!(target_ratio >= ONE, "Invalid target ratio");
    assert!(k >= MIN_K, "Invalid k");

    // Calculate the price at equilibrium (p0) using the given formula
    surplus / shortfall / (ONE + k * (target_ratio - ONE))
}

/// Determines the corresponding output from the given input amount by integrating along the trading curve towards
/// equilibrium: the difference between the surplus the curve holds before and after the input is added.
///
/// ### Parameters
/// * `input_amount`: Input quantity of tokens that should be greater than ZERO, otherwise, the function will panic.
/// * `target`: The desired token reserves. It must exceed the `actual` token reserves or else the function will panic.
/// * `actual`: The actual reserves of tokens. This must be a positive Decimal value, or else the function will panic.
/// * `p0`: The reference token price. This needs to be a positive Decimal value, otherwise, the function will panic.
/// * `k_in`: The liquidity concentration parameter. This value should be a Decimal in the range MIN_K to ONE
///    inclusively, otherwise, the function will panic. Lower values of k represent higher concentration.
///
/// ### Function Equation
/// The curve holds surplus(a) = (target - a) * p0 * (1 + k_in * (target - a) / a) at reserves `a`. Rather than
/// subtracting two such surpluses, which loses precision when the input is small next to them, the difference is
/// taken in closed form. With shortfalls x = target - actual and y = target - actual_after:
/// output = input * (1 + k_in * (target * (x + y) - x * y) / (actual * actual_after)) * p0,
/// evaluated exactly on the attos and rounded down, in favour of the pool.
///
/// ### Returns
/// Returns a `Decimal` indicating the calculated output corresponding to the given input amount.
///
/// ### Panics
/// The function can panic if any of the input assertions fail. It may also overflow when extreme (unrealistic)
/// input parameters are used.
pub fn calc_incoming(
    input_amount: Decimal,
    target: Decimal,
    actual: Decimal,
    p0: Decimal,
    k_in: Decimal,
) -> Decimal {
    // Ensure the sum of the actual and input amounts does not exceed the target
    assert!(input_amount > ZERO, "Invalid input amount");
    assert!(target > actual, "Invalid target reserves");
    assert!(actual > ZERO, "Invalid actual reserves");
    assert!(p0 > ZERO, "Invalid reference price");
    assert!(k_in >= MIN_K, "Invalid k_in");
    assert!(actual + input_amount <= target, "Infeasible combination");

    let actual_after = actual + input_amount;
    let (x, y) = (wide(target - actual), wide(target - actual_after));
    let cross = wide(target) * (x + y) - x * y;
    let slope = floor_div(wide(k_in) * cross, wide(actual) * wide(actual_after));
    floor_div(wide(input_amount) * (SCALE + wide(slope)) * wide(p0), SCALE * SCALE)
}

/// This function utilizes the provided `input_amount` to calculate a corresponding output amount by integrating
/// along the trading curve away from equilibrium: the input is added to the surplus, and the output is the increase
/// in shortfall at which the curve holds the new surplus.
///
/// Arguments:
/// * `input_amount`: The amount to be traded.
/// * `target`: The amount of primary tokens to reach equilbrium.
/// * `actual`: The actual amount of primary tokens.
/// * `p_ref`: The reference price (price at equilibrium).
/// * `k_out`: The liquidity concentration parameter, at least `MIN_K`. Lower values of k represent higher
///    concentration; one is constant product.
///
/// Returns: A Decimal representing the computed output.
///
/// Panics:
/// * If `input_amount` is less than or equal to zero.
/// * If `target` is less than `actual`.
/// * If `actual` is less than or equal to zero.
/// * If 'p_ref' is less than or equal to zero.
/// * If `k_out` is below `MIN_K`.
/// * If the result overflows `Decimal`.
///
/// ### Function equation
/// With S the curve's surplus scaled by the price, S = shortfall * (actual + k_out * shortfall) / actual +
/// input / p_ref, the new shortfall x solves (k_out - 1) * x^2 + (target + S) * x - S * target = 0. Its usual
/// root (target + S - sqrt(R)) / (2 * (1 - k_out)), with R = (target - S)^2 + 4 * k_out * target * S, needs a separate
/// case at k_out = 1 and loses precision next to it. Multiplying by the conjugate gives the equivalent
/// x = 2 * target * S / (target + S + sqrt(R)),
/// which holds for every k_out (at one it is target * S / (target + S)), divides by a sum of positive terms and
/// never subtracts nearly equal numbers. Everything is evaluated exactly on the attos, with the new shortfall
/// rounded down, so the output never exceeds the exact curve. Intermediate products are 384 bits wide.
pub fn calc_outgoing(
    input_amount: Decimal,
    target: Decimal,
    actual: Decimal,
    p_ref: Decimal,
    k_out: Decimal,
) -> Decimal {
    assert!(input_amount > ZERO, "Invalid input amount");
    assert!(target >= actual, "Invalid target reserves");
    assert!(actual > ZERO, "Invalid actual reserves");
    assert!(p_ref > ZERO, "Invalid reference price");
    assert!(k_out >= MIN_K, "Invalid k_out");

    let shortfall = target - actual;
    let (target_w, actual_w, shortfall_w) = (wide(target), wide(actual), wide(shortfall));

    // The scaled surplus S, rounded down
    let surplus = floor_div(shortfall_w * (actual_w * SCALE + wide(k_out) * shortfall_w), actual_w * SCALE)
        + floor_div(wide(input_amount) * SCALE, wide(p_ref));
    let surplus_w = wide(surplus);

    // sqrt(R) in attos is the square root of R * 10^36, rounded up along with R
    let difference = target_w - surplus_w;
    let r_scaled = difference * difference + ceil_wide(FOUR_WIDE * wide(k_out) * target_w * surplus_w, SCALE);
    let root = isqrt_up(r_scaled);
    let new_shortfall = floor_div(TWO_WIDE * target_w * surplus_w, target_w + surplus_w + root);

    // The output is the difference in shortfall. Mathematically it is positive; the floor at zero only absorbs the
    // last atto of rounding, which for a dust input can otherwise come out below the current shortfall.
    (new_shortfall - shortfall).max(ZERO)
}

/// The attos of `value`, widened so that products of several amounts cannot overflow.
fn wide(value: Decimal) -> I384 {
    I384::from(value.attos())
}

/// One, in attos.
const SCALE: I384 = I384::from_digits([1_000_000_000_000_000_000, 0, 0, 0, 0, 0]);
const TWO_WIDE: I384 = I384::from_digits([2, 0, 0, 0, 0, 0]);
const FOUR_WIDE: I384 = I384::from_digits([4, 0, 0, 0, 0, 0]);

/// The Decimal whose attos are `numerator / denominator`, rounded down. Both must be positive, or the numerator zero.
fn floor_div(numerator: I384, denominator: I384) -> Decimal {
    assert!(numerator >= I384::ZERO && denominator > I384::ZERO, "Invalid division");
    to_decimal(numerator / denominator)
}

/// The Decimal whose attos are `numerator / denominator`, rounded up. Both must be positive, or the numerator zero.
fn ceil_div(numerator: I384, denominator: I384) -> Decimal {
    to_decimal(ceil_wide(numerator, denominator))
}

/// `numerator / denominator`, rounded up, for a non-negative numerator and a positive denominator.
fn ceil_wide(numerator: I384, denominator: I384) -> I384 {
    assert!(numerator >= I384::ZERO && denominator > I384::ZERO, "Invalid division");
    let quotient = numerator / denominator;
    if quotient * denominator < numerator { quotient + I384::ONE } else { quotient }
}

/// The integer square root of a non-negative `value`, rounded up.
fn isqrt_up(value: I384) -> I384 {
    assert!(value >= I384::ZERO, "Negative radicand");
    let root = value.sqrt();
    if root * root < value { root + I384::ONE } else { root }
}

/// The square root of a non-negative `value`, rounded up to the next atto.
fn sqrt_up(value: Decimal) -> Decimal {
    to_decimal(isqrt_up(wide(value) * SCALE))
}

/// `a * b` for non-negative `a` and `b`, rounded up to the next atto.
fn mul_up(a: Decimal, b: Decimal) -> Decimal {
    ceil_div(wide(a) * wide(b), SCALE)
}

fn to_decimal(attos: I384) -> Decimal {
    Decimal::from_attos(I192::try_from(attos).expect("Overflow"))
}
