use defiplaza::pair::plazapair_test::*;
use defiplaza::types::*;
use scrypto_test::prelude::*;
use std::sync::OnceLock;

const ZERO: Decimal = Decimal::zero();
const ONE: Decimal = Decimal::one();

// Tests for the anchoring of the outgoing curve in `PlazaPair`: the outgoing (k_out) curve is fitted through the
// filtered spot price by solving for a virtual target at the filtered reference price, while the real target is
// kept in state so that the reference price keeps drifting with the market.
//
// * Reference values come from an independent high precision model of the curve math (Python, 40 digits).
// * The fuzz tests drive the pair through long pseudo-random trade sequences over a range of configs and check
//   that `quote` is a faithful preview of `swap`, that the state invariants hold and that no round trip is
//   profitable.

// The package is compiled once per test binary and published into every fresh environment.
fn package_code() -> &'static (Vec<u8>, PackageDefinition) {
    static CODE: OnceLock<(Vec<u8>, PackageDefinition)> = OnceLock::new();
    CODE.get_or_init(|| PackageFactory::compile(this_package!(), CompileProfile::Fast))
}

struct Ctx {
    env: DefaultTestEnvironment,
    pair: PlazaPair,
    base: Bucket,
    quote: Bucket,
    base_address: ResourceAddress,
    fee: Decimal,
    now: i64,
}

impl Ctx {
    fn new(k_in: Decimal, k_out: Decimal, fee: Decimal, decay_factor: Decimal) -> Result<Self, RuntimeError> {
        // A test environment is a single transaction: lift its limits, such as the number of events, so that long
        // trade sequences fit
        let mut env = DefaultTestEnvironment::new();
        env.disable_limits_module();
        let (code, definition) = package_code().clone();
        let package = PackageFactory::publish_advanced(
            OwnerRole::None, definition, code, Default::default(), None, &mut env,
        )?;

        let base: Bucket = ResourceBuilder::new_fungible(OwnerRole::None)
            .divisibility(18)
            .mint_initial_supply(dec!("1000000000"), &mut env)?.into();
        let quote: Bucket = ResourceBuilder::new_fungible(OwnerRole::None)
            .divisibility(18)
            .mint_initial_supply(dec!("1000000000"), &mut env)?.into();
        let base_address = base.resource_address(&mut env)?;
        let quote_address = quote.resource_address(&mut env)?;

        // Work on whole minutes so that the filter decay is exactly predictable
        let now = (env.get_current_time().seconds_since_unix_epoch / 60 + 1) * 60;
        env.set_current_time(Instant::new(now));

        let config = PairConfig { k_in, k_out, fee, decay_factor };
        let mut pair = PlazaPair::instantiate_pair(
            OwnerRole::None, base_address, quote_address, config, dec!(1), package, &mut env,
        )?;
        let _ = pair.add_liquidity(base.take(dec!(1000), &mut env)?, None, &mut env)?;
        let _ = pair.add_liquidity(quote.take(dec!(1000), &mut env)?, None, &mut env)?;

        Ok(Ctx { env, pair, base, quote, base_address, fee, now })
    }

    fn advance(&mut self, seconds: i64) {
        self.now += seconds;
        self.env.set_current_time(Instant::new(self.now));
    }

    fn state(&mut self) -> Result<PairState, RuntimeError> {
        self.pair.get_state(&mut self.env)
    }

    /// Swaps `amount` of quote (`input_is_quote`) or base tokens. Checks that the swap does exactly what `quote`
    /// previewed, returns the output to the stash and returns the output amount and the untraded remainder.
    fn swap(&mut self, amount: Decimal, input_is_quote: bool) -> Result<(Decimal, Decimal), RuntimeError> {
        let (q_out, q_rem, _fee, _alloc, q_state) = self.pair.quote(amount, input_is_quote, &mut self.env)?;
        let input = match input_is_quote {
            true => self.quote.take(amount, &mut self.env)?,
            false => self.base.take(amount, &mut self.env)?,
        };
        let (output, remainder) = self.pair.swap(input, &mut self.env)?;
        let out = output.amount(&mut self.env)?;
        let rem = match remainder {
            Some(r) => { let a = r.amount(&mut self.env)?; self.put(r)?; a }
            None => ZERO,
        };
        let out_is_base = output.resource_address(&mut self.env)? == self.base_address;
        assert!(out_is_base == input_is_quote, "Output in the wrong token");
        self.put(output)?;

        assert!(out == q_out, "swap output {} differs from quote {}", out, q_out);
        assert!(rem == q_rem, "swap remainder {} differs from quote {}", rem, q_rem);
        // The fee is donated to the output pool after the quoted state is written, which lowers the target ratio
        // when the output token is in shortage. Without a fee the state must match exactly.
        let s = self.state()?;
        assert!(
            s.p0 == q_state.p0 && s.shortage == q_state.shortage && s.last_outgoing == q_state.last_outgoing
                && s.last_out_spot == q_state.last_out_spot,
            "State after swap differs from quoted state"
        );
        assert!(
            s.target_ratio == q_state.target_ratio || (self.fee > ZERO && s.target_ratio <= q_state.target_ratio),
            "Target ratio after swap {} differs from quoted {}", s.target_ratio, q_state.target_ratio
        );
        Ok((out, rem))
    }

