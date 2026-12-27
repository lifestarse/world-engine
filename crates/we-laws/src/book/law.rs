//! Laws: what acts, on whom, and when.
use super::act::{expr, is_name, to_expr, Act, End};
use super::{bare_name, Settings};
use crate::error::{LawsError, Result};
use crate::expr::{Expr, Node};
use crate::formula::Status;
use crate::json::Row;
use crate::quantity::Quantity;
use crate::unit::Units;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

/// When a row acts. `rate` and `ask` come with branch 2.
#[derive(Clone, Debug, PartialEq)]
pub enum Timing {
    /// All the time while `when` is true.
    Running,
    /// Once each time `when` becomes true.
    Event,
    /// On dates: `at`, then every `every` (seconds).
    Every { every: Expr, at: Option<Expr> },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Law {
    pub id: String,
    /// The letters it acts on. `a`, `b`, `c` are the ends of one link (only `a`: a node alone); any other letter but `r` must
    /// be found by a reference such as `a.ruler`, given as the value.
    pub on: BTreeMap<String, Option<String>>,
    /// It has `r` in `on`: it drives a reaction.
    pub reacts: bool,
    pub num: BTreeMap<String, Quantity>,
    /// In an order in which each uses only what stands before it.
    pub lets: Vec<(String, Expr)>,
    pub when: Option<Expr>,
    pub timing: Timing,
    pub acts: Vec<Act>,
    pub status: Option<Status>,
    /// The way of an exchange; two laws that exchange the same by the same path are refused when bound.
    pub path: Option<String>,
    /// By what heat becomes motion or stored energy.
    pub makes_work: Option<String>,
    /// Why something comes from or goes to nowhere.
    pub outside: Option<String>,
    /// Laws whose place this one takes.
    pub instead_of: Vec<String>,
    /// Things that are allowed but probably not meant; shown by `check`.
    pub notes: Vec<String>,
}

/// Keys of a law in this build.
pub const KEYS: [&str; 16] = [
    "id",
    "on",
    "num",
    "let",
    "when",
    "event",
    "every",
    "at",
    "do",
    "status",
    "source",
    "path",
    "makes_work",
    "outside",
    "note",
    "instead_of",
];

/// What a law of branch 2 may say besides.
const LATER: [&str; 4] = ["near", "rate", "ask", "choices"];

/// Most actions of one law (design.md, section 6).
const MAX_ACTS: usize = 16;

/// Names with a meaning of their own; no number and no let may take one.
const TAKEN: [&str; 4] = ["w", "l", "left", "q"];

impl Law {
    /// Reads the form of one law (the loop over `s.laws` in `World.__init__`). Units are checked later, by [`super::verify::law`].
    /// Messages start with `law <id>` for an unknown key and with the id alone for all others.
    ///
    /// Not in this build: `near`, `rate`, `ask`, `choices`, each by name ([`crate::LawsError::NotYet`]), before unknown keys are looked for.
    ///
    /// Refused:
    /// * no `do`, or more than 16 actions; `on` without `a`, or with `c` but without `b`; a letter with a dot; a reference that is not `<letter>.<name>`;
    ///   `event` together with `every`; `at` without `every`; a `status` that is none; an empty `makes_work`, `outside` or `path`;
    /// * `draw(` anywhere in `when`: `draw() in a condition would be thrown at every instant; ...` (text of the prototype), and else
    ///   `not_yet("draw()")`;
    /// * a row on `a` and `b` that moves or exchanges and never says `l.`: `acts between two things but reads nothing of what joins them`;
    /// * with `paths` in the book: an energy or move between two ends without one of them: `say with "path" which way it goes, one of air, rays`
    ///   (`end_of`: the letter before the dot counts; `send` does not);
    /// * a let that uses itself, directly or through others, and a let or number called like a letter of `on`, `w`, `l`, `left`, `q` or a number;
    /// * a path that the book does not know, also where none is needed; a letter called `w`, `l` or like a carrier; a letter other than `a b c r`
    ///   without a reference, or one of these with a reference; a reference that starts at no letter of the row or at itself.
    ///
    /// Not in this build either: a reference to a `room` or to something that arrives (`gets.`).
    ///
    /// A note: `one push holds a drive and a brake; only their difference is paid. Write two rows`, if some but not all
    /// [`crate::expr::Node::terms`] of a push read the speed of the pushed thing.
    ///
    /// `carriers` are the names of all carriers, for [`Act::read`].
    pub fn read(units: &Units, settings: &Settings, carriers: &[&str], v: &Value) -> Result<Law> {
        let id = Row::free("law", v)?.str("id")?;
        if let Some(later) = LATER.into_iter().find(|k| v.get(*k).is_some()) {
            return Err(LawsError::not_yet(later).at(id));
        }
        Row::new(&format!("law {id}"), v, &KEYS)?;
        let row = Row::free(id, v)?;
        let on = letters(&row, carriers)?;
        let num = row.quantities(units, "num")?;
        let mut lets = BTreeMap::new();
        for (k, e) in row.pairs("let")? {
            lets.insert(k.to_string(), to_expr(id, k, e)?);
        }
        for name in num.keys().chain(lets.keys()) {
            bare_name(name).map_err(|e| e.at(id))?;
            if on.contains_key(name) || TAKEN.contains(&name.as_str()) {
                return Err(row.fault(format!(
                    "{name} has a meaning of its own; give the number or let another name"
                )));
            }
        }
        if let Some(name) = lets.keys().find(|k| num.contains_key(*k)) {
            return Err(row.fault(format!("{name} is both a number and a let")));
        }
        let when = match row.has("when") {
            true => Some(expr(&row, "when")?),
            false => None,
        };
        let timing = timing(&row)?;
        let given = row.list("do")?;
        if given.is_empty() {
            return Err(row.fault("does nothing; say what under \"do\""));
        }
        if given.len() > MAX_ACTS {
            return Err(row.fault(format!("has {} actions, at most {MAX_ACTS}", given.len())));
        }
        let mut acts = Vec::new();
        for a in given {
            acts.push(Act::read(id, carriers, a)?);
        }
        let status =
            match row.opt_str("status")? {
                None => None,
                Some(s) => Some(Status::named(s).ok_or_else(|| {
                    row.fault("status must be law, fit, model, estimate or decided")
                })?),
            };
        let mut law = Law {
            id: id.to_string(),
            reacts: on.contains_key("r"),
            on,
            num,
            lets: in_order(lets).map_err(|e| e.at(id))?,
            when,
            timing,
            acts,
            status,
            path: said(&row, "path")?,
            makes_work: said(&row, "makes_work")?,
            outside: said(&row, "outside")?,
            instead_of: instead_of(&row)?,
            notes: Vec::new(),
        };
        law.no_draw().map_err(|e| e.at(id))?;
        law.reads_its_link().map_err(|e| e.at(id))?;
        law.says_its_path(settings).map_err(|e| e.at(id))?;
        law.notes = law.mixed_pushes(settings);
        Ok(law)
    }

