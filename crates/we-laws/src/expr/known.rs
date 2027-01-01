//! What formulas gave the last times.
//!
//! The laws of a thing ask the same formula for the same numbers over and over: how damp it is stands in every law of what lives
//! in it, and while the solver moves one store to see a slope, most of what the laws read stays as it was. A formula hangs on its inputs
//! alone, so what it gave for the very same bits is what it gives. This changes no digit, only the time.
use crate::formula::{FormulaId, Library};
use std::cell::RefCell;

/// How many answers a thread keeps; a newer one takes the place of an older one at the same place. A power of two.
const PLACES: usize = 2048;
/// A formula with more inputs is worked out each time.
const MOST_INPUTS: usize = 12;
/// One of fewer operations is worked out sooner than it is looked up.
const LEAST_COST: usize = 6;

#[derive(Copy, Clone)]
struct Row {
    /// [`Library::mark`]; 0: nothing is kept here.
    library: u32,
    formula: u32,
    inputs: [u64; MOST_INPUTS],
    value: f64,
}

const NONE: Row = Row {
    library: 0,
    formula: 0,
    inputs: [0; MOST_INPUTS],
    value: 0.0,
};

thread_local! {
    static ROWS: RefCell<Vec<Row>> = const { RefCell::new(Vec::new()) };
}

/// A question to a formula, and the place where its answer is kept.
#[derive(Copy, Clone)]
pub struct Asked {
    library: u32,
    formula: u32,
    place: usize,
}

impl Asked {
    /// None: this one is not worth keeping.
    pub(super) fn of(lib: &Library, id: FormulaId, inputs: &[f64]) -> Option<Asked> {
        let dear = lib.at(id).is_some_and(|f| f.cost >= LEAST_COST);
        if !dear || inputs.len() > MOST_INPUTS {
            return None;
        }
        let mut mixed = u64::from(id.0);
        for x in inputs {
            mixed = (mixed.rotate_left(5) ^ x.to_bits()).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        }
        // The upper bits are the well mixed ones.
        let place = (mixed >> 40) as usize % PLACES;
        Some(Asked {
            library: lib.mark(),
            formula: id.0,
            place,
        })
    }

    /// `inputs`: those of the question. A formula always has the same number of them, so what lies behind them in the row means nothing.
    pub(super) fn known(&self, inputs: &[f64]) -> Option<f64> {
        ROWS.with_borrow(|rows| {
            let kept = rows.get(self.place)?;
            let same = kept.library == self.library
                && kept.formula == self.formula
                && inputs
                    .iter()
                    .zip(&kept.inputs)
                    .all(|(x, k)| x.to_bits() == *k);
            same.then_some(kept.value)
        })
    }

    pub(super) fn keep(self, inputs: &[f64], value: f64) {
        ROWS.with_borrow_mut(|rows| {
            if rows.is_empty() {
                rows.resize(PLACES, NONE);
            }
            if let Some(kept) = rows.get_mut(self.place) {
                kept.library = self.library;
                kept.formula = self.formula;
                kept.value = value;
                for (to, x) in kept.inputs.iter_mut().zip(inputs) {
                    *to = x.to_bits();
                }
            }
        });
    }
}
