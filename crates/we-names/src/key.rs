//! Identifiers and closed vocabularies of the names subsystem (s05 2.1, 2.3).

use core::fmt;
use core::str::FromStr;

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use we_core::id::{PersonId, SiteId, WorldSeed};
use we_core::prelude::{PolityId, ProvinceId};
use we_core::rng::{KeyHasher, KeyPart};

use crate::keytag;

/// A language of a world (s05 2.1). Base languages are `<world>-L<index>`; every 4 consecutive indices form
/// a family sharing a proto-language. \[NEW\] `split != 0` marks a daughter spawned by history
/// (`LanguageTree::split`, s05 8.3); it keeps the index (and so the family) of its base language.
#[derive(Copy, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct LanguageId {
    pub world: WorldSeed,
    pub index: u32,
    pub split: u32,
}

/// A language family: one proto-language per (world, family index).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct FamilyId {
    pub world: WorldSeed,
    pub index: u32,
}

/// Number of daughter languages per family (Python `k // 4`).
pub const FAMILY_SIZE: u32 = 4;

impl LanguageId {
    /// Base language `index` of a world.
    pub const fn base(world: WorldSeed, index: u32) -> LanguageId {
        LanguageId {
            world,
            index,
            split: 0,
        }
    }
    pub fn family(&self) -> FamilyId {
        FamilyId {
            world: self.world,
            index: self.index / FAMILY_SIZE,
        }
    }
    pub fn is_base(&self) -> bool {
        self.split == 0
    }
    /// The base language this one descends from (itself for a base language).
    pub fn base_of(&self) -> LanguageId {
        LanguageId::base(self.world, self.index)
    }
    /// Canonical text: `"42-L3"`, or `"42-L3~0000abcd"` for a split daughter.
    pub fn text(&self) -> String {
        if self.split == 0 {
            format!("{}-L{}", self.world.0, self.index)
        } else {
            format!("{}-L{}~{:08x}", self.world.0, self.index, self.split)
        }
    }
    /// Parse the canonical text.
    pub fn parse(s: &str) -> Option<LanguageId> {
        let (w, rest) = s.split_once("-L")?;
        let world: u64 = canonical_uint(w)?;
        let (idx, split) = match rest.split_once('~') {
            Some((i, sp)) => {
                // Exactly 8 lower-case hex digits: `from_str_radix` alone would also take upper case and '+'.
                if sp.len() != 8
                    || !sp
                        .bytes()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
                {
                    return None;
                }
                let v = u32::from_str_radix(sp, 16).ok()?;
                if v == 0 {
                    return None;
                }
                (i, v)
            }
            None => (rest, 0),
        };
        let index: u32 = canonical_uint(idx)?;
        Some(LanguageId {
            world: WorldSeed(world),
            index,
            split,
        })
    }
}

fn canonical_uint<T: FromStr + ToString>(s: &str) -> Option<T> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let v: T = s.parse().ok()?;
    (v.to_string() == s).then_some(v)
}

impl fmt::Display for LanguageId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.text())
    }
}
impl fmt::Debug for LanguageId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.text())
    }
}
impl Serialize for LanguageId {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.text())
    }
}
impl<'de> Deserialize<'de> for LanguageId {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        LanguageId::parse(&s)
            .ok_or_else(|| serde::de::Error::custom(format!("bad language id {s:?}")))
    }
}
impl KeyPart for LanguageId {
    fn absorb(&self, h: &mut KeyHasher) {
        h.tag(keytag::LANGUAGE);
        h.uint(self.world.0);
        h.uint(u64::from(self.index));
        h.uint(u64::from(self.split));
    }
}
impl KeyPart for FamilyId {
    fn absorb(&self, h: &mut KeyHasher) {
        h.tag(keytag::FAMILY);
        h.uint(self.world.0);
        h.uint(u64::from(self.index));
    }
}

/// What is being named (Python `KINDS`, in this order).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NameKind {
    Person,
    Family,
    Place,
    Province,
    State,
    Language,
    Faith,
    Street,
    Workplace,
    Currency,
}