    fn put(&mut self, bucket: Bucket) -> Result<(), RuntimeError> {
        match bucket.resource_address(&mut self.env)? == self.base_address {
            true => self.base.put(bucket, &mut self.env),
            false => self.quote.put(bucket, &mut self.env),
        }
    }

    /// Checks the state invariants. The last one is specific to anchoring at the filtered reference price: the last
    /// outgoing spot price lies on a k_out curve anchored at the stored p0, so it is never on the near side of it.
    fn check_invariants(&mut self, context: &str) -> Result<PairState, RuntimeError> {
        let s = self.state()?;
        assert!(s.p0 > ZERO, "{}: p0 not positive: {}", context, s.p0);
        assert!(s.target_ratio >= ONE, "{}: target ratio below one: {}", context, s.target_ratio);
        match s.shortage {
            Shortage::Equilibrium => {
                assert!(s.target_ratio == ONE, "{}: target ratio {} at equilibrium", context, s.target_ratio);
                assert!(s.last_out_spot == s.p0, "{}: spot {} != p0 {} at equilibrium", context, s.last_out_spot, s.p0);
            }
            Shortage::BaseShortage => assert!(
                s.last_out_spot >= s.p0,
                "{}: base shortage with last spot {} below p0 {}", context, s.last_out_spot, s.p0
            ),
            Shortage::QuoteShortage => assert!(
                s.last_out_spot <= s.p0,
                "{}: quote shortage with last spot {} above p0 {}", context, s.last_out_spot, s.p0
            ),
        }
        Ok(s)
    }
}

fn assert_close(actual: Decimal, expected: Decimal, what: &str) {
    let tolerance = dec!("0.000000000001") * expected.checked_abs().unwrap().max(ONE);
    assert!(
        (actual - expected).checked_abs().unwrap() <= tolerance,
        "{}: got {}, expected {}", what, actual, expected
    );
}

// Default config of the pair
fn default_ctx(decay_factor: Decimal) -> Result<Ctx, RuntimeError> {
    Ctx::new(dec!(1), dec!(2), dec!(0), decay_factor)
}

// ------------------------------------------------------------------------------------------------------------------
// Reference values (k_in = 1, k_out = 2, no fee, 1000/1000 liquidity at p0 = 1)
// ------------------------------------------------------------------------------------------------------------------

// (output, p0, target_ratio, last_out_spot) after each of 10 buys of 25, a full minute or more apart.
const SUSTAINED: [(&str, &str, &str, &str); 10] = [
    ("23.835948823123360", "1.000000000000000", "1.024417974411562", "1.098864372594974"),
    ("22.253920520900273", "1.023835948823123", "1.048316783586656", "1.173490709985900"),
    ("21.073532891316402", "1.034837095692123", "1.071999107235161", "1.236499988961159"),
    ("20.059701636405257", "1.041679582984802", "1.095557966291348", "1.296561242156300"),
    ("19.151411920909477", "1.046485226517989", "1.119037021294228", "1.355790078969208"),
    ("18.322010097214330", "1.050093480506647", "1.142460905935099", "1.415021376981914"),
    ("17.556546819573755", "1.052920441684788", "1.165845039117529", "1.474667755142845"),
    ("16.845293960386723", "1.055201897694287", "1.189199735574020", "1.534962258178805"),
    ("16.181281105743186", "1.057083929812126", "1.212532220531251", "1.596048734220199"),
    ("15.559176868555903", "1.058663008543290", "1.235847727815410", "1.658021787737768"),
];

