//! The occupation table (s07 3.2; Py mind/tables.py OCCUPATION_SKILLS, 55 rows translated to English ids).
//!
//! Schema per row: id, 4..=6 distinct skills, `income_permille` of the settlement median wage [NEW],
//! `literate` [NEW, replaces Py WRITER_JOBS], `workplace` kind [NEW]. Income levels are invented relative
//! levels (median = 1000) and are `// [unverified]` as a whole. Rows after the 55 Python ones are the
//! writer occupations of Py literacy.WRITER_JOBS that had no skill row; they are [NEW].

use serde::{Deserialize, Serialize};
use we_core::scale::SkillId as S;

/// Kind of a workplace (where an occupation is practised). [NEW]
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Workplace {
    Shop,
    Clinic,
    School,
    Kitchen,
    Workshop,
    Office,
    Field,
    Water,
    Barracks,
    Road,
    Home,
    Temple,
    Wild,
}

/// One occupation row.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct OccupationRow {
    pub id: &'static str,
    pub skills: &'static [S],
    /// [NEW] income relative to the settlement median, permille. // [unverified]
    pub income_permille: u32,
    /// [NEW] occupation implies writing (literacy level 3).
    pub literate: bool,
    pub workplace: Workplace,
}

use Workplace as W;

macro_rules! occ {
    ($id:literal, [$($s:ident),+], $inc:literal, $lit:literal, $w:ident) => {
        OccupationRow { id: $id, skills: &[$(S::$s),+], income_permille: $inc, literate: $lit, workplace: W::$w }
    };
}

/// DEFAULT_SKILLS (unknown or no occupation): attention, insight, persuasion, craft.
pub const DEFAULT_SKILLS: &[S] = &[S::ATTENTION, S::INSIGHT, S::PERSUASION, S::CRAFT];

