//! Units: SI without prefixes, a few counted things, and the units a book adds (`unit` of check.py,
//! `own_unit`, `show` of kernel.py).
use crate::error::{LawsError, Result};
use crate::rat::Rat;
use std::sync::Arc;

/// The base units, in the order in which a unit is shown. The units of a book follow them.
const BASE: [&str; 10] = [
    "kg", "m", "s", "A", "K", "mol", "cd", "person", "coin", "bit",
];

/// Units made of base units.
const DERIVED: [(&str, &[(&str, i64)]); 20] = [
    ("1", &[]),
    ("rad", &[]),
    ("sr", &[]),
    ("N", &[("kg", 1), ("m", 1), ("s", -2)]),
    ("J", &[("kg", 1), ("m", 2), ("s", -2)]),
    ("W", &[("kg", 1), ("m", 2), ("s", -3)]),
    ("Pa", &[("kg", 1), ("m", -1), ("s", -2)]),
    ("Hz", &[("s", -1)]),
    ("C", &[("A", 1), ("s", 1)]),
    ("V", &[("kg", 1), ("m", 2), ("s", -3), ("A", -1)]),
    ("ohm", &[("kg", 1), ("m", 2), ("s", -3), ("A", -2)]),
    ("F", &[("kg", -1), ("m", -2), ("s", 4), ("A", 2)]),
    ("H", &[("kg", 1), ("m", 2), ("s", -2), ("A", -2)]),
    ("T", &[("kg", 1), ("s", -2), ("A", -1)]),
    ("Wb", &[("kg", 1), ("m", 2), ("s", -2), ("A", -1)]),
    ("lm", &[("cd", 1)]),
    ("lx", &[("cd", 1), ("m", -2)]),
    ("Bq", &[("s", -1)]),
    ("Gy", &[("m", 2), ("s", -2)]),
    ("Sv", &[("m", 2), ("s", -2)]),
];

/// Most units a book may add.
pub const MAX_OWN: usize = 32;

/// What a number is measured in: base units with their exponents, sorted, none of them zero. Without any,
/// a plain number.
#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Dim(Arc<[(u8, Rat)]>);

impl Dim {
    pub fn none() -> Dim {
        Dim::default()
    }
    pub fn is_none(&self) -> bool {
        self.0.is_empty()
    }
    fn add(&self, o: &Dim, times: Rat) -> Result<Dim> {
        if o.is_none() {
            return Ok(self.clone());
        }
        if self.is_none() && times == Rat::ONE {
            return Ok(o.clone());
        }
        // Both are sorted.
        let mut sum = Vec::with_capacity(self.0.len() + o.0.len());
        let mut old = self.0.iter().copied().peekable();
        for &(base, e) in o.0.iter() {
            while let Some(before) = old.next_if(|(b, _)| *b < base) {
                sum.push(before);
            }
            let here = old.next_if(|(b, _)| *b == base);
            let e = here.map_or(Rat::ZERO, |(_, e)| e).plus(e.times(times)?)?;
            if !e.is_zero() {
                sum.push((base, e));
            }
        }
        sum.extend(old);
        Ok(Dim(sum.into()))
    }
    /// The unit of a product.
    pub fn times(&self, o: &Dim) -> Result<Dim> {
        self.add(o, Rat::ONE)
    }
    /// The unit of a quotient.
    pub fn over(&self, o: &Dim) -> Result<Dim> {
        self.add(o, Rat::ONE.negated()?)
    }
    /// The unit of a power.
    pub fn power(&self, e: Rat) -> Result<Dim> {
        Dim::none().add(self, e)
    }
}

/// The units that a book knows. The units it adds are sorted by name, so the order of rows means nothing.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Units {
    own: Vec<String>,
}

impl Units {
    /// The shipped units and those of a book. A name must be letters only and not taken.
    pub fn with_own(names: impl IntoIterator<Item = String>) -> Result<Units> {
        let mut own: Vec<String> = Vec::new();
        for n in names {
            if n.is_empty() || !n.bytes().all(|b| b.is_ascii_alphabetic()) {
                return Err(LawsError::why(format!(
                    "the unit \"{n}\" must have a name of letters only"
                )));
            }
            if BASE.contains(&n.as_str())
                || DERIVED.iter().any(|(d, _)| *d == n)
                || own.contains(&n)
            {
                return Err(LawsError::why(format!("the unit \"{n}\" exists already")));
            }
            own.push(n);
        }
        if own.len() > MAX_OWN {
            return Err(LawsError::why(format!(
                "more than {MAX_OWN} units of its own"
            )));
        }
        own.sort();
        Ok(Units { own })
    }