impl NameKind {
    pub const ALL: [NameKind; 10] = [
        NameKind::Person,
        NameKind::Family,
        NameKind::Place,
        NameKind::Province,
        NameKind::State,
        NameKind::Language,
        NameKind::Faith,
        NameKind::Street,
        NameKind::Workplace,
        NameKind::Currency,
    ];
    pub fn as_str(self) -> &'static str {
        match self {
            NameKind::Person => "person",
            NameKind::Family => "family",
            NameKind::Place => "place",
            NameKind::Province => "province",
            NameKind::State => "state",
            NameKind::Language => "language",
            NameKind::Faith => "faith",
            NameKind::Street => "street",
            NameKind::Workplace => "workplace",
            NameKind::Currency => "currency",
        }
    }
    pub fn parse(s: &str) -> Option<NameKind> {
        NameKind::ALL.iter().copied().find(|k| k.as_str() == s)
    }
    /// s05 2.3 `ANIMATE`: Person, Family.
    pub fn is_animate(self) -> bool {
        matches!(self, NameKind::Person | NameKind::Family)
    }
    /// s05 2.3 `ROOTS`: (min, max) roots per word.
    pub fn roots(self) -> (u8, u8) {
        match self {
            NameKind::Place | NameKind::Province | NameKind::State | NameKind::Street => (1, 2),
            _ => (1, 1),
        }
    }
    /// Kinds whose names have plural forms (Python `PLURAL_KINDS`).
    pub fn has_plural(self) -> bool {
        matches!(self, NameKind::Currency)
    }
}

impl KeyPart for NameKind {
    fn absorb(&self, h: &mut KeyHasher) {
        h.tag(keytag::KIND);
        h.uint(*self as u64);
    }
}

/// Place sub-kind, from the key (s05 2.1): "river:" / "mountain:" prefixes, else a city.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlaceSub {
    City,
    River,
    Mountain,
}

/// Biological sex of a named person (s05 2.1).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Sex {
    #[serde(rename = "m")]
    M,
    #[serde(rename = "f")]
    F,
}

impl Sex {
    pub fn gender(self) -> Gender {
        match self {
            Sex::M => Gender::M,
            Sex::F => Gender::F,
        }
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Sex::M => "m",
            Sex::F => "f",
        }
    }
}

impl KeyPart for Sex {
    fn absorb(&self, h: &mut KeyHasher) {
        h.tag(keytag::SEX);
        h.uint(*self as u64);
    }
}

/// Grammatical gender / noun class (3-way).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Gender {
    #[serde(rename = "m")]
    M,
    #[serde(rename = "f")]
    F,
    #[serde(rename = "n")]
    N,
}

/// Grammatical number.
#[derive(
    Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Default,
)]
#[serde(rename_all = "snake_case")]
pub enum Number {
    #[default]
    Sg,
    Pl,
}

/// Order of name parts.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NameOrder {
    GivenFamily,
    FamilyGiven,
}

/// Provenance of inflected forms; worst-of when combining: Data < Rule < Guess (one order, fixes B7).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FormSource {
    Data,
    Rule,
    Guess,
}

impl FormSource {
    pub fn worst(self, other: FormSource) -> FormSource {
        self.max(other)
    }
}

/// Stable key of a named entity (s05 2.1). The canonical text is what enters hashes and is the serialized
/// form, so a `NameKey` is a valid canonical map key. `NameKey::parse` normalises: a raw string that has the
/// canonical text of a structured key becomes that key, so the canonical text is injective.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum NameKey {
    /// A state (Python "country:<id>").
    State(u32),
    Province(u32),
    /// A settlement by its dense map index (Python "s:<id>").
    Settlement(u32),
    /// \[NEW\] A settlement by its tier-independent `SiteId` ("site:<cell>.<nth>").
    Site {
        cell: u32,
        nth: u16,
    },
    River(u32),
    Mountain(u32),
    Person(u64),
    Family(u64),
    Street(u64),
    Workplace(u64),
    Currency(u32),
    Faith(u32),
    LanguageName(u32),
    /// Part i of a compound name ("<key>#<i>").
    Part(Box<NameKey>, u8),
    Raw(String),
}

