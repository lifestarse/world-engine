//! Described things: nodes and links, as they are placed (`add`, `add_node`, `add_link`, `state`, `word` of kernel.py).
use crate::book::settings::{FIXED_LINK, FIXED_NODE, PACE};
use crate::book::{Book, Grain};
use crate::error::{LawsError, Result};
use crate::json::Row;
use crate::quantity::Quantity;
use crate::text::g;
use crate::unit::Dim;
use serde_json::Value;
use std::collections::BTreeMap;

/// Most nodes of one thing (design.md, section 6).
pub const MAX_NODES: usize = 200;

const THING_KEYS: [&str; 2] = ["nodes", "links"];
const NODE_KEYS: [&str; 8] = [
    "stuff", "energy", "state", "par", "ref", "outside", "T", "age",
];
const LINK_KEYS: [&str; 5] = ["a", "b", "c", "par", "state"];
const STATE_KEYS: [&str; 5] = ["value", "scale", "min", "max", "about"];
/// The temperature at which a kind has the energy content of its row, K.
const T0: f64 = 298.15;
/// A node whose stuff has a heat capacity of at most this, J/K, has no temperature.
pub(crate) const LEAST_CAPACITY: f64 = 1e-24;

/// A plain number that is not kept.
#[derive(Clone, Debug, PartialEq)]
pub struct StateRow {
    pub value: f64,
    /// The change that matters for the length of a step; 0.001.
    pub scale: f64,
    pub min: Option<f64>,
    pub max: Option<f64>,
}