fn sustained_pressure(input_is_quote: bool) -> Result<(), RuntimeError> {
    let mut ctx = default_ctx(dec!(0))?;
    for (i, (out, p0, ratio, spot)) in SUSTAINED.iter().enumerate() {
        ctx.advance(3600);
        let (output, remainder) = ctx.swap(dec!(25), input_is_quote)?;
        let s = ctx.check_invariants("sustained")?;
        let what = |name: &str| format!("buy {} {}", i + 1, name);

        assert!(remainder == ZERO, "Unexpected remainder");
        assert_close(output, Decimal::try_from(*out).unwrap(), &what("output"));
        assert_close(s.target_ratio, Decimal::try_from(*ratio).unwrap(), &what("target ratio"));
        // By symmetry the quote side mirrors the base side with prices inverted
        let (p0, spot) = (Decimal::try_from(*p0).unwrap(), Decimal::try_from(*spot).unwrap());
        match input_is_quote {
            true => {
                assert!(s.shortage == Shortage::BaseShortage, "Wrong shortage");
                assert_close(s.p0, p0, &what("p0"));
                assert_close(s.last_out_spot, spot, &what("last spot"));
            }
            false => {
                assert!(s.shortage == Shortage::QuoteShortage, "Wrong shortage");
                assert_close(s.p0, ONE / p0, &what("p0"));
                assert_close(s.last_out_spot, ONE / spot, &what("last spot"));
            }
        }
    }
    Ok(())
}

#[test]
fn matches_reference_under_sustained_buying_of_base() -> Result<(), RuntimeError> {
    sustained_pressure(true)
}

#[test]
fn matches_reference_under_sustained_buying_of_quote() -> Result<(), RuntimeError> {
    sustained_pressure(false)
}

#[test]
fn reference_price_drifts_with_sustained_buying() -> Result<(), RuntimeError> {
    let mut ctx = default_ctx(dec!("0.9"))?;
    let mut last_p0 = ctx.state()?.p0;
    for i in 0..30 {
        ctx.advance(3600);
        ctx.swap(dec!(25), true)?;
        let p0 = ctx.check_invariants("drift")?.p0;
        // The first buy starts at equilibrium and only sets up the shortage, after that p0 must rise every time
        if i > 0 {
            assert!(p0 > last_p0, "p0 did not rise on buy {}: {} -> {}", i + 1, last_p0, p0);
        }
        last_p0 = p0;
    }
    assert!(last_p0 > dec!("1.06"), "p0 drifted too little: {}", last_p0);
    Ok(())
}

#[test]
fn matches_reference_with_partially_decayed_filter() -> Result<(), RuntimeError> {
    // Second buy two minutes after the first with decay factor 0.5: the filter weight of the old values is 0.25
    let mut ctx = default_ctx(dec!("0.5"))?;
    ctx.advance(3600);
    let (out1, _) = ctx.swap(dec!(300), true)?;
    ctx.advance(120);
    let (out2, _) = ctx.swap(dec!(100), true)?;
    let s = ctx.check_invariants("partial decay")?;

    assert_close(out1, dec!(200), "first output");
    assert_close(out2, dec!("46.948607566486801"), "second output");
    assert_close(s.p0, dec!("1.15"), "p0");
    assert_close(s.target_ratio, dec!("1.327930616751751"), "target ratio");
    assert_close(s.last_out_spot, dec!("2.334477852463611"), "last spot");
    Ok(())
}

#[test]
fn matches_reference_after_incoming_trade() -> Result<(), RuntimeError> {
    let mut ctx = default_ctx(dec!(0))?;
    ctx.advance(3600);
    let (out1, _) = ctx.swap(dec!(300), true)?;
    ctx.advance(3600);
    let (back, _) = ctx.swap(dec!(100), false)?;
    ctx.advance(3600);
    let (out2, _) = ctx.swap(dec!(50), true)?;
    let s = ctx.check_invariants("incoming then outgoing")?;

    assert_close(out1, dec!(200), "first output");
    assert_close(back, dec!("166.666666666666667"), "incoming output");
    assert_close(out2, dec!("31.660575574790991"), "second output");
    assert_close(s.p0, dec!("1.2"), "p0");
    assert_close(s.target_ratio, dec!("1.151623399642303"), "target ratio");
    assert_close(s.last_out_spot, dec!("1.680585579399228"), "last spot");
    Ok(())
}

// ------------------------------------------------------------------------------------------------------------------
// Structural properties
// ------------------------------------------------------------------------------------------------------------------

