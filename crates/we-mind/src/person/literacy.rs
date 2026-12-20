//! Literacy by era and class, reading and writing rules, letters (s07 3.15; Py person/literacy.py).
//!
//! Shares able to write [refs: Harris 1989 "Ancient Literacy"; Cressy 1980, signatures in England
//! 1600-1640; OWID/UNESCO]. READ_OVER_WRITE = 1.5 (Schofield 1968: more readers than signers) [OWNER].
//! Text content is a list of fact ids (knowledge subsystem), never prose.

use crate::det::{det_unit, D_LITERACY};
use crate::mind::occupations::OccupationTable;
use crate::person::languages::{level_in, LangSkill};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use we_contracts::keys::{FactId, LangId};
use we_core::id::{PersonId, WorldSeed};

/// READ_OVER_WRITE = 1.5.
pub const READ_OVER_WRITE: f64 = 1.5;
/// SCHOOL_TECH_K = 5 (industrial tier gives schools).
pub const SCHOOL_TECH_K: f64 = 5.0;
/// Below this age nobody reads.
pub const MIN_READ_AGE: f64 = 7.0;

/// Literacy level.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Literacy {
    #[default]
    None = 0,
    Syllables = 1,
    Reads = 2,
    Writes = 3,
}

/// Writing era of a society.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WritingEra {
    None,
    Script,
    Print,
    School,
}

/// Social class.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SocialClass {
    Elite,
    Middle,
    Common,
}

/// Era from the tech tree: no "writing" -> None; schools (flag or tech_k >= 5) -> School (only if writing
/// is known or the tree is empty); "printing" -> Print; else Script.
pub fn era_of(known: &BTreeSet<String>, tech_k: f64, school_flag: bool) -> WritingEra {
    let writing = known.contains("writing");
    let school = school_flag || tech_k >= SCHOOL_TECH_K;
    if school && (writing || known.is_empty()) {
        return WritingEra::School;
    }
    if !writing {
        return WritingEra::None;
    }
    if known.contains("printing") {
        WritingEra::Print
    } else {
        WritingEra::Script
    }
}

/// Share able to write by era and class.
pub fn share(era: WritingEra, class: SocialClass) -> f64 {
    use SocialClass::*;
    match (era, class) {
        (WritingEra::None, _) => 0.0,
        (WritingEra::Script, Elite) => 0.6,
        (WritingEra::Script, Middle) => 0.15,
        (WritingEra::Script, Common) => 0.02,
        (WritingEra::Print, Elite) => 0.95,
        (WritingEra::Print, Middle) => 0.6,
        (WritingEra::Print, Common) => 0.15,
        (WritingEra::School, Elite) => 1.0,
        (WritingEra::School, Middle) => 0.98,
        (WritingEra::School, Common) => 0.9,
    }
}

/// What the rule needs about a person.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LitPerson {
    pub id: PersonId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub age: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub occupation: Option<String>,
    pub class: SocialClass,
    #[serde(default)]
    pub school_years: u8,
}

/// literate(person, era, seed).
pub fn literacy_of(p: &LitPerson, era: WritingEra, seed: WorldSeed) -> Literacy {
    literacy_of_in(OccupationTable::builtin(), p, era, seed)
}

/// [`literacy_of`] with a data-driven occupation table (s07 8.8): writers are the rows marked literate.
pub fn literacy_of_in(table: &OccupationTable, p: &LitPerson, era: WritingEra, seed: WorldSeed) -> Literacy {
    if era == WritingEra::None {
        return Literacy::None;
    }
    if p.age.is_some_and(|a| a < MIN_READ_AGE) {
        return Literacy::None;
    }
    if table.is_writer(p.occupation.as_deref()) || p.school_years >= 4 {
        return Literacy::Writes;
    }
    let s = share(era, p.class);
    let u = det_unit(seed, D_LITERACY, p.id);
    if u < s {
        Literacy::Writes
    } else if u < (READ_OVER_WRITE * s).min(1.0) || p.school_years >= 2 {
        Literacy::Reads
    } else if p.school_years == 1 {
        Literacy::Syllables
    } else {
        Literacy::None
    }
}

/// Kinds of text.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TextKind {
    Sign,
    Book,
    Document,
    Letter,
    Note,
}

impl TextKind {
    /// READ_LUX: sign 3, book 30, document 30, letter 50, note 50.
    pub fn read_lux(self) -> f64 {
        match self {
            TextKind::Sign => 3.0,
            TextKind::Book | TextKind::Document => 30.0,
            TextKind::Letter | TextKind::Note => 50.0,
        }
    }
    /// Needed level: sign Syllables, others Reads.
    pub fn need(self) -> Literacy {
        if self == TextKind::Sign {
            Literacy::Syllables
        } else {
            Literacy::Reads
        }
    }
    /// Text item mass kg: sign 5, book 0.5, document and letter 0.01, note 0.002.
    pub fn mass_kg(self) -> f64 {
        match self {
            TextKind::Sign => 5.0,
            TextKind::Book => 0.5,
            TextKind::Document | TextKind::Letter => 0.01,
            TextKind::Note => 0.002,
        }
    }
}

/// Why a text cannot be read.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReadRefusal {
    TooDark,
    Illiterate,
    UnknownLanguage,
}

