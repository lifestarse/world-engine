//! Everything about a law that can be told before there is a world (`World.build` of kernel.py without a place).
use super::{Book, Law, Settings};
use crate::error::Result;
use crate::formula::Library;
use crate::unit::Units;

/// Checks a law against the rest of the book: once without a reaction, or once for each reaction that names it.
///
/// Units: `when` is a truth; `every` and `at` are seconds; an amount is what it must be, in a running row per second:
/// energy J, move and turn the unit of the kind (turn: of what is used up), push force = inertia x speed per second (an event row: without the per
/// second), state the unit of the word, a sent value the unit of the carrier.
///
/// Refused, with the texts of `build`:
/// * `turn` or `r.` without `r` in `on`; `r` in `on` and no reaction that names the law: `no reaction names it under "by"` (the
///   prototype never wakes such a law and says nothing); a reaction that names a law without `r`;
/// * energy from or to `w` without `outside`: `energy from or to the outside needs a reason under "outside"`; a move from or to `w` without it:
///   `makes or ends <kind>; say why under "outside"`;
/// * heat of a node into a named store without `makes_work`: `turns heat of a into b.spring; say under "makes_work" by what (an expanding gas, a cell)`;
/// * energy from a carrier when no expression of the row reads `<letter>.gets.<carrier>.`: `takes energy from x without reading how much of it arrived
///   (a.gets.x...)`; a carrier that carries no energy as a giver;
/// * a store or letter that is not on the row; a store whose word is not in J and is no field; a kind or tag that nobody has;
/// * a state that the kernel works out or keeps (`T m C heat gas`, `kg.x`, `n.x`, a field, a kind): `a.x is conserved or follows from what is conserved;
///   use energy, move or turn with a giver and a taker`; a place or a speed of a motion: `a.x is motion; only a push changes it`; the inertia of a motion
///   without `pays`, and `pays` for anything else;
/// * `no motion "x" in the book`; `unknown carrier x`; a carrier without a speed; `<carrier> sends P, eta` if other values are given; `<carrier> carries energy; say how
///   much ("energy") and out of which store ("from")`, and energy in one that carries none;
/// * a law in `instead_of` that does not exist, or the law itself.
pub fn law(book: &Book, law: &Law) -> Result<()> {
    todo!("task law: {} {}", book.laws.len(), law.id)
}

/// The energy of each `with_mass` row is in J kg^-1 and reads only `w.` and words of `a.` and `b.`; else `with_mass <store>: ...`.
pub fn with_mass(units: &Units, lib: &Library, settings: &Settings) -> Result<()> {
    todo!(
        "task law: {units:?} {} {}",
        lib.len(),
        settings.with_mass.len()
    )
}
