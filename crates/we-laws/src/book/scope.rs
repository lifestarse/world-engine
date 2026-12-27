//! What the names in a law mean before it is bound to a place: their units only (`World.read` of kernel.py).
use super::{Book, Law, Reaction};
use crate::error::Result;
use crate::expr::{Named, Node, Scope};
use crate::formula::{FormulaId, Signature};
use crate::unit::Units;

/// The names of one law, with one of its reactions. Every number that only a world knows is an `Op::Slot`;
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
/// | `left`, `q` | with a reaction: the unit of what is used up and is no gas (kg if there are several), J kg^-1 |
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
    /// How many places to read have been given out.
    slots: u32,
}

impl<'a> LawScope<'a> {
    /// Works out the lets too, so a fault in one shows here.
    pub fn new(
        book: &'a Book,
        law: &'a Law,
        reaction: Option<&'a Reaction>,
    ) -> Result<LawScope<'a>> {
        let _ = LawScope {
            book,
            law,
            reaction,
            lets: Vec::new(),
            slots: 0,
        };
        todo!("task law")
    }
}

impl Scope for LawScope<'_> {
    fn name(&mut self, name: &str) -> Result<Named> {
        todo!(
            "task law: {name} {} {:?} {} {}",
            self.law.id,
            self.reaction,
            self.lets.len(),
            self.slots
        )
    }
    fn call(&mut self, name: &str, plain: &[Node]) -> Result<Option<Named>> {
        todo!("task law: {name} {plain:?}")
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