/// The table, sorted by nothing in particular: lookups go through `occupation`.
pub const OCCUPATIONS: &[OccupationRow] = &[
    occ!(
        "shop_assistant",
        [ATTENTION, PERSUASION, INSIGHT, DECEPTION, COMPOSURE],
        800,
        false,
        Shop
    ),
    occ!(
        "nurse",
        [SURGERY, ATTENTION, INSIGHT, COMPOSURE],
        950,
        false,
        Clinic
    ),
    occ!(
        "teacher",
        [PERSUASION, INSIGHT, COMPOSURE, ATTENTION],
        1000,
        true,
        School
    ),
    occ!(
        "nursery_teacher",
        [ATTENTION, INSIGHT, PERSUASION, COMPOSURE, ATHLETICS],
        850,
        false,
        School
    ),
    occ!(
        "cook",
        [CRAFT, ATTENTION, ATHLETICS, COMPOSURE],
        850,
        false,
        Kitchen
    ),
    occ!(
        "hairdresser",
        [CRAFT, INSIGHT, PERSUASION, ATTENTION],
        800,
        false,
        Shop
    ),
    occ!(
        "postman",
        [ATHLETICS, ATTENTION, DODGE, PERSUASION],
        800,
        false,
        Road
    ),
    occ!(
        "social_worker",
        [INSIGHT, PERSUASION, COMPOSURE, ATTENTION],
        850,
        false,
        Office
    ),
    occ!(
        "accountant",
        [ATTENTION, INSIGHT, DECEPTION, COMPOSURE],
        1200,
        true,
        Office
    ),
    occ!(
        "pharmacist",
        [ATTENTION, CRAFT, INSIGHT, SURGERY],
        1150,
        true,
        Clinic
    ),
    occ!(
        "administrator",
        [PERSUASION, INSIGHT, ATTENTION, COMPOSURE, DECEPTION],
        1100,
        true,
        Office
    ),
    occ!(
        "lab_assistant",
        [ATTENTION, CRAFT, COMPOSURE, SURGERY],
        900,
        false,
        Workshop
    ),
    occ!(
        "delivery_dispatcher",
        [ATTENTION, COMPOSURE, PERSUASION, INSIGHT],
        900,
        false,
        Office
    ),
    occ!(
        "lawyer",
        [PERSUASION, INSIGHT, DECEPTION, ATTENTION, COMPOSURE],
        1600,
        true,
        Office
    ),
    occ!(
        "cost_engineer",
        [ATTENTION, CRAFT, INSIGHT, COMPOSURE],
        1300,
        true,
        Office
    ),
    occ!(
        "programmer",
        [ATTENTION, CRAFT, COMPOSURE, INSIGHT],
        1500,
        true,
        Office
    ),
    occ!(
        "designer",
        [CRAFT, ATTENTION, INSIGHT, PERSUASION],
        1200,
        false,
        Workshop
    ),
    occ!(
        "translator",
        [ATTENTION, INSIGHT, PERSUASION, COMPOSURE],
        1100,
        true,
        Office
    ),
    occ!(
        "journalist",
        [PERSUASION, INSIGHT, DECEPTION, ATTENTION, STEALTH],
        1100,
        true,
        Office
    ),
    occ!(
        "resident_doctor",
        [SURGERY, ATTENTION, INSIGHT, COMPOSURE, PERSUASION],
        1400,
        true,
        Clinic
    ),
    occ!(
        "freight_dispatcher",
        [ATTENTION, COMPOSURE, PERSUASION, ATHLETICS],
        950,
        false,
        Office
    ),
    occ!(
        "customs_declarant",
        [ATTENTION, INSIGHT, DECEPTION, PERSUASION],
        1100,
        true,
        Office
    ),
    occ!(
        "fish_plant_technologist",
        [CRAFT, ATTENTION, COMPOSURE, ATHLETICS],
        1000,
        false,
        Workshop
    ),
    occ!(
        "fishery_inspector",
        [ATTENTION, STEALTH, ATHLETICS, FIREARMS, INSIGHT, COMPOSURE],
        1050,
        false,
        Water
    ),
    occ!(
        "fish_farm_worker",
        [ATHLETICS, CRAFT, ATTENTION, CLIMBING],
        750,
        false,
        Water
    ),
    occ!(
        "hydrologist",
        [ATTENTION, ATHLETICS, CRAFT, CLIMBING],
        1150,
        true,
        Water
    ),
    occ!(
        "water_plant_operator",
        [ATTENTION, CRAFT, COMPOSURE, ATHLETICS],
        950,
        false,
        Workshop
    ),
    occ!(
        "river_dispatcher",
        [ATTENTION, COMPOSURE, PERSUASION, INSIGHT],
        950,
        false,
        Office
    ),
    occ!(
        "ferry_keeper",
        [ATHLETICS, ATTENTION, CRAFT, CLIMBING],
        800,
        false,
        Water
    ),
    occ!(
        "road_foreman",
        [ATHLETICS, CRAFT, ATTENTION, COMPOSURE, CLIMBING],
        1000,
        false,
        Road
    ),
    occ!(
        "mine_surveyor",
        [ATTENTION, CLIMBING, CRAFT, ATHLETICS],
        1150,
        true,
        Field
    ),
    occ!(
        "assay_lab_assistant",
        [ATTENTION, CRAFT, COMPOSURE, INSIGHT],
        900,
        false,
        Workshop
    ),
    occ!(
        "salt_works_lab_assistant",
        [ATTENTION, CRAFT, COMPOSURE, ATHLETICS],
        850,
        false,
        Workshop
    ),
    occ!(
        "merchandiser",
        [ATTENTION, PERSUASION, INSIGHT, DECEPTION],
        1000,
        false,
        Shop
    ),
    occ!(
        "agronomist",
        [ATTENTION, CRAFT, ATHLETICS, INSIGHT],
        1100,
        true,
        Field
    ),
    occ!(
        "veterinary_assistant",
        [SURGERY, ATTENTION, WRESTLING, COMPOSURE, ATHLETICS],
        900,
        false,
        Field
    ),
    occ!(
        "farm_worker",
        [ATHLETICS, CRAFT, WRESTLING, ATTENTION],
        700,
        false,
        Field
    ),
    occ!(
        "warrior",
        [MELEE, PARRY, DODGE, WRESTLING, ATHLETICS, COMPOSURE],
        1000,
        false,
        Barracks
    ),
    occ!(
        "retainer",
        [MELEE, PARRY, WRESTLING, DODGE, COMPOSURE, ATHLETICS],
        1100,
        false,
        Barracks
    ),
    occ!(
        "militiaman",
        [MELEE, ATHLETICS, PARRY, CRAFT],
        700,
        false,
        Field
    ),
    occ!(
        "spearman",
        [MELEE, PARRY, ATHLETICS, COMPOSURE],
        850,
        false,
        Barracks
    ),
    occ!(
        "archer",
        [ARCHERY, ATTENTION, ATHLETICS, DODGE, COMPOSURE],
        900,
        false,
        Barracks
    ),
    occ!(
        "rifleman",
        [FIREARMS, ATTENTION, DODGE, COMPOSURE, ATHLETICS],
        950,
        false,
        Barracks
    ),
    occ!(
        "guard",
        [MELEE, ATTENTION, WRESTLING, INSIGHT, COMPOSURE],
        900,
        false,
        Barracks
    ),
    occ!(
        "decurion",
        [MELEE, PARRY, PERSUASION, COMPOSURE, ATTENTION, INSIGHT],
        1200,
        false,
        Barracks
    ),
    occ!(
        "centurion",
        [PERSUASION, COMPOSURE, INSIGHT, MELEE, PARRY, ATTENTION],
        1500,
        false,
        Barracks
    ),
    occ!(
        "bandit",
        [MELEE, STEALTH, DODGE, DECEPTION, WRESTLING],
        600,
        false,
        Wild
    ),
    occ!(
        "hunter",
        [ARCHERY, STEALTH, ATTENTION, ATHLETICS, CRAFT],
        800,
        false,
        Wild
    ),
    occ!(
        "smith",
        [CRAFT, ATHLETICS, MELEE, ATTENTION],
        1100,
        false,
        Workshop
    ),
    occ!(
        "fisher",
        [ATHLETICS, CRAFT, ATTENTION, CLIMBING],
        750,
        false,
        Water
    ),
    occ!(
        "boatman",
        [ATHLETICS, CRAFT, ATTENTION, COMPOSURE],
        800,
        false,
        Water
    ),
    occ!(
        "carrier",
        [ATHLETICS, CRAFT, ATTENTION, PERSUASION],
        800,
        false,
        Road
    ),
    occ!(
        "sailor",
        [ATHLETICS, CLIMBING, CRAFT, WRESTLING, COMPOSURE],
        900,
        false,
        Water
    ),
    occ!(
        "farmer",
        [ATHLETICS, CRAFT, ATTENTION, INSIGHT],
        800,
        false,
        Field
    ),
    occ!(
        "weaver",
        [CRAFT, ATTENTION, COMPOSURE, INSIGHT],
        750,
        false,
        Home
    ),
    // [NEW] writer occupations of Py WRITER_JOBS without a skill row.
    occ!(
        "scribe",
        [ATTENTION, CRAFT, INSIGHT, COMPOSURE],
        1100,
        true,
        Office
    ),
    occ!(
        "clerk",
        [ATTENTION, INSIGHT, PERSUASION, COMPOSURE],
        1000,
        true,
        Office
    ),
    occ!(
        "priest",
        [PERSUASION, INSIGHT, COMPOSURE, ATTENTION],
        1100,
        true,
        Temple
    ),
    occ!(
        "merchant",
        [PERSUASION, INSIGHT, DECEPTION, ATTENTION, COMPOSURE],
        1400,
        true,
        Shop
    ),
    occ!(
        "doctor",
        [SURGERY, ATTENTION, INSIGHT, COMPOSURE, PERSUASION],
        1600,
        true,
        Clinic
    ),
    occ!(
        "secretary",
        [ATTENTION, PERSUASION, COMPOSURE, INSIGHT],
        950,
        true,
        Office
    ),
    occ!(
        "librarian",
        [ATTENTION, INSIGHT, COMPOSURE, CRAFT],
        900,
        true,
        Office
    ),
    occ!(
        "student",
        [ATTENTION, INSIGHT, PERSUASION, CRAFT],
        0,
        true,
        School
    ),
    occ!(
        "scholar",
        [ATTENTION, INSIGHT, PERSUASION, COMPOSURE],
        1200,
        true,
        School
    ),
    occ!(
        "engineer",
        [ATTENTION, CRAFT, INSIGHT, COMPOSURE, CLIMBING],
        1400,
        true,
        Workshop
    ),
    // [NEW] Pre-industrial rows of the we-society household pack that had no skill row (WB-10:
    // genesis households draw these occupations). Income levels as above. // [unverified]
    occ!(
        "herder",
        [ATHLETICS, ATTENTION, CRAFT, INSIGHT],
        750,
        false,
        Field
    ),
    occ!(
        "ploughman",
        [ATHLETICS, CRAFT, ATTENTION, COMPOSURE],
        800,
        false,
        Field
    ),
    occ!(
        "woodcutter",
        [ATHLETICS, CRAFT, CLIMBING, ATTENTION],
        750,
        false,
        Wild
    ),
    occ!(
        "charcoal_burner",
        [CRAFT, ATTENTION, ATHLETICS, COMPOSURE],
        700,
        false,
        Wild
    ),
    occ!(
        "beekeeper",
        [CRAFT, ATTENTION, COMPOSURE, CLIMBING],
        800,
        false,
        Field
    ),
    occ!(
        "thatcher",
        [CRAFT, CLIMBING, ATHLETICS, ATTENTION],
        800,
        false,
        Road
    ),
    occ!(
        "potter",
        [CRAFT, ATTENTION, INSIGHT, COMPOSURE],
        850,
        false,
        Workshop
    ),
    occ!(
        "carpenter",
        [CRAFT, ATHLETICS, ATTENTION, INSIGHT],
        950,
        false,
        Workshop
    ),
    occ!(
        "tanner",
        [CRAFT, ATHLETICS, ATTENTION, COMPOSURE],
        800,
        false,
        Workshop
    ),
    occ!(
        "shoemaker",
        [CRAFT, ATTENTION, INSIGHT, PERSUASION],
        850,
        false,
        Workshop
    ),
    occ!(
        "tailor",
        [CRAFT, ATTENTION, INSIGHT, PERSUASION],
        850,
        false,
        Workshop
    ),
    occ!(
        "cooper",
        [CRAFT, ATHLETICS, ATTENTION, INSIGHT],
        950,
        false,
        Workshop
    ),
    occ!(
        "wheelwright",
        [CRAFT, ATHLETICS, ATTENTION, INSIGHT, COMPOSURE],
        1050,
        false,
        Workshop
    ),
    occ!(
        "mason",
        [CRAFT, ATHLETICS, CLIMBING, ATTENTION],
        1000,
        false,
        Road
    ),
    occ!(
        "miller",
        [CRAFT, ATTENTION, PERSUASION, INSIGHT, ATHLETICS],
        1100,
        false,
        Workshop
    ),
    occ!(
        "brewer",
        [CRAFT, ATTENTION, INSIGHT, PERSUASION],
        950,
        false,
        Kitchen
    ),
    occ!(
        "baker",
        [CRAFT, ATTENTION, ATHLETICS, PERSUASION],
        900,
        false,
        Kitchen
    ),
    occ!(
        "butcher",
        [CRAFT, MELEE, ATHLETICS, ATTENTION],
        950,
        false,
        Shop
    ),
    occ!(
        "innkeeper",
        [PERSUASION, INSIGHT, ATTENTION, CRAFT, COMPOSURE],
        1100,
        false,
        Kitchen
    ),
    occ!(
        "healer",
        [SURGERY, INSIGHT, ATTENTION, PERSUASION],
        950,
        false,
        Home
    ),
    occ!(
        "midwife",
        [SURGERY, ATTENTION, INSIGHT, COMPOSURE],
        900,
        false,
        Home
    ),
    occ!(
        "ferryman",
        [ATHLETICS, CRAFT, ATTENTION, PERSUASION],
        800,
        false,
        Water
    ),
    occ!(
        "carter",
        [ATHLETICS, CRAFT, ATTENTION, PERSUASION],
        800,
        false,
        Road
    ),
    occ!(
        "miner",
        [ATHLETICS, CRAFT, CLIMBING, ATTENTION, COMPOSURE],
        950,
        false,
        Wild
    ),
    // [NEW] Trades of the industrial tiers and of the locks. // [unverified]
    occ!(
        "driver",
        [ATTENTION, CRAFT, COMPOSURE, ATHLETICS],
        1000,
        false,
        Road
    ),
    occ!(
        "docker",
        [ATHLETICS, CRAFT, WRESTLING, ATTENTION, CLIMBING],
        1100,
        false,
        Water
    ),
    occ!(
        "lock_keeper",
        [ATTENTION, CRAFT, ATHLETICS, COMPOSURE],
        900,
        false,
        Water
    ),
    occ!(
        "salt_boiler",
        [CRAFT, ATHLETICS, ATTENTION, COMPOSURE],
        800,
        false,
        Workshop
    ),
];

