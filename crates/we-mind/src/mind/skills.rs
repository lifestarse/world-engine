//! Skills (s07 3.2; Py mind/skills.py, mind/tables.py).
//!
//! The 17-skill sheet is derived on every read from (seed, person, occupation, tenure) and then overwritten
//! by the learned levels stored in the mind. Success marks (Call of Cthulhu 7e) grow during sleep.

use crate::det::{det_range, D_SKILL};
use crate::error::{MindError, MindResult};
use crate::mind::occupations::OccupationTable;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use we_checks::dice::{DiceSource, RollKey};
use we_core::id::{PersonId, WorldSeed};
use we_core::scale::SkillId;

/// Number of built-in skills.
pub const N_SKILLS: usize = 17;
/// SKILL_MAX = 100 (range 0..=100).
pub const SKILL_MAX: u8 = 100;
/// LEVEL_MIN = 30 \[own\].
pub const LEVEL_MIN: u8 = 30;
/// LEVEL_MAX = 70 \[own\].
pub const LEVEL_MAX: u8 = 70;
/// NOVICE_MIN = 20. // [unverified]
pub const NOVICE_MIN: u8 = 20;
/// NOVICE_MAX = 40. // [unverified]
pub const NOVICE_MAX: u8 = 40;
/// TENURE_CAP = 90. // [unverified]
pub const TENURE_CAP: u8 = 90;
/// TENURE_TAU_Y = 6.0 years: exponential approach (chosen over the Newell & Rosenbloom 1981 power law
/// because it is bounded and monotone).
pub const TENURE_TAU_Y: f64 = 6.0;
/// GROW_ALWAYS = 95: a d100 above this always grows.
pub const GROW_ALWAYS: u32 = 95;
/// GROW_DIE = 10.
pub const GROW_DIE: u32 = 10;

/// Base levels of an untrained adult, adapted from Call of Cthulhu 7e base chances
/// [UNVERIFIED; dodge, parry, archery, craft, composure are own]. Index = `SkillId.0`.
pub const BASE: [u8; N_SKILLS] = [
    20, 5, 20, 25, 25, 10, 20, 20, 20, 1, 1, 5, 25, 10, 5, 10, 20,
];

/// Every built-in skill in sheet order.
pub fn all_skills() -> impl Iterator<Item = SkillId> {
    (0..N_SKILLS as u16).map(SkillId)
}

fn idx(s: SkillId) -> MindResult<usize> {
    if s.is_builtin() {
        Ok(usize::from(s.0))
    } else {
        Err(MindError::UnknownSkill(s))
    }
}

/// A full sheet of current levels (derived each read, never stored whole).
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct SkillSheet(pub [u8; N_SKILLS]);

impl SkillSheet {
    /// Base levels only.
    pub fn base() -> SkillSheet {
        SkillSheet(BASE)
    }
    pub fn get(&self, s: SkillId) -> MindResult<u8> {
        Ok(self.0[idx(s)?])
    }
    /// Level, 0 for a skill outside the built-in sheet.
    pub fn level(&self, s: SkillId) -> u8 {
        idx(s).map_or(0, |i| self.0[i])
    }
    /// (skill, level) pairs, for building a we-checks actor sheet.
    pub fn pairs(&self) -> Vec<(SkillId, u8)> {
        all_skills().zip(self.0.iter().copied()).collect()
    }
}

/// Derived levels before the learned overrides (s07 3.2).
///
/// No tenure: occupation skills get `max(BASE, 30 + h % 41)`. With tenure (years >= 0): the novice level
/// `20 + h % 21` approaches the cap 90 as `1 - exp(-years / 6)`. The same hash feeds both, so equal tenure
/// still spreads people. Negative or non-finite years are an error.
pub fn derived_sheet(
    seed: WorldSeed,
    pid: PersonId,
    occ: Option<&str>,
    years: Option<f64>,
) -> MindResult<SkillSheet> {
    derived_sheet_in(OccupationTable::builtin(), seed, pid, occ, years)
}

/// [`derived_sheet`] with a data-driven occupation table (s07 8.8).
pub fn derived_sheet_in(
    table: &OccupationTable,
    seed: WorldSeed,
    pid: PersonId,
    occ: Option<&str>,
    years: Option<f64>,
) -> MindResult<SkillSheet> {
    if let Some(y) = years {
        if !y.is_finite() || y < 0.0 {
            return Err(MindError::BadYears(y));
        }
    }
    let mut out = BASE;
    for &s in table.skills(occ) {
        let i = idx(s)?;
        let lvl = match years {
            None => det_range(
                seed,
                D_SKILL,
                (pid, s),
                i64::from(LEVEL_MIN),
                i64::from(LEVEL_MAX),
            ) as u8,
            Some(y) => {
                let novice = det_range(
                    seed,
                    D_SKILL,
                    (pid, s),
                    i64::from(NOVICE_MIN),
                    i64::from(NOVICE_MAX),
                ) as f64;
                let cap = f64::from(TENURE_CAP.min(SKILL_MAX));
                let top = cap.max(novice);
                let l = (novice + (top - novice) * (1.0 - we_core::math::exp(-y / TENURE_TAU_Y)))
                    .floor();
                l.min(f64::from(SKILL_MAX)) as u8
            }
        };
        out[i] = out[i].max(lvl);
    }
    Ok(SkillSheet(out))
}

