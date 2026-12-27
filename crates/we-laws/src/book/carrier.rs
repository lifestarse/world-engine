//! Carriers: what travels, how fast, and what is felt at a distance.
use super::settings::{dotless, find_word};
use super::{bare_name, expression, under, Names, Word};
use crate::error::{LawsError, Result};
use crate::expr::compile::{compile, compile_in, Ty};
use crate::expr::{Expr, Node};
use crate::formula::Library;
use crate::json::Row;
use crate::quantity::Quantity;
use crate::unit::{Dim, Units};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, PartialEq)]
pub struct Carrier {
    pub id: String,
    pub sends: BTreeMap<String, Dim>,
    pub num: BTreeMap<String, Quantity>,
    /// The range of what is sent within which `feel` is true; outside it there is a named gap.
    pub within: BTreeMap<String, (f64, f64)>,
    /// m s^-1; None: nothing is said, and a law that sends it is refused.
    pub speed: Option<Expr>,
    /// What is felt at distance `r`, in an order in which each uses only what stands before it.
    pub feel: Vec<(String, Expr, Dim)>,
    pub carries_energy: bool,
    /// Sent values that add up over a group and through a door.
    pub adds: BTreeSet<String>,
    /// Of several signals the strongest counts, not the sum.
    pub joins_max: bool,
    /// Relative change after which a lasting signal is told anew; 0.1.
    pub step: f64,
    /// Felt values below which nothing is felt.
    pub least: BTreeMap<String, f64>,
    /// The share that a link lets through.
    pub pass: Option<Expr>,
    /// Words that speed and feel use: of the sender `a.`, of the hearer `b.`, and `m.` of what is outside around them, which is the first outside
    /// node that a link joins to the hearer, else to the sender.
    pub reads: BTreeMap<String, Dim>,
}

impl Carrier {
    /// Reads one carrier (`feelfn` and `mentions` of kernel.py). Keys: sends num within speed feel carries adds joins step least pass src
    /// source reads; `for` of the prototype is read by nobody and therefore refused.
    ///
    /// In `speed` and `feel` the names are what is sent, `r` (m), `dx dy dz` (m), the numbers, the words in `reads` and, in `feel`,
    /// the other felt values. Without `feel` what is sent is felt. A sent value may be handed on as it is, `"P": "P"`.
    ///
    /// Refused: a carrier that sends no value; a speed that is not in m s^-1; `carries` other than `energy`; `joins` other than `max`; a name in `adds` or `within` that is not
    /// sent, or in `least` that is not felt; a range that is not `[lo, hi]`; a `step` not between 0 and 1; a felt value called
    /// `says`, `from` or `back`; one name with two meanings, also a felt value that is called like a sent one and is anything but that value; a word in `reads` that does not start with `a.`, `b.` or `m.`, is
    /// not in `words`, or has another unit there; a `pass` that reads anything but words of the link `l.` and the ends `a.` `b.`, or is no plain number.
    /// A speed or a `feel` that reads a cycle is refused by [`Carrier::reads_no_cycle`], because `words` do not tell a cycle from a constant.
    /// All messages start with `carrier <id>`.
    ///
    /// `speed` and `feel` may also read constants of the world, `w.<name>`. `words` must hold them, with the `w.`: give
    /// [`super::Settings::names`], not the words alone. A constant that is not there is refused.
    ///
    /// Also refused: a carrier named by one letter, because such a name is a node of a row.
    pub fn read(
        units: &Units,
        lib: &Library,
        words: &BTreeMap<String, super::Word>,
        id: &str,
        v: &Value,
    ) -> Result<Carrier> {
        let at = format!("carrier {id}");
        Carrier::row(units, lib, words, id, v, &at).map_err(|e| e.at(&at))
    }

