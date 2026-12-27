//! A carrier made ready to run.
use super::super::world::GapNote;
use super::super::Ms;
use super::Path;
use crate::book::{Book, Carrier};
use crate::error::Result;
use crate::expr::code::Code;
use std::collections::BTreeMap;

/// Nearer than this nothing is asked, m: the speed on the first mm of the way is that at its end, and who stands nearer feels what is felt
/// there.
pub const NEAREST_M: f64 = 1e-3;

/// A carrier of the book, compiled. The inputs of its codes (`Op::Arg`) are: what is sent, r, dx, dy, dz, the words, then what is felt, each
/// in the order given here. Constants of the world are numbers in the code.
#[derive(Clone, Debug, PartialEq)]
pub struct Wave {
    pub carrier: String,
    /// The names of what is sent, sorted, each with the range in which `feel` is true.
    pub sends: Vec<(String, Option<(f64, f64)>)>,
    /// The names of what is felt, in the order of [`Carrier::feel`], each with the value below which nothing is felt.
    pub felt: Vec<(String, Option<f64>)>,
    /// Words with their letter: `a.`, `b.` or `m.`, sorted.
    pub reads: Vec<String>,
    /// Does it read dx, dy or dz?
    pub directed: bool,
    /// Of several signals the strongest counts, not the sum.
    pub strongest: bool,
    /// [`Carrier::step`].
    pub step: f64,
    pub speed: Code,
    /// In the order of `felt`.
    pub feel: Vec<Code>,
}

/// What a signal is at the end of a path.
#[derive(Clone, Debug, PartialEq)]
pub enum Felt {
    /// `faint`: at least one value is below its `least`, so nobody feels it. A value that could not be worked out is 0, and `gaps` says why.
    Comes {
        delay_ms: Ms,
        values: Vec<f64>,
        faint: bool,
        gaps: Vec<GapNote>,
    },
    /// Somewhere on the way its speed is 0 or less: against the wind, or past its reach. No gap.
    Never,
    /// It cannot be told: something sent is outside its range, or the speed has no value somewhere on the way.
    Unknown(GapNote),
}

impl Wave {
    /// Compiles a carrier (`feelfn`, lines 1671-1683 of kernel.py). None: it has no speed, so no law may send it.
    pub fn of(book: &Book, carrier: &Carrier) -> Result<Option<Wave>> {
        let _ = (book, carrier);
        todo!("task: carriers")
    }

    /// All carriers of the book that have a speed, by name.
    pub fn all(book: &Book) -> Result<BTreeMap<String, Wave>> {
        let mut out = BTreeMap::new();
        for (id, carrier) in &book.carriers {
            if let Some(wave) = Wave::of(book, carrier)? {
                out.insert(id.clone(), wave);
            }
        }
        Ok(out)
    }

    /// What is felt of `sent` at the end of the path, and after how many ms it comes (`feel`, lines 1698-1717 of kernel.py).
    ///
    /// * Something sent that is not 0 and outside its range: `Unknown` with the sort `range <name>` and the text of the prototype,
    ///   `<carrier>: E = 1e+30 is outside 1..1.6e+18`.
    /// * All gaps stand at `carrier <id>`.
    /// * **The time on the way** is the integral of dr / speed from 0 to the distance, rounded up to whole ms (a rounding error of f64 is no ms).
    ///   On the way r, dx, dy and dz grow together from 0: at the share s of the way they are s r and s dx. (The prototype
    ///   leaves dx whole and loses the first e^-9 of the way; neither is copied.) A speed that reads none of these is r / speed exactly. The
    ///   integral is good to 1e-9 of itself for a speed that falls as a power of r, and for one that reads only the direction dx/r.
    /// * The values are worked out at the distance, but not nearer than [`NEAREST_M`]. Each may read those before it.
    pub fn feel(&self, book: &Book, sent: &[f64], path: &Path) -> Felt {
        let _ = (book, sent, path);
        todo!("task: carriers")
    }
}
