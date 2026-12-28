//! we-laws: laws, kinds and things are data; this crate is only a general kernel (DECISIONS.md 72 to 75).
//!
//! How to write files for it is told in `laws/GUIDE.md`; `tests/guide.rs` holds that text against this code.
//!
//! No name of a kind, law, carrier, thing or formula of the shipped book stands in this source: a test
//! searches for them. The crate opens no file; its callers hand it the texts.
//!
//! * [`expr`]: the expression language: units are checked once, then bytecode runs, on plain numbers or
//!   on lines with an error band.
//! * [`formula`]: the library of formulas, with ranges, aliases, groups and worked examples.
//! * [`book`]: kinds, reactions, laws, carriers, words, checks and settings, and every refusal that needs
//!   no running world.
//! * [`thing`]: described things.
//! * [`source`]: files put together; [`check`]: a verdict for each row.
//! * [`run`]: a world of placed things that is stepped: stores in whole grains, laws bound to places, steps,
//!   motion, events, save and load. What a law sends to all around travels, is felt where it arrives, and
//!   can set off events there. Rooms, sends to one receiver, counted kinds, chance and things made during
//!   play are not there yet.
//!
//! The rule above all others: the kernel is never wrong silently. What it cannot do right is refused with
//! a reason, is a named gap, or is refused by name as "not in this build yet".
#![forbid(unsafe_code)]
// `!(x > 0.0)` is used on purpose: it is true for NaN as well.
#![allow(clippy::neg_cmp_op_on_partial_ord)]
#![cfg_attr(test, allow(clippy::unwrap_used))]

pub mod book;
pub mod check;
pub mod error;
pub mod expr;
pub mod formula;
pub mod json;
pub mod quantity;
pub mod rat;
pub mod run;
pub mod source;
pub mod text;
pub mod thing;
pub mod unit;

pub use book::Book;
pub use check::{check, Checked, RowReport};
pub use error::{Gap, LawsError};
pub use formula::Library;
pub use quantity::Quantity;
pub use run::{Around, Grains, Lot, Share, World};
pub use source::Sources;
pub use unit::{Dim, Units};
