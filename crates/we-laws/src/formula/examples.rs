//! The worked examples of the formulas.
use super::library::{Formula, Library};
use crate::error::LawsError;
use crate::expr::run::run_formula;
use crate::text::g;

/// Runs every worked example of `f` (end of `check` in check.py): `example 1: computed 2, source says 3` if it is off by
/// more than its tolerance, relative to the larger of |out| and 1e-300. An example that cannot be computed is a
/// fault too, with the reason.
///
/// The examples belong to the constants of the row itself. For a library in which the world replaced a constant
/// of `f`, or of a formula it calls, they say nothing: use a library built with an empty world.
pub fn faults(lib: &Library, f: &Formula) -> Vec<LawsError> {
    let id = f.row.id.as_str();
    let Some((place, _)) = lib.find(id) else {
        return vec![LawsError::why("is not in this library").at(id)];
    };
    let mut out = Vec::new();
    let mut stack: Vec<f64> = Vec::new();
    for (i, x) in f.row.examples.iter().enumerate() {
        let n = i + 1;
        let why = match run_formula(lib, place, &x.inputs, &mut stack) {
            Ok(got) if (got - x.out).abs() <= x.rel_tol * x.out.abs().max(1e-300) => continue,
            Ok(got) => format!(
                "example {n}: computed {}, source says {}",
                g(got, 6),
                g(x.out, 6)
            ),
            Err(stop) => format!("example {n}: {}", lib.explain(stop)),
        };
        out.push(LawsError::why(why).at(id));
    }
    out
}