/// Row of an occupation id.
pub fn occupation(id: &str) -> Option<&'static OccupationRow> {
    OCCUPATIONS.iter().find(|r| r.id == id)
}

/// Occupation skills of an occupation (DEFAULT_SKILLS for none or unknown).
pub fn occupation_skills(id: Option<&str>) -> &'static [S] {
    id.and_then(occupation).map_or(DEFAULT_SKILLS, |r| r.skills)
}

/// Literate occupation (Py WRITER_JOBS)?
pub fn is_writer(id: Option<&str>) -> bool {
    id.and_then(occupation).is_some_and(|r| r.literate)
}

/// [NEW] One owned occupation row, the data form of [`OccupationRow`] (loadable from JSON world content).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OccupationData {
    pub id: String,
    pub skills: Vec<S>,
    /// Income relative to the settlement median, permille. // [unverified]
    #[serde(default)]
    pub income_permille: u32,
    #[serde(default)]
    pub literate: bool,
    pub workplace: Workplace,
}

impl From<&OccupationRow> for OccupationData {
    fn from(r: &OccupationRow) -> Self {
        OccupationData {
            id: r.id.to_string(),
            skills: r.skills.to_vec(),
            income_permille: r.income_permille,
            literate: r.literate,
            workplace: r.workplace,
        }
    }
}