    fn row(
        units: &Units,
        lib: &Library,
        words: &BTreeMap<String, Word>,
        id: &str,
        v: &Value,
        at: &str,
    ) -> Result<Carrier> {
        let row = Row::new(at, v, &KEYS)?;
        dotless(id)?;
        if id.chars().count() == 1 {
            return Err(LawsError::why(
                "one letter names a node; choose a longer name",
            ));
        }

        let mut sends = BTreeMap::new();
        for (name, unit) in row.pairs("sends")? {
            felt_name(name)?;
            let Some(unit) = unit.as_str() else {
                return Err(LawsError::why(format!(
                    "sends: {name} needs a unit, a text"
                )));
            };
            let dim = units.parse(unit).map_err(|e| under(name, e))?;
            sends.insert(name.to_string(), dim);
        }
        if sends.is_empty() {
            return Err(LawsError::why(
                "sends nothing, so nobody could hear it; name a value under \"sends\"",
            ));
        }
        let num = row.quantities(units, "num")?;
        let reads = read_words(units, words, &row)?;

        let mut names = Names::new(units, lib);
        for (name, dim) in &sends {
            names.place(name, dim)?;
        }
        let metre = units.parse("m")?;
        for name in ["r", "dx", "dy", "dz"] {
            names.place(name, &metre)?;
        }
        for (name, q) in &num {
            bare_name(name)?;
            names.constant(name, q)?;
        }
        for (name, dim) in &reads {
            names.place(name, dim)?;
        }
        for (name, word) in words.iter().filter(|(n, _)| n.starts_with("w.")) {
            names.place(name, &word.dim)?;
        }

        let speed = match row.get("speed") {
            None => None,
            Some(e) => {
                let e = expression(e).map_err(|x| under("speed", x))?;
                compile_in(&e.text, &e.node, &units.parse("m s^-1")?, &mut names)
                    .map_err(|x| under("speed", x))?;
                Some(e)
            }
        };
        let feel = match row.has("feel") {
            true => read_feel(&row, &sends, &mut names)?,
            false => {
                let mut same = Vec::new();
                for (name, dim) in &sends {
                    same.push((name.clone(), Expr::parse(name)?, dim.clone()));
                }
                same
            }
        };

        let carries_energy = match row.opt_str("carries")? {
            None => false,
            Some("energy") => true,
            Some(x) => {
                return Err(LawsError::why(format!(
                    "carries: \"{x}\"; a carrier can only carry \"energy\""
                )))
            }
        };
        let joins_max = match row.opt_str("joins")? {
            None => false,
            Some("max") => true,
            Some(x) => {
                return Err(LawsError::why(format!(
                    "joins: \"{x}\"; only \"max\" is known, else signals add up"
                )))
            }
        };
        let adds: BTreeSet<String> = row.texts("adds")?.into_iter().collect();
        if let Some(x) = adds.iter().find(|x| !sends.contains_key(*x)) {
            return Err(LawsError::why(format!("adds: {x} is not sent")));
        }
        let mut within = BTreeMap::new();
        for (name, range) in row.pairs("within")? {
            if !sends.contains_key(name) {
                return Err(LawsError::why(format!("within: {name} is not sent")));
            }
            within.insert(name.to_string(), read_range(name, range)?);
        }
        let mut least = BTreeMap::new();
        for (name, x) in row.pairs("least")? {
            if !feel.iter().any(|(n, _, _)| n == name) {
                return Err(LawsError::why(format!("least: {name} is not felt")));
            }
            let Some(x) = x.as_f64().filter(|x| x.is_finite()) else {
                return Err(LawsError::why(format!("least: {name} must be a number")));
            };
            least.insert(name.to_string(), x);
        }
        let step = row.opt_num("step")?.unwrap_or(0.1);
        if !(step > 0.0 && step < 1.0) {
            return Err(LawsError::why("step must lie between 0 and 1"));
        }
        let pass = match row.get("pass") {
            None => None,
            Some(e) => Some(read_pass(units, lib, words, e).map_err(|x| under("pass", x))?),
        };

        Ok(Carrier {
            id: id.to_string(),
            sends,
            num,
            within,
            speed,
            feel,
            carries_energy,
            adds,
            joins_max,
            step,
            least,
            pass,
            reads,
        })
    }

    /// Refuses a speed or a `feel` that reads a cycle of the world: `reads w.x, which runs with time; send it as a value`. A lasting signal is told
    /// again when what is sent changes, not when time passes, so it would stay as it was.
    pub fn reads_no_cycle(&self, cycles: &BTreeMap<String, i64>) -> Result<()> {
        let speed = self.speed.iter().map(|e| ("speed", e));
        let feel = self.feel.iter().map(|(name, e, _)| (name.as_str(), e));
        for (key, e) in speed.chain(feel) {
            let clock = e.node.names().into_iter().find(|name| {
                let cycle = name.strip_prefix("w.");
                cycle.is_some_and(|c| cycles.contains_key(c))
            });
            if let Some(name) = clock {
                let why = format!("reads {name}, which runs with time; send it as a value");
                return Err(under(key, LawsError::why(why)));
            }
        }
        Ok(())
    }

    /// The unit of a felt value.
    pub fn felt(&self, name: &str) -> Option<&Dim> {
        self.feel
            .iter()
            .find(|(n, _, _)| n == name)
            .map(|(_, _, d)| d)
    }
}