const CONFIGS: [(&str, &str); 5] = [("1", "2"), ("0.5", "1"), ("0.1", "0.5"), ("1.5", "4"), ("0.001", "0.002")];

fn config(i: usize) -> (Decimal, Decimal) {
    (Decimal::try_from(CONFIGS[i].0).unwrap(), Decimal::try_from(CONFIGS[i].1).unwrap())
}

/// Within the same minute the filter does not move, so a trade split in two must land on the same curve as the
/// whole trade: the virtual target recovered from the stored spot price must be the one the first part used.
#[test]
fn split_outgoing_trade_equals_single_trade_within_a_minute() -> Result<(), RuntimeError> {
    for i in 0..CONFIGS.len() {
        let (k_in, k_out) = config(i);
        for input_is_quote in [true, false] {
            let mut results = vec![];
            for split in [false, true] {
                // Start from a shortage whose filter has partly decayed, so p_ref and the spot are not round
                let mut ctx = Ctx::new(k_in, k_out, dec!(0), dec!("0.9"))?;
                ctx.advance(3600);
                ctx.swap(dec!(300), input_is_quote)?;
                ctx.advance(180);
                ctx.swap(dec!(100), !input_is_quote)?;
                ctx.advance(240);
                let total = match split {
                    false => ctx.swap(dec!(150), input_is_quote)?.0,
                    true => ctx.swap(dec!(40), input_is_quote)?.0 + ctx.swap(dec!(110), input_is_quote)?.0,
                };
                let s = ctx.check_invariants("split")?;
                results.push((total, s));
            }
            let ((single, s1), (split, s2)) = (results[0], results[1]);
            let what = format!("config {:?} quote input {}", CONFIGS[i], input_is_quote);
            assert_close(split, single, &format!("{} total output", what));
            assert_close(s2.p0, s1.p0, &format!("{} p0", what));
            assert_close(s2.target_ratio, s1.target_ratio, &format!("{} target ratio", what));
            assert_close(s2.last_out_spot, s1.last_out_spot, &format!("{} last spot", what));
            // Rounding favours the pool on every part of the split
            assert!(split <= single, "{}: splitting gained {} over {}", what, split, single);
        }
    }
    Ok(())
}

/// Right after a trade crosses equilibrium, the filtered spot price blends p_ref with itself, which can round to
/// an atto below p_ref. This exercises that path with many non-round reference prices and partial filter decay.
#[test]
fn crossing_equilibrium_with_partial_decay() -> Result<(), RuntimeError> {
    let amounts = [dec!("123.456789"), dec!("333.333333333333333333"), dec!("777.7"), dec!("71.0000001")];
    for i in 0..CONFIGS.len() {
        let (k_in, k_out) = config(i);
        let mut ctx = Ctx::new(k_in, k_out, dec!(0), dec!("0.9"))?;
        let mut input_is_quote = true;
        for (j, amount) in amounts.iter().cycle().take(24).enumerate() {
            ctx.advance(60 * (1 + j as i64 % 5));
            // Push into a shortage, then cross back with more than the shortfall (which is below the target)
            ctx.swap(*amount, input_is_quote)?;
            ctx.advance(60 * (1 + j as i64 % 3));
            let before = ctx.state()?.shortage;
            ctx.swap(*amount * dec!(4) + dec!(3000), !input_is_quote)?;
            let s = ctx.check_invariants("crossing")?;
            assert!(before != Shortage::Equilibrium, "Setup did not create a shortage");
            assert!(s.shortage != before, "Trade did not cross equilibrium: config {:?} iteration {} amount {} state {:?} ratio {} p0 {}", CONFIGS[i], j, amount, before as u8, s.target_ratio, s.p0);
            input_is_quote = !input_is_quote;
        }
    }
    Ok(())
}