/// [NEW] A validated, data-driven occupation table. `Default` is the built-in [`OCCUPATIONS`];
/// `from_json` loads world content (a JSON array of [`OccupationData`]). Rows are kept in a BTreeMap,
/// so iteration order is by id (deterministic).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct OccupationTable {
    rows: std::collections::BTreeMap<String, OccupationData>,
    default_skills: Vec<S>,
}

impl Default for OccupationTable {
    fn default() -> Self {
        OccupationTable {
            rows: OCCUPATIONS
                .iter()
                .map(|r| (r.id.to_string(), OccupationData::from(r)))
                .collect(),
            default_skills: DEFAULT_SKILLS.to_vec(),
        }
    }
}

impl OccupationTable {
    /// The shared built-in table (built once; read-only, so deterministic).
    pub fn builtin() -> &'static OccupationTable {
        static T: std::sync::OnceLock<OccupationTable> = std::sync::OnceLock::new();
        T.get_or_init(OccupationTable::default)
    }

    /// Income relative to the settlement median, permille (1000 for none or unknown).
    pub fn income_permille(&self, id: Option<&str>) -> u32 {
        id.and_then(|i| self.rows.get(i))
            .map_or(1000, |r| r.income_permille)
    }

    /// Build from rows. Each row needs a non-empty unique id and 4..=6 distinct skills (s07 3.2).
    pub fn new(rows: Vec<OccupationData>) -> crate::MindResult<Self> {
        let mut map = std::collections::BTreeMap::new();
        for r in rows {
            if r.id.is_empty() {
                return Err(crate::MindError::BadArg {
                    field: "occupation.id",
                    why: "empty",
                });
            }
            if !(4..=6).contains(&r.skills.len()) {
                return Err(crate::MindError::BadArg {
                    field: "occupation.skills",
                    why: "need 4..=6 skills",
                });
            }
            let set: std::collections::BTreeSet<_> = r.skills.iter().collect();
            if set.len() != r.skills.len() {
                return Err(crate::MindError::BadArg {
                    field: "occupation.skills",
                    why: "duplicate skill",
                });
            }
            if !r.skills.iter().all(|s| s.is_builtin()) {
                return Err(crate::MindError::BadArg {
                    field: "occupation.skills",
                    why: "unknown skill",
                });
            }
            let id = r.id.clone();
            if map.insert(id, r).is_some() {
                return Err(crate::MindError::BadArg {
                    field: "occupation.id",
                    why: "duplicate id",
                });
            }
        }
        Ok(OccupationTable {
            rows: map,
            default_skills: DEFAULT_SKILLS.to_vec(),
        })
    }

    /// Load from a JSON array of rows.
    pub fn from_json(text: &str) -> crate::MindResult<Self> {
        let rows: Vec<OccupationData> =
            serde_json::from_str(text).map_err(|_| crate::MindError::BadArg {
                field: "occupations",
                why: "malformed JSON",
            })?;
        Self::new(rows)
    }

    /// Serialize the rows (id order) as a JSON array.
    pub fn to_json(&self) -> String {
        let rows: Vec<&OccupationData> = self.rows.values().collect();
        serde_json::to_string_pretty(&rows).unwrap_or_default()
    }

    pub fn get(&self, id: &str) -> Option<&OccupationData> {
        self.rows.get(id)
    }

    pub fn len(&self) -> usize {
        self.rows.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = &OccupationData> {
        self.rows.values()
    }

    /// Skills of an occupation (the default four for none or unknown).
    pub fn skills(&self, id: Option<&str>) -> &[S] {
        id.and_then(|i| self.rows.get(i))
            .map_or(&self.default_skills[..], |r| &r.skills[..])
    }

    pub fn is_writer(&self, id: Option<&str>) -> bool {
        id.and_then(|i| self.rows.get(i))
            .is_some_and(|r| r.literate)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn rows_valid() {
        let mut ids = BTreeSet::new();
        assert!(OCCUPATIONS.len() >= 55);
        for r in OCCUPATIONS {
            assert!(ids.insert(r.id), "duplicate {}", r.id);
            assert!((4..=6).contains(&r.skills.len()), "{}", r.id);
            let set: BTreeSet<_> = r.skills.iter().collect();
            assert_eq!(set.len(), r.skills.len(), "{}", r.id);
            assert!(r.skills.iter().all(|s| s.is_builtin()));
        }
        assert_eq!(occupation_skills(None), DEFAULT_SKILLS);
        assert_eq!(occupation_skills(Some("nobody")), DEFAULT_SKILLS);
        assert!(is_writer(Some("scribe")) && !is_writer(Some("farmer")));
    }

    #[test]
    fn table_json_roundtrip_and_validation() {
        let t = OccupationTable::default();
        assert_eq!(t.len(), OCCUPATIONS.len());
        for r in OCCUPATIONS {
            assert_eq!(t.skills(Some(r.id)), r.skills);
            assert_eq!(t.is_writer(Some(r.id)), r.literate);
        }
        assert_eq!(t.skills(None), DEFAULT_SKILLS);
        let back = OccupationTable::from_json(&t.to_json()).unwrap();
        assert_eq!(back, t);
        assert_eq!(t.to_json(), back.to_json());
        let bad = r#"[{"id":"x","skills":[0,1,2],"workplace":"shop"}]"#;
        assert!(OccupationTable::from_json(bad).is_err());
        let dup = r#"[{"id":"x","skills":[0,1,2,2],"workplace":"shop"}]"#;
        assert!(OccupationTable::from_json(dup).is_err());
        let ok = r#"[{"id":"x","skills":[0,1,2,3],"workplace":"shop"},{"id":"y","skills":[4,5,6,7],"literate":true,"workplace":"office"}]"#;
        let t2 = OccupationTable::from_json(ok).unwrap();
        assert!(t2.is_writer(Some("y")) && !t2.is_writer(Some("x")));
        let twice = r#"[{"id":"x","skills":[0,1,2,3],"workplace":"shop"},{"id":"x","skills":[4,5,6,7],"workplace":"shop"}]"#;
        assert!(OccupationTable::from_json(twice).is_err());
    }
}
