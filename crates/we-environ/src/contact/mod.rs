//! What happens when two described things meet \[NEW\] (DECISIONS.md 70).
//!
//! One law for every contact: a blow, a push or a bend loads the things, and the limit with the lowest force gives
//! first. Everything is calculated from masses, sizes and numbers of the material table. No recipe, no name and no
//! label such as sharp decides a result, and nothing here reads dice, the clock or the world.

pub mod edge;
pub mod flake;
pub mod force;

pub use force::contact;

/// Names of the numbers and laws that were missing, each once, in the order in which they were asked for.
pub type Gaps = Vec<String>;

/// Adds a name to a list of gaps, once.
fn name(list: &mut Gaps, what: &str) {
    if !list.iter().any(|x| x == what) {
        list.push(what.to_owned());
    }
}

/// The value, or its names among the gaps.
fn known<T>(r: Result<T, impl Into<Gaps>>, gaps: &mut Gaps) -> Option<T> {
    match r {
        Ok(x) => Some(x),
        Err(missing) => {
            let missing: Gaps = missing.into();
            for what in &missing {
                name(gaps, what);
            }
            None
        }
    }
}