impl NameKey {
    pub fn person(p: PersonId) -> NameKey {
        NameKey::Person(p.0)
    }
    pub fn province(p: ProvinceId) -> NameKey {
        NameKey::Province(p.0)
    }
    pub fn state(p: PolityId) -> NameKey {
        NameKey::State(p.0)
    }
    pub fn site(s: SiteId) -> NameKey {
        NameKey::Site {
            cell: s.cell.0,
            nth: s.nth,
        }
    }
    /// A raw key, normalised through `parse`.
    pub fn raw(s: &str) -> NameKey {
        NameKey::parse(s)
    }
    pub fn part(&self, i: u8) -> NameKey {
        NameKey::Part(Box::new(self.clone()), i)
    }
    /// The canonical string (Python string keys).
    pub fn canonical(&self) -> String {
        match self {
            NameKey::State(i) => format!("country:{i}"),
            NameKey::Province(i) => format!("province:{i}"),
            NameKey::Settlement(i) => format!("s:{i}"),
            NameKey::Site { cell, nth } => format!("site:{cell}.{nth}"),
            NameKey::River(i) => format!("river:{i}"),
            NameKey::Mountain(i) => format!("mountain:{i}"),
            NameKey::Person(i) => format!("person:{i}"),
            NameKey::Family(i) => format!("family:{i}"),
            NameKey::Street(i) => format!("street:{i}"),
            NameKey::Workplace(i) => format!("workplace:{i}"),
            NameKey::Currency(i) => format!("currency:{i}"),
            NameKey::Faith(i) => format!("faith:{i}"),
            NameKey::LanguageName(i) => format!("language:{i}"),
            NameKey::Part(k, i) => format!("{}#{i}", k.canonical()),
            NameKey::Raw(s) => s.clone(),
        }
    }
    /// The same key in normal form (`parse` of the canonical text): a `Raw` built directly whose text is
    /// the canonical text of a structured key becomes that key. Every `NameRegistry` entry point keys by
    /// the normal form, so equal canonical texts always reach the same override.
    pub fn normalized(&self) -> NameKey {
        match self {
            NameKey::Raw(_) | NameKey::Part(..) => NameKey::parse(&self.canonical()),
            k => k.clone(),
        }
    }
    /// Parse a canonical string; anything unrecognised is `Raw`.
    pub fn parse(s: &str) -> NameKey {
        if let Some((head, tail)) = s.rsplit_once('#') {
            if let Some(i) = canonical_uint::<u8>(tail) {
                return NameKey::Part(Box::new(NameKey::parse(head)), i);
            }
        }
        if let Some((prefix, rest)) = s.split_once(':') {
            let k = match prefix {
                "country" => canonical_uint(rest).map(NameKey::State),
                "province" => canonical_uint(rest).map(NameKey::Province),
                "s" => canonical_uint(rest).map(NameKey::Settlement),
                "site" => rest.split_once('.').and_then(|(c, n)| {
                    Some(NameKey::Site {
                        cell: canonical_uint(c)?,
                        nth: canonical_uint(n)?,
                    })
                }),
                "river" => canonical_uint(rest).map(NameKey::River),
                "mountain" => canonical_uint(rest).map(NameKey::Mountain),
                "person" => canonical_uint(rest).map(NameKey::Person),
                "family" => canonical_uint(rest).map(NameKey::Family),
                "street" => canonical_uint(rest).map(NameKey::Street),
                "workplace" => canonical_uint(rest).map(NameKey::Workplace),
                "currency" => canonical_uint(rest).map(NameKey::Currency),
                "faith" => canonical_uint(rest).map(NameKey::Faith),
                "language" => canonical_uint(rest).map(NameKey::LanguageName),
                _ => None,
            };
            if let Some(k) = k {
                return k;
            }
        }
        NameKey::Raw(s.to_string())
    }
    /// Place sub-kind by canonical prefix (Python `slot_of` for kind place).
    pub fn place_sub(&self) -> PlaceSub {
        let c = self.canonical();
        if c.starts_with("river:") {
            PlaceSub::River
        } else if c.starts_with("mountain:") {
            PlaceSub::Mountain
        } else {
            PlaceSub::City
        }
    }
    /// The key without any `Part` wrappers.
    pub fn root(&self) -> &NameKey {
        match self {
            NameKey::Part(k, _) => k.root(),
            k => k,
        }
    }
}

impl fmt::Display for NameKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.canonical())
    }
}
impl fmt::Debug for NameKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "NameKey({})", self.canonical())
    }
}
impl Serialize for NameKey {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.canonical())
    }
}
impl<'de> Deserialize<'de> for NameKey {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        Ok(NameKey::parse(&s))
    }
}
impl KeyPart for NameKey {
    fn absorb(&self, h: &mut KeyHasher) {
        h.tag(keytag::NAME_KEY);
        h.str(&self.canonical());
    }
}

/// Morpheme slots (Python `SLOTS` order; the order is part of the RNG contract). \[NEW\] `Patronymic` and
/// `Epithet` are appended for the naming conventions of s05 8.5.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Slot {
    Male,
    Female,
    City,
    River,
    Mountain,
    Province,
    State,
    Family,
    Language,
    Faith,
    Street,
    Workplace,
    Currency,
    Patronymic,
    Epithet,
}

