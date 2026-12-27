//! Reactions and changes of phase.
use super::Kind;
use crate::error::{LawsError, Result};
use crate::json::Row;
use crate::quantity::Quantity;
use crate::unit::Units;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, PartialEq)]
pub struct Reaction {
    pub id: String,
    /// Units of each kind for one unit of turnover; negative: used up.
    pub turn: BTreeMap<String, f64>,
    /// The laws that drive it.
    pub by: BTreeSet<String>,
    pub num: BTreeMap<String, Quantity>,
    /// What is kept when elements change; None: every element.
    pub keeps: Option<BTreeSet<String>>,
    /// It may run backwards.
    pub reverse: bool,
}

impl Reaction {
    /// Reads one reaction (the loop over `s.react` in `World.__init__`). Keys: id by turn num keeps reverse src source.
    /// Messages start with `reaction <id>`, except the balance, which starts with the id alone.
    ///
    /// Refused: no `by`, or a law in it that is not among `laws`: `say with "by" which laws drive it (x, y)`;
    /// `unknown kind x`; a share in `keeps` that no kind of it has; nothing used up; an amount of 0; an unbalanced element (off by more than 2e-3, and named in `keeps` if that is given)
    /// or mass (off by more than 2e-3 of the largest part): `does not keep: Pb +1, Ra -1, mass +0.2`, sorted by name.
    ///
    /// Where all amounts are below 1 the 2e-3 of an element counts relative to the largest amount: else a reaction written in
    /// small amounts could turn anything into anything.
    pub fn read(
        units: &Units,
        kinds: &BTreeMap<String, Kind>,
        laws: &BTreeSet<String>,
        v: &Value,
    ) -> Result<Reaction> {
        let id = Row::free("reaction", v)?.str("id")?;
        let at = format!("reaction {id}");
        let row = Row::new(&at, v, &KEYS)?;

        let by: BTreeSet<String> = row.texts("by")?.into_iter().collect();
        if by.is_empty() || !by.is_subset(laws) {
            let given: Vec<&str> = by.iter().map(String::as_str).collect();
            return Err(row.fault(format!(
                "say with \"by\" which laws drive it ({})",
                given.join(", ")
            )));
        }

        row.need("turn")?;
        let mut turn = BTreeMap::new();
        for (kind, n) in row.pairs("turn")? {
            if !kinds.contains_key(kind) {
                return Err(row.fault(format!("unknown kind {kind}")));
            }
            match n.as_f64().filter(|n| n.is_finite()) {
                Some(0.0) => return Err(row.fault(format!("the amount of {kind} is 0"))),
                Some(n) => turn.insert(kind.to_string(), n),
                None => return Err(row.fault(format!("the amount of {kind} must be a number"))),
            };
        }
        if !turn.values().any(|n| *n < 0.0) {
            return Err(row.fault("nothing is used up; give what is used up a negative amount"));
        }

        let keeps: Option<BTreeSet<String>> = match row.has("keeps") {
            true => Some(row.texts("keeps")?.into_iter().collect()),
            false => None,
        };
        let off = unbalanced(&turn, kinds, keeps.as_ref()).map_err(|e| e.at(&at))?;
        if !off.is_empty() {
            let list: Vec<String> = off
                .iter()
                .map(|(name, x)| format!("{name} {}", crate::text::signed(*x, 3)))
                .collect();
            return Err(LawsError::why(format!("does not keep: {}", list.join(", "))).at(id));
        }

        Ok(Reaction {
            id: id.to_string(),
            turn,
            by,
            num: row.quantities(units, "num")?,
            keeps,
            reverse: row.flag("reverse")?,
        })
    }

    /// Energy content used up per unit of turnover, J (`q` of a law: minus the sum of turn times h). `kinds` are those
    /// it was read with; a kind that is missing there makes the result NaN.
    pub fn heat(&self, kinds: &BTreeMap<String, Kind>) -> f64 {
        let gained: f64 = self
            .turn
            .iter()
            .map(|(kind, n)| n * kinds.get(kind).map_or(f64::NAN, |k| k.h))
            .sum();
        -gained
    }
}

const KEYS: [&str; 8] = [
    "id", "by", "turn", "num", "keeps", "reverse", "src", "source",
];

/// What a reaction makes or loses, by element, and `mass`.
fn unbalanced(
    turn: &BTreeMap<String, f64>,
    kinds: &BTreeMap<String, Kind>,
    keeps: Option<&BTreeSet<String>>,
) -> Result<BTreeMap<String, f64>> {
    let mut sums: BTreeMap<String, f64> = BTreeMap::new();
    let (mut mass, mut heaviest, mut most) = (0.0f64, 0.0f64, 0.0f64);
    for (kind, n) in turn {
        let k = kinds
            .get(kind)
            .ok_or_else(|| LawsError::why(format!("unknown kind {kind}")))?;
        mass += n * k.kg;
        heaviest = heaviest.max((n * k.kg).abs());
        most = most.max(n.abs());
        for (element, share) in &k.of {
            *sums.entry(element.clone()).or_insert(0.0) += n * share;
        }
    }
    if let Some(x) = keeps.and_then(|k| k.iter().find(|e| !sums.contains_key(*e))) {
        return Err(LawsError::why(format!(
            "keeps: none of its kinds consists of {x}"
        )));
    }
    let slack = 2e-3 * most.min(1.0);
    let mut off: BTreeMap<String, f64> = sums
        .into_iter()
        .filter(|(e, x)| !(x.abs() <= slack) && keeps.is_none_or(|k| k.contains(e)))
        .collect();
    if !(mass.abs() <= 2e-3 * heaviest) {
        off.insert("mass".to_string(), mass);
    }
    Ok(off)
}