    /// All expressions of the row.
    pub fn exprs(&self) -> Vec<&Expr> {
        let mut out: Vec<&Expr> = self.lets.iter().map(|(_, e)| e).collect();
        out.extend(&self.when);
        if let Timing::Every { every, at } = &self.timing {
            out.push(every);
            out.extend(at);
        }
        out.extend(self.acts.iter().flat_map(Act::exprs));
        out
    }

    /// The lets of a running row are read at every instant too, so a draw in one is as wrong as in `when`.
    fn no_draw(&self) -> Result<()> {
        let draws = |e: &Expr| calls(&e.node, "draw");
        let always = self.when.as_ref().is_some_and(draws)
            || (self.timing == Timing::Running && self.lets.iter().any(|(_, e)| draws(e)));
        if always && !matches!(self.timing, Timing::Every { .. }) {
            return Err(LawsError::why("draw() in a condition would be thrown at every instant; give the row a \"rate\", or a date with \"every\""));
        }
        if self.exprs().into_iter().any(draws) {
            return Err(LawsError::not_yet("draw()"));
        }
        Ok(())
    }

    fn reads_its_link(&self) -> Result<()> {
        let exchanges = self.acts.iter().any(|a| {
            matches!(
                a,
                Act::Energy { .. }
                    | Act::Move { .. }
                    | Act::Send {
                        energy: Some(_),
                        ..
                    }
            )
        });
        let changes = |a: &Act| matches!(a, Act::State { letter, .. } if letter == "l");
        let reads = |e: &Expr| e.node.names().iter().any(|n| n.starts_with("l."));
        if self.on.contains_key("b")
            && exchanges
            && !self.acts.iter().any(changes)
            && !self.exprs().into_iter().any(reads)
        {
            return Err(LawsError::why(
                "acts between two things but reads nothing of what joins them",
            ));
        }
        Ok(())
    }

