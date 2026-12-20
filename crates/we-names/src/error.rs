//! Errors of the names subsystem (s05 4 `NameError`).

use serde::Serialize;

/// Invalid requests and generator failures. Variants name the offending input; no message carries meaning.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, thiserror::Error)]
#[serde(rename_all = "snake_case")]
pub enum NameError {
    #[error("unknown name kind {0:?}")]
    UnknownKind(String),
    #[error("a person name needs a sex")]
    SexRequired,
    #[error("bad sex {0:?}")]
    BadSex(String),
    #[error("a lineage surname needs a culture")]
    LineageWithoutCulture,
    #[error("surname {surname:?} is not in the bank of culture {culture}")]
    SurnameNotInBank { culture: String, surname: String },
    #[error(
        "cannot compose a name for {lang}/{kind}/{key} in {attempts} attempts and {links} links"
    )]
    Exhausted {
        lang: String,
        kind: String,
        key: String,
        attempts: u16,
        links: usize,
    },
    #[error("no clean morpheme for slot {slot} in family {family}")]
    NoCleanMorpheme { slot: String, family: String },
    #[error("unknown case {0:?}")]
    UnknownCase(String),
    #[error("record has no plural forms")]
    NoPlural,
    #[error("no real-name bank is loaded")]
    BankMissing,
    #[error("unknown culture {0:?}")]
    UnknownCulture(String),
    #[error("bad culture code {0:?}")]
    BadCulture(String),
    #[error("unknown language {0}")]
    UnknownLanguage(String),
    #[error("names are disabled in this world")]
    Disabled,
    #[error("empty name text")]
    EmptyText,
    #[error("bank data {file}:{line}: {reason}")]
    BankData {
        file: String,
        line: usize,
        reason: String,
    },
    #[error("invalid names config: {0}")]
    Config(String),
    #[error("no override for {0}")]
    NoOverride(String),
    #[error("bad sound-change rule: {0}")]
    BadRule(String),
}