#[test]
fn stays_functional_far_out_of_balance() -> Result<(), RuntimeError> {
    for i in 0..CONFIGS.len() {
        let (k_in, k_out) = config(i);
        let mut ctx = Ctx::new(k_in, k_out, dec!("0.003"), dec!("0.99"))?;
        // Drive the base pool deep into shortage
        for _ in 0..20 {
            ctx.advance(600);
            ctx.swap(dec!(50000), true)?;
            ctx.check_invariants("deep shortage")?;
        }
        let s = ctx.state()?;
        assert!(s.shortage == Shortage::BaseShortage, "Expected a base shortage");
        assert!(s.target_ratio > dec!(10), "Pool not far out of balance: ratio {}", s.target_ratio);

        // Small trades both ways while far out of balance
        for j in 0..20 {
            ctx.advance(60 * (j % 4));
            ctx.swap(dec!("0.01"), j % 2 == 0)?;
            ctx.check_invariants("small trades")?;
        }

        // And all the way back through equilibrium into the other shortage
        ctx.advance(3600);
        ctx.swap(dec!(5000), false)?;
        let s = ctx.check_invariants("back")?;
        assert!(s.shortage == Shortage::QuoteShortage, "Did not cross back over equilibrium");
    }
    Ok(())
}

// ------------------------------------------------------------------------------------------------------------------
// Fuzzing
// ------------------------------------------------------------------------------------------------------------------

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn pick<T: Copy>(&mut self, items: &[T]) -> T {
        items[(self.next() % items.len() as u64) as usize]
    }
}

const SIZES: [&str; 10] = ["0.000001", "0.0137", "1", "3.3", "27.5", "99.9999", "250", "613.37", "1500", "12000"];
const GAPS: [i64; 6] = [0, 0, 60, 180, 1200, 86400];

/// Runs `steps` pseudo-random trades, checking after each one that the swap matched its quote and that the state
/// invariants hold. Every fourth trade is immediately reversed; that round trip may not gain more than
/// `max_round_trip_gain`. For low `k` the spread of a tiny round trip drops below the truncation error of the curve
/// math, which then shows as gains of a few thousand attos at most (with either way of anchoring the outgoing curve).
fn fuzz(seed: u64, k_in: Decimal, k_out: Decimal, fee: Decimal, decay_factor: Decimal, steps: usize,
    max_round_trip_gain: Decimal) -> Result<(), RuntimeError>
{
    let mut rng = Rng(seed);
    let mut ctx = Ctx::new(k_in, k_out, fee, decay_factor)?;
    let mut shortages = [0usize; 3];
    for step in 0..steps {
        let context = format!("seed {} k_in {} k_out {} decay {} step {}", seed, k_in, k_out, decay_factor, step);
        ctx.advance(rng.pick(&GAPS));
        let input_is_quote = rng.next() % 2 == 0;
        let amount = Decimal::try_from(rng.pick(&SIZES)).unwrap();
        let (output, _) = ctx.swap(amount, input_is_quote)?;
        let s = ctx.check_invariants(&context)?;
        shortages[s.shortage as usize] += 1;

        // Now and then, immediately trade the output back. That must not return more than went in.
        if rng.next() % 4 == 0 && output > ZERO {
            let (back, remainder) = ctx.swap(output, !input_is_quote)?;
            ctx.check_invariants(&format!("{} (round trip)", context))?;
            assert!(
                back + remainder <= amount + max_round_trip_gain,
                "{}: round trip of {} returned {} (+{} untraded)", context, amount, back, remainder
            );
        }
    }
    // Make sure the sequence actually visited both shortages
    assert!(shortages[0] > 0 && shortages[2] > 0, "Fuzz run did not visit both shortages: {:?}", shortages);
    Ok(())
}

#[test]
fn fuzz_default_config() -> Result<(), RuntimeError> {
    for (seed, decay) in [(1, "0"), (2, "0.5"), (3, "0.9"), (4, "0.999")] {
        fuzz(seed, dec!(1), dec!(2), dec!(0), Decimal::try_from(decay).unwrap(), 150, ZERO)?;
    }
    Ok(())
}

#[test]
fn fuzz_default_config_with_fee() -> Result<(), RuntimeError> {
    for (seed, decay) in [(5, "0.9"), (6, "0.99")] {
        fuzz(seed, dec!(1), dec!(2), dec!("0.003"), Decimal::try_from(decay).unwrap(), 150, ZERO)?;
    }
    Ok(())
}

#[test]
fn fuzz_other_configs() -> Result<(), RuntimeError> {
    for i in 1..CONFIGS.len() {
        let (k_in, k_out) = config(i);
        for (seed, decay) in [(10 + i as u64, "0.9"), (20 + i as u64, "0.5")] {
            let max_gain = if k_in < dec!("0.5") { dec!("0.0000000000001") } else { ZERO };
            fuzz(seed, k_in, k_out, dec!(0), Decimal::try_from(decay).unwrap(), 120, max_gain)?;
        }
    }
    Ok(())
}
