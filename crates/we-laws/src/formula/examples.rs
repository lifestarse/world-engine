//! The worked examples of the formulas.
use super::library::{Formula, Library};
use crate::error::LawsError;
use crate::expr::run::{run_formula, Stop};
use crate::text::g;

/// What the worked examples of one formula say.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Verdict {
    pub faults: Vec<LawsError>,
    /// Examples of an alias that a called formula does not reach, each with its number and the gap.
    pub gaps: Vec<String>,
}

/// Runs every worked example of `f` (end of `check` in check.py): `example 1: computed 2, source says 3` if it is off by
/// more than its tolerance, relative to the larger of |out| and 1e-300. An example that cannot be computed is a
/// fault too, with the reason.
///
/// One case is no fault but a named gap: the examples of an alias were written for its old text, so the stricter
/// range of a called formula may stop one. This holds only if another example of the row is right; else nothing
/// is proven, and the gaps are faults.
///
/// The examples belong to the constants of the row itself. For a library in which the world replaced a constant
/// of `f`, or of a formula it calls, they say nothing: use a library built with an empty world.
pub fn judge(lib: &Library, f: &Formula) -> Verdict {
    let id = f.row.id.as_str();
    let mut out = Verdict::default();
    let Some((place, _)) = lib.find(id) else {
        out.faults
            .push(LawsError::why("is not in this library").at(id));
        return out;
    };
    let mut right = false;
    let mut stack: Vec<f64> = Vec::new();
    for (i, x) in f.row.examples.iter().enumerate() {
        let n = i + 1;
        let why = match run_formula(lib, place, &x.inputs, &mut stack) {
            Ok(got) if (got - x.out).abs() <= x.rel_tol * x.out.abs().max(1e-300) => {
                right = true;
                continue;
            }
            Ok(got) => format!(
                "example {n}: computed {}, source says {}",
                g(got, 6),
                g(x.out, 6)
            ),
            Err(stop) => {
                let inside = matches!(stop, Stop::Range { formula, .. } if formula != place);
                let why = lib.explain(stop);
                if inside && f.row.same_as.is_some() {
                    out.gaps.push(format!("example {n} was not run: {why}"));
                    continue;
                }
                format!("example {n}: {why}")
            }
        };
        out.faults.push(LawsError::why(why).at(id));
    }
    if !right {
        let gaps = std::mem::take(&mut out.gaps);
        out.faults
            .extend(gaps.into_iter().map(|why| LawsError::why(why).at(id)));
    }
    out
}
