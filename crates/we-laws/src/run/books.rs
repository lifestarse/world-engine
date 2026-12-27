//! What there is in all, in grains (`total`, `off_by` of kernel.py), and the account of the outside.
use super::grains::Grains;
use super::place::Places;
use super::store::Stores;
use crate::book::Book;
use crate::error::Result;
use std::collections::BTreeMap;

/// Everything that is kept, with what the outside gave or took and with what is under way. It never changes by a grain
/// but through [`super::World::place`]. (Part 3 adds the energy of motion to `joules`.)
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Totals {
    pub joules: Grains,
    /// The mass of all kinds, in 2^-100 kg.
    pub kg: Grains,
    /// For kinds not counted in kg, by what one unit consists of: grains times the share, the share in steps of 2^-32.
    pub parts: BTreeMap<String, Grains>,
}

impl Totals {
    /// Adds up all nodes and accounts. What does not fit the ledger is an error with the name of the sum.
    pub fn of(book: &Book, places: &Places, stores: &Stores) -> Result<Totals> {
        let _ = (book, places, stores);
        todo!("task world")
    }
    /// `self - o`; a part that one of them lacks counts as 0.
    pub fn minus(&self, o: &Totals) -> Result<Totals> {
        let _ = o;
        todo!("task world")
    }
    pub fn plus(&self, o: &Totals) -> Result<Totals> {
        let _ = o;
        todo!("task world")
    }
    /// Is every number 0?
    pub fn is_zero(&self) -> bool {
        self.joules.is_zero() && self.kg.is_zero() && self.parts.values().all(|g| g.is_zero())
    }
}

/// One line of the account: what came into an outside store or went under way (positive), or came from it.
#[derive(Clone, Debug, PartialEq)]
pub struct AccountRow {
    /// The name of the store, as in [`super::store::StoreRow::name`].
    pub name: String,
    pub amount: f64,
    pub unit: String,
}

/// All lines that are not 0, sorted by name.
pub fn account(book: &Book, stores: &Stores) -> Vec<AccountRow> {
    let _ = (book, stores);
    todo!("task world")
}
