//! Literacy, reading and writing rules, letters (s07 3.15). Who knows letters had lessons in them
//! (`mind::MindState::literacy`); only where there are schools a share by class stands for them [ref: OWID/UNESCO].
//! Text content is a list of fact ids (knowledge subsystem), never prose.

use crate::det::{det_unit, D_LITERACY};
use crate::mind::occupations::OccupationTable;
use crate::person::languages::{level_in, LangSkill};
use serde::{Deserialize, Serialize};
use we_contracts::keys::{FactId, LangId};
use we_core::id::{PersonId, WorldSeed};

/// SCHOOL_TECH_K = 5 (industrial tier gives schools).
pub const SCHOOL_TECH_K: f64 = 5.0;
/// Below this age nobody reads.
pub const MIN_READ_AGE: f64 = 7.0;

/// Literacy level.
#[derive(
    Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum Literacy {
    #[default]
    None = 0,
    Syllables = 1,
    Reads = 2,
    Writes = 3,
}

/// Social class.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SocialClass {
    Elite,
    Middle,
    Common,
}

/// Share able to write where there are schools, by class.
pub fn share(class: SocialClass) -> f64 {
    match class {
        SocialClass::Elite => 1.0,
        SocialClass::Middle => 0.98,
        SocialClass::Common => 0.9,
    }
}

/// What the rule of the schools needs about a person.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LitPerson {
    pub id: PersonId,
    pub age: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub occupation: Option<String>,
    pub class: SocialClass,
}

/// Letters of a society with schools (from `SCHOOL_TECH_K` on), whose teachers are not modelled. Below it they are what
/// lessons have left (`MindState::literacy`).
pub fn schooled(table: &OccupationTable, p: &LitPerson, seed: WorldSeed) -> Literacy {
    if p.age < MIN_READ_AGE {
        Literacy::None
    } else if table.is_writer(p.occupation.as_deref())
        || det_unit(seed, D_LITERACY, p.id) < share(p.class)
    {
        Literacy::Writes
    } else {
        Literacy::Reads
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
pub fn can_read(
    kind: TextKind,
    lux: f64,
    lit: Literacy,
    langs: &[LangSkill],
    text_lang: Option<LangId>,
) -> Result<(), ReadRefusal> {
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
pub fn can_write(
    body_can: bool,
    lit: Literacy,
    tools: &[WriteTool],
    free_hand: bool,
) -> Result<(), WriteRefusal> {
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
pub fn letter(
    sender: PersonId,
    to: PersonId,
    facts: Vec<FactId>,
    sent: i64,
    travel_min: i64,
    lang: Option<LangId>,
) -> Letter {
    Letter {
        sender,
        to,
        facts,
        sent,
        arrives: sent + travel_min.max(0),
        lang,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use we_contracts::scales::LangLevel;

    #[test]
    fn where_there_are_schools_most_write() {
        let s = WorldSeed(3);
        let table = OccupationTable::builtin();
        let p = |id: u64, age: f64, class| LitPerson {
            id: PersonId(id),
            age,
            occupation: None,
            class,
        };
        let writers = |c| {
            (0..400)
                .filter(|i| schooled(table, &p(*i, 30.0, c), s) == Literacy::Writes)
                .count()
        };
        assert!(writers(SocialClass::Elite) == 400 && writers(SocialClass::Common) < 400);
        assert_eq!(
            schooled(table, &p(1, 5.0, SocialClass::Elite), s),
            Literacy::None
        );
    }

    #[test]
    fn read_write_letter() {
        let langs = vec![LangSkill {
            lang: LangId(1),
            level: LangLevel::Native,
            accent: None,
        }];
        assert_eq!(
            can_read(TextKind::Book, 10.0, Literacy::Reads, &langs, None),
            Err(ReadRefusal::TooDark)
        );
        assert_eq!(
            can_read(TextKind::Sign, 10.0, Literacy::Syllables, &langs, None),
            Ok(())
        );
        assert_eq!(
            can_read(TextKind::Letter, 60.0, Literacy::Syllables, &langs, None),
            Err(ReadRefusal::Illiterate)
        );
        assert_eq!(
            can_read(
                TextKind::Letter,
                60.0,
                Literacy::Reads,
                &langs,
                Some(LangId(9))
            ),
            Err(ReadRefusal::UnknownLanguage)
        );
        assert_eq!(
            can_write(true, Literacy::Writes, &[WriteTool::Quill], true),
            Ok(())
        );
        assert_eq!(
            can_write(true, Literacy::Reads, &[WriteTool::Quill], true),
            Err(WriteRefusal::Illiterate)
        );
        assert_eq!(
            can_write(true, Literacy::Writes, &[], true),
            Err(WriteRefusal::NoTool)
        );
        let l = letter(PersonId(1), PersonId(2), vec![], 100, 60, None);
        assert_eq!(l.arrives, 160);
        assert_eq!(TextKind::Note.mass_kg(), 0.002);
    }
}
