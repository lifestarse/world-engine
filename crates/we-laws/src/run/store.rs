//! Stores: everything that has an amount or a number which can change (`slot`, `shift`, `book_out` of kernel.py).
use super::grains::Grains;
use super::kept::{Kept, List, Undo};
use crate::book::Grain;
use crate::error::{LawsError, Result};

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
    /// A room of a hosted world: what is told of it ([`super::host`]). It belongs to no node.
    Room,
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
    /// ([`Levels::booked`]). Also what is told of a room: no step changes it, only the host does.
    pub fixed: bool,
}

/// What is in the stores now.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Levels {
    /// By [`SlotId`], in the unit of the store. Where there are grains it is their amount, never anything else.
    pub value: List<f64>,
    /// By [`SlotId`]; zero for a state.
    pub grains: List<Grains>,
    /// What came into (positive) or out of (negative) the fixed stores.
    pub booked: Kept<SlotId, Grains>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Stores {
    rows: List<StoreRow>,
    index: Kept<String, SlotId>,
    pub levels: Levels,
}

impl Undo for Stores {
    /// Rows, index, values, grains, what is booked.
    type Mark = [usize; 5];
    fn mark(&self) -> [usize; 5] {
        [
            self.rows.mark(),
            self.index.mark(),
            self.levels.value.mark(),
            self.levels.grains.mark(),
            self.levels.booked.mark(),
        ]
    }
    fn back(&mut self, [rows, index, value, grains, booked]: [usize; 5]) {
        self.rows.back(rows);
        self.index.back(index);
        self.levels.value.back(value);
        self.levels.grains.back(grains);
        self.levels.booked.back(booked);
    }
    fn settle(&mut self) {
        self.rows.settle();
        self.index.settle();
        self.levels.value.settle();
        self.levels.grains.settle();
        self.levels.booked.settle();
    }
    fn is_settled(&self) -> bool {
        self.rows.is_settled()
            && self.index.is_settled()
            && self.levels.value.is_settled()
            && self.levels.grains.is_settled()
            && self.levels.booked.is_settled()
    }
}

impl Stores {
    /// Adds a store with `x` in it, or gives the one that has this name already, unchanged (`slot`). An amount that the
    /// ledger cannot hold is an error with the name. So is a name that already means a store of another sort or owner: two
    /// things in one place would be mixed.
    pub fn open(&mut self, row: StoreRow, x: f64) -> Result<SlotId> {
        if let Some(s) = self.find(&row.name) {
            let same = |r: &StoreRow| r.sort == row.sort && r.owner == row.owner;
            return if self.row(s).is_some_and(same) {
                Ok(s)
            } else {
                Err(LawsError::why("this name already means another store").at(&row.name))
            };
        }
        match row.sort.grain() {
            Some(grain) => {
                let grains = Grains::of(&row.name, x, grain)?;
                self.push(row, grains, grains.amount(grain))
            }
            None => {
                finite(&row.name, x)?;
                self.push(row, Grains::ZERO, x)
            }
        }
    }
    /// Adds a store with exact grains, for a save. A state takes `value`, all others `grains`. A name that is there
    /// already is [`crate::LawsError::Save`].
    pub fn restore(&mut self, row: StoreRow, grains: Grains, value: f64) -> Result<SlotId> {
        let fault = |why: &str| Err(LawsError::Save(format!("{}: {why}", row.name)));
        if self.index.contains_key(&row.name) {
            return fault("is there twice");
        }
        match row.sort.grain() {
            Some(grain) => self.push(row, grains, grains.amount(grain)),
            None if !grains.is_zero() => fault("a state has no grains"),
            None if !value.is_finite() => fault("is no finite number"),
            None => self.push(row, Grains::ZERO, value),
        }
    }

    /// Adds a store whose name is new.
    fn push(&mut self, row: StoreRow, grains: Grains, value: f64) -> Result<SlotId> {
        let Ok(n) = u32::try_from(self.rows.len()) else {
            return Err(LawsError::why("the world has too many stores").at(&row.name));
        };
        let s = SlotId(n);
        self.index.insert(row.name.clone(), s);
        self.rows.push(row);
        self.levels.value.push(value);
        self.levels.grains.push(grains);
        Ok(s)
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
    /// The stores whose names begin with `start`, sorted by name. Nobody else is looked at.
    pub fn starting<'a>(&'a self, start: &'a str) -> impl Iterator<Item = (&'a str, SlotId)> + 'a {
        let from = self.index.range(start.to_string()..);
        from.take_while(move |(name, _)| name.starts_with(start))
            .map(|(name, s)| (name.as_str(), *s))
    }
    /// None only for a place of another table.
    pub fn row(&self, s: SlotId) -> Option<&StoreRow> {
        self.rows.get(usize::try_from(s.0).ok()?)
    }
    /// All rows, by [`SlotId`].
    pub fn rows(&self) -> &[StoreRow] {
        &self.rows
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
        let row = place(&self.rows, s)?;
        let Some(grain) = row.sort.grain() else {
            return Err(LawsError::why("is a state; it is set, not moved").at(&row.name));
        };
        if row.fixed {
            let before = self.levels.booked.get(&s).copied().unwrap_or_default();
            let after = before.add_to(&row.name, x, grain)?;
            self.levels.booked.insert(s, after);
            return Ok(());
        }
        let grains = *place(&self.levels.grains, s)?;
        let after = grains.add_to(&row.name, x, grain)?;
        write(&mut self.levels.value, s, after.amount(grain))?;
        write(&mut self.levels.grains, s, after)
    }
    /// Sets a state to a finite number; its limits are the caller's. For any other store an error: what is kept is only moved.
    pub fn set_state(&mut self, s: SlotId, x: f64) -> Result<()> {
        let row = place(&self.rows, s)?;
        if row.sort != Sort::State {
            return Err(LawsError::why("is a store; it is moved, not set").at(&row.name));
        }
        finite(&row.name, x)?;
        write(&mut self.levels.value, s, x)
    }
    /// The account of energy with this name (`acct`): fixed, 0 in it.
    pub fn energy_account(&mut self, name: &str) -> Result<SlotId> {
        self.account(name, Sort::Energy)
    }
    /// The account of a kind with this name.
    pub fn kind_account(&mut self, name: &str, grain: Grain) -> Result<SlotId> {
        self.account(name, Sort::Kind(grain))
    }

    fn account(&mut self, name: &str, sort: Sort) -> Result<SlotId> {
        let row = StoreRow {
            name: name.to_string(),
            sort,
            owner: Owner::Account,
            scale: 1.0,
            lo: None,
            hi: None,
            fixed: true,
        };
        self.open(row, 0.0)
    }
}

fn no_store() -> LawsError {
    LawsError::why("this is a place in another table of stores")
}

fn place<T>(list: &[T], s: SlotId) -> Result<&T> {
    let i = usize::try_from(s.0).ok();
    i.and_then(|i| list.get(i)).ok_or_else(no_store)
}

fn write<T>(list: &mut List<T>, s: SlotId, x: T) -> Result<()> {
    let i = usize::try_from(s.0).ok();
    if i.is_some_and(|i| list.set(i, x)) {
        return Ok(());
    }
    Err(no_store())
}

fn finite(name: &str, x: f64) -> Result<()> {
    if x.is_finite() {
        return Ok(());
    }
    Err(LawsError::why(format!("{x} is no finite number")).at(name))
}
