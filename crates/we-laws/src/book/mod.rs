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

use crate::formula::Library;
use crate::unit::Units;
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
}
