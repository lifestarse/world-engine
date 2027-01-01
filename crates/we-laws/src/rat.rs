//! Small exact fractions: the exponents of units (`s m^-1/3`).
use crate::error::{LawsError, Result};

/// A reduced fraction with a positive denominator. Too large a number is an error, never a wrong exponent.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Rat {
    num: i32,
    den: i32,
}

/// The largest denominator that a decimal exponent is turned into (`limit_denominator(1000)` of lang.py).
const MAX_DEN: i32 = 1000;

impl Rat {
    pub const ZERO: Rat = Rat { num: 0, den: 1 };
    pub const ONE: Rat = Rat { num: 1, den: 1 };

    pub fn new(num: i64, den: i64) -> Result<Rat> {
        Rat::reduced(i128::from(num), i128::from(den))
    }

    fn reduced(num: i128, den: i128) -> Result<Rat> {
        if den == 0 {
            return Err(LawsError::why("an exponent is divided by zero"));
        }
        let (mut a, mut b) = (num.abs(), den.abs());
        while b != 0 {
            (a, b) = (b, a % b);
        }
        let k = if den < 0 { -a } else { a };
        match (i32::try_from(num / k), i32::try_from(den / k)) {
            (Ok(num), Ok(den)) => Ok(Rat { num, den }),
            _ => Err(LawsError::why("the exponent of a unit is too large")),
        }
    }

    /// The fraction with a denominator up to 1000 that is nearest to `x`; the smaller denominator wins a tie.
    pub fn near(x: f64) -> Result<Rat> {
        if !(x.abs() <= 1000.0) {
            return Err(LawsError::why("the exponent of a unit is too large"));
        }
        let mut best = (f64::INFINITY, Rat::ZERO);
        for den in 1..=MAX_DEN {
            let num = (x * f64::from(den)).round();
            let off = (x - num / f64::from(den)).abs();
            if off < best.0 {
                best = (off, Rat::new(num as i64, i64::from(den))?);
            }
            // Nothing is nearer than this.
            if best.0 == 0.0 {
                break;
            }
        }
        Ok(best.1)
    }

    pub fn is_zero(self) -> bool {
        self.num == 0
    }
    pub fn plus(self, o: Rat) -> Result<Rat> {
        // Most exponents are whole.
        if let (1, 1, Some(num)) = (self.den, o.den, self.num.checked_add(o.num)) {
            return Ok(Rat { num, den: 1 });
        }
        let (a, b) = (i128::from(self.num), i128::from(self.den));
        let (c, d) = (i128::from(o.num), i128::from(o.den));
        Rat::reduced(a * d + c * b, b * d)
    }
    pub fn times(self, o: Rat) -> Result<Rat> {
        if let (1, 1, Some(num)) = (self.den, o.den, self.num.checked_mul(o.num)) {
            return Ok(Rat { num, den: 1 });
        }
        Rat::reduced(
            i128::from(self.num) * i128::from(o.num),
            i128::from(self.den) * i128::from(o.den),
        )
    }
    pub fn negated(self) -> Result<Rat> {
        Rat::reduced(-i128::from(self.num), i128::from(self.den))
    }
}

impl std::fmt::Display for Rat {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.den == 1 {
            write!(f, "{}", self.num)
        } else {
            write!(f, "{}/{}", self.num, self.den)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fractions_are_exact() {
        let third = Rat::new(1, 3).unwrap();
        assert_eq!(third.plus(third).unwrap().plus(third).unwrap(), Rat::ONE);
        assert_eq!(Rat::new(2, -4).unwrap().to_string(), "-1/2");
        assert_eq!(Rat::near(1.0 / 3.0).unwrap(), third);
        assert_eq!(Rat::near(-1.25).unwrap(), Rat::new(-5, 4).unwrap());
        assert_eq!(Rat::near(0.0).unwrap(), Rat::ZERO);
        assert!(Rat::new(1, 0).is_err());
        assert!(Rat::near(f64::NAN).is_err());
        assert!(Rat::new(i64::MAX, 2).is_err());
    }
}
