//! What the names in a law mean before it is bound to a place: their units only (`World.read` of kernel.py).
use super::law::readable_reference;
use super::{Book, Kind, Law, Reaction};
use crate::error::{LawsError, Result};
use crate::expr::code::Op;
use crate::expr::{compile, Named, Node, Scope, Ty};
use crate::formula::{FormulaId, Signature};
use crate::unit::{Dim, Units};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, PoisonError};

/// The names of one law, with one of its reactions. Every number that only a world knows is an `Op::Slot` with the number 0;
/// the code made with this scope is thrown away.
///
/// | Name | Unit |
/// |---|---|
/// | `w.<constant>`, `w.<cycle>` | of the constant; a cycle is the plain share 0..1 |
/// | `l.far` `l.age` | m, s |
/// | `l.<word>` | of the word |
/// | `r.<number>` | of the number of the reaction |
/// | `a.T m C heat gas gaskg age` | K, kg, J K^-1, J, mol, kg, s |
/// | `a.kg.<kind>`, `a.n.<kind>` | of the kind; of a tag: the one unit of all kinds that carry it, else refused |
/// | `a.gets.<carrier>.<felt>` | of the felt value |
/// | `a.<field>` | J |
/// | `a.<word>` | of the word |
/// | `left`, `q` | with a reaction: the unit of what is used up and is no gas (kg if there are several), J per that unit |
/// | a number or a let of the row | its own |
///
/// `a.count`, `a.aboard`, `a.in`, `a.gets.<carrier>.says`, `.from` and `.back` are not in this build. `l.` needs a row on a link.
/// Everything else is refused: an unknown letter, constant, kind, carrier, felt value, or a word that
/// nobody explained ([`super::Settings::word`]).
///
/// Calls: `sum(x)`, `most(x)`, `least(x)` (`most` and `least` with a second input for the case of no neighbour) work out `x` with `b` as the
/// neighbour and `l` as the link, over all links. With the second input `b.<reference>` they go over everybody who names `a` under that
/// reference; there is no link then, only `l.far`. Rooms (`b.room`) and any other second input of `sum` are not in this build.
/// `same(a.x, b)` and `known(a.x)` compare references: truths. Their inputs are letters or `<letter>.<name>`.
pub struct LawScope<'a> {
    book: &'a Book,
    law: &'a Law,
    reaction: Option<&'a Reaction>,
    /// Lets already worked out, in order. Empty when `kept` has them.
    lets: Vec<(String, Named)>,
    /// What was found out before about the same law of the same book.
    kept: Option<Arc<Meaning>>,
    /// Inside `sum`, `most` or `least`: `b` and `l` are there also in a row on `a` alone.
    met: Option<Met>,
}

/// What the names of the laws of a book mean, kept from the first time a law is bound. It hangs on the book alone and on no place, and a law is bound
/// at every place and each time that something there changes. A copy of a book starts with nothing, for it may be changed.
#[derive(Default)]
pub struct Meanings(Mutex<BTreeMap<String, BTreeMap<String, Arc<Meaning>>>>);

impl Clone for Meanings {
    fn clone(&self) -> Meanings {
        Meanings::default()
    }
}

impl std::fmt::Debug for Meanings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Meanings")
    }
}

/// The names of one law with one of its reactions. Only what has a meaning is kept; a fault is found anew each time.
#[derive(Debug)]
struct Meaning {
    lets: Vec<(String, Named)>,
    /// On the row, at a neighbour over a link, at one that names `a`.
    names: [Mutex<BTreeMap<String, Named>>; 3],
    calls: Mutex<Vec<(usize, String, Vec<Node>, Option<Named>)>>,
}

/// How the neighbour `b` of a `sum` hangs together with `a`.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(crate) enum Met {
    Link,
    /// It names `a` under a reference.
    Reference,
}

