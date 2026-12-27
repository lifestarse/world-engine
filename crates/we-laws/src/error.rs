//! The one error type of the crate, and the gap of a value outside a measured range.
use crate::text::g;

pub type Result<T> = std::result::Result<T, LawsError>;

/// Why a description or a question is not accepted. The texts are part of the interface: an AI that writes
/// a description learns from them what is wrong.
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum LawsError {
    /// The text is no JSON, or gives a key twice.
    #[error("{file}: {why}")]
    Json { file: String, why: String },
    /// A row is wrong. `at` names the row ("kind x", or the id of a law); empty while nobody has said it.
    #[error("{}", refused(.at, .why))]
    Refused { at: String, why: String },
    /// The row asks for something that a later branch adds.
    #[error("{}", later(.at, .what))]
    NotYet { at: String, what: String },
    /// A value lies outside the range for which a formula is known.
    #[error("{0}")]
    Gap(Gap),
    /// More than the whole grains of the ledger can count. The step is not taken; the world stays as it was.
    #[error("{}", over(.store, .amount, .most))]
    Ledger {
        store: String,
        amount: f64,
        most: f64,
    },
    /// A step of the kernel came out as none may, and also the shortest one did. It is no fault of the laws. The step is not taken; the world stays as it was.
    /// `at` names the store, the law or the first node of those that are stepped together; `at_ms` is the start of the step.
    #[error("{at}: the step from {at_ms} ms on is not taken, by a fault of the kernel and not of the laws: {why}")]
    Fault { at: String, at_ms: i64, why: String },
    /// A saved world that cannot be opened.
    #[error("the save cannot be read: {0}")]
    Save(String),
}

fn refused(at: &str, why: &str) -> String {
    if at.is_empty() {
        why.to_string()
    } else {
        format!("{at}: {why}")
    }
}

fn over(store: &str, amount: &f64, most: &f64) -> String {
    let (amount, most) = (g(*amount, 3), g(*most, 3));
    format!("{store}: {amount} is more than the ledger can hold ({most})")
}

fn later(at: &str, what: &str) -> String {
    refused(at, &format!("{what} is not in this build yet"))
}

impl LawsError {
    /// A refusal whose row is not known yet; see [`LawsError::at`].
    pub fn why(why: impl Into<String>) -> LawsError {
        LawsError::Refused {
            at: String::new(),
            why: why.into(),
        }
    }
    /// A feature of a later branch, by name.
    pub fn not_yet(what: impl Into<String>) -> LawsError {
        LawsError::NotYet {
            at: String::new(),
            what: what.into(),
        }
    }
    /// Says which row is meant, if nobody closer to the fault has said it.
    #[must_use]
    pub fn at(self, row: &str) -> LawsError {
        match self {
            LawsError::Refused { at, why } if at.is_empty() => LawsError::Refused {
                at: row.to_string(),
                why,
            },
            LawsError::NotYet { at, what } if at.is_empty() => LawsError::NotYet {
                at: row.to_string(),
                what,
            },
            other => other,
        }
    }
}

/// A named gap: nothing is known about this value of this input. Never replaced by a guess.
#[derive(Clone, Debug, PartialEq)]
pub struct Gap {
    /// The formula or carrier.
    pub id: String,
    pub name: String,
    pub value: f64,
    pub lo: f64,
    pub hi: f64,
}

impl std::fmt::Display for Gap {
    /// `x.y: E = 6e+32 is outside 1..1.6e+18` (`guarded` of kernel.py).
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (v, lo, hi) = (g(self.value, 4), g(self.lo, 6), g(self.hi, 6));
        write!(f, "{}: {} = {v} is outside {lo}..{hi}", self.id, self.name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_row_closest_to_the_fault_is_named() {
        let e = LawsError::why("no unit").at("kind x").at("book");
        assert_eq!(e.to_string(), "kind x: no unit");
        assert_eq!(LawsError::why("no unit").to_string(), "no unit");
        assert_eq!(
            LawsError::not_yet("near").at("l").to_string(),
            "l: near is not in this build yet"
        );
    }

    #[test]
    fn a_gap_names_id_name_value_and_range() {
        let gap = Gap {
            id: "wave".into(),
            name: "E".into(),
            value: 6e32,
            lo: 1.0,
            hi: 1.6e18,
        };
        assert_eq!(gap.to_string(), "wave: E = 6e+32 is outside 1..1.6e+18");
    }
}