/// All values are in the units of the book.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct NodeRow {
    pub stuff: BTreeMap<String, f64>,
    /// Named stores, J.
    pub energy: BTreeMap<String, f64>,
    pub state: BTreeMap<String, StateRow>,
    pub par: BTreeMap<String, f64>,
    /// A node of this thing, a node elsewhere (`thing.node`), or a text that names nobody here.
    pub refs: BTreeMap<String, String>,
    /// So large that nothing changes it.
    pub outside: bool,
    /// K; None: the `T_air` of the world.
    pub temperature: Option<f64>,
    /// Seconds at the start.
    pub age: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct LinkRow {
    /// Nodes of this thing, or `thing.node`.
    pub a: String,
    pub b: String,
    pub c: Option<String>,
    pub par: BTreeMap<String, f64>,
    pub state: BTreeMap<String, StateRow>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Thing {
    pub id: String,
    pub nodes: BTreeMap<String, NodeRow>,
    pub links: Vec<LinkRow>,
}

impl Thing {
    /// Reads one thing. Keys: thing: nodes links; node: stuff energy state par ref outside T age; link: a b c par state; a state that is an object:
    /// value scale min max about. Messages start with `thing <id>`, `node <id>.<node>` or `link <id>#<n>` (from 0) for unknown keys and with
    /// `<id>.<node>` or `<id>#<n>` for all others.
    ///
    /// Not in this build: `count` (`count (groups)`), `in` (`in (rooms)`), the word `time_rate` other than 1.
    ///
    /// Refused:
    /// * a store of energy, unless it is a field, with less than nothing in it;
    /// * no node; more than [`MAX_NODES`]; a name with a dot, `#`, `~`, `/`, `>`, `@` or a blank;
    /// * `unknown kind x; describe it first`; `5 kg has unit kg, needs coin` for stuff in a wrong unit; `less than nothing of x`;
    ///   more than the ledger holds ([`crate::book::Grain::most`]): `x: 1e+30 is more than the ledger can hold (2.48e+27)`, for energies and for the
    ///   heat of all stuff too;
    /// * a word that the book does not explain ([`crate::book::Settings::word`]), or in another unit: `x is kg, the book says m (meaning)`; an energy whose word is not in J and is no field;
    ///   one word twice in a node (as par and state, say);
    /// * `x is a store, not a state` (a kind, or a word that the kernel works out);
    /// * a state in the unit of a kind that is not counted in kg, without `"about": true`: `x counts something that is kept; describe a kind and put it
    ///   under stuff, or say "about": true if it only speaks of them`;
    /// * a state outside its own min and max, a scale not above 0; a negative T or age; a T on a node whose stuff has no heat capacity (it would
    ///   be lost); no T on a node with heat capacity where the world has no `T_air`;
    /// * a node that has the speed of a motion both as state and as number; an outside node with a speed other than 0. A world refuses that
    ///   too, but a check of the rows alone places nothing, so it is told here;
    /// * `link to unknown node x` (an end in another thing is let through here: [`Thing::far_ends`]); a link without `b`; one node at both ends; a reference called
    ///   `says` or `from`.
    pub fn read(book: &Book, id: &str, v: &Value) -> Result<Thing> {
        let at = format!("thing {id}");
        let row = Row::new(&at, v, &THING_KEYS)?;
        good_name(id).map_err(|e| e.at(&at))?;
        let entries = row.pairs("nodes")?;
        if entries.is_empty() {
            return Err(row.fault("has no node"));
        }
        if entries.len() > MAX_NODES {
            let n = entries.len();
            return Err(row.fault(format!("has {n} nodes; {MAX_NODES} is the most")));
        }
        let mut nodes = BTreeMap::new();
        for (name, node) in entries {
            let short = format!("{id}.{name}");
            good_name(name).map_err(|e| e.at(&short))?;
            nodes.insert(name.to_string(), read_node(book, &short, node)?);
        }
        let mut links = Vec::new();
        for (i, link) in row.list("links")?.iter().enumerate() {
            links.push(read_link(book, id, &nodes, &format!("{id}#{i}"), link)?);
        }
        Ok(Thing {
            id: id.to_string(),
            nodes,
            links,
        })
    }

    /// The ends of links that lie in other things: the name of the link (`<id>#<n>`), the other thing and its node. [`Thing::read`] sees one
    /// thing only, so whether they are there is for those to tell who know the others.
    pub fn far_ends(&self) -> Vec<(String, &str, &str)> {
        let mut out = Vec::new();
        for (i, link) in self.links.iter().enumerate() {
            let ends = [Some(&link.a), Some(&link.b), link.c.as_ref()];
            for (thing, node) in ends.into_iter().flatten().filter_map(|x| x.split_once('.')) {
                if thing != self.id {
                    out.push((format!("{}#{i}", self.id), thing, node));
                }
            }
        }
        out
    }
}

/// A name that can stand in a path: `thing.node`, `thing#0`.
pub(crate) fn good_name(name: &str) -> Result<()> {
    let bad = |c: char| c.is_whitespace() || c.is_control() || ".#~/>@".contains(c);
    if name.is_empty() || name.contains(bad) {
        return Err(LawsError::why(format!(
            "\"{name}\" cannot be a name; leave out blanks and . # ~ / > @"
        )));
    }
    Ok(())
}

fn read_node(book: &Book, at: &str, v: &Value) -> Result<NodeRow> {
    let long = format!("node {at}");
    let row = Row::free(at, v)?;
    for (key, what) in [("count", "count (groups)"), ("in", "in (rooms)")] {
        if row.has(key) {
            return Err(LawsError::not_yet(what).at(at));
        }
    }
    Row::new(&long, v, &NODE_KEYS)?;

    let kelvin = book.units.parse("K")?;
    let seconds = book.units.parse("s")?;
    let mut words = Words::new(book, at, &FIXED_NODE);
    let mut out = NodeRow {
        outside: row.flag("outside")?,
        ..NodeRow::default()
    };
    for (kind, x) in row.pairs("stuff")? {
        out.stuff
            .insert(kind.to_string(), read_stuff(book, at, kind, x)?);
    }
    if let Some(x) = row.get("T") {
        out.temperature = Some(not_negative(book, at, "T", x, &kelvin)?);
    }
    if let Some(x) = row.get("age") {
        out.age = not_negative(book, at, "age", x, &seconds)?;
    }
    let mut capacity = 0.0;
    for (kind, amount) in &out.stuff {
        capacity += amount * book.kinds.get(kind).map_or(0.0, |k| k.c_p);
    }
    let t = warmth(book, at, out.temperature, capacity)?;
    let heat = out.stuff.iter().filter_map(|(kind, amount)| {
        let k = book.kinds.get(kind)?;
        Some(amount * (k.h + k.c_p * (t - T0)))
    });
    in_ledger(at, "heat", heat.sum(), Grain::Fine)?;
    for (name, x) in row.pairs("energy")? {
        out.energy.insert(name.to_string(), words.energy(name, x)?);
    }
    for (name, x) in row.pairs("par")? {
        out.par.insert(name.to_string(), words.par(name, x)?);
    }
    for (name, x) in row.pairs("state")? {
        out.state.insert(name.to_string(), words.state(name, x)?);
    }
    for (name, x) in row.pairs("ref")? {
        out.refs.insert(name.to_string(), read_ref(at, name, x)?);
    }
    if out.outside {
        let moves =
            |m: &&crate::book::Motion| out.state.get(&m.speed).is_some_and(|s| s.value != 0.0);
        if let Some(m) = book.settings.motions.values().find(moves) {
            return Err(LawsError::why(format!(
                "is outside and has a speed {} other than 0; nothing can push what nothing changes",
                m.speed
            ))
            .at(at));
        }
    }
    Ok(out)
}

fn read_stuff(book: &Book, at: &str, kind: &str, v: &Value) -> Result<f64> {
    let Some(k) = book.kinds.get(kind) else {
        return Err(LawsError::why(format!("unknown kind {kind}; describe it first")).at(at));
    };
    let x = measured(book, at, kind, v, &k.dim)?;
    if x < 0.0 {
        return Err(LawsError::why(format!("less than nothing of {kind}")).at(at));
    }
    in_ledger(at, kind, x, k.grain)?;
    Ok(x)
}

fn read_ref(at: &str, name: &str, v: &Value) -> Result<String> {
    let fault = |why: String| Err(LawsError::why(why).at(at));
    if matches!(name, "says" | "from") {
        return fault(format!(
            "a reference must not be called {name}; signals use that word"
        ));
    }
    good_name(name).map_err(|e| e.at(at))?;
    match v {
        Value::String(s) if !s.is_empty() => Ok(s.clone()),
        _ => fault(format!("{name}: a reference must be a text")),
    }
}

/// The temperature at which the stuff of a node is placed, K: `given`, else the `T_air` of the world.
///
/// A node whose stuff has no heat capacity (`capacity`, J/K) has no temperature. A T given there would be lost, so it is
/// refused; without one the energy content at `T0` is all there is, and no `T_air` is asked for.
pub(crate) fn warmth(book: &Book, at: &str, given: Option<f64>, capacity: f64) -> Result<f64> {
    match (given, capacity > LEAST_CAPACITY) {
        (Some(t), true) => Ok(t),
        (Some(_), false) => Err(LawsError::why(
            "has a T, but holds nothing that can have a temperature; give it stuff with c_p",
        )
        .at(at)),
        (None, true) => air(book, at, &book.units.parse("K")?),
        (None, false) => Ok(T0),
    }
}

/// The temperature of a node that gives none.
fn air(book: &Book, at: &str, kelvin: &Dim) -> Result<f64> {
    match book.settings.world.get("T_air") {
        Some(q) => q.in_unit(&book.units, kelvin).map_err(|e| {
            LawsError::why(format!("the T_air of the world cannot be used: {e}")).at(at)
        }),
        None => Err(LawsError::why("give it a T; the world has no T_air").at(at)),
    }
}

fn read_link(
    book: &Book,
    id: &str,
    nodes: &BTreeMap<String, NodeRow>,
    at: &str,
    v: &Value,
) -> Result<LinkRow> {
    Row::new(&format!("link {at}"), v, &LINK_KEYS)?;
    let row = Row::free(at, v)?;
    // An end with a dot belongs to a thing that may not be there yet; only its form can be told here.
    let end = |key: &str| -> Result<Option<String>> {
        let Some(name) = row.opt_str(key)? else {
            return Ok(None);
        };
        let known = match name.split_once('.') {
            None => nodes.contains_key(name),
            Some((thing, node)) => {
                good_name(thing).is_ok()
                    && good_name(node).is_ok()
                    && (thing != id || nodes.contains_key(node))
            }
        };
        if known {
            Ok(Some(name.to_string()))
        } else {
            Err(row.fault(format!("link to unknown node {name}")))
        }
    };
    let (Some(a), Some(b)) = (end("a")?, end("b")?) else {
        return Err(row.fault("a link needs two ends, a and b"));
    };
    let c = end("c")?;
    let own = format!("{id}.");
    let bare = |x: &str| x.strip_prefix(&own).unwrap_or(x).to_string();
    if bare(&a) == bare(&b) {
        return Err(row.fault(format!("has {a} at both ends")));
    }
    let mut words = Words::new(book, at, &FIXED_LINK);
    let mut par = BTreeMap::new();
    for (name, x) in row.pairs("par")? {
        par.insert(name.to_string(), words.par(name, x)?);
    }
    let mut state = BTreeMap::new();
    for (name, x) in row.pairs("state")? {
        state.insert(name.to_string(), words.state(name, x)?);
    }
    Ok(LinkRow {
        a,
        b,
        c,
        par,
        state,
    })
}

/// The free words of one node or link: each is explained in the book and given once.
struct Words<'a> {
    book: &'a Book,
    at: &'a str,
    /// Words that the kernel works out here.
    fixed: &'a [&'a str],
    /// Where each word was given.
    given: BTreeMap<String, &'static str>,
}