/// can_read(kind, lux, literacy, langs, text language).
pub fn can_read(kind: TextKind, lux: f64, lit: Literacy, langs: &[LangSkill], text_lang: Option<LangId>) -> Result<(), ReadRefusal> {
    if !(lux >= kind.read_lux()) {
        return Err(ReadRefusal::TooDark);
    }
    if lit < kind.need() {
        return Err(ReadRefusal::Illiterate);
    }
    if let Some(l) = text_lang {
        if level_in(langs, l).is_none() {
            return Err(ReadRefusal::UnknownLanguage);
        }
    }
    Ok(())
}

/// Writing tools.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WriteTool {
    Quill,
    Pencil,
    Pen,
    Charcoal,
    Stylus,
    Brush,
    Chalk,
}

/// Why a person cannot write.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WriteRefusal {
    BodyCannot,
    Illiterate,
    NoTool,
    NoFreeHand,
}

/// can_write: the body allows writing (species), literacy 3, a writing tool, a free hand.
pub fn can_write(body_can: bool, lit: Literacy, tools: &[WriteTool], free_hand: bool) -> Result<(), WriteRefusal> {
    if !body_can {
        return Err(WriteRefusal::BodyCannot);
    }
    if lit < Literacy::Writes {
        return Err(WriteRefusal::Illiterate);
    }
    if tools.is_empty() {
        return Err(WriteRefusal::NoTool);
    }
    if !free_hand {
        return Err(WriteRefusal::NoFreeHand);
    }
    Ok(())
}

/// A letter in the post.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Letter {
    pub sender: PersonId,
    pub to: PersonId,
    pub facts: Vec<FactId>,
    pub sent: i64,
    pub arrives: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lang: Option<LangId>,
}

/// letter(sender, to, facts, sent, travel_min): arrives = sent + travel.
pub fn letter(sender: PersonId, to: PersonId, facts: Vec<FactId>, sent: i64, travel_min: i64, lang: Option<LangId>) -> Letter {
    Letter { sender, to, facts, sent, arrives: sent + travel_min.max(0), lang }
}

#[cfg(test)]
mod tests {
    use super::*;
    use we_contracts::scales::LangLevel;

    fn p(id: u64, class: SocialClass) -> LitPerson {
        LitPerson { id: PersonId(id), age: Some(30.0), occupation: None, class, school_years: 0 }
    }

    #[test]
    fn literacy_rules() {
        let s = WorldSeed(3);
        assert_eq!(literacy_of(&p(1, SocialClass::Elite), WritingEra::None, s), Literacy::None);
        let scribe = LitPerson { occupation: Some("scribe".into()), ..p(1, SocialClass::Common) };
        assert_eq!(literacy_of(&scribe, WritingEra::Script, s), Literacy::Writes);
        assert_eq!(literacy_of(&LitPerson { age: Some(5.0), ..scribe.clone() }, WritingEra::Script, s), Literacy::None);
        // A data table that drops the scribe's literacy flag changes the rule (s07 8.8).
        let mut rows: Vec<crate::mind::occupations::OccupationData> = OccupationTable::default().iter().cloned().collect();
        for r in rows.iter_mut() {
            r.literate = false;
        }
        let plain = OccupationTable::new(rows).unwrap();
        let unschooled = LitPerson { occupation: Some("scribe".into()), ..p(1, SocialClass::Common) };
        assert_eq!(literacy_of_in(&plain, &unschooled, WritingEra::Script, s), literacy_of_in(&plain, &p(1, SocialClass::Common), WritingEra::Script, s));
        for i in 0..50 {
            let a = p(i, SocialClass::Middle);
            assert_eq!(literacy_of(&LitPerson { age: None, ..a.clone() }, WritingEra::Print, s), literacy_of(&a, WritingEra::Print, s));
        }
        let writers = |c| (0..400).filter(|i| literacy_of(&p(*i, c), WritingEra::Print, s) == Literacy::Writes).count();
        assert!(writers(SocialClass::Elite) > writers(SocialClass::Common));
        let known: BTreeSet<String> = ["writing".to_string()].into_iter().collect();
        assert_eq!(era_of(&known, 1.0, false), WritingEra::Script);
        assert_eq!(era_of(&BTreeSet::new(), 1.0, false), WritingEra::None);
        assert_eq!(era_of(&BTreeSet::new(), 6.0, false), WritingEra::School);
        let mut k2 = known.clone();
        k2.insert("printing".into());
        assert_eq!(era_of(&k2, 1.0, false), WritingEra::Print);
    }

    #[test]
    fn read_write_letter() {
        let langs = vec![LangSkill { lang: LangId(1), level: LangLevel::Native, accent: None }];
        assert_eq!(can_read(TextKind::Book, 10.0, Literacy::Reads, &langs, None), Err(ReadRefusal::TooDark));
        assert_eq!(can_read(TextKind::Sign, 10.0, Literacy::Syllables, &langs, None), Ok(()));
        assert_eq!(can_read(TextKind::Letter, 60.0, Literacy::Syllables, &langs, None), Err(ReadRefusal::Illiterate));
        assert_eq!(can_read(TextKind::Letter, 60.0, Literacy::Reads, &langs, Some(LangId(9))), Err(ReadRefusal::UnknownLanguage));
        assert_eq!(can_write(true, Literacy::Writes, &[WriteTool::Quill], true), Ok(()));
        assert_eq!(can_write(true, Literacy::Reads, &[WriteTool::Quill], true), Err(WriteRefusal::Illiterate));
        assert_eq!(can_write(true, Literacy::Writes, &[], true), Err(WriteRefusal::NoTool));
        let l = letter(PersonId(1), PersonId(2), vec![], 100, 60, None);
        assert_eq!(l.arrives, 160);
        assert_eq!(TextKind::Note.mass_kg(), 0.002);
    }
}