/// Whom `sum`, `most` and `least` go over.
#[derive(Copy, Clone, Debug, PartialEq)]
pub(crate) enum Over<'n> {
    /// The other end of each link. The input is for the case of no neighbour.
    Links(Option<&'n Node>),
    /// Everybody who names `a` under this reference.
    Naming(&'n str),
}

impl Over<'_> {
    pub(crate) fn met(self) -> Met {
        match self {
            Over::Links(_) => Met::Link,
            Over::Naming(_) => Met::Reference,
        }
    }
}

/// The inputs of `sum`, `most` or `least`: what is worked out for each neighbour, and who they are.
pub(crate) fn over<'n>(name: &str, plain: &'n [Node]) -> Result<(&'n Node, Over<'n>)> {
    let (x, second) = match plain {
        [x] => return Ok((x, Over::Links(None))),
        [x, second] => (x, second),
        _ => return Err(LawsError::why(format!("{name}(x) expected"))),
    };
    let reference = match second {
        Node::Name(n) => n.strip_prefix("b.").filter(|r| !r.contains('.')),
        _ => None,
    };
    match reference {
        None | Some("room") if name == "sum" => Err(LawsError::not_yet("sum with a second input")),
        None => Ok((x, Over::Links(Some(second)))),
        Some(r) => {
            readable_reference(r)?;
            Ok((x, Over::Naming(r)))
        }
    }
}

