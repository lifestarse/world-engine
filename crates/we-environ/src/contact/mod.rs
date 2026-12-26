//! What happens when two described things meet \[NEW\] (DECISIONS.md 70).
//!
//! One law for every contact: a blow, a push or a bend loads the things, and the limit with the lowest force gives
//! first. Everything is calculated from masses, sizes and numbers of the material table. No recipe, no name and no
//! label such as sharp decides a result, and nothing here reads dice, the clock or the world.

pub mod edge;
pub mod flake;
pub mod force;

pub use force::contact;