    fn named(&self, name: &str) -> Result<Option<Dim>> {
        let base = |n: &str| BASE.iter().position(|b| *b == n);
        let place = base(name).or_else(|| {
            self.own
                .iter()
                .position(|o| o == name)
                .map(|i| i + BASE.len())
        });
        if let Some(i) = place.and_then(|i| u8::try_from(i).ok()) {
            return Ok(Some(Dim([(i, Rat::ONE)].into())));
        }
        let Some((_, parts)) = DERIVED.iter().find(|(d, _)| *d == name) else {
            return Ok(None);
        };
        let mut out = Dim::none();
        for (b, e) in *parts {
            if let Some(i) = base(b).and_then(|i| u8::try_from(i).ok()) {
                out = out.times(&Dim([(i, Rat::new(*e, 1)?)].into()))?;
            }
        }
        Ok(Some(out))
    }

    /// Reads "kg m^-1/3": names with exponents (whole, a fraction or a decimal), joined by spaces or `*`.
    /// An empty text is a plain number.
    pub fn parse(&self, text: &str) -> Result<Dim> {
        let bad = |t: &str| {
            LawsError::why(format!(
                "unknown unit \"{t}\" in \"{text}\" (SI only, no prefixes, no slash)"
            ))
        };
        let mut out = Dim::none();
        for t in text.split([' ', '*']).filter(|t| !t.is_empty()) {
            let (name, exp) = t.split_once('^').map_or((t, None), |(n, e)| (n, Some(e)));
            let dim = self.named(name)?.ok_or_else(|| bad(t))?;
            let exp = match exp {
                None => Rat::ONE,
                Some(e) => exponent(e).ok_or_else(|| bad(t))??,
            };
            out = out.times(&dim.power(exp)?)?;
        }
        Ok(out)
    }

    /// A unit as text, in base units: "kg m^2 s^-2"; "1" for a plain number.
    pub fn show(&self, d: &Dim) -> String {
        if d.is_none() {
            return "1".into();
        }
        let name = |i: usize| match BASE.get(i) {
            Some(b) => (*b).to_string(),
            None => self
                .own
                .get(i - BASE.len())
                .cloned()
                .unwrap_or_else(|| "?".into()),
        };
        let one = |(i, e): &(u8, Rat)| match *e {
            Rat::ONE => name(usize::from(*i)),
            e => format!("{}^{e}", name(usize::from(*i))),
        };
        d.0.iter().map(one).collect::<Vec<_>>().join(" ")
    }
}

/// `-?digits`, `-?digits/digits` or `-?digits.digits`; anything else is None.
fn exponent(text: &str) -> Option<Result<Rat>> {
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let body = text.strip_prefix('-').unwrap_or(text);
    if let Some((a, b)) = body.split_once('/') {
        if !digits(a) || !digits(b) {
            return None;
        }
        let (n, d) = (a.parse::<i64>().ok()?, b.parse::<i64>().ok()?);
        return Some(Rat::new(if body.len() < text.len() { -n } else { n }, d));
    }
    let whole = body
        .split_once('.')
        .map_or(digits(body), |(a, b)| digits(a) && digits(b));
    if !whole {
        return None;
    }
    text.parse::<f64>().ok().map(Rat::near)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn units_are_checked_by_their_base_units() {
        let u = Units::default();
        assert_eq!(u.parse("N m").unwrap(), u.parse("J").unwrap());
        assert_eq!(u.parse("kg*m^2 s^-2").unwrap(), u.parse("J").unwrap());
        assert_eq!(u.show(&u.parse("s m^-1/3").unwrap()), "m^-1/3 s");
        assert_eq!(u.parse("m^0.5").unwrap(), u.parse("m^1/2").unwrap());
        assert!(u.parse("").unwrap().is_none());
        assert_eq!(u.show(&u.parse("rad").unwrap()), "1");
        for bad in ["km", "kg/m", "m^", "m^x", "m^1/0", "m^+2"] {
            assert!(u.parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_book_adds_units_in_any_order() {
        let of = |v: &[&str]| Units::with_own(v.iter().map(|s| (*s).to_string()));
        let u = of(&["luck", "awe"]).unwrap();
        assert_eq!(u, of(&["awe", "luck"]).unwrap());
        assert_eq!(u.show(&u.parse("awe s^-1").unwrap()), "s^-1 awe");
        assert!(Units::default().parse("awe").is_err());
        assert!(of(&["kg"])
            .unwrap_err()
            .to_string()
            .contains("exists already"));
        assert!(of(&["a1"]).is_err());
        assert!(Units::with_own((0..33).map(|i| "x".repeat(i + 1))).is_err());
    }
}