impl<'a> LawScope<'a> {
    /// Works out the lets too, so a fault in one shows here. A let is copied in whole at each use, as it is where the law acts
    /// (`PlaceScope::prepare`). So a law that would be too long at every place is refused here already.
    pub fn new(
        book: &'a Book,
        law: &'a Law,
        reaction: Option<&'a Reaction>,
    ) -> Result<LawScope<'a>> {
        let mut scope = LawScope {
            book,
            law,
            reaction,
            lets: Vec::new(),
            kept: None,
            met: None,
        };
        for (name, e) in &law.lets {
            let (code, ty) = compile(&e.node, &mut scope)?;
            let ops = code.ops().to_vec();
            scope.lets.push((name.clone(), Named { ops, ty }));
        }
        Ok(scope)
    }

    /// As [`LawScope::new`], for a law that is bound: what was found out once about it is not found out again. So the book may not change any more.
    pub(crate) fn kept(
        book: &'a Book,
        law: &'a Law,
        reaction: Option<&'a Reaction>,
    ) -> Result<LawScope<'a>> {
        // No reaction has an empty name.
        let by = reaction.map_or("", |r| r.id.as_str());
        let all = || {
            book.meanings
                .0
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
        };
        let held = all().get(&law.id).and_then(|m| m.get(by)).cloned();
        let kept = match held {
            Some(kept) => kept,
            None => {
                let made = Arc::new(Meaning {
                    lets: LawScope::new(book, law, reaction)?.lets,
                    names: Default::default(),
                    calls: Mutex::default(),
                });
                let mut all = all();
                let its = all.entry(law.id.clone()).or_default();
                its.entry(by.to_string()).or_insert(made).clone()
            }
        };
        Ok(LawScope {
            book,
            law,
            reaction,
            lets: Vec::new(),
            kept: Some(kept),
            met: None,
        })
    }

    /// Where names are looked up now, as a place in [`Meaning::names`].
    fn stand(&self) -> usize {
        match self.met {
            None => 0,
            Some(Met::Link) => 1,
            Some(Met::Reference) => 2,
        }
    }

    /// Goes to a neighbour, or back to the row; gives where it was before.
    pub(crate) fn meet(&mut self, met: Option<Met>) -> Option<Met> {
        std::mem::replace(&mut self.met, met)
    }

    fn in_unit(&self, unit: &str) -> Result<Named> {
        Ok(slot(self.book.units.parse(unit)?))
    }

    /// Does this letter stand for a node here?
    fn is_node(&self, letter: &str) -> bool {
        let of_row = letter != "r" && self.law.on.contains_key(letter);
        of_row || (self.met.is_some() && letter == "b")
    }

    fn of_world(&self, what: &str) -> Result<Named> {
        let s = &self.book.settings;
        if let Some(q) = s.world.get(what) {
            return Ok(constant(q.value, q.dim.clone()));
        }
        if s.cycles.contains_key(what) {
            return Ok(slot(Dim::none()));
        }
        Err(LawsError::why(format!(
            "no constant or cycle \"{what}\" in the book"
        )))
    }

    fn of_link(&self, what: &str) -> Result<Named> {
        if self.met.is_none() && !self.law.on.contains_key("b") {
            return Err(LawsError::why(format!(
                "l.{what} needs a link: a row with b in \"on\", or sum()"
            )));
        }
        match what {
            "far" => self.far(),
            _ if self.met == Some(Met::Reference) => Err(LawsError::why(format!(
                "l.{what}: who names a has no link to it; only l.far can be read"
            ))),
            "age" => self.in_unit("s"),
            _ => Ok(slot(self.book.settings.word(what)?.dim.clone())),
        }
    }

    /// The distance is worked out from the words x, y and z, so they must be lengths.
    fn far(&self) -> Result<Named> {
        let units = &self.book.units;
        let metre = units.parse("m")?;
        for axis in AXES {
            let word = self.book.settings.words.get(axis);
            if let Some(w) = word.filter(|w| w.dim != metre) {
                return Err(LawsError::why(format!(
                    "l.far is worked out from {axis}, which has unit {}, needs m",
                    units.show(&w.dim)
                )));
            }
        }
        Ok(slot(metre))
    }

    fn of_reaction(&self, what: &str) -> Result<Named> {
        let Some(r) = self.reaction else {
            return Err(LawsError::why(format!("r.{what} needs r in \"on\"")));
        };
        match r.num.get(what) {
            Some(q) => Ok(constant(q.value, q.dim.clone())),
            None => Err(LawsError::why(format!(
                "reaction {} has no number \"{what}\"",
                r.id
            ))),
        }
    }

    fn of_node(&self, what: &str) -> Result<Named> {
        if let Some(kind) = what.strip_prefix("kg.").or_else(|| what.strip_prefix("n.")) {
            return Ok(slot(counted_in(self.book, kind)?.clone()));
        }
        if let Some(arrived) = what.strip_prefix("gets.") {
            return self.arrived(arrived);
        }
        match what {
            "T" => self.in_unit("K"),
            "m" | "gaskg" => self.in_unit("kg"),
            "C" => self.in_unit("J K^-1"),
            "heat" => self.in_unit("J"),
            "gas" => self.in_unit("mol"),
            "age" => self.in_unit("s"),
            "count" => Err(LawsError::not_yet("count (groups)")),
            "aboard" => Err(LawsError::not_yet("aboard (rooms)")),
            "in" => Err(LawsError::not_yet("in (rooms)")),
            _ if self.book.settings.fields.contains(what) => self.in_unit("J"),
            _ => Ok(slot(self.book.settings.word(what)?.dim.clone())),
        }
    }

    /// `<carrier>.<felt>`.
    fn arrived(&self, what: &str) -> Result<Named> {
        let (id, felt) = what.split_once('.').unwrap_or((what, ""));
        let Some(c) = self.book.carriers.get(id) else {
            return Err(LawsError::why(format!("unknown carrier {id}")));
        };
        if matches!(felt, "says" | "from" | "back") {
            return Err(LawsError::not_yet(format!("gets.{what}")));
        }
        match c.felt(felt) {
            Some(dim) => Ok(slot(dim.clone())),
            None => {
                let all: Vec<&str> = c.feel.iter().map(|(n, _, _)| n.as_str()).collect();
                Err(LawsError::why(format!(
                    "\"{felt}\" is not felt of {id}; it gives {}",
                    all.join(", ")
                )))
            }
        }
    }

    /// What can still react. A reaction that uses up nothing but gases has no such amount: the prototype would
    /// say 1e300.
    fn left(&self, r: &Reaction) -> Result<Named> {
        match used_up(self.book, r)? {
            Some(dim) => Ok(slot(dim)),
            None => Err(LawsError::why(format!(
                "left: reaction {} uses up only gases; read their amounts instead",
                r.id
            ))),
        }
    }

    /// `x` for one neighbour.
    fn of_neighbour(&mut self, x: &Node, met: Met) -> Result<Named> {
        let before = self.meet(Some(met));
        let made = compile(x, self);
        self.meet(before);
        let (code, ty) = made?;
        Ok(Named {
            ops: code.ops().to_vec(),
            ty,
        })
    }

    fn over_neighbours(&mut self, name: &str, plain: &[Node]) -> Result<Named> {
        let (x, over) = over(name, plain)?;
        let mut out = self.of_neighbour(x, over.met())?;
        if out.ty == Ty::Truth {
            return Err(LawsError::why(format!(
                "{name} of a condition; write if(..., 1, 0)"
            )));
        }
        if let Over::Links(Some(other)) = over {
            let (code, ty) = compile(other, self)?;
            if ty != out.ty {
                return Err(LawsError::why(format!("{name} of different units")));
            }
            out.ops.extend_from_slice(code.ops());
            out.ops.push(if name == "most" { Op::Max } else { Op::Min });
        }
        // How many neighbours there are only a world knows, so this is no constant even if x is one.
        out.ops.extend([Op::Slot(0), Op::Add]);
        Ok(out)
    }

    /// `same(a.x, b)`, `known(a.x)`.
    fn compare(&self, name: &str, plain: &[Node]) -> Result<Named> {
        let wanted = if name == "same" { 2 } else { 1 };
        if plain.len() != wanted {
            return Err(LawsError::why(format!(
                "{name} needs {wanted} letters or references such as a.x"
            )));
        }
        for x in plain {
            let Node::Name(x) = x else {
                return Err(LawsError::why(format!(
                    "{name} compares letters or references such as a.x, not numbers"
                )));
            };
            let (letter, reference) = match x.split_once('.') {
                Some((l, r)) => (l, Some(r)),
                None => (x.as_str(), None),
            };
            if !self.is_node(letter) {
                return Err(no_node(letter));
            }
            if let Some(r) = reference {
                readable_reference(r)?;
            }
        }
        Ok(Named {
            ops: vec![Op::Slot(0)],
            ty: Ty::Truth,
        })
    }
}

