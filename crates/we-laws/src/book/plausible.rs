//! Tests on kinds, written as data (`checks` of a book).
use super::{bare_name, expression, under, Kind, Names};
use crate::error::{LawsError, Result};
use crate::expr::compile::compile_truth;
use crate::expr::{compile, run, Code, Env, Expr, Named, Node, Stop};
use crate::formula::Library;
use crate::json::Row;
use crate::quantity::Quantity;
use crate::text::g;
use crate::unit::{Dim, Units};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

/// One test: for each kind it fits, `needs` must hold where `when` holds.
#[derive(Clone, Debug, PartialEq)]
pub struct Plausible {
    pub id: String,
    /// The test concerns kinds in kg that consist of nothing else than these.
    pub shares: Vec<String>,
    pub num: BTreeMap<String, Quantity>,
    /// In an order in which each uses only what stands before it ([`super::law::in_order`]).
    pub lets: Vec<(String, Expr)>,
    pub when: Expr,
    pub needs: Expr,
    /// The reason, with `%(name)s` for the value of a `let`, written with 3 digits.
    pub says: String,
}

/// The keys of a test.
const KEYS: [&str; 8] = ["id", "on", "shares", "num", "let", "when", "needs", "says"];

/// The numbers of one kind, in the order in which [`Names::place`] numbered them.
struct Values(Vec<f64>);

impl Env<f64> for Values {
    fn slot(&self, n: u32) -> std::result::Result<f64, Stop> {
        usize::try_from(n)
            .ok()
            .and_then(|n| self.0.get(n))
            .copied()
            .ok_or(Stop::Math("reading a number that is not there"))
    }
}

impl Plausible {
    /// Keys: id on shares num let when needs says. `on` must be `kind`. A `%(name)s` in `says` that names no `let` is
    /// refused, and so is any other `%`.
    pub fn read(units: &Units, v: &Value) -> Result<Plausible> {
        let id = Row::free("check", v)?.str("id")?;
        let at = format!("check {id}");
        Plausible::row(units, id, v, &at).map_err(|e| e.at(&at))
    }

    fn row(units: &Units, id: &str, v: &Value, at: &str) -> Result<Plausible> {
        let row = Row::new(at, v, &KEYS)?;
        if row.str("on")? != "kind" {
            return Err(LawsError::why("\"on\" must be \"kind\""));
        }
        row.need("shares")?;
        let shares = row.texts("shares")?;
        let mut seen = BTreeSet::new();
        for s in &shares {
            if s == "h" || s == "c_p" {
                return Err(LawsError::why(format!("k.{s} is no share of a kind")));
            }
            if !seen.insert(s) {
                return Err(LawsError::why(format!("shares: {s} is given twice")));
            }
        }
        let num = row.quantities(units, "num")?;
        let mut lets = BTreeMap::new();
        for (name, e) in row.pairs("let")? {
            if num.contains_key(name) {
                return Err(LawsError::why(format!("\"{name}\" has two meanings")));
            }
            lets.insert(name.to_string(), expression(e).map_err(|x| under(name, x))?);
        }
        for name in num.keys().chain(lets.keys()) {
            bare_name(name)?;
        }
        let says = row.str("says")?.to_string();
        fill(&says, |name| match lets.contains_key(name) {
            true => Ok(String::new()),
            false => Err(LawsError::why(format!(
                "says: there is no let called \"{name}\""
            ))),
        })?;
        let part = |key: &str| expression(row.need(key)?).map_err(|e| under(key, e));
        Ok(Plausible {
            id: id.to_string(),
            shares,
            num,
            when: part("when")?,
            needs: part("needs")?,
            lets: super::law::in_order(lets)?,
            says,
        })
    }

    /// Tests one kind (the loop over `checks` in `World.__init__`). The names are `k.<share>` (0 if the kind has none), `k.h`,
    /// `k.c_p` (per kg), the numbers and the lets. A failed test is refused as `<kind>: <says>`, for example
    /// `its h gives 2.44e+07 J/kg when burned, its elements allow about 2e+07`. A value outside the range of a
    /// formula tells nothing: it is returned as a note, not as a fault.
    ///
    /// Of a `when` made of parts joined by `and`, one false part is enough, also if another cannot be worked out.
    pub fn test(&self, units: &Units, lib: &Library, kind: &Kind) -> Result<Option<String>> {
        let fits = kind.of.keys().all(|e| self.shares.contains(e));
        if !fits || kind.dim != units.parse("kg")? {
            return Ok(None);
        }
        self.judge(units, lib, kind).map_err(|e| e.at(&kind.id))
    }