const KEYS: [&str; 14] = [
    "sends", "num", "within", "speed", "feel", "carries", "adds", "joins", "step", "least", "pass",
    "src", "source", "reads",
];

/// A name of something sent or felt. Three names are taken: what is said, by whom, and that it comes back.
fn felt_name(name: &str) -> Result<()> {
    bare_name(name)?;
    if ["says", "from", "back"].contains(&name) {
        return Err(LawsError::why(format!(
            "\"{name}\" is told by the kernel; choose another name"
        )));
    }
    Ok(())
}

/// `"reads": {"b.ux": "m s^-1"}`.
fn read_words(
    units: &Units,
    words: &BTreeMap<String, Word>,
    row: &Row<'_>,
) -> Result<BTreeMap<String, Dim>> {
    let mut out = BTreeMap::new();
    for (name, unit) in row.pairs("reads")? {
        let word = match name.split_once('.') {
            Some(("a" | "b" | "m", w)) if !w.contains('.') => find_word(words, w)?,
            _ => {
                return Err(LawsError::why(format!(
                    "reads: {name} must be a word of a. (sender), b. (hearer) or m. (what is outside around them)"
                )))
            }
        };
        let Some(unit) = unit.as_str() else {
            return Err(LawsError::why(format!(
                "reads: {name} needs a unit, a text"
            )));
        };
        let dim = units.parse(unit).map_err(|e| under(name, e))?;
        if dim != word.dim {
            return Err(LawsError::why(format!(
                "reads: {name} is {}, the book says {} ({})",
                units.show(&dim),
                units.show(&word.dim),
                word.meaning
            )));
        }
        out.insert(name.to_string(), dim);
    }
    Ok(out)
}

/// The felt values: first the sent ones that are handed on as they are, then the others, each worked out from what stands before it.
/// The others are added to `names`.
fn read_feel(
    row: &Row<'_>,
    sends: &BTreeMap<String, Dim>,
    names: &mut Names<'_>,
) -> Result<Vec<(String, Expr, Dim)>> {
    let mut given = BTreeMap::new();
    let mut out = Vec::new();
    for (name, e) in row.pairs("feel")? {
        felt_name(name)?;
        let e = expression(e).map_err(|x| under(name, x))?;
        // Handed on as it is, the name still has one meaning.
        let same = matches!(&e.node, Node::Name(n) if n == name);
        if let Some(dim) = sends.get(name).filter(|_| same) {
            out.push((name.to_string(), e, dim.clone()));
            continue;
        }
        if names.known.contains_key(name) {
            return Err(LawsError::why(format!("\"{name}\" has two meanings")));
        }
        given.insert(name.to_string(), e);
    }
    for (name, e) in super::law::in_order(given)? {
        let dim = match compile(&e.node, names).map_err(|x| under(&name, x))? {
            (_, Ty::Num(dim)) => dim,
            (_, Ty::Truth) => {
                return Err(LawsError::why(format!(
                    "feel: {name} is a condition, not a number"
                )))
            }
        };
        names.place(&name, &dim)?;
        out.push((name, e, dim));
    }
    Ok(out)
}

/// `[lo, hi]`.
fn read_range(name: &str, v: &Value) -> Result<(f64, f64)> {
    let ends = match v.as_array().map(Vec::as_slice) {
        Some([lo, hi]) => lo.as_f64().zip(hi.as_f64()),
        _ => None,
    };
    match ends {
        Some((lo, hi)) if lo <= hi && lo.is_finite() && hi.is_finite() => Ok((lo, hi)),
        _ => Err(LawsError::why(format!(
            "within: {name} must be [lo, hi], two numbers with lo below hi"
        ))),
    }
}

/// The share that a link lets through: a plain number made of words of the link and its ends.
fn read_pass(
    units: &Units,
    lib: &Library,
    words: &BTreeMap<String, Word>,
    v: &Value,
) -> Result<Expr> {
    let e = expression(v)?;
    let mut names = Names::new(units, lib);
    for name in e.node.names() {
        match name.split_once('.') {
            Some(("l" | "a" | "b", w)) if !w.contains('.') => {
                names.place(name, &find_word(words, w)?.dim)?;
            }
            _ => {
                return Err(LawsError::why(format!(
                    "{name}: only words of the link (l.) and of its ends (a. and b.) can be read"
                )))
            }
        }
    }
    compile_in(&e.text, &e.node, &Dim::none(), &mut names)?;
    Ok(e)
}
