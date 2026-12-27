//! A world as text and back (`save`, `load` of kernel.py).
//!
//! JSON with sorted keys, so equal worlds give equal bytes. It holds everything a step reads: the instant, the tolerance, nodes
//! with their clocks and paces, links, references, every number of a thing, every store with its name, sort, scale, limits and
//! grains, the booked amounts, what each event remembers (by key), the sum of what was placed, the gaps told so far, and the hash of the
//! book. Only the look-ahead and the list of events are left out. f64 stand as the 16 hex digits of their bits, grains as decimal text.
//!
//! Every word is saved with its unit; if the book now gives it another one, the save is refused. The same for the unit of a kind.
use super::world::World;
use crate::book::Book;
use crate::error::Result;
use std::sync::Arc;

/// The number of the form; another one is refused.
pub const FORMAT: u32 = 1;

pub fn save(world: &World) -> Result<String> {
    let _ = world;
    todo!("task world")
}

/// Opens a save with a book that may have grown since: new rows act from now on ([`World::book_changed`] is then true). A kind, field
/// or word that the save needs and the book lacks is refused by name. Unknown keys, a missing key or a number of wrong form are
/// [`crate::LawsError::Save`]; so is a save whose parts do not fit each other (a store without its node, grains and value that differ).
pub fn load(book: Arc<Book>, text: &str) -> Result<World> {
    let _ = (book, text);
    todo!("task world")
}
