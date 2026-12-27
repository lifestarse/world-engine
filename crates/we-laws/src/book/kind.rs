//! Kinds: anything that is kept.
use super::settings::dotless;
use crate::error::{LawsError, Result};
use crate::json::Row;
use crate::quantity::Quantity;
use crate::unit::{Dim, Units};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

/// The smallest amount the ledger knows.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Grain {
    /// 2^-100 kg: kinds counted in kg.
    Mass,
    /// 2^-64 of its unit: joules and all other kinds.
    Fine,
}

impl Grain {
    /// Grains in one unit.
    pub fn per_unit(self) -> f64 {
        match self {
            Grain::Mass => 1_267_650_600_228_229_401_496_703_205_376.0,
            Grain::Fine => 18_446_744_073_709_551_616.0,
        }
    }
    /// The most that one store can hold: 2^191 - 1 grains. A larger amount is refused by name.
    pub fn most(self) -> f64 {
        we_core::math::powi(2.0, 191) / self.per_unit()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Kind {
    pub id: String,
    /// What it is counted in.
    pub dim: Dim,
    pub grain: Grain,
    /// kg of one unit; 1 for a kind counted in kg, 0 for one without mass.
    pub kg: f64,
    /// What one unit consists of; shares of the mass for a kind counted in kg. May be negative (a debt).
    pub of: BTreeMap<String, f64>,
    /// Energy content of one unit at 298.15 K, J (`h_` of kernel.py: for other kinds times `kg`).
    pub h: f64,
    /// J per K and unit (`c_`). 0: it holds no heat.
    pub c_p: f64,
    pub gas: bool,
    /// kg per mol; there for every gas.
    pub molar: Option<f64>,
    /// The smallest amount that matters, in its unit.
    pub notice: Option<f64>,
    pub tags: BTreeSet<String>,
}

/// Keys of a kind that are no tags. A tag must have another name: a tag `gas` is meant by the key.
pub const KEYS: [&str; 12] = [
    "of", "h", "c_p", "gas", "M", "unit", "whole", "kg", "notice", "src", "source", "tags",
];

impl Kind {
    /// Reads one kind (the loop over `s.sub` in `World.__init__`). Each name in the list `tags` is a tag and also a key that may be
    /// given (`"money": 1`), as in the prototype; a tag that is a word of [`KEYS`] is refused.
    ///
    /// Refused: `its composition adds up to 0.900` (kg kinds, off by more than 1e-3); a missing `of`; a heat content above
    /// c^2, if `light_speed` (the `c` of the world) is given: `holds 1e+18 J/kg, more than its mass is worth (8.99e+16 J/kg)`;
    /// `h` not in J kg^-1, `c_p` not in J kg^-1 K^-1 or negative, `M` not in kg mol^-1 or not above 0, `kg` not in kg or negative,
    /// `notice` not in its unit or not above 0; a gas without `M`, or one not counted in kg; a name with a dot or a `/`, or one
    /// that is a word of `words` (a store and a state of one name: `is also a word`).
    /// `whole: true` is `not_yet("whole (counted kinds)")`.
    ///
    /// Also refused: `kg` for a kind counted in kg; `h` or `c_p` (both are per kg) of a kind without mass, they would be lost;
    /// a share called `mass`, which a balance always looks at; the name `gas`, which means all gases.
    ///
    /// The prototype checks none of the units of h, c_p and M; a wrong one would be read silently.
    pub fn read(
        units: &Units,
        words: &BTreeMap<String, super::Word>,
        light_speed: Option<&Quantity>,
        id: &str,
        v: &Value,
    ) -> Result<Kind> {
        let at = format!("kind {id}");
        Kind::row(units, words, light_speed, id, v, &at).map_err(|e| e.at(&at))
    }

    fn row(
        units: &Units,
        words: &BTreeMap<String, super::Word>,
        light_speed: Option<&Quantity>,
        id: &str,
        v: &Value,
        at: &str,
    ) -> Result<Kind> {
        let tags: BTreeSet<String> = Row::free(at, v)?.texts("tags")?.into_iter().collect();
        if let Some(t) = tags.iter().find(|t| KEYS.contains(&t.as_str())) {
            return Err(LawsError::why(format!(
                "\"{t}\" is a key and cannot be a tag"
            )));
        }
        let keys: Vec<&str> = KEYS
            .into_iter()
            .chain(tags.iter().map(String::as_str))
            .collect();
        let row = Row::new(at, v, &keys)?;
        dotless(id)?;
        if id.contains('/') {
            return Err(LawsError::why(
                "the name of a kind must not have a /; it stands behind one in the names of accounts",
            ));
        }
        if id == "gas" {
            return Err(LawsError::why(
                "\"gas\" means all gases; choose another name",
            ));
        }
        if words.contains_key(id) {
            return Err(LawsError::why("is also a word; choose another name"));
        }
        for t in &tags {
            dotless(t)?;
            if row.has(t) && !row.flag(t)? {
                return Err(LawsError::why(format!(
                    "\"{t}\" is among its tags and is also denied"
                )));
            }
        }
        if row.flag("whole")? {
            return Err(LawsError::not_yet("whole (counted kinds)"));
        }

        let in_kg = units.parse("kg")?;
        let dim = units.parse(row.opt_str("unit")?.unwrap_or("kg"))?;
        let is_kg = dim == in_kg;
        let number = |key: &str, unit: &Dim| -> Result<Option<f64>> {
            match row.opt_quantity(units, key)? {
                None => Ok(None),
                Some(q) => q
                    .in_unit(units, unit)
                    .map(Some)
                    .map_err(|e| super::under(key, e)),
            }
        };

        let kg = match (is_kg, number("kg", &in_kg)?) {
            (true, None) => 1.0,
            (true, Some(_)) => {
                return Err(LawsError::why(
                    "\"kg\" is only for a kind that is not counted in kg",
                ))
            }
            (false, None) => 0.0,
            (false, Some(x)) if x >= 0.0 => x,
            (false, Some(_)) => return Err(LawsError::why("\"kg\" is negative")),
        };

        row.need("of")?;
        let mut of = BTreeMap::new();
        for (part, share) in row.pairs("of")? {
            let Some(x) = share.as_f64().filter(|x| x.is_finite()) else {
                return Err(LawsError::why(format!("of: {part} must be a number")));
            };
            if part == "mass" {
                return Err(LawsError::why(
                    "of: mass is always kept; give this share another name",
                ));
            }
            of.insert(part.to_string(), x);
        }
        let sum = of.values().fold(0.0, |s, x| s + x);
        if is_kg && !((sum - 1.0).abs() <= 1e-3) {
            return Err(LawsError::why(format!(
                "its composition adds up to {sum:.3}"
            )));
        }

        let h = number("h", &units.parse("J kg^-1")?)?.unwrap_or(0.0);
        if let Some(c) = light_speed {
            let c = c
                .in_unit(units, &units.parse("m s^-1")?)
                .map_err(|e| super::under("the constant c of the world", e))?;
            let worth = c * c;
            if h.abs() > worth {
                return Err(LawsError::why(format!(
                    "holds {} J/kg, more than its mass is worth ({} J/kg)",
                    crate::text::g(h, 3),
                    crate::text::g(worth, 3)
                )));
            }
        }
        let c_p = number("c_p", &units.parse("J kg^-1 K^-1")?)?.unwrap_or(0.0);
        if c_p < 0.0 {
            return Err(LawsError::why("c_p is negative"));
        }
        if kg == 0.0 && (h != 0.0 || c_p != 0.0) {
            return Err(LawsError::why(
                "h and c_p are per kg, but it has no mass; say with \"kg\" what one unit weighs",
            ));
        }
        let (h, c_p) = (h * kg, c_p * kg);
        if !(h.is_finite() && c_p.is_finite()) {
            return Err(LawsError::why("h or c_p of one unit is too large a number"));
        }

        let gas = row.flag("gas")?;
        let molar = above_zero("M", number("M", &units.parse("kg mol^-1")?)?)?;
        if gas && !is_kg {
            return Err(LawsError::why("a gas must be counted in kg"));
        }
        if gas && molar.is_none() {
            return Err(LawsError::why("a gas needs \"M\", its kg per mol"));
        }
        let notice = above_zero("notice", number("notice", &dim)?)?;

        Ok(Kind {
            id: id.to_string(),
            grain: if is_kg { Grain::Mass } else { Grain::Fine },
            dim,
            kg,
            of,
            h,
            c_p,
            gas,
            molar,
            notice,
            tags,
        })
    }
}

fn above_zero(key: &str, x: Option<f64>) -> Result<Option<f64>> {
    match x {
        Some(x) if !(x > 0.0) => Err(LawsError::why(format!("{key} must be above 0"))),
        other => Ok(other),
    }
}
