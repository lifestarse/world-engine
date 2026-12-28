//! Whole numbers of 192 bits: the ledger. Nothing here rounds but the way in from f64 and the way out.
use crate::book::Grain;
use crate::error::{LawsError, Result};

/// An amount in grains of its store ([`Grain`]), from -(2^191 - 1) to 2^191 - 1. Two's complement; the order of the
/// fields makes the derived order the numeric one. No operation wraps: what does not fit is None.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Grains {
    hi: i64,
    mid: u64,
    lo: u64,
}

/// The largest power of ten in 64 bits: a text is made of parts of 19 digits.
const PART: u128 = 10_000_000_000_000_000_000;

/// One unit is 2 to this power in grains.
fn bits(grain: Grain) -> i32 {
    match grain {
        Grain::Mass => 100,
        Grain::Fine => 64,
    }
}

/// `x` times 2^by, the lowest limb first. What goes over the top is lost; the callers make sure that nothing does.
fn shifted(x: [u64; 3], by: u32) -> [u64; 3] {
    let [a, b, c] = match by / 64 {
        0 => x,
        1 => [0, x[0], x[1]],
        2 => [0, 0, x[0]],
        _ => [0; 3],
    };
    match by % 64 {
        0 => [a, b, c],
        r => [
            a << r,
            (b << r) | (a >> (64 - r)),
            (c << r) | (b >> (64 - r)),
        ],
    }
}

/// `x` / 2^by, rounded half to even, for by above 0. `x` is at most 2^63 if by is above 63.
fn half_even(x: u64, by: u32) -> u64 {
    if by > 63 {
        return 0;
    }
    let whole = x >> by;
    let rest = x & ((1u64 << by) - 1);
    let half = 1u64 << (by - 1);
    whole + u64::from(rest > half || (rest == half && whole & 1 == 1))
}

impl Grains {
    pub const ZERO: Grains = Grains {
        hi: 0,
        mid: 0,
        lo: 0,
    };

    pub fn is_zero(self) -> bool {
        self == Grains::ZERO
    }
    pub fn is_negative(self) -> bool {
        self.hi < 0
    }

    /// `round(Fr(x)*gr)` of kernel.py: the exact product of `x` and the grains of one unit, rounded half to even. Both
    /// grains are powers of two, so this is a shift of the mantissa. None: not finite, or more than fits.
    pub fn from_amount(x: f64, grain: Grain) -> Option<Grains> {
        if !x.is_finite() {
            return None;
        }
        let raw = x.to_bits();
        let fraction = raw & ((1u64 << 52) - 1);
        // |x| = mantissa x 2^power, exactly.
        let (mantissa, power) = match ((raw >> 52) & 0x7ff) as i32 {
            0 => (fraction, -1074),
            e => (fraction | (1u64 << 52), e - 1075),
        };
        if mantissa == 0 {
            return Some(Grains::ZERO);
        }
        let shift = power + bits(grain);
        let by = shift.unsigned_abs();
        let limbs = if shift < 0 {
            [half_even(mantissa, by), 0, 0]
        } else if by + (64 - mantissa.leading_zeros()) > 191 {
            return None;
        } else {
            shifted([mantissa, 0, 0], by)
        };
        Grains::signed(x < 0.0, limbs)
    }

    /// The nearest f64, half to even: the correctly rounded quotient, as `int/int` of Python gives it.
    pub fn amount(self, grain: Grain) -> f64 {
        let (negative, limbs) = self.split();
        let zeros = match limbs {
            [0, 0, 0] => return 0.0,
            [lo, 0, 0] => 128 + lo.leading_zeros(),
            [_, mid, 0] => 64 + mid.leading_zeros(),
            [_, _, hi] => hi.leading_zeros(),
        };
        // The highest bit goes to the very top; 53 bits of the top limb stay. All that lies below that limb only
        // matters as "more than nothing", which its lowest bit can say: that bit is far below the half.
        let [lo, mid, top] = shifted(limbs, zeros);
        let mantissa = half_even(top | u64::from((lo | mid) != 0), 11);
        // From 2^-100 to 2^127: never too small or too large for a normal f64, so nothing is rounded twice.
        let power = 139 - zeros as i32 - bits(grain);
        let x = mantissa as f64 * we_core::math::powi(2.0, power);
        if negative {
            -x
        } else {
            x
        }
    }

