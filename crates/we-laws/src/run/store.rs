//! Stores: everything that has an amount or a number which can change (`slot`, `shift`, `book_out` of kernel.py).
use super::grains::Grains;
use crate::book::Grain;
use crate::error::Result;
use std::collections::BTreeMap;

/// The place of a store in [`Stores`]. Never saved: a save names stores.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct SlotId(pub u32);

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Sort {
    /// A kind, counted in this grain.
    Kind(Grain),
    /// Joules: the heat of a node, a named store, an account of energy.
    Energy,
    /// A plain number that is not kept.
    State,
}

impl Sort {
    /// None for a state.
    pub fn grain(self) -> Option<Grain> {
        match self {
            Sort::Kind(g) => Some(g),
            Sort::Energy => Some(Grain::Fine),
            Sort::State => None,
        }
    }
}

/// Whom a store belongs to. A state of a link belongs to its first end (a, b, c) that is not outside, so that it is
/// stepped with it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Owner {
    Node(String),
    /// An account of the outside or of what is under way.
    Account,
}

/// What does not change while a world runs.
#[derive(Clone, Debug, PartialEq)]
pub struct StoreRow {
    /// `x.bed.kg.<kind>`, `x.bed.H`, `x.bed.E.<store>`, `x.bed.<state>`, `x#0.<state>`, or an account:
    /// `~out.E.given/<law>`, `~out.E.given/hand`, `~out.E.under way/<carrier>`, `~out.M.given/<law>/<kind>`,
    /// `~out.M.given/hand/<kind>` (the names of the prototype; the fixtures use them).
    pub name: String,
    pub sort: Sort,
    pub owner: Owner,
    /// The change that matters, in the unit of the store: length of steps, fading, crumbs.
    pub scale: f64,
    pub lo: Option<f64>,
    pub hi: Option<f64>,
    /// A kind or an energy of an outside node, or an account: its value never changes, what flows is booked
    /// ([`Levels::booked`]).
    pub fixed: bool,
}

/// What is in the stores now.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Levels {
    /// By [`SlotId`], in the unit of the store. Where there are grains it is their amount, never anything else.
    pub value: Vec<f64>,
    /// By [`SlotId`]; zero for a state.
    pub grains: Vec<Grains>,
    /// What came into (positive) or out of (negative) the fixed stores.
    pub booked: BTreeMap<SlotId, Grains>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Stores {
    rows: Vec<StoreRow>,
    index: BTreeMap<String, SlotId>,
    pub levels: Levels,
}

impl Stores {
    /// Adds a store with `x` in it, or gives the one that has this name already, unchanged (`slot`). An amount that the
    /// ledger cannot hold is an error with the name.
    pub fn open(&mut self, row: StoreRow, x: f64) -> Result<SlotId> {
        let _ = (row, x);
        todo!("task places")
    }
    /// Adds a store with exact grains, for a save. A state takes `value`, all others `grains`. A name that is there
    /// already is [`crate::LawsError::Save`].
    pub fn restore(&mut self, row: StoreRow, grains: Grains, value: f64) -> Result<SlotId> {
        let _ = (row, grains, value);
        todo!("task places")
    }
    pub fn find(&self, name: &str) -> Option<SlotId> {
        self.index.get(name).copied()
    }
    /// All stores, sorted by name.
    pub fn by_name(&self) -> impl Iterator<Item = (SlotId, &StoreRow)> + '_ {
        self.index
            .values()
            .filter_map(move |s| Some((*s, self.row(*s)?)))
    }
    /// None only for a place of another table.
    pub fn row(&self, s: SlotId) -> Option<&StoreRow> {
        self.rows.get(usize::try_from(s.0).ok()?)
    }
    pub fn len(&self) -> usize {
        self.rows.len()
    }
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }
    /// The value now; NaN for a place of another table.
    pub fn value(&self, s: SlotId) -> f64 {
        usize::try_from(s.0)
            .ok()
            .and_then(|i| self.levels.value.get(i).copied())
            .unwrap_or(f64::NAN)
    }
    /// Adds grains to a store and works out its value anew; for a fixed store they are booked instead (`shift`,
    /// `book_out`). On an error nothing has changed.
    pub fn shift(&mut self, s: SlotId, x: Grains) -> Result<()> {
        let _ = (s, x);
        todo!("task places")
    }
    /// Sets a state. For any other store an error: what is kept is only moved.
    pub fn set_state(&mut self, s: SlotId, x: f64) -> Result<()> {
        let _ = (s, x);
        todo!("task places")
    }
    /// The account of energy with this name (`acct`): fixed, 0 in it.
    pub fn energy_account(&mut self, name: &str) -> Result<SlotId> {
        let _ = name;
        todo!("task places")
    }
    /// The account of a kind with this name.
    pub fn kind_account(&mut self, name: &str, grain: Grain) -> Result<SlotId> {
        let _ = (name, grain);
        todo!("task places")
    }
}