    /// A path that the book does not know is refused also where none is needed: it would never be compared.
    fn says_its_path(&self, settings: &Settings) -> Result<()> {
        let Some(paths) = &settings.paths else {
            return Ok(());
        };
        let between = self.acts.iter().any(|a| match a {
            Act::Energy { from, to, .. } | Act::Move { from, to, .. } => end_of(from) != end_of(to),
            _ => false,
        });
        let known = match &self.path {
            Some(p) => paths.contains(p),
            None => !between,
        };
        if known {
            return Ok(());
        }
        let all: Vec<&str> = paths.iter().map(String::as_str).collect();
        Err(LawsError::why(format!(
            "say with \"path\" which way it goes, one of {}",
            all.join(", ")
        )))
    }

    /// A drive and a brake in one push. The speed counts also where it is read through a let.
    fn mixed_pushes(&self, settings: &Settings) -> Vec<String> {
        let mut notes = Vec::new();
        for a in &self.acts {
            let Act::Push {
                force, along, of, ..
            } = a
            else {
                continue;
            };
            let Some(m) = settings.motions.get(along) else {
                continue;
            };
            let speed = format!("{of}.{}", m.speed);
            let mut readers: BTreeSet<&str> = BTreeSet::from([speed.as_str()]);
            for (name, e) in &self.lets {
                if !readers.is_disjoint(&e.node.names()) {
                    readers.insert(name);
                }
            }
            let terms = force.node.terms();
            let slowed = terms
                .iter()
                .filter(|t| !readers.is_disjoint(&t.names()))
                .count();
            if slowed > 0 && slowed < terms.len() {
                notes.push(
                    "one push holds a drive and a brake; only their difference is paid. Write two rows"
                        .to_string(),
                );
            }
        }
        notes.dedup();
        notes
    }
}

/// Reads `on`: a list of letters, or an object whose values are references (null or "" for an end of a link).
fn letters(row: &Row<'_>, carriers: &[&str]) -> Result<BTreeMap<String, Option<String>>> {
    let bad = || row.fault("on must be a list of letters, or an object of letters and references");
    let mut given: Vec<(String, Option<String>)> = Vec::new();
    match row.need("on")? {
        Value::Array(_) => given.extend(row.texts("on")?.into_iter().map(|l| (l, None))),
        Value::Object(_) => {
            for (l, v) in row.pairs("on")? {
                let from = match v {
                    Value::Null => None,
                    Value::String(s) if s.is_empty() => None,
                    Value::String(s) => Some(s.clone()),
                    _ => return Err(bad()),
                };
                given.push((l.to_string(), from));
            }
        }
        _ => return Err(bad()),
    }
    let mut on = BTreeMap::new();
    for (l, from) in given {
        if !is_name(&l) {
            return Err(row.fault(format!("\"{l}\" is no letter")));
        }
        if l == "w" || l == "l" || carriers.contains(&l.as_str()) {
            return Err(row.fault(format!(
                "{l} has a meaning of its own; choose another letter"
            )));
        }
        let of_link = matches!(l.as_str(), "a" | "b" | "c" | "r");
        if of_link && from.is_some() {
            return Err(row.fault(format!("{l} is no reference; choose another letter for it")));
        }
        if !of_link && from.is_none() {
            return Err(row.fault(format!(
                "say where {l} is found, by a reference such as {{\"{l}\":\"a.x\"}}"
            )));
        }
        if on.insert(l.clone(), from).is_some() {
            return Err(row.fault(format!("on names {l} twice")));
        }
    }
    if !on.contains_key("a") {
        return Err(row.fault("on needs a, the thing it acts on"));
    }
    if on.contains_key("c") && !on.contains_key("b") {
        return Err(row.fault("on has c, the third end of a link, but no b"));
    }
    for (l, from) in &on {
        if let Some(from) = from {
            reference(&on, l, from).map_err(|e| e.at(row.at))?;
        }
    }
    Ok(on)
}

/// Checks one reference: its form, and that it starts at a letter which does not hang on it.
fn reference(on: &BTreeMap<String, Option<String>>, l: &str, from: &str) -> Result<()> {
    let Some((base, name)) = from.split_once('.') else {
        return Err(LawsError::why(format!(
            "{l}: \"{from}\" is no reference; write a letter, a dot and a name, such as a.x"
        )));
    };
    readable_reference(name)?;
    let mut at = base;
    for _ in 0..=on.len() {
        match on.get(at) {
            None => {
                return Err(LawsError::why(format!(
                    "{l}: {from} starts at {at}, which is not on the row"
                )))
            }
            Some(_) if at == "r" => {
                return Err(LawsError::why(format!("{l}: a reaction has no references")))
            }
            Some(None) => return Ok(()),
            // The form of this one is told when its own turn comes.
            Some(Some(next)) => at = next.split_once('.').map_or(next.as_str(), |(b, _)| b),
        }
    }
    Err(LawsError::why(format!("{l} is found from itself")))
}

/// The part of a reference after the letter.
pub(super) fn readable_reference(name: &str) -> Result<()> {
    if name == "room" {
        return Err(LawsError::not_yet("room (rooms)"));
    }
    if name.starts_with("gets.") {
        return Err(LawsError::not_yet(format!("the reference {name}")));
    }
    if !is_name(name) {
        return Err(LawsError::why(format!("\"{name}\" is no reference")));
    }
    Ok(())
}

fn timing(row: &Row<'_>) -> Result<Timing> {
    let event = row.flag("event")?;
    match (event, row.has("every"), row.has("at")) {
        (true, true, _) => Err(row.fault("say \"event\" or \"every\", not both")),
        (_, false, true) => Err(row.fault("\"at\" needs \"every\"")),
        (true, false, false) => Ok(Timing::Event),
        (false, false, false) => Ok(Timing::Running),
        (false, true, at) => Ok(Timing::Every {
            every: expr(row, "every")?,
            at: match at {
                true => Some(expr(row, "at")?),
                false => None,
            },
        }),
    }
}

/// A text that must say something if it is there.
fn said(row: &Row<'_>, key: &str) -> Result<Option<String>> {
    match row.opt_str(key)? {
        Some(s) if s.trim().is_empty() => Err(row.fault(format!("{key} says nothing"))),
        s => Ok(s.map(str::to_string)),
    }
}

/// One id or a list of ids; a set, so its order means nothing.
fn instead_of(row: &Row<'_>) -> Result<Vec<String>> {
    let ids: BTreeSet<String> = match row.get("instead_of") {
        Some(Value::String(s)) => BTreeSet::from([s.clone()]),
        _ => row.texts("instead_of")?.into_iter().collect(),
    };
    Ok(ids.into_iter().collect())
}

/// Whose account an end belongs to (`end_of` of kernel.py).
fn end_of(e: &End) -> &str {
    match e {
        End::Node(letter) | End::Store { letter, .. } => letter,
        End::Carrier(id) => id,
        End::World => "w",
    }
}

/// Is a function called anywhere in the tree?
fn calls(node: &Node, function: &str) -> bool {
    let mut todo = vec![node];
    while let Some(n) = todo.pop() {
        if matches!(n, Node::Call { name, .. } if name == function) {
            return true;
        }
        todo.extend(n.parts());
    }
    false
}

/// Sorts named expressions so that each uses only what stands before it; among those that are free, by name. So the order of keys in a file
/// means nothing. A circle is refused: `x is worked out from itself`. (The prototype takes the order of the file.)
pub fn in_order(mut lets: BTreeMap<String, Expr>) -> Result<Vec<(String, Expr)>> {
    let mut out = Vec::new();
    while !lets.is_empty() {
        let waits = |e: &Expr| {
            let names = e.node.names();
            names
                .into_iter()
                .find(|n| lets.contains_key(*n))
                .map(str::to_string)
        };
        let free = lets.iter().find(|(_, e)| waits(e).is_none());
        let Some(name) = free.map(|(k, _)| k.clone()) else {
            // Everything left waits for something left: going from one to the next must come to a circle.
            let mut seen = BTreeSet::new();
            let mut at = lets.keys().next().cloned();
            while let Some(k) = at {
                if !seen.insert(k.clone()) {
                    return Err(LawsError::why(format!("{k} is worked out from itself")));
                }
                at = lets.get(&k).and_then(waits);
            }
            return Err(LawsError::why("the lets have no order"));
        };
        if let Some(e) = lets.remove(&name) {
            out.push((name, e));
        }
    }
    Ok(out)
}