impl Slot {
    pub const ALL: [Slot; 15] = [
        Slot::Male,
        Slot::Female,
        Slot::City,
        Slot::River,
        Slot::Mountain,
        Slot::Province,
        Slot::State,
        Slot::Family,
        Slot::Language,
        Slot::Faith,
        Slot::Street,
        Slot::Workplace,
        Slot::Currency,
        Slot::Patronymic,
        Slot::Epithet,
    ];
    /// Shapes and weights (s05 2.3 table). Shape alphabet: 'C' weighted onset, 'K' uniform coda, 'V'
    /// weighted vowel, lowercase vowels literal.
    pub fn shapes(self) -> &'static [(&'static str, f64)] {
        match self {
            Slot::Male => &[
                ("VK", 4.0),
                ("K", 3.0),
                ("VCVK", 2.0),
                ("a", 1.0),
                ("o", 1.0),
            ],
            Slot::Female => &[
                ("a", 4.0),
                ("ia", 3.0),
                ("Ca", 3.0),
                ("VCa", 3.0),
                ("e", 1.0),
                ("VK", 1.0),
            ],
            Slot::City => &[
                ("VK", 4.0),
                ("K", 2.0),
                ("VCa", 2.0),
                ("a", 2.0),
                ("o", 1.0),
            ],
            Slot::River => &[("a", 3.0), ("VK", 2.0), ("Ca", 2.0), ("i", 1.0)],
            Slot::Mountain => &[("VK", 3.0), ("Ca", 2.0), ("a", 2.0)],
            Slot::Province => &[("ia", 3.0), ("VCa", 3.0), ("VK", 2.0)],
            Slot::State => &[("ia", 4.0), ("VK", 2.0), ("VCa", 2.0)],
            Slot::Family => &[("VK", 4.0), ("K", 2.0), ("VCVK", 2.0)],
            Slot::Language => &[("VK", 3.0), ("K", 2.0), ("a", 1.0)],
            Slot::Faith => &[("a", 3.0), ("VK", 2.0), ("VCa", 2.0)],
            Slot::Street => &[("a", 2.0), ("VK", 3.0), ("Ca", 1.0)],
            Slot::Workplace => &[("VK", 3.0), ("a", 2.0), ("o", 1.0)],
            Slot::Currency => &[("VK", 3.0), ("a", 2.0), ("K", 1.0)],
            // [NEW] patronymic suffixes ("son of"): consonant-final like -ovich, or vowel-final.
            Slot::Patronymic => &[("VK", 3.0), ("VCVK", 2.0), ("VCa", 2.0), ("i", 1.0)],
            // [NEW] epithet suffixes ("the brave"): adjectival endings.
            Slot::Epithet => &[("a", 2.0), ("VK", 2.0), ("o", 1.0), ("i", 1.0)],
        }
    }
    /// s05 2.3 `PICK`: proto-morphemes a language keeps (male 2, female 2, city 2, others 1).
    /// \[NEW\] Patronymic keeps 2: entry 0 for sons, entry 1 for daughters.
    pub fn pick(self) -> usize {
        match self {
            Slot::Male | Slot::Female | Slot::City | Slot::Patronymic => 2,
            _ => 1,
        }
    }
    /// Slots whose generic gender is the bearer's sex.
    pub fn is_personal(self) -> bool {
        matches!(
            self,
            Slot::Male | Slot::Female | Slot::Patronymic | Slot::Epithet
        )
    }
    /// s05 2.3 `GENERIC`: gender of the implicit head noun (None for the personal slots: the sex decides).
    pub fn generic(self) -> Option<Gender> {
        match self {
            Slot::City | Slot::Family | Slot::Language => Some(Gender::M),
            Slot::River
            | Slot::Mountain
            | Slot::Province
            | Slot::State
            | Slot::Faith
            | Slot::Street
            | Slot::Currency => Some(Gender::F),
            Slot::Workplace => Some(Gender::N),
            Slot::Male | Slot::Female | Slot::Patronymic | Slot::Epithet => None,
        }
    }
    /// Kind -> slot (s05 2.3). Person needs a sex.
    pub fn of(kind: NameKind, key: &NameKey, sex: Option<Sex>) -> Option<Slot> {
        Some(match kind {
            NameKind::Person => match sex? {
                Sex::M => Slot::Male,
                Sex::F => Slot::Female,
            },
            NameKind::Place => match key.place_sub() {
                PlaceSub::River => Slot::River,
                PlaceSub::Mountain => Slot::Mountain,
                PlaceSub::City => Slot::City,
            },
            NameKind::Family => Slot::Family,
            NameKind::Province => Slot::Province,
            NameKind::State => Slot::State,
            NameKind::Language => Slot::Language,
            NameKind::Faith => Slot::Faith,
            NameKind::Street => Slot::Street,
            NameKind::Workplace => Slot::Workplace,
            NameKind::Currency => Slot::Currency,
        })
    }
}