    /// Its sign and its size, the lowest limb first. The size is below 2^191.
    fn split(self) -> (bool, [u64; 3]) {
        let negative = self.is_negative();
        let size = if negative { self.negated() } else { self };
        (negative, [size.lo, size.mid, size.hi as u64])
    }

    /// The way back from [`Grains::split`]. None: 2^191 or more.
    fn signed(negative: bool, [lo, mid, hi]: [u64; 3]) -> Option<Grains> {
        let hi = i64::try_from(hi).ok()?;
        let size = Grains { hi, mid, lo };
        Some(if negative { size.negated() } else { size })
    }

    pub fn plus(self, o: Grains) -> Option<Grains> {
        let (lo, over) = self.lo.overflowing_add(o.lo);
        let mid = u128::from(self.mid) + u128::from(o.mid) + u128::from(over);
        let hi = i128::from(self.hi) + i128::from(o.hi) + i128::from(mid >> 64 != 0);
        let sum = Grains {
            hi: i64::try_from(hi).ok()?,
            mid: mid as u64,
            lo,
        };
        // -2^191 has no number on the other side of 0.
        let lowest = Grains {
            hi: i64::MIN,
            mid: 0,
            lo: 0,
        };
        (sum != lowest).then_some(sum)
    }
    pub fn minus(self, o: Grains) -> Option<Grains> {
        self.plus(o.negated())
    }
    /// Never fails: the range is the same on both sides of 0.
    pub fn negated(self) -> Grains {
        let (lo, over) = (!self.lo).overflowing_add(1);
        let (mid, over) = (!self.mid).overflowing_add(u64::from(over));
        // Only -2^191 could go over here, and that is no value.
        let hi = (!self.hi).wrapping_add(i64::from(over));
        Grains { hi, mid, lo }
    }
    /// Times a whole number.
    pub fn times(self, n: i64) -> Option<Grains> {
        let (negative, mut limbs) = self.split();
        let by = u128::from(n.unsigned_abs());
        let mut carry = 0u128;
        for limb in &mut limbs {
            let x = u128::from(*limb) * by + carry;
            *limb = x as u64;
            carry = x >> 64;
        }
        if carry != 0 {
            return None;
        }
        Grains::signed(negative != (n < 0), limbs)
    }

    /// This share of it, rounded once, half to even: the product is worked out exactly. None: the share is not in 0..=1.
    pub fn part(self, share: f64) -> Option<Grains> {
        if !(0.0..=1.0).contains(&share) {
            return None;
        }
        if share == 1.0 {
            return Some(self);
        }
        let raw = share.to_bits();
        let fraction = raw & ((1u64 << 52) - 1);
        // share = mantissa / 2^by, exactly. Below 1 it is by 53 or more.
        let (mantissa, by) = match ((raw >> 52) & 0x7ff) as u32 {
            0 => (fraction, 1074),
            e => (fraction | (1u64 << 52), 1075 - e),
        };
        // The product is below 2^244, so with more than this less than half a grain is left.
        if by > 245 {
            return Some(Grains::ZERO);
        }
        let (negative, [lo, mid, hi]) = self.split();
        let mut product = [lo, mid, hi, 0];
        let mut carry = 0u128;
        for limb in &mut product {
            let x = u128::from(*limb) * u128::from(mantissa) + carry;
            *limb = x as u64;
            carry = x >> 64;
        }
        let limb = |i: u32| product.get(i as usize).copied().unwrap_or(0);
        let (skip, off) = (by / 64, by % 64);
        let whole = [0, 1, 2].map(|i| match off {
            0 => limb(skip + i),
            _ => (limb(skip + i) >> off) | (limb(skip + i + 1) << (64 - off)),
        });
        let (at, bit) = ((by - 1) / 64, (by - 1) % 64);
        let half = (limb(at) >> bit) & 1 == 1;
        let more = limb(at) & ((1u64 << bit) - 1) != 0 || (0..at).any(|i| limb(i) != 0);
        let up = half && (more || whole[0] & 1 == 1);
        let size = Grains::signed(false, whole)?.plus(Grains {
            hi: 0,
            mid: 0,
            lo: u64::from(up),
        })?;
        Some(if negative { size.negated() } else { size })
    }