/// Current levels: derived, then overwritten by the learned levels (unknown learned skill = error).
pub fn skill_sheet(
    seed: WorldSeed,
    pid: PersonId,
    occ: Option<&str>,
    years: Option<f64>,
    learned: &BTreeMap<SkillId, u8>,
) -> MindResult<SkillSheet> {
    skill_sheet_in(OccupationTable::builtin(), seed, pid, occ, years, learned)
}

/// [`skill_sheet`] with a data-driven occupation table (s07 8.8).
pub fn skill_sheet_in(
    table: &OccupationTable,
    seed: WorldSeed,
    pid: PersonId,
    occ: Option<&str>,
    years: Option<f64>,
    learned: &BTreeMap<SkillId, u8>,
) -> MindResult<SkillSheet> {
    let mut sheet = derived_sheet_in(table, seed, pid, occ, years)?;
    for (&s, &v) in learned {
        sheet.0[idx(s)?] = v.min(SKILL_MAX);
    }
    Ok(sheet)
}

/// Record a successful use (one mark per skill until the next sleep).
pub fn mark_success(marks: &mut BTreeSet<SkillId>, s: SkillId) -> MindResult<()> {
    idx(s)?;
    marks.insert(s);
    Ok(())
}

/// Growth on sleep (CoC 7e improvement check). `roll(skill, sides)` returns 1..=sides.
///
/// For every mark in skill order: if the level is below 100 and d100 > level or d100 > 95, gain
/// `min(d10, 100 - level)`. Marks are cleared. Returns the gains.
pub fn grow_on_sleep(
    marks: &mut BTreeSet<SkillId>,
    learned: &mut BTreeMap<SkillId, u8>,
    sheet: &SkillSheet,
    mut roll: impl FnMut(SkillId, u32) -> u32,
) -> Vec<(SkillId, u8)> {
    let mut gains = Vec::new();
    let list: Vec<SkillId> = marks.iter().copied().collect();
    for s in list {
        let lvl = sheet.level(s);
        if lvl >= SKILL_MAX {
            continue;
        }
        let d = roll(s, 100);
        if d > u32::from(lvl) || d > GROW_ALWAYS {
            let gain = roll(s, GROW_DIE).min(u32::from(SKILL_MAX - lvl)) as u8;
            if gain > 0 {
                learned.insert(s, lvl + gain);
                gains.push((s, gain));
            }
        }
    }
    marks.clear();
    gains
}

/// Roll key of a growth die: `("grow", pid, start_min, skill)` then `sides`, keyed by the minute the sleep starts, so
/// two sleeps of one local day roll separately.
pub fn grow_key(pid: PersonId, start_min: i64, s: SkillId, sides: u32) -> RollKey {
    RollKey::new(("grow", pid, start_min, s)).sub(u64::from(sides))
}

/// `grow_on_sleep` with the keyed dice of the daily scope, for the sleep that starts at minute `start_min`.
pub fn grow_on_sleep_keyed(
    marks: &mut BTreeSet<SkillId>,
    learned: &mut BTreeMap<SkillId, u8>,
    sheet: &SkillSheet,
    dice: &DiceSource,
    pid: PersonId,
    start_min: i64,
) -> Vec<(SkillId, u8)> {
    grow_on_sleep(marks, learned, sheet, |s, sides| {
        dice.roll(&grow_key(pid, start_min, s, sides), sides)
    })
}

/// Skill effect of an action: `learned[s] = clamp(current + delta, 0, 100)`.
pub fn apply_skill_delta(
    learned: &mut BTreeMap<SkillId, u8>,
    sheet: &SkillSheet,
    s: SkillId,
    delta: i32,
) -> MindResult<u8> {
    let cur = i32::from(sheet.get(s)?);
    let v = (cur + delta).clamp(0, i32::from(SKILL_MAX)) as u8;
    learned.insert(s, v);
    Ok(v)
}

