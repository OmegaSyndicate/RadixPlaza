use scrypto::prelude::*;
use crate::constants::*;

/// This function determines the target ratio of tokens in a liquidity pool at equilibrium by solving a quadratic
/// equation derived from parameters of the trading curve. 
///
/// ### Parameters
/// * `p0`: The initial token price. Must be a positive Decimal or the function will panic.
/// * `actual`: The current reserves of tokens. Must be a positive Decimal or the function will panic.
/// * `surplus`: The surplus of tokens. Must be a Decimal greater than or equal to ZERO or the function will panic.
/// * `k`: The pool's curvature rate. Must be a Decimal within the range of MIN_K and ONE inclusively, or the
///    function will panic.
///
/// ### Function equation
/// The function calculates the following equation: 
/// radicand = 1 + 4*k*surplus/(p0*actual),
/// num = 2*k - 1 + sqrt(radicand),
/// target_ratio = num/(2*k).
///
/// ### Returns
/// The function returns a `Decimal` value representing the target ratio of tokens at equilibrium state. 
///
/// ### Panics
/// The function can cause a panic if any of the input assertions fail. It may panic due to overflow from extreme
/// combinations of input parameters.
pub fn calc_target_ratio(p0: Decimal, actual: Decimal, surplus: Decimal, k: Decimal) -> Decimal {
    assert!(p0 > ZERO, "Invalid p0");
    assert!(actual > ZERO, "Invalid actual reserves");
    assert!(surplus >= ZERO, "Invalid surplus amount");
    assert!(k >= MIN_K, "Invalid k");

    let radicand = ONE + FOUR * k * surplus / p0 / actual;
    let num = TWO * k - ONE + radicand.checked_sqrt().unwrap();
    num / k / TWO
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
/// target = sqrt((p_spot + p0 * (k - 1)) / (p0 * k)) * actual.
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

    // Rounded up throughout: a higher target means a higher spot price on the outgoing curve, which favours the pool.
    let numerator = if k >= ONE { p_spot + mul_up(p0, k - ONE) } else { p_spot - p0 * (ONE - k) };
    let radicand = div_up(numerator, p0 * k);
    mul_up(sqrt_up(radicand), actual)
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
/// equilibrium. The function explicitly computes the integrated Dodo spot price curve both before and after the
/// input amount is added. The difference represents the amount of output tokens.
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
/// The output is calculated using these formulas:
/// surplus_before = (target - actual) * p0 * (1 + k_in * (target - actual) / actual),
/// surplus_after = (target - actual_after) * p0 * (1 + k_in * (target - actual_after) / actual_after),
/// The output amount is calculated as a difference between the `surplus_before` and `surplus_after`.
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

    // Calculate the expected surplus values
    let actual_after = actual + input_amount;
    let surplus_before = (target - actual) * p0 * (ONE + k_in * (target - actual) / actual);
    let surplus_after = (target - actual_after) * p0 * (ONE + k_in * (target - actual_after) / actual_after);

    // The difference is the output amount
    surplus_before - surplus_after
}

