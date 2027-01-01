//! A book: everything a world is made of, as data. Reading it is `World.__init__` of kernel.py, and the parts
//! of `World.build` that need no running world.
//!
//! The rows are typed, so that the stepper that comes next needs no JSON. What belongs to a later branch has
//! no type here; its key is refused by name with [`crate::LawsError::NotYet`], and that branch adds the type.

pub mod act;
pub mod carrier;
pub mod kind;
pub mod law;
pub mod plausible;
pub mod reaction;
pub mod scope;
pub mod settings;
pub mod verify;

pub use act::{Act, End};
pub use carrier::Carrier;
pub use kind::{Grain, Kind};
pub use law::{Law, Timing};
pub use reaction::Reaction;
pub use settings::{Motion, Settings, WithMass, Word};

use crate::error::{LawsError, Result};
use crate::expr::code::Op;
use crate::expr::{Expr, Named, Node, Scope, Ty};
use crate::formula::{FormulaId, Library, Signature};
use crate::quantity::Quantity;
use crate::unit::{Dim, Units};
use serde_json::Value;
use std::collections::BTreeMap;
use we_core::canon::Hash128;

/// An accepted book. It is made by [`crate::check()`] only, so every row in it has passed every check.
#[derive(Clone, Debug)]
pub struct Book {
    pub units: Units,
    /// Compiled with the constants of this world.
    pub library: Library,
    pub settings: Settings,
    pub kinds: BTreeMap<String, Kind>,
    pub reactions: BTreeMap<String, Reaction>,
    pub carriers: BTreeMap<String, Carrier>,
    pub laws: BTreeMap<String, Law>,
    /// Of all rows, formulas included; the order of rows and keys does not matter ([`crate::Sources::hash`]).
    pub hash: Hash128,
    /// Found out as the laws are bound.
    pub meanings: scope::Meanings,
    /// What came of the laws for things that stood alone in their world.
    pub molds: crate::run::bind::Molds,
}

/// An expression as it stands in a row: a text, or a plain number.
fn expression(v: &Value) -> Result<Expr> {
    match v {
        Value::String(s) => Expr::parse(s),
        Value::Number(n) => Expr::parse(&n.to_string()),
        other => Err(LawsError::why(format!("{other} is not an expression"))),
    }
}

/// Says which key of a row is meant. A fault that names its row already stays as it is.
fn under(key: &str, e: LawsError) -> LawsError {
    match e {
        LawsError::Refused { at, why } if at.is_empty() => LawsError::why(format!("{key}: {why}")),
        other => other,
    }
}

/// A name that stands alone in an expression. `pi`, `and` or `x-y` would be read as something else, and
/// the value would be lost silently.
fn bare_name(name: &str) -> Result<()> {
    let read = Expr::parse(name).map(|e| e.node);
    if !name.contains('.') && matches!(&read, Ok(Node::Name(n)) if n == name) {
        return Ok(());
    }
    Err(LawsError::why(format!(
        "\"{name}\" cannot be a name in an expression; use letters, digits and _"
    )))
}

/// The names of an expression that belongs to no law: a list, each name with one meaning.
struct Names<'a> {
    units: &'a Units,
    lib: &'a Library,
    known: BTreeMap<String, Named>,
    slots: u32,
}

impl<'a> Names<'a> {
    fn new(units: &'a Units, lib: &'a Library) -> Names<'a> {
        Names {
            units,
            lib,
            known: BTreeMap::new(),
            slots: 0,
        }
    }

    fn add(&mut self, name: &str, meaning: Named) -> Result<()> {
        if self.known.contains_key(name) {
            return Err(LawsError::why(format!("\"{name}\" has two meanings")));
        }
        self.known.insert(name.to_string(), meaning);
        Ok(())
    }

    /// A value that is known later; the places are numbered from 0 in the order of the calls.
    fn place(&mut self, name: &str, dim: &Dim) -> Result<()> {
        let slot = Named {
            ops: vec![Op::Slot(self.slots)],
            ty: Ty::Num(dim.clone()),
        };
        self.add(name, slot)?;
        self.slots += 1;
        Ok(())
    }

    fn constant(&mut self, name: &str, q: &Quantity) -> Result<()> {
        let value = Named {
            ops: vec![Op::Const(q.value)],
            ty: Ty::Num(q.dim.clone()),
        };
        self.add(name, value)
    }
}

impl Scope for Names<'_> {
    fn name(&mut self, name: &str) -> Result<Named> {
        self.known.get(name).cloned().ok_or_else(|| {
            let known: Vec<&str> = self.known.keys().map(String::as_str).collect();
            LawsError::why(format!(
                "\"{name}\" means nothing here; known are {}",
                known.join(", ")
            ))
        })
    }
    fn formula(&self, id: &str) -> Option<(FormulaId, &Signature)> {
        self.lib.find(id).map(|(i, f)| (i, &f.signature))
    }
    fn units(&self) -> &Units {
        self.units
    }
}
