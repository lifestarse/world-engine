//! What the names in a law mean before it is bound to a place: their units only (`World.read` of kernel.py).
use super::law::readable_reference;
use super::{Book, Law, Reaction};
use crate::error::{LawsError, Result};
use crate::expr::code::Op;
use crate::expr::{compile, Named, Node, Scope, Ty};
use crate::formula::{FormulaId, Signature};
use crate::unit::{Dim, Units};
use std::collections::BTreeSet;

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
/// neighbour and `l` as the link, over all links; `sum` with a second input goes over rooms or references and is not in this build.
/// `same(a.x, b)` and `known(a.x)` compare references: truths. Their inputs are letters or `<letter>.<name>`.
pub struct LawScope<'a> {
    book: &'a Book,
    law: &'a Law,
    reaction: Option<&'a Reaction>,
    /// Lets already worked out, in order.
    lets: Vec<(String, Named)>,
    /// Inside `sum`, `most` or `least`: `b` and `l` are there also in a row on `a` alone.
    neighbour: bool,
}

impl<'a> LawScope<'a> {
    /// Works out the lets too, so a fault in one shows here.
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
            neighbour: false,
        };
        for (name, e) in &law.lets {
            let (code, ty) = compile(&e.node, &mut scope)?;
            let ops = code.ops().to_vec();
            scope.lets.push((name.clone(), Named { ops, ty }));
        }
        Ok(scope)
    }

    fn in_unit(&self, unit: &str) -> Result<Named> {
        Ok(slot(self.book.units.parse(unit)?))
    }

    /// Does this letter stand for a node here?
    fn is_node(&self, letter: &str) -> bool {
        let of_row = letter != "r" && self.law.on.contains_key(letter);
        of_row || (self.neighbour && letter == "b")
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
        if !self.neighbour && !self.law.on.contains_key("b") {
            return Err(LawsError::why(format!(
                "l.{what} needs a link: a row with b in \"on\", or sum()"
            )));
        }
        match what {
            "far" => self.in_unit("m"),
            "age" => self.in_unit("s"),
            _ => Ok(slot(self.book.settings.word(what)?.dim.clone())),
        }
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
    fn of_neighbour(&mut self, x: &Node) -> Result<Named> {
        let before = std::mem::replace(&mut self.neighbour, true);
        let made = compile(x, self);
        self.neighbour = before;
        let (code, ty) = made?;
        Ok(Named {
            ops: code.ops().to_vec(),
            ty,
        })
    }

    fn over_neighbours(&mut self, name: &str, plain: &[Node]) -> Result<Named> {
        let (x, other) = match plain {
            [x] => (x, None),
            [_, _] if name == "sum" => {
                return Err(LawsError::not_yet("sum with a second input"));
            }
            [x, other] => (x, Some(other)),
            _ => return Err(LawsError::why(format!("{name}(x) expected"))),
        };
        let mut out = self.of_neighbour(x)?;
        if out.ty == Ty::Truth {
            return Err(LawsError::why(format!(
                "{name} of a condition; write if(..., 1, 0)"
            )));
        }
        if let Some(other) = other {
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

/// The unit of a kind, or the one unit of all kinds with a tag (`gas` is one).
pub(super) fn counted_in<'b>(book: &'b Book, name: &str) -> Result<&'b Dim> {
    if let Some(k) = book.kinds.get(name) {
        return Ok(&k.dim);
    }
    let dims: BTreeSet<&Dim> = book
        .kinds
        .values()
        .filter(|k| k.tags.contains(name) || (name == "gas" && k.gas))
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

impl Scope for LawScope<'_> {
    fn name(&mut self, name: &str) -> Result<Named> {
        if let Some(q) = self.law.num.get(name) {
            return Ok(constant(q.value, q.dim.clone()));
        }
        if let Some((_, worked_out)) = self.lets.iter().find(|(n, _)| n == name) {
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
    fn call(&mut self, name: &str, plain: &[Node]) -> Result<Option<Named>> {
        match name {
            "sum" | "most" | "least" => self.over_neighbours(name, plain).map(Some),
            "same" | "known" => self.compare(name, plain).map(Some),
            _ => Ok(None),
        }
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
}
