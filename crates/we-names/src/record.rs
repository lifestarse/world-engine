//! Generator output and name records (s05 2.6).

use serde::{Deserialize, Serialize};

use crate::key::{FormSource, Gender, LanguageId, NameKey, NameKind, NameOrder, Number};
use crate::meaning::MeaningId;
use crate::phoneme::Morph;

/// `RECORD_VERSION` of s05 2.6.
pub const RECORD_VERSION: u8 = 1;

fn is_false(b: &bool) -> bool {
    !*b
}
fn is_sg(n: &Number) -> bool {
    *n == Number::Sg
}

/// Base lexeme of a surface form that a convention changed (fixes B2: a feminine surname keeps its
/// masculine bank spelling here, the surface form is in `NameDraft::display`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Lexeme {
    pub src: String,
    pub display: String,
}

/// Generator output before inflection (Python "Draft").
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NameDraft {
    /// Phonemes of a generated single-word name; None for bank names, guesses and compounds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phonemes: Option<Morph>,
    /// Phoneme string, or native spelling for bank names.
    pub src: String,
    /// Nominative singular in the canonical orthography.
    pub display: String,
    pub gender: Gender,
    #[serde(default, skip_serializing_if = "is_false")]
    pub animate: bool,
    /// 1-based stressed syllable; None = unknown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stress: Option<u8>,
    /// Inflector hint.
    #[serde(default, skip_serializing_if = "is_false")]
    pub indeclinable: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub meanings: Vec<MeaningId>,
    #[serde(default, skip_serializing_if = "is_sg")]
    pub number: Number,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub order: Option<NameOrder>,
    /// Compound parts in written order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parts: Vec<NamePart>,
    /// Base lexeme when the surface form was derived by a convention rule.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lexeme: Option<Lexeme>,
}

impl NameDraft {
    /// A plain single-word draft.
    pub fn simple(src: &str, display: &str, gender: Gender) -> NameDraft {
        NameDraft {
            phonemes: None,
            src: src.to_string(),
            display: display.to_string(),
            gender,
            animate: false,
            stress: None,
            indeclinable: false,
            meanings: Vec::new(),
            number: Number::Sg,
            order: None,
            parts: Vec::new(),
            lexeme: None,
        }
    }
    /// Whole draft from parts: src joined by `src_sep`, display by spaces.
    pub fn compound(
        parts: Vec<NamePart>,
        gender: Gender,
        animate: bool,
        order: Option<NameOrder>,
        src_sep: &str,
    ) -> NameDraft {
        let src = parts
            .iter()
            .map(|p| p.draft.src.as_str())
            .collect::<Vec<_>>()
            .join(src_sep);
        let display = parts
            .iter()
            .map(|p| p.draft.display.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        let mut meanings = Vec::new();
        for p in &parts {
            for m in &p.draft.meanings {
                if !meanings.contains(m) {
                    meanings.push(*m);
                }
            }
        }
        NameDraft {
            phonemes: None,
            src,
            display,
            gender,
            animate,
            stress: None,
            indeclinable: !parts.is_empty() && parts.iter().all(|p| p.draft.indeclinable),
            meanings,
            number: Number::Sg,
            order,
            parts,
            lexeme: None,
        }
    }
    pub fn is_compound(&self) -> bool {
        !self.parts.is_empty()
    }
}

/// Role of a part of a compound name.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PartRole {
    Given,
    Patronymic,
    Family,
    /// \[NEW\] earned epithet (s05 8.5).
    Epithet,
}

impl PartRole {
    /// Name kind of a part record (fixes B1: the surname part is a family name, not a given name).
    pub fn kind(self) -> NameKind {
        match self {
            PartRole::Family => NameKind::Family,
            _ => NameKind::Person,
        }
    }
}

/// One part of a compound name.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NamePart {
    pub role: PartRole,
    pub draft: NameDraft,
}

/// Case forms of a name (plugin view, not core state).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InflectedForms {
    /// One form per inflector case; `sg[0]` is the display form.
    pub sg: Vec<String>,
    /// Plural forms (only kinds with plurals).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pl: Option<Vec<String>>,
    /// All singular forms equal.
    pub indeclinable: bool,
    pub source: FormSource,
    /// Per-part forms from the same compound pass (fixes B1).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parts: Vec<InflectedForms>,
}

impl InflectedForms {
    /// Python `make.validate`: sg length = case count, all non-empty, sg[0] == display, pl same shape,
    /// indeclinable => all sg equal.
    pub fn validate(&self, cases: usize, display: &str) -> bool {
        let shape_ok = |v: &Vec<String>| v.len() == cases && v.iter().all(|s| !s.is_empty());
        if !shape_ok(&self.sg) || self.sg.first().map(String::as_str) != Some(display) {
            return false;
        }
        if let Some(pl) = &self.pl {
            if !shape_ok(pl) {
                return false;
            }
        }
        !self.indeclinable || self.sg.iter().all(|s| *s == self.sg[0])
    }
}

/// A resolved name (Python "Record").
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NameRecord {
    pub version: u8,
    pub kind: NameKind,
    pub key: NameKey,
    /// None for names from outside (agent-given text, renames).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lang: Option<LanguageId>,
    pub draft: NameDraft,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub forms: Option<InflectedForms>,
    /// One record per part, keyed `Part(key, i)`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub part_records: Vec<NameRecord>,
}

impl NameRecord {
    /// Display form (nominative singular).
    pub fn display(&self) -> &str {
        &self.draft.display
    }
    /// The given name: the `Given` part, or the whole display of a single-word name.
    pub fn given(&self) -> &str {
        self.draft
            .parts
            .iter()
            .find(|p| p.role == PartRole::Given)
            .map_or(self.draft.display.as_str(), |p| p.draft.display.as_str())
    }
    /// Re-key the record and, recursively, its part records (`<key>#<i>`, s05 3.7), for a record moved to
    /// another entity.
    pub fn rekey(&mut self, key: NameKey) {
        for (i, p) in self.part_records.iter_mut().enumerate() {
            p.rekey(key.part(u8::try_from(i).unwrap_or(u8::MAX)));
        }
        self.key = key;
    }
    /// Whether every part record is keyed `<key>#<i>` (recursively).
    pub fn keys_consistent(&self) -> bool {
        self.part_records.iter().enumerate().all(|(i, p)| {
            p.key == self.key.part(u8::try_from(i).unwrap_or(u8::MAX)) && p.keys_consistent()
        })
    }
}
