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
        let _ = (x, grain);
        todo!("task grains")
    }

    /// The nearest f64, half to even: the correctly rounded quotient, as `int/int` of Python gives it.
    pub fn amount(self, grain: Grain) -> f64 {
        let _ = grain;
        todo!("task grains")
    }

    pub fn plus(self, o: Grains) -> Option<Grains> {
        let _ = o;
        todo!("task grains")
    }
    pub fn minus(self, o: Grains) -> Option<Grains> {
        let _ = o;
        todo!("task grains")
    }
    /// Never fails: the range is the same on both sides of 0.
    pub fn negated(self) -> Grains {
        todo!("task grains")
    }
    /// Times a whole number.
    pub fn times(self, n: i64) -> Option<Grains> {
        let _ = n;
        todo!("task grains")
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

/// Decimal digits, with `-` if negative: the form in a save and in "+0 grains".
impl std::fmt::Display for Grains {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let _ = f;
        todo!("task grains")
    }
}

/// Reads what `Display` writes and nothing else: no blank, no `+`, no leading zero, no `-0`. An error is
/// [`LawsError::Save`].
impl std::str::FromStr for Grains {
    type Err = LawsError;
    fn from_str(text: &str) -> Result<Grains> {
        let _ = text;
        todo!("task grains")
    }
}