/// [NEW] s07 8.10: a learned level above the derived one decays toward it with a half-life (standard
/// years). Levels at or below the derived level are dropped from `learned` when they meet it.
pub fn decay_learned(
    learned: &mut BTreeMap<SkillId, u8>,
    derived: &SkillSheet,
    years: f64,
    half_years: f64,
) {
    if !(years > 0.0) || !(half_years > 0.0) {
        return;
    }
    let k = we_core::math::powf(0.5, years / half_years);
    let keys: Vec<SkillId> = learned.keys().copied().collect();
    for s in keys {
        let base = f64::from(derived.level(s));
        let v = f64::from(learned[&s]);
        if v <= base {
            continue;
        }
        let nv = (base + (v - base) * k).round();
        if nv <= base {
            learned.remove(&s);
        } else {
            learned.insert(s, nv as u8);
        }
    }
}

/// Skill tier (Py SKILL_WORDS, CoC 7e anchors [UNVERIFIED]); the words are dropped.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SkillTier {
    Novice,
    Apprentice,
    Skilled,
    Experienced,
    Master,
}

/// Tier = last bound <= level: 0 novice, 20 apprentice, 50 skilled, 75 experienced, 90 master.
pub fn tier(level: u8) -> SkillTier {
    match level {
        90.. => SkillTier::Master,
        75.. => SkillTier::Experienced,
        50.. => SkillTier::Skilled,
        20.. => SkillTier::Apprentice,
        _ => SkillTier::Novice,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const S7: WorldSeed = WorldSeed(7);

    #[test]
    fn derived_sheet_reads_the_table() {
        use crate::mind::occupations::{OccupationData, Workplace};
        let t = OccupationTable::new(vec![OccupationData {
            id: "x".into(),
            skills: vec![
                SkillId::SURGERY,
                SkillId::CLIMBING,
                SkillId::STEALTH,
                SkillId::DODGE,
            ],
            income_permille: 1000,
            literate: false,
            workplace: Workplace::Home,
        }])
        .unwrap();
        let a = derived_sheet_in(&t, S7, PersonId(1), Some("x"), None).unwrap();
        assert!(a.level(SkillId::SURGERY) >= 30);
        assert_eq!(
            derived_sheet(S7, PersonId(1), None, None).unwrap(),
            derived_sheet_in(&OccupationTable::default(), S7, PersonId(1), None, None).unwrap()
        );
        assert_eq!(
            derived_sheet(S7, PersonId(1), Some("nurse"), None).unwrap(),
            derived_sheet_in(
                OccupationTable::builtin(),
                S7,
                PersonId(1),
                Some("nurse"),
                None
            )
            .unwrap()
        );
    }

    #[test]
    fn quick_sheet() {
        let a = derived_sheet(S7, PersonId(1), Some("nurse"), None).unwrap();
        assert_eq!(
            a,
            derived_sheet(S7, PersonId(1), Some("nurse"), None).unwrap()
        );
        for s in [
            SkillId::SURGERY,
            SkillId::ATTENTION,
            SkillId::INSIGHT,
            SkillId::COMPOSURE,
        ] {
            let l = a.level(s);
            assert!((30..=70).contains(&l), "{s:?} {l}");
        }
        assert_eq!(a.level(SkillId::LOCKPICKING), 1);
        let others: Vec<_> = (0..20)
            .map(|i| derived_sheet(WorldSeed(100 + i), PersonId(1), Some("nurse"), None).unwrap())
            .collect();
        assert!(others.iter().any(|o| *o != a));
        assert_eq!(
            derived_sheet(S7, PersonId(1), Some("zzz"), None).unwrap(),
            derived_sheet(S7, PersonId(1), None, None).unwrap()
        );
    }

    #[test]
    fn tenure_curve() {
        let ys = [0.0, 0.5, 1.0, 2.0, 3.5, 5.0, 8.0, 12.0, 20.0, 40.0, 80.0];
        for p in 0..10 {
            let sheets: Vec<_> = ys
                .iter()
                .map(|y| derived_sheet(S7, PersonId(p), Some("warrior"), Some(*y)).unwrap())
                .collect();
            for w in sheets.windows(2) {
                for s in all_skills() {
                    assert!(w[0].level(s) <= w[1].level(s));
                }
            }
        }
        let huge = derived_sheet(S7, PersonId(3), Some("warrior"), Some(1e6)).unwrap();
        assert!(huge.level(SkillId::MELEE) <= 90);
        let melee: BTreeSet<u8> = (0..30)
            .map(|p| {
                derived_sheet(S7, PersonId(p), Some("warrior"), Some(5.0))
                    .unwrap()
                    .level(SkillId::MELEE)
            })
            .collect();
        assert!(melee.len() > 1);
        assert!(derived_sheet(S7, PersonId(1), None, Some(-1.0)).is_err());
        assert!(derived_sheet(S7, PersonId(1), None, Some(f64::NAN)).is_err());
    }

    #[test]
    fn learned_overrides() {
        let mut l = BTreeMap::new();
        l.insert(SkillId::CRAFT, 77);
        assert_eq!(
            skill_sheet(S7, PersonId(1), None, None, &l)
                .unwrap()
                .level(SkillId::CRAFT),
            77
        );
        l.insert(SkillId(40), 5);
        assert!(skill_sheet(S7, PersonId(1), None, None, &l).is_err());
        let mut m = BTreeSet::new();
        mark_success(&mut m, SkillId::CRAFT).unwrap();
        mark_success(&mut m, SkillId::CRAFT).unwrap();
        mark_success(&mut m, SkillId::MELEE).unwrap();
        assert_eq!(
            m.iter().copied().collect::<Vec<_>>(),
            vec![SkillId::MELEE, SkillId::CRAFT]
        );
        assert!(mark_success(&mut m, SkillId(99)).is_err());
    }

    #[test]
    fn growth_spec_case() {
        let mut sheet = SkillSheet::base();
        sheet.0[SkillId::CRAFT.0 as usize] = 40;
        sheet.0[SkillId::STEALTH.0 as usize] = 99;
        sheet.0[SkillId::INSIGHT.0 as usize] = 100;
        let dice = |d_craft: u32| {
            move |s: SkillId, sides: u32| match (s, sides) {
                (SkillId::CRAFT, 100) => d_craft,
                (SkillId::CRAFT, 10) => 7,
                (SkillId::STEALTH, 100) => 96,
                (SkillId::STEALTH, 10) => 9,
                (_, _) => 100,
            }
        };
        let mut marks: BTreeSet<SkillId> = [SkillId::CRAFT, SkillId::STEALTH, SkillId::INSIGHT]
            .into_iter()
            .collect();
        let mut learned = BTreeMap::new();
        let g = grow_on_sleep(&mut marks, &mut learned, &sheet, dice(41));
        assert_eq!(g, vec![(SkillId::STEALTH, 1), (SkillId::CRAFT, 7)]);
        assert!(marks.is_empty());
        assert_eq!(learned[&SkillId::CRAFT], 47);
        let mut marks: BTreeSet<SkillId> = [SkillId::CRAFT].into_iter().collect();
        let mut learned = BTreeMap::new();
        assert!(grow_on_sleep(&mut marks, &mut learned, &sheet, dice(40)).is_empty());
    }

    #[test]
    fn keyed_growth_deterministic() {
        let dice = DiceSource::new(S7, we_checks::DiceScope::Daily);
        let sheet = SkillSheet::base();
        let run = || {
            let mut m: BTreeSet<SkillId> = all_skills().collect();
            let mut l = BTreeMap::new();
            grow_on_sleep_keyed(&mut m, &mut l, &sheet, &dice, PersonId(4), 14_400)
        };
        assert_eq!(run(), run());
        assert!(!run().is_empty());
    }

    /// A nap in the first hour and the night of the same local day are two sleeps.
    #[test]
    fn two_sleeps_of_one_day_roll_twice() {
        let dice = DiceSource::new(S7, we_checks::DiceScope::Daily);
        assert_ne!(
            grow_key(PersonId(1), 30, SkillId::CRAFT, 100),
            grow_key(PersonId(1), 1380, SkillId::CRAFT, 100)
        );
        let d100 =
            |p: u64, start: i64| dice.roll(&grow_key(PersonId(p), start, SkillId::CRAFT, 100), 100);
        assert!((0..100).any(|p| d100(p, 30) != d100(p, 1380)));
        let gains = |p: u64, start: i64| {
            let mut marks: BTreeSet<SkillId> = all_skills().collect();
            grow_on_sleep_keyed(
                &mut marks,
                &mut BTreeMap::new(),
                &SkillSheet::base(),
                &dice,
                PersonId(p),
                start,
            )
        };
        assert_eq!(gains(1, 30), gains(1, 30));
    }

    #[test]
    fn deltas_tiers_decay() {
        let sheet = SkillSheet::base();
        let mut l = BTreeMap::new();
        assert_eq!(
            apply_skill_delta(&mut l, &sheet, SkillId::MELEE, 500).unwrap(),
            100
        );
        assert_eq!(
            apply_skill_delta(&mut l, &sheet, SkillId::LOCKPICKING, -5).unwrap(),
            0
        );
        assert_eq!(tier(0), SkillTier::Novice);
        assert_eq!(tier(20), SkillTier::Apprentice);
        assert_eq!(tier(74), SkillTier::Skilled);
        assert_eq!(tier(90), SkillTier::Master);
        let mut l: BTreeMap<SkillId, u8> = [(SkillId::MELEE, 60)].into_iter().collect();
        decay_learned(&mut l, &sheet, 5.0, 5.0);
        assert_eq!(l[&SkillId::MELEE], 40);
        decay_learned(&mut l, &sheet, 500.0, 5.0);
        assert!(!l.contains_key(&SkillId::MELEE));
    }
}
