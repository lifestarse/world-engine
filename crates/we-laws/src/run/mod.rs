//! A running world (`class World` of the prototype kernel.py, without what branch 2 adds).
//!
//! | Module | Job |
//! |---|---|
//! | [`grains`] | whole numbers of 192 bits, in which everything that is kept is counted |
//! | [`store`] | the table of stores, states and accounts, and what is in them |
//! | [`place`] | nodes, links and references; a described thing becomes part of the world; what has a speed gets a place |
//! | [`motion`] | what moves, what resists a push, the energy of motion (it has no store; the sums and every input count it) |
//! | [`gauge`] | what an expression reads at a place, on plain numbers and on lines with a band |
//! | [`bind`] | which law acts where, what the others lack, pushes and what mass takes along, and which nodes are stepped together |
//! | [`signal`] | what is sent, how it travels, what is felt where it arrives |
//! | [`step`] | one step of one island: rates, solver, posting, motion, search for changed conditions, events |
//! | [`world`] | the front door: place, run, look, give, set |
//! | [`ask`] | questions that change nothing: what a word is now, what a thing wakes, why a law rests |
//! | [`save`] | the world as text and back |
//! | [`books`] | what is there in all, and what the outside gave and took |
//!
//! **What never changes a bit of the result:** slicing a run, looking in between, saving and opening again, the order
//! of rows, keys and files. Therefore a step is a function of the saved state alone; a step that would pass "now" waits
//! as a finished look-ahead; everything is walked in the order of names; no gauge reads a sum of small time steps, only
//! whole ms.
//!
//! **Later parts.** Signals (`send`, `gets`) are the next part of this branch; counted kinds, chance, rooms and changes of what exists come with
//! branch 2. A law that needs one of them is refused by name until then.

pub mod ask;
pub mod bind;
pub mod books;
pub mod gauge;
pub mod grains;
pub mod motion;
pub mod place;
pub mod save;
pub mod signal;
pub mod step;
pub mod store;
pub mod world;

pub use books::{AccountRow, Totals};
pub use signal::Seen;
pub use world::{Event, GapNote, GapRow, Wakes, Why, World};

/// Whole milliseconds since the start of the world.
pub type Ms = i64;

/// The latest instant that can be reached (about 73 million years). Beyond it a run is refused, so that no sum of
/// instants can overflow.
pub const MAX_MS: Ms = i64::MAX / 4;

/// The temperature at which a kind has the energy content of its row, K.
pub const T0: f64 = 298.15;