/// This function utilizes the provided `input_amount` to calculate a corresponding output amount by integrating
/// along the trading curve away from equilibrium. It explicitly solves the quadratic formula both prior and post
/// to the `input_amount` application. The difference between these two represents the corresponding output amount.
/// 
/// Arguments:
/// * `input_amount`: The amount to be traded.
/// * `target`: The amount of primary tokens to reach equilbrium. 
/// * `actual`: The actual amount of primary tokens.
/// * `p_ref`: The reference price (price at equilibrium).
/// * `k_out`: The liquidity concentration parameter. This value should be a Decimal in the range MIN_K to ONE
///    inclusively, otherwise, the function will panic. Lower values of k represent higher concentration. Note that
///    there are numeric issues close to ONE, so this value is restricted to either below 0.999, exactly ONE or
///    larger than 1.001 in the pair constructor.
/// 
/// Returns: A Decimal representing the computed output.
/// 
/// Panics: 
/// * If `input_amount` is less than or equal to zero.
/// * If `target` is less than `actual`.
/// * If `actual` is less than or equal to zero.
/// * If 'p_ref' is less than or equal to zero.
/// * If `k_out` is larger than one.
/// 
/// When `k` equals 1, a special solution is provided to avert a divide by zero situation.
/// Overflow: the products of `target`-sized amounts (`target * target` and `shortfall * (actual + k_out * shortfall)`)
/// must stay below Decimal's maximum of about 3e39, so `target` must stay below roughly 1e19 tokens. The price enters
/// only as `input_amount / p_ref`.
/// Note that for valid values of k_out, the square root in the calculation will always be defined.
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
    assert!(k_out >= MIN_K, "Invalid k_in");

    // Calculate current shortfall of tokens
    let shortfall = target - actual;

    // The surplus the curve holds at this shortfall, `shortfall * (actual + k_out * shortfall) / actual * p_ref`, plus
    // the input, all divided by `p_ref`. Multiplying before dividing, and never scaling by `p_ref` and back, keeps
    // the full 18 decimals: dividing first loses up to `(actual + k_out * shortfall)` attos, which near equilibrium
    // can exceed a small input and make the output negative.
    let scaled_new_surplus = shortfall * (actual + k_out * shortfall) / actual + input_amount / p_ref;

    // Special case for k_out equal to 1 (constant product)
    let new_shortfall = if k_out == ONE {
        scaled_new_surplus * target / (target + scaled_new_surplus)
    } else if k_out < ONE {
        // The root is subtracted, so it is rounded up (and its radicand with it) to keep the output from rounding in
        // the trader's favour. `4 * k_out - 2` is negative below one half, where truncating its product rounds up.
        let cross = FOUR * k_out - TWO;
        let cross_term = if cross >= ZERO {
            mul_up(mul_up(cross, target), scaled_new_surplus)
        } else {
            cross * target * scaled_new_surplus
        };
        let radicand = mul_up(target, target) + cross_term + mul_up(scaled_new_surplus, scaled_new_surplus);
        (target + scaled_new_surplus - sqrt_up(radicand)) / TWO / (ONE - k_out)
    } else {
        // Above one the numerator and `1 - k_out` are both negative, and truncation already rounds toward the pool
        (
            target + scaled_new_surplus -
            (
                target * target
                + (FOUR * k_out - TWO) * target * scaled_new_surplus
                + scaled_new_surplus * scaled_new_surplus
            ).checked_sqrt().unwrap()
        )
        / TWO
        / (ONE - k_out)
    };

    // The output is the difference in shortfall. Mathematically it is positive; the floor at zero only absorbs the
    // last atto of rounding, which for a dust input can otherwise come out below the current shortfall.
    (new_shortfall - shortfall).max(ZERO)
}

/// `a * b` for non-negative `a` and `b`, rounded up to the next atto instead of truncated. Like `Decimal`'s own
/// multiplication it works on the attos in 256 bits, so it overflows only if the result does.
fn mul_up(a: Decimal, b: Decimal) -> Decimal {
    assert!(a >= ZERO && b >= ZERO, "Negative factor");
    let product = I256::from(a.attos()) * I256::from(b.attos());
    ceil_to_decimal(product, I256::from(ONE.attos()))
}

/// `a / b` for non-negative `a` and positive `b`, rounded up to the next atto instead of truncated.
fn div_up(a: Decimal, b: Decimal) -> Decimal {
    assert!(a >= ZERO && b > ZERO, "Invalid division");
    let scaled = I256::from(a.attos()) * I256::from(ONE.attos());
    ceil_to_decimal(scaled, I256::from(b.attos()))
}

/// The square root of a non-negative `a`, rounded up to the next atto instead of truncated.
fn sqrt_up(a: Decimal) -> Decimal {
    assert!(a >= ZERO, "Negative radicand");
    let scaled = I256::from(a.attos()) * I256::from(ONE.attos());
    let root = scaled.sqrt();
    let root = if root * root < scaled { root + I256::ONE } else { root };
    Decimal::from_attos(I192::try_from(root).expect("Overflow"))
}

/// `numerator / denominator` in attos, rounded up, for a non-negative numerator and a positive denominator.
fn ceil_to_decimal(numerator: I256, denominator: I256) -> Decimal {
    let quotient = numerator / denominator;
    let quotient = if quotient * denominator < numerator { quotient + I256::ONE } else { quotient };
    Decimal::from_attos(I192::try_from(quotient).expect("Overflow"))
}
