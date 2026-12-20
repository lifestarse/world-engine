//! The few closed scales every layer shares (ARCHITECTURE.md section 12, decision 8):
//! `Degree`, `Difficulty`, `BodyPart`, `SkillId`. Nothing else domain-specific belongs in core.

use crate::rng::{KeyHasher, KeyPart};
use serde::{Deserialize, Serialize};

/// Outcome of a check. There is no zero. Impossible = the act cannot be attempted.
///
/// `Ord` follows `value()` (the derive orders a fieldless enum by its explicit discriminants), so
/// `Impossible < Fumble < ... < Critical`; the test `degree_order_is_value_order` pins this.
///
/// `Impossible` (-4) is a ruling, never a rolled value: we-checks `resolve::degree_of` gives at worst
/// `Fumble` for every (roll, target), and `Impossible` only marks a check that could not be attempted
/// (no die was cast; `CheckResult::possible()` is false). Callers that see -4 from a roll have a bug.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[repr(i8)]
pub enum Degree {
    Critical = 3,
    Great = 2,
    Success = 1,
    Failure = -1,
    BadFailure = -2,
    Fumble = -3,
    Impossible = -4,
}

impl Degree {
    pub const ALL: [Degree; 7] = [
        Degree::Critical,
        Degree::Great,
        Degree::Success,
        Degree::Failure,
        Degree::BadFailure,
        Degree::Fumble,
        Degree::Impossible,
    ];
    pub fn value(self) -> i8 {
        self as i8
    }
    pub fn from_value(v: i8) -> Option<Degree> {
        Degree::ALL.iter().copied().find(|d| d.value() == v)
    }
    pub fn is_success(self) -> bool {
        self.value() > 0
    }
}

/// Ordered easiest to hardest, with the d100 modifier of p6.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Difficulty {
    Routine,
    Easy,
    Average,
    Hard,
    VeryHard,
    Extreme,
}

impl Difficulty {
    pub const ALL: [Difficulty; 6] = [
        Difficulty::Routine,
        Difficulty::Easy,
        Difficulty::Average,
        Difficulty::Hard,
        Difficulty::VeryHard,
        Difficulty::Extreme,
    ];
    /// d100 target modifier (p6): +30, +15, 0, -20, -40, -60.
    pub fn modifier(self) -> i32 {
        match self {
            Difficulty::Routine => 30,
            Difficulty::Easy => 15,
            Difficulty::Average => 0,
            Difficulty::Hard => -20,
            Difficulty::VeryHard => -40,
            Difficulty::Extreme => -60,
        }
    }
    /// Shift by `steps` (positive = harder), clamped to the scale.
    pub fn harder(self, steps: i32) -> Difficulty {
        let i = (self as i32 + steps).clamp(0, 5) as usize;
        Difficulty::ALL[i]
    }
    pub fn index(self) -> usize {
        self as usize
    }
}

/// Body regions of hit location and wounds.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BodyPart {
    Head,
    Neck,
    Chest,
    Abdomen,
    LeftArm,
    RightArm,
    LeftLeg,
    RightLeg,
}

impl BodyPart {
    pub const ALL: [BodyPart; 8] = [
        BodyPart::Head,
        BodyPart::Neck,
        BodyPart::Chest,
        BodyPart::Abdomen,
        BodyPart::LeftArm,
        BodyPart::RightArm,
        BodyPart::LeftLeg,
        BodyPart::RightLeg,
    ];
    pub fn is_limb(self) -> bool {
        matches!(self, BodyPart::LeftArm | BodyPart::RightArm | BodyPart::LeftLeg | BodyPart::RightLeg)
    }
}

// Each closed scale carries its own tag (rng::tag), so it never collides with plain integers or
// with another scale in the same key position (ARCHITECTURE.md 5.3: typed, self-delimiting).
impl KeyPart for Degree {
    fn absorb(&self, h: &mut KeyHasher) {
        h.tag(crate::rng::tag::DEGREE);
        h.sint(i64::from(self.value()))
    }
}
impl KeyPart for Difficulty {
    fn absorb(&self, h: &mut KeyHasher) {
        h.tag(crate::rng::tag::DIFFICULTY);
        h.uint(*self as u64)
    }
}
impl KeyPart for BodyPart {
    fn absorb(&self, h: &mut KeyHasher) {
        h.tag(crate::rng::tag::BODY_PART);
        h.uint(*self as u64)
    }
}