impl<'a> Words<'a> {
    fn new(book: &'a Book, at: &'a str, fixed: &'a [&'a str]) -> Words<'a> {
        Words {
            book,
            at,
            fixed,
            given: BTreeMap::new(),
        }
    }

    fn fault(&self, why: String) -> LawsError {
        LawsError::why(why).at(self.at)
    }

    fn once(&mut self, name: &str, place: &'static str) -> Result<()> {
        match self.given.insert(name.to_string(), place) {
            Some(first) => Err(self.fault(format!(
                "{name} is given under {first} and under {place}; one of them must go"
            ))),
            None => Ok(()),
        }
    }

    /// The value of a word in its own unit (`word` of kernel.py).
    fn value(&self, name: &str, v: &Value) -> Result<f64> {
        let word = self.book.settings.word(name).map_err(|e| e.at(self.at))?;
        let q = self.quantity(name, v)?;
        if q.dim != word.dim {
            return Err(self.other_unit(name, &q.dim, &word.dim, &word.meaning));
        }
        Ok(q.value)
    }

    fn quantity(&self, name: &str, v: &Value) -> Result<Quantity> {
        Quantity::from_json(&self.book.units, v).map_err(|e| self.fault(format!("{name}: {e}")))
    }

    fn other_unit(&self, name: &str, is: &Dim, says: &Dim, meaning: &str) -> LawsError {
        let units = &self.book.units;
        self.fault(format!(
            "{name} is {}, the book says {} ({meaning})",
            units.show(is),
            units.show(says)
        ))
    }

    fn energy(&mut self, name: &str, v: &Value) -> Result<f64> {
        self.not_fixed(name)?;
        self.once(name, "energy")?;
        let joule = self.book.units.parse("J")?;
        let x = if self.book.settings.fields.contains(name) {
            measured(self.book, self.at, name, v, &joule)?
        } else {
            let x = self.value(name, v)?;
            let word = self.book.settings.word(name).map_err(|e| e.at(self.at))?;
            if word.dim != joule {
                return Err(self.fault(format!(
                    "{name} is {} in the book; a store of energy is in J",
                    self.book.units.show(&word.dim)
                )));
            }
            if x < 0.0 {
                return Err(self.fault(format!("less than nothing of {name}")));
            }
            x
        };
        in_ledger(self.at, name, x, Grain::Fine)?;
        Ok(x)
    }

    fn par(&mut self, name: &str, v: &Value) -> Result<f64> {
        self.not_fixed(name)?;
        self.once(name, "par")?;
        self.even_pace(name, v)?;
        self.value(name, v)
    }

    fn state(&mut self, name: &str, v: &Value) -> Result<StateRow> {
        let settings = &self.book.settings;
        if self.fixed.contains(&name)
            || self.book.kinds.contains_key(name)
            || settings.fields.contains(name)
        {
            return Err(self.fault(format!("{name} is a store, not a state")));
        }
        self.once(name, "state")?;
        let plain;
        let (value, row) = match v {
            Value::Object(_) => {
                let long = format!("state {name} of {}", self.at);
                Row::new(&long, v, &STATE_KEYS)?;
                let row = Row::free(self.at, v)?;
                (row.need("value")?, row)
            }
            _ => {
                plain = Value::Object(serde_json::Map::new());
                (v, Row::free(self.at, &plain)?)
            }
        };
        self.even_pace(name, value)?;
        let q = self.quantity(name, value)?;
        let kilo = self.book.units.parse("kg")?;
        let kept = |k: &crate::book::Kind| k.dim != kilo && k.dim == q.dim;
        if !row.flag("about")? && self.book.kinds.values().any(kept) {
            return Err(self.fault(format!(
                "{name} counts something that is kept; describe a kind and put it under stuff, \
                 or say \"about\": true if it only speaks of them"
            )));
        }
        let value = self.value(name, value)?;
        let side = |key: &str| match row.get(key) {
            None => Ok(None),
            Some(x) => {
                measured(self.book, self.at, &format!("{key} of {name}"), x, &q.dim).map(Some)
            }
        };
        let (min, max) = (side("min")?, side("max")?);
        if min.is_some_and(|m| value < m) || max.is_some_and(|m| value > m) {
            return Err(self.fault(format!(
                "{name} = {} is outside its own range {}..{}",
                g(value, 6),
                g(min.unwrap_or(f64::NEG_INFINITY), 6),
                g(max.unwrap_or(f64::INFINITY), 6)
            )));
        }
        let scale = row.opt_num("scale")?.unwrap_or(1e-3);
        if !(scale > 0.0) {
            return Err(self.fault(format!("the scale of {name} must be above 0")));
        }
        Ok(StateRow {
            value,
            scale,
            min,
            max,
        })
    }

    fn not_fixed(&self, name: &str) -> Result<()> {
        if self.fixed.contains(&name) {
            return Err(self.fault(format!(
                "\"{name}\" is worked out by the kernel; it cannot be given"
            )));
        }
        Ok(())
    }

    /// Time runs everywhere alike in this build.
    fn even_pace(&self, name: &str, v: &Value) -> Result<()> {
        if name == PACE && self.quantity(name, v)? != Quantity::plain(1.0) {
            return Err(LawsError::not_yet(format!("{PACE} other than 1")).at(self.at));
        }
        Ok(())
    }
}