    /// As [`Grains::from_amount`]; what does not fit is [`LawsError::Ledger`] with the name of the store.
    pub fn of(store: &str, x: f64, grain: Grain) -> Result<Grains> {
        Grains::from_amount(x, grain).ok_or_else(|| LawsError::Ledger {
            store: store.to_string(),
            amount: x,
            most: grain.most(),
        })
    }

    /// As [`Grains::plus`], with the same error.
    pub fn add_to(self, store: &str, x: Grains, grain: Grain) -> Result<Grains> {
        self.plus(x).ok_or_else(|| LawsError::Ledger {
            store: store.to_string(),
            amount: self.amount(grain) + x.amount(grain),
            most: grain.most(),
        })
    }
}

/// Decimal digits, with `-` if negative: the form in a save. `{:+}` writes a `+` before all others, as in "+0 grains".
impl std::fmt::Display for Grains {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (negative, mut limbs) = self.split();
        let mut digits = String::new();
        loop {
            // Divides by the part; what is left over are its digits.
            let mut rest = 0u128;
            for limb in limbs.iter_mut().rev() {
                let x = (rest << 64) | u128::from(*limb);
                *limb = (x / PART) as u64;
                rest = x % PART;
            }
            if limbs == [0; 3] {
                digits.insert_str(0, &rest.to_string());
                return f.pad_integral(!negative, "", &digits);
            }
            digits.insert_str(0, &format!("{rest:019}"));
        }
    }
}

/// Reads what `Display` writes and nothing else: no blank, no `+`, no leading zero, no `-0`. An error is
/// [`LawsError::Save`].
impl std::str::FromStr for Grains {
    type Err = LawsError;
    fn from_str(text: &str) -> Result<Grains> {
        read(text).ok_or_else(|| {
            LawsError::Save(format!(
                "\"{text}\" is no whole number of grains below 2^191"
            ))
        })
    }
}