/// The words that say where something is, m.
pub(crate) const AXES: [&str; 3] = ["x", "y", "z"];

/// A number that only a world knows.
fn slot(dim: Dim) -> Named {
    Named {
        ops: vec![Op::Slot(0)],
        ty: Ty::Num(dim),
    }
}

fn constant(value: f64, dim: Dim) -> Named {
    Named {
        ops: vec![Op::Const(value)],
        ty: Ty::Num(dim),
    }
}

/// A letter that stands for no node of the row.
pub(super) fn no_node(letter: &str) -> LawsError {
    LawsError::why(format!("{letter} is not on the row"))
}

/// Is this one of the kinds that `name` means, a tag or `gas`?
pub(crate) fn has_tag(kind: &Kind, name: &str) -> bool {
    kind.tags.contains(name) || (name == "gas" && kind.gas)
}

/// The unit of a kind, or the one unit of all kinds with a tag (`gas` is one).
pub(super) fn counted_in<'b>(book: &'b Book, name: &str) -> Result<&'b Dim> {
    if let Some(k) = book.kinds.get(name) {
        return Ok(&k.dim);
    }
    let dims: BTreeSet<&Dim> = book
        .kinds
        .values()
        .filter(|k| has_tag(k, name))
        .map(|k| &k.dim)
        .collect();
    let mut all = dims.iter();
    match (all.next(), all.next()) {
        (Some(one), None) => Ok(*one),
        (None, _) => Err(LawsError::why(format!("unknown kind {name}"))),
        _ => {
            let units: Vec<String> = dims.iter().map(|d| book.units.show(d)).collect();
            Err(LawsError::why(format!(
                "the kinds with the tag {name} are counted in {}; name one kind",
                units.join(" and ")
            )))
        }
    }
}

/// The unit in which a reaction turns over: that of [`used_up`], and kg if only gases are used up.
pub(super) fn turned_in(book: &Book, r: &Reaction) -> Result<Dim> {
    match used_up(book, r)? {
        Some(dim) => Ok(dim),
        None => book.units.parse("kg"),
    }
}