/// Skill identity. The 17 built-in skills are consts; world content may register more in we-checks
/// (ids >= `BUILTIN`).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SkillId(pub u16);

impl SkillId {
    pub const MELEE: SkillId = SkillId(0);
    pub const ARCHERY: SkillId = SkillId(1);
    pub const FIREARMS: SkillId = SkillId(2);
    pub const WRESTLING: SkillId = SkillId(3);
    pub const DODGE: SkillId = SkillId(4);
    pub const PARRY: SkillId = SkillId(5);
    pub const STEALTH: SkillId = SkillId(6);
    pub const ATHLETICS: SkillId = SkillId(7);
    pub const CLIMBING: SkillId = SkillId(8);
    pub const LOCKPICKING: SkillId = SkillId(9);
    pub const SURGERY: SkillId = SkillId(10);
    pub const CRAFT: SkillId = SkillId(11);
    pub const ATTENTION: SkillId = SkillId(12);
    pub const INSIGHT: SkillId = SkillId(13);
    pub const DECEPTION: SkillId = SkillId(14);
    pub const PERSUASION: SkillId = SkillId(15);
    pub const COMPOSURE: SkillId = SkillId(16);
    pub const BUILTIN: u16 = 17;

    /// snake_case English names of the built-in skills, indexed by id.
    pub const BUILTIN_NAMES: [&'static str; 17] = [
        "melee", "archery", "firearms", "wrestling", "dodge", "parry", "stealth", "athletics", "climbing",
        "lockpicking", "surgery", "craft", "attention", "insight", "deception", "persuasion", "composure",
    ];

    pub fn is_builtin(self) -> bool {
        self.0 < Self::BUILTIN
    }
    /// Name of a built-in skill; None for registered ones.
    pub fn builtin_name(self) -> Option<&'static str> {
        Self::BUILTIN_NAMES.get(self.0 as usize).copied()
    }
    pub fn builtin_by_name(name: &str) -> Option<SkillId> {
        Self::BUILTIN_NAMES.iter().position(|n| *n == name).map(|i| SkillId(i as u16))
    }
}

impl KeyPart for SkillId {
    fn absorb(&self, h: &mut KeyHasher) {
        h.tag(crate::rng::tag::SKILL);
        h.uint(u64::from(self.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn degrees() {
        for d in Degree::ALL {
            assert_eq!(Degree::from_value(d.value()), Some(d));
        }
        assert_eq!(Degree::from_value(0), None);
        assert!(Degree::Success.is_success() && !Degree::Failure.is_success() && !Degree::Impossible.is_success());
        assert_eq!(serde_json::to_string(&Degree::BadFailure).unwrap(), "\"bad_failure\"");
    }

    #[test]
    fn degree_order_is_value_order() {
        let mut v = Degree::ALL.to_vec();
        v.sort();
        let vals: Vec<i8> = v.iter().map(|d| d.value()).collect();
        assert_eq!(vals, vec![-4, -3, -2, -1, 1, 2, 3]);
        assert!(Degree::Critical > Degree::Impossible);
        assert!(Degree::Success > Degree::Failure);
    }

    #[test]
    fn difficulty() {
        let mods: Vec<i32> = Difficulty::ALL.iter().map(|d| d.modifier()).collect();
        assert_eq!(mods, vec![30, 15, 0, -20, -40, -60]);
        assert_eq!(Difficulty::Average.harder(1), Difficulty::Hard);
        assert_eq!(Difficulty::Average.harder(-5), Difficulty::Routine);
        assert_eq!(Difficulty::Hard.harder(10), Difficulty::Extreme);
        assert!(Difficulty::Easy < Difficulty::Hard);
    }

    #[test]
    fn skills() {
        assert_eq!(SkillId::COMPOSURE.0 + 1, SkillId::BUILTIN);
        assert_eq!(SkillId::builtin_by_name("surgery"), Some(SkillId::SURGERY));
        assert_eq!(SkillId::PERSUASION.builtin_name(), Some("persuasion"));
        assert_eq!(SkillId(40).builtin_name(), None);
        assert_eq!(BodyPart::ALL.len(), 8);
    }
}