fn read(text: &str) -> Option<Grains> {
    let (negative, digits) = match text.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, text),
    };
    if digits.is_empty() || (digits.starts_with('0') && text != "0") {
        return None;
    }
    let mut size = Grains::ZERO;
    for c in digits.chars() {
        let digit = Grains {
            hi: 0,
            mid: 0,
            lo: u64::from(c.to_digit(10)?),
        };
        size = size.times(10)?.plus(digit)?;
    }
    Some(if negative { size.negated() } else { size })
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    const MOST: Grains = Grains {
        hi: i64::MAX,
        mid: u64::MAX,
        lo: u64::MAX,
    };
    const MOST_TEXT: &str = "3138550867693340381917894711603833208051177722232017256447";
    const ONE: Grains = Grains {
        hi: 0,
        mid: 0,
        lo: 1,
    };

    fn whole(n: i128) -> Grains {
        Grains {
            hi: if n < 0 { -1 } else { 0 },
            mid: (n >> 64) as u64,
            lo: n as u64,
        }
    }

    fn text(t: &str) -> Grains {
        t.parse().unwrap()
    }

    /// The numbers are `round(Fraction(x)*grains)` and `n/grains` of Python.
    #[test]
    fn the_way_in_is_the_exact_product_rounded_half_to_even() {
        let two = |n: i32| we_core::math::powi(2.0, n);
        for (x, mass, fine) in [
            (0.0, "0", "0"),
            (-0.0, "0", "0"),
            (
                1.0,
                "1267650600228229401496703205376",
                "18446744073709551616",
            ),
            (0.1, "126765060022822947186544738304", "1844674407370955264"),
            (
                -0.75,
                "-950737950171172051122527404032",
                "-13835058055282163712",
            ),
            (
                1.2345678901234567e20,
                "156500072693749861987250566545502067509479377731584",
                "2277375791072697931482261142016826015744",
            ),
            (5e-324, "0", "0"),
        ] {
            assert_eq!(
                Grains::from_amount(x, Grain::Mass).unwrap().to_string(),
                mass
            );
            assert_eq!(
                Grains::from_amount(x, Grain::Fine).unwrap().to_string(),
                fine
            );
        }
        for (grain, bits) in [(Grain::Mass, 100), (Grain::Fine, 64)] {
            assert_eq!(grain.per_unit(), two(bits));
            let half = two(-bits - 1);
            for (x, want) in [
                (half, 0),
                (half * 1.0000000000000002, 1),
                (half * 0.9999999999999999, 0),
                (3.0 * half, 2),
                (5.0 * half, 2),
                (-half * 1.0000000000000002, -1),
                (-3.0 * half, -2),
                (half / 2.0, 0),
            ] {
                assert_eq!(Grains::from_amount(x, grain), Some(whole(want)), "{x}");
            }
        }
    }

    #[test]
    fn the_way_out_is_the_nearest_number_half_to_even() {
        for (n, fine, mass) in [
            ("0", 0.0, 0.0),
            ("9007199254740993", 0.00048828125, 7.105427357601002e-15),
            (
                "9007199254740995",
                0.0004882812500000002,
                7.105427357601005e-15,
            ),
            ("18014398509481986", 0.0009765625, 1.4210854715202004e-14),
            (
                "18014398509481987",
                0.0009765625000000002,
                1.4210854715202007e-14,
            ),
            (
                "18014398509481990",
                0.0009765625000000004,
                1.421085471520201e-14,
            ),
            (
                "332306998946229005119439912489189376",
                1.8014398509481984e16,
                262144.0,
            ),
            (
                "332306998946229005119439912489189377",
                1.8014398509481988e16,
                262144.00000000006,
            ),
            (
                "340282366920938463463374607431768211456",
                1.8446744073709552e19,
                268435456.0,
            ),
            (
                "1569275433846670365183519219322409897273387866181332893696",
                8.507059173023462e37,
                1.2379400392853803e27,
            ),
            (
                "1569275433846670365183519219322409897273387866181332893697",
                8.507059173023463e37,
                1.2379400392853805e27,
            ),
            (
                "1569275433846670713632662946363396483768985876311981424640",
                8.507059173023465e37,
                1.2379400392853808e27,
            ),
            (MOST_TEXT, 1.7014118346046923e38, 2.4758800785707605e27),
        ] {
            let g = text(n);
            assert_eq!((g.amount(Grain::Fine), g.amount(Grain::Mass)), (fine, mass));
            let g = g.negated();
            assert_eq!(
                (g.amount(Grain::Fine), g.amount(Grain::Mass)),
                (-fine, -mass)
            );
        }
        assert!(Grains::ZERO.amount(Grain::Fine).is_sign_positive());
    }

    #[test]
    fn nothing_goes_over_the_border() {
        let least = MOST.negated();
        assert_eq!(MOST.to_string(), MOST_TEXT);
        assert_eq!(least.to_string(), format!("-{MOST_TEXT}"));
        assert_eq!((text(MOST_TEXT), least.negated()), (MOST, MOST));
        assert_eq!((MOST.plus(ONE), least.minus(ONE)), (None, None));
        assert_eq!((least.plus(least), MOST.plus(MOST)), (None, None));
        assert_eq!(MOST.minus(ONE).unwrap().plus(ONE), Some(MOST));
        assert_eq!(MOST.plus(least), Some(Grains::ZERO));
        assert_eq!((MOST.times(-1), least.times(-1)), (Some(least), Some(MOST)));
        assert_eq!((MOST.times(2), MOST.times(i64::MIN)), (None, None));
        assert_eq!(MOST.times(0), Some(Grains::ZERO));
        assert!(least < ONE.negated() && ONE.negated() < Grains::ZERO && ONE < MOST);
        for grain in [Grain::Mass, Grain::Fine] {
            let most = grain.most();
            let below = f64::from_bits(most.to_bits() - 1);
            for x in [most, -most, f64::MAX, f64::INFINITY, f64::NAN] {
                assert_eq!(Grains::from_amount(x, grain), None, "{x}");
            }
            for x in [below, -below] {
                assert_eq!(Grains::from_amount(x, grain).unwrap().amount(grain), x);
            }
        }
    }

    #[test]
    fn a_product_carries_through_all_words() {
        for (a, n, want) in [
            (
                "170141183460469231731687303715884105727",
                i64::MAX,
                "1569275433846670190788806172341447372284678185363269746689",
            ),
            (
                "-170141183460469231731687303715884105727",
                i64::MIN,
                "1569275433846670190958947355801916604016365489079153852416",
            ),
            ("18446744073709551615", -3, "-55340232221128654845"),
        ] {
            assert_eq!(text(a).times(n).unwrap().to_string(), want);
        }
    }

    #[test]
    fn too_much_is_an_error_with_the_name_of_the_store() {
        let want = "p.q.H: 1e+39 is more than the ledger can hold (1.7e+38)";
        let e = Grains::of("p.q.H", 1e39, Grain::Fine).unwrap_err();
        assert_eq!(e.to_string(), want);
        let e = MOST.add_to("p.q.H", ONE, Grain::Fine).unwrap_err();
        assert!(
            matches!(&e, LawsError::Ledger { store, .. } if store == "p.q.H"),
            "{e:?}"
        );
        assert_eq!(ONE.add_to("p.q.H", ONE, Grain::Fine), Ok(whole(2)));
    }

    #[test]
    fn only_the_written_form_is_read() {
        let over = "3138550867693340381917894711603833208051177722232017256448";
        for bad in [
            "", "-", "-0", "+1", "01", "-01", "00", " 1", "1 ", "1.0", "1e3", "--1", "1_0", "x",
            "\u{661}", over,
        ] {
            let e = bad.parse::<Grains>().unwrap_err();
            assert!(matches!(e, LawsError::Save(_)), "{bad}: {e:?}");
        }
        assert_eq!(
            "7x".parse::<Grains>().unwrap_err().to_string(),
            "the save cannot be read: \"7x\" is no whole number of grains below 2^191"
        );
        assert_eq!((text("0"), text("-1")), (Grains::ZERO, ONE.negated()));
        // Parts of the text that begin with zeros keep them.
        for t in [
            "10000000000000000000",
            "100000000000000000000000000000000000007",
        ] {
            assert_eq!(text(t).to_string(), t);
        }
        assert_eq!(format!("{:+} {:+}", Grains::ZERO, ONE.negated()), "+0 -1");
    }

    /// Any value that the ledger can hold.
    fn any_grains() -> impl Strategy<Value = Grains> {
        (any::<i64>(), any::<u64>(), any::<u64>(), 0u32..191).prop_map(|(hi, mid, lo, cut)| {
            // Shorter numbers as often as long ones.
            let size = [lo, mid, hi.unsigned_abs() & (u64::MAX >> 1)];
            let mask = shifted([1, 0, 0], 191 - cut);
            let mask = Grains::signed(false, mask).map_or(MOST, |m| m.minus(ONE).unwrap());
            let (_, m) = mask.split();
            Grains::signed(hi < 0, [size[0] & m[0], size[1] & m[1], size[2] & m[2]]).unwrap()
        })
    }

    /// Numbers of every size from far below a grain to the most.
    fn any_amount() -> impl Strategy<Value = f64> {
        (any::<bool>(), 0u64..1 << 52, 0u64..=1023 + 126).prop_map(|(negative, fraction, e)| {
            let x = f64::from_bits((e << 52) | fraction);
            if negative {
                -x
            } else {
                x
            }
        })
    }

    proptest! {
        #[test]
        fn sums_are_those_of_whole_numbers(a in any::<i128>(), b in any::<i128>()) {
            let (x, y) = (whole(a), whole(b));
            if let Some(c) = a.checked_add(b) {
                prop_assert_eq!(x.plus(y), Some(whole(c)));
            }
            if let Some(c) = a.checked_sub(b) {
                prop_assert_eq!(x.minus(y), Some(whole(c)));
            }
            if let Some(c) = a.checked_neg() {
                prop_assert_eq!(x.negated(), whole(c));
            }
            prop_assert_eq!(x.cmp(&y), a.cmp(&b));
            prop_assert_eq!(x.to_string(), a.to_string());
        }

        #[test]
        fn products_are_those_of_whole_numbers(a in any::<i64>(), n in any::<i64>()) {
            let want = whole(i128::from(a) * i128::from(n));
            prop_assert_eq!(whole(i128::from(a)).times(n), Some(want));
        }

        #[test]
        fn a_product_is_a_sum_of_products(a in any_grains(), b in any_grains(), n in any::<i32>()) {
            let n = i64::from(n);
            let parts = a.times(n).zip(b.times(n)).and_then(|(x, y)| x.plus(y));
            if let (Some(sum), Some(parts)) = (a.plus(b), parts) {
                prop_assert_eq!(sum.times(n), Some(parts));
            }
        }

        #[test]
        fn what_came_can_go(a in any_grains(), b in any_grains()) {
            prop_assert_eq!(a.negated().negated(), a);
            if let Some(sum) = a.plus(b) {
                prop_assert_eq!(sum.minus(b), Some(a));
                prop_assert_eq!(b.plus(a), Some(sum));
                prop_assert_eq!(sum > a, b > Grains::ZERO);
            }
        }

        #[test]
        fn a_text_gives_the_same_number(a in any_grains()) {
            prop_assert_eq!(a.to_string().parse::<Grains>(), Ok(a));
        }

        #[test]
        fn an_amount_comes_back_or_is_off_by_half_a_grain(x in any_amount()) {
            let (grain, fits) = (Grain::Fine, x.abs() < Grain::Fine.most());
            let g = Grains::from_amount(x, grain);
            prop_assert_eq!(g.is_some(), fits);
            let back = g.unwrap().amount(grain);
            // From 2^-12 on the last bit of x is a grain or more.
            if x.abs() >= 1.0 / 4096.0 {
                prop_assert_eq!(back, x);
            }
            prop_assert!((back - x).abs() <= 0.5 / grain.per_unit());
            prop_assert_eq!(Grains::from_amount(back, grain), g);
        }

        #[test]
        fn a_mass_comes_back_or_does_not_fit(x in any_amount()) {
            let grain = Grain::Mass;
            let g = Grains::from_amount(x, grain);
            prop_assert_eq!(g.is_some(), x.abs() < grain.most());
            if let Some(g) = g {
                let back = g.amount(grain);
                prop_assert!(back == x || (back - x).abs() <= 0.5 / grain.per_unit());
            }
        }

        #[test]
        fn the_way_out_keeps_the_order(a in any_grains(), b in any_grains()) {
            if a <= b {
                prop_assert!(a.amount(Grain::Fine) <= b.amount(Grain::Fine));
            }
        }
    }
}