/// The unit of what a reaction uses up and is no gas, kg if there are several. None: only gases are used up.
fn used_up(book: &Book, r: &Reaction) -> Result<Option<Dim>> {
    let mut dims: BTreeSet<&Dim> = BTreeSet::new();
    for (id, n) in &r.turn {
        let Some(k) = book.kinds.get(id) else {
            return Err(LawsError::why(format!("unknown kind {id}")));
        };
        if *n < 0.0 && !k.gas {
            dims.insert(&k.dim);
        }
    }
    let mut all = dims.into_iter();
    match (all.next(), all.next()) {
        (Some(one), None) => Ok(Some(one.clone())),
        (None, _) => Ok(None),
        _ => Ok(Some(book.units.parse("kg")?)),
    }
}

impl LawScope<'_> {
    fn meant(&self, name: &str) -> Result<Named> {
        if let Some(q) = self.law.num.get(name) {
            return Ok(constant(q.value, q.dim.clone()));
        }
        let lets = self.kept.as_ref().map_or(&self.lets, |k| &k.lets);
        if let Some((_, worked_out)) = lets.iter().find(|(n, _)| n == name) {
            return Ok(worked_out.clone());
        }
        let Some((letter, what)) = name.split_once('.') else {
            return match (name, self.reaction) {
                ("left", Some(r)) => self.left(r),
                ("q", Some(r)) => {
                    let joule = self.book.units.parse("J")?;
                    let dim = joule.over(&turned_in(self.book, r)?)?;
                    Ok(constant(r.heat(&self.book.kinds), dim))
                }
                _ => Err(LawsError::why(format!(
                    "unknown name \"{name}\"; it is no number and no let of this row"
                ))),
            };
        };
        match letter {
            "w" => self.of_world(what),
            "l" => self.of_link(what),
            "r" => self.of_reaction(what),
            _ if self.is_node(letter) => self.of_node(what),
            _ => Err(no_node(letter)),
        }
    }
}

impl Scope for LawScope<'_> {
    fn name(&mut self, name: &str) -> Result<Named> {
        let Some(names) = self.kept.as_ref().and_then(|k| k.names.get(self.stand())) else {
            return self.meant(name);
        };
        let names = || names.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(known) = names().get(name) {
            return Ok(known.clone());
        }
        let found = self.meant(name)?;
        names().insert(name.to_string(), found.clone());
        Ok(found)
    }
    fn call(&mut self, name: &str, plain: &[Node]) -> Result<Option<Named>> {
        if !matches!(name, "sum" | "most" | "least" | "same" | "known") {
            return Ok(None);
        }
        let (kept, stand) = (self.kept.clone(), self.stand());
        let calls = |k: &Arc<Meaning>| {
            let calls = k.calls.lock().unwrap_or_else(PoisonError::into_inner);
            let known = calls
                .iter()
                .find(|(s, n, p, _)| *s == stand && n == name && p == plain);
            known.map(|(.., found)| found.clone())
        };
        if let Some(found) = kept.as_ref().and_then(calls) {
            return Ok(found);
        }
        let found = match name {
            "same" | "known" => self.compare(name, plain),
            _ => self.over_neighbours(name, plain),
        };
        let found = Some(found?);
        if let Some(k) = &kept {
            let mut calls = k.calls.lock().unwrap_or_else(PoisonError::into_inner);
            calls.push((stand, name.to_string(), plain.to_vec(), found.clone()));
        }
        Ok(found)
    }
    fn formula(&self, id: &str) -> Option<(FormulaId, &Signature)> {
        self.book.library.find(id).map(|(i, f)| (i, &f.signature))
    }
    fn units(&self) -> &Units {
        &self.book.units
    }
    fn may_jump(&self) -> bool {
        self.law.timing != super::Timing::Running
    }
    fn jumps(&self, id: FormulaId) -> bool {
        self.book.library.at(id).is_some_and(|f| f.jumps)
    }
}
