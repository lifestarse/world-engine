//! A number with its unit, written as one text: "5 kg" (`World.q` of kernel.py).
use crate::error::{LawsError, Result};
use crate::unit::{Dim, Units};
use serde_json::Value;

#[derive(Clone, Debug, PartialEq)]
pub struct Quantity {
    pub value: f64,
    pub dim: Dim,
}

impl Quantity {
    pub fn plain(value: f64) -> Quantity {
        Quantity {
            value,
            dim: Dim::none(),
        }
    }

    /// Reads "5 kg", "1.2e6 J kg^-1" or "0.3" (a plain number).
    pub fn parse(units: &Units, text: &str) -> Result<Quantity> {
        let t = text.trim();
        let (number, unit) = t.split_once(' ').unwrap_or((t, ""));
        match number.parse::<f64>() {
            Ok(value) if value.is_finite() => Ok(Quantity {
                value,
                dim: units.parse(unit)?,
            }),
            _ => Err(LawsError::why(format!(
                "\"{text}\" is not a number with a unit; a text belongs in ref"
            ))),
        }
    }

    /// A text as in [`Quantity::parse`], or a JSON number without a unit.
    pub fn from_json(units: &Units, v: &Value) -> Result<Quantity> {
        match v {
            Value::String(s) => Quantity::parse(units, s),
            Value::Number(n) => match n.as_f64().filter(|x| x.is_finite()) {
                Some(x) => Ok(Quantity::plain(x)),
                None => Err(LawsError::why(format!("{n} is too large a number"))),
            },
            other => Err(LawsError::why(format!(
                "{other} is not a number with a unit"
            ))),
        }
    }

    /// The value, if the unit is `want` (a unit text of the kernel itself or of a word).
    pub fn in_unit(&self, units: &Units, want: &Dim) -> Result<f64> {
        if self.dim == *want {
            return Ok(self.value);
        }
        Err(LawsError::why(format!(
            "{} has unit {}, needs {}",
            crate::text::g(self.value, 6),
            units.show(&self.dim),
            units.show(want)
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_quantity_is_a_number_and_a_unit() {
        let u = Units::default();
        let q = Quantity::parse(&u, " 5  kg ").unwrap();
        assert_eq!((q.value, u.show(&q.dim)), (5.0, "kg".to_string()));
        assert_eq!(
            Quantity::from_json(&u, &serde_json::json!(2)).unwrap(),
            Quantity::plain(2.0)
        );
        for bad in ["king", "inf", "nan kg", "1e999 J", "", "5 kgs"] {
            assert!(Quantity::parse(&u, bad).is_err(), "{bad}");
        }
        let e = q.in_unit(&u, &u.parse("coin").unwrap()).unwrap_err();
        assert_eq!(e.to_string(), "5 has unit kg, needs coin");
    }
}