/// The value of `v` in the unit `want`; else `x: 5 kg has unit kg, needs coin`.
fn measured(book: &Book, at: &str, name: &str, v: &Value, want: &Dim) -> Result<f64> {
    let units = &book.units;
    let q =
        Quantity::from_json(units, v).map_err(|e| LawsError::why(format!("{name}: {e}")).at(at))?;
    if q.dim != *want {
        let text = v.as_str().map_or_else(|| v.to_string(), str::to_string);
        return Err(LawsError::why(format!(
            "{name}: {text} has unit {}, needs {}",
            units.show(&q.dim),
            units.show(want)
        ))
        .at(at));
    }
    Ok(q.value)
}

fn not_negative(book: &Book, at: &str, name: &str, v: &Value, want: &Dim) -> Result<f64> {
    let x = measured(book, at, name, v, want)?;
    if x < 0.0 {
        return Err(LawsError::why(format!("{name} is below 0")).at(at));
    }
    Ok(x)
}

/// Refuses what the whole grains of the ledger cannot count.
fn in_ledger(at: &str, name: &str, x: f64, grain: Grain) -> Result<()> {
    let most = grain.most();
    if x.abs() < most {
        return Ok(());
    }
    Err(LawsError::why(format!(
        "{name}: {} is more than the ledger can hold ({})",
        g(x, 3),
        g(most, 3)
    ))
    .at(at))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_ends_in_other_things_are_told_with_their_link() {
        let link = |a: &str, b: &str, c: Option<&str>| LinkRow {
            a: a.to_string(),
            b: b.to_string(),
            c: c.map(str::to_string),
            par: BTreeMap::new(),
            state: BTreeMap::new(),
        };
        let thing = Thing {
            id: "x".to_string(),
            nodes: BTreeMap::new(),
            links: vec![
                link("n", "x.o", None),
                link("y.p", "n", Some("z.q")),
                link("n", "o", Some("y.r")),
            ],
        };
        let name = |s: &str| s.to_string();
        assert_eq!(
            thing.far_ends(),
            [
                (name("x#1"), "y", "p"),
                (name("x#1"), "z", "q"),
                (name("x#2"), "y", "r"),
            ]
        );
    }
}