impl KeyPart for Slot {
    fn absorb(&self, h: &mut KeyHasher) {
        h.tag(keytag::SLOT);
        h.uint(*self as u64);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn language_ids() {
        let l3 = LanguageId::parse("42-L3").unwrap();
        assert_eq!(l3, LanguageId::base(WorldSeed(42), 3));
        assert_eq!(l3.family().index, 0);
        assert_eq!(LanguageId::parse("42-L4").unwrap().family().index, 1);
        assert_eq!(
            LanguageId::parse("42-L13").unwrap(),
            LanguageId::base(WorldSeed(42), 13)
        );
        let s = LanguageId {
            world: WorldSeed(7),
            index: 2,
            split: 0xabc,
        };
        assert_eq!(LanguageId::parse(&s.text()), Some(s));
        assert_eq!(LanguageId::parse("42-L03"), None);
        assert_eq!(LanguageId::parse("x-L1"), None);
        // The split suffix is exactly 8 lower-case hex digits.
        assert!(LanguageId::parse("42-L3~0000abcd").is_some());
        assert_eq!(LanguageId::parse("42-L3~0000ABCD"), None);
        assert_eq!(LanguageId::parse("42-L3~+000abcd"), None);
        assert_eq!(LanguageId::parse("42-L3~00000000"), None);
        assert!(serde_json::from_str::<LanguageId>("\"42-L3~0000ABCD\"").is_err());
        // Raw keys normalise to the structured key with the same text.
        assert_eq!(
            NameKey::Raw("country:1".into()).normalized(),
            NameKey::State(1)
        );
        assert_eq!(
            NameKey::Part(Box::new(NameKey::Raw("person:7".into())), 1).normalized(),
            NameKey::Person(7).part(1)
        );
        assert_eq!(
            NameKey::Raw("Anna".into()).normalized(),
            NameKey::Raw("Anna".into())
        );
        let j = serde_json::to_string(&l3).unwrap();
        assert_eq!(j, "\"42-L3\"");
        assert_eq!(serde_json::from_str::<LanguageId>(&j).unwrap(), l3);
    }

    #[test]
    fn name_keys_round_trip() {
        let keys = [
            NameKey::State(1),
            NameKey::Province(2),
            NameKey::Settlement(17),
            NameKey::Site { cell: 4, nth: 2 },
            NameKey::River(3),
            NameKey::Mountain(9),
            NameKey::Person(5),
            NameKey::Family(5),
            NameKey::Street(8),
            NameKey::Workplace(8),
            NameKey::Currency(1),
            NameKey::Faith(0),
            NameKey::LanguageName(3),
            NameKey::Person(7).part(0),
            NameKey::Raw("home".into()),
            NameKey::Raw("s:017".into()),
            NameKey::Raw("street:home".into()).part(2),
        ];
        for k in keys {
            assert_eq!(NameKey::parse(&k.canonical()), k, "{k}");
            let j = serde_json::to_string(&k).unwrap();
            assert_eq!(serde_json::from_str::<NameKey>(&j).unwrap(), k);
        }
        assert_eq!(NameKey::raw("s:17"), NameKey::Settlement(17));
        assert_eq!(NameKey::Person(7).part(0).canonical(), "person:7#0");
        assert_eq!(NameKey::River(3).place_sub(), PlaceSub::River);
        assert_eq!(NameKey::River(3).part(1).place_sub(), PlaceSub::River);
        assert_eq!(NameKey::Settlement(3).place_sub(), PlaceSub::City);
    }

    #[test]
    fn slots_and_kinds() {
        assert_eq!(Slot::of(NameKind::Person, &NameKey::Person(1), None), None);
        assert_eq!(
            Slot::of(NameKind::Person, &NameKey::Person(1), Some(Sex::F)),
            Some(Slot::Female)
        );
        assert_eq!(
            Slot::of(NameKind::Place, &NameKey::Mountain(1), Some(Sex::F)),
            Some(Slot::Mountain)
        );
        assert_eq!(Slot::Workplace.generic(), Some(Gender::N));
        assert!(NameKind::Family.is_animate() && !NameKind::Place.is_animate());
        assert_eq!(FormSource::Data.worst(FormSource::Guess), FormSource::Guess);
        assert_eq!(FormSource::Rule.worst(FormSource::Data), FormSource::Rule);
        for s in Slot::ALL {
            assert!(!s.shapes().is_empty());
        }
    }
}