    fn judge(&self, units: &Units, lib: &Library, kind: &Kind) -> Result<Option<String>> {
        let mut names = Names::new(units, lib);
        let mut values = Vec::new();
        for s in &self.shares {
            names.place(&format!("k.{s}"), &Dim::none())?;
            values.push(kind.of.get(s).copied().unwrap_or(0.0));
        }
        names.place("k.h", &units.parse("J kg^-1")?)?;
        names.place("k.c_p", &units.parse("J kg^-1 K^-1")?)?;
        values.extend([kind.h, kind.c_p]);
        for (name, q) in &self.num {
            names.constant(name, q)?;
        }
        let mut lets: BTreeMap<&str, Code> = BTreeMap::new();
        for (name, e) in &self.lets {
            let (code, ty) = compile(&e.node, &mut names).map_err(|x| self.names_it(name, x))?;
            let ops = code.ops().to_vec();
            names.add(name, Named { ops, ty })?;
            lets.insert(name, code);
        }
        let truth = |key: &str, text: &str, node: &Node, names: &mut Names<'_>| {
            compile_truth(text, node, names).map_err(|x| self.names_it(key, x))
        };
        let mut when = Vec::new();
        for part in conditions(&self.when.node) {
            when.push(truth("when", &self.when.text, part, &mut names)?);
        }
        let needs = truth("needs", &self.needs.text, &self.needs.node, &mut names)?;

        let env = Values(values);
        let mut stack: Vec<f64> = Vec::new();
        let mut value = |code: &Code| run::<f64, _>(lib, code, &env, &[], &mut stack);
        let mut unknown: Option<Stop> = None;
        for code in &when {
            match value(code) {
                Ok(x) if x > 0.0 => {}
                Ok(_) => return Ok(None),
                Err(stop) => unknown = unknown.or(Some(stop)),
            }
        }
        if let Some(stop) = unknown {
            return self.untold(lib, kind, stop);
        }
        match value(&needs) {
            Ok(x) if x > 0.0 => return Ok(None),
            Ok(_) => {}
            Err(stop) => return self.untold(lib, kind, stop),
        }
        let why = fill(&self.says, |name| {
            Ok(match lets.get(name).map(&mut value) {
                Some(Ok(x)) => g(x, 3),
                // Neither `when` nor `needs` used it, so the fault stands without it.
                Some(Err(_)) | None => "(unknown)".to_string(),
            })
        })?;
        Err(LawsError::why(why))
    }

    fn names_it(&self, key: &str, e: LawsError) -> LawsError {
        under(&format!("check {}: {key}", self.id), e)
    }

    /// Outside the range of a formula nothing is known, so nothing is wrong; anything else is a fault.
    fn untold(&self, lib: &Library, kind: &Kind, stop: Stop) -> Result<Option<String>> {
        let why = lib.explain(stop);
        match stop {
            Stop::Range { .. } => Ok(Some(format!(
                "check {} tells nothing about {}: {why}",
                self.id, kind.id
            ))),
            Stop::Math(_) | Stop::Unsure => {
                Err(LawsError::why(format!("check {}: {why}", self.id)))
            }
        }
    }
}

/// The parts of a condition that must all be true.
fn conditions(node: &Node) -> Vec<&Node> {
    match node {
        Node::And(parts) => parts.iter().flat_map(conditions).collect(),
        other => vec![other],
    }
}

/// `says` with each `%(name)s` replaced by `value(name)`.
fn fill(says: &str, mut value: impl FnMut(&str) -> Result<String>) -> Result<String> {
    let mut out = String::new();
    let mut rest = says;
    while let Some((before, after)) = rest.split_once('%') {
        let Some((name, tail)) = after.strip_prefix('(').and_then(|t| t.split_once(")s")) else {
            return Err(LawsError::why(
                "says: after % there must be (name)s, with the name of a let",
            ));
        };
        out.push_str(before);
        out.push_str(&value(name)?);
        rest = tail;
    }
    out.push_str(rest);
    Ok(out)
}
