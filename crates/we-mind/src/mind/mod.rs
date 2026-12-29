//! The inside of one person: traits, skills, mood, stress, event memory, morale (s07 2.2, 3.1-3.4).

pub mod mood;
pub mod morale;
pub mod occupations;
pub mod skills;
pub mod traits;

use crate::config::{MindConfig, MoodConfig};
use crate::error::MindResult;
use mood::{MemoryEvent, MoodAnchor, StressAnchor, Temper};
use morale::FearAnchor;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use we_contracts::keys::VerbKey;
use we_core::id::{PersonId, PlaceId, WorldSeed};
use we_core::scale::SkillId;

/// The only stored mind data per person (s07 2.2). Traits, temper and the skill sheet are derived.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MindState {
    /// Overrides of derived levels after growth or effects.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub learned: BTreeMap<SkillId, u8>,
    /// Success marks awaiting the next sleep.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub marks: BTreeSet<SkillId>,
    pub mood: MoodAnchor,
    pub stress: StressAnchor,
    /// At most EVENTS_MAX, sorted by m.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub events: Vec<MemoryEvent>,
    /// [NEW] stored fear.
    #[serde(default)]
    pub fear: FearAnchor,
    /// [NEW] minute of the last skill-decay pass (s07 8.10).
    #[serde(default)]
    pub skills_m: i64,
    /// [NEW] s07 8.10: minute of the last successful use of each skill; decay only runs over the
    /// unused span since then.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub used: BTreeMap<SkillId, i64>,
    /// \[NEW\] Whose need of help he knows of, his own or another's.
    #[serde(default, skip_serializing_if = "Alarm::is_none")]
    pub alarm: Alarm,
}

/// \[NEW\] What broke into what he was doing. Kept with the person, so an advance cut anywhere goes on the same.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Alarm {
    /// He knows that he bleeds and has decided since.
    pub own: bool,
    /// Whose cry he heard, or whom he saw bleed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub who: Option<PersonId>,
    /// Where that one was when he cried. None: he has got there, or saw him.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub place: Option<PlaceId>,
    /// The minute he learned it: a messenger on his way has not told him yet.
    pub since: i64,
}

impl Alarm {
    pub fn is_none(&self) -> bool {
        *self == Alarm::default()
    }
}

/// What one mood change did (for the MoodChanged event).
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MoodChange {
    pub dp: i32,
    pub da: i32,
    pub dstress: i32,
}

impl MindState {
    /// fresh(seed, pid, now): mood = temper, stress 0, nothing learned, no marks, no events.
    pub fn fresh(seed: WorldSeed, pid: PersonId, now: i64) -> MindState {
        let t = mood::temper(seed, pid);
        MindState {
            learned: BTreeMap::new(),
            marks: BTreeSet::new(),
            mood: MoodAnchor {
                m: now,
                p: t.p,
                a: t.a,
            },
            stress: StressAnchor { m: now, v: 0 },
            events: Vec::new(),
            fear: FearAnchor { m: now, v: 0.0 },
            skills_m: now,
            used: BTreeMap::new(),
            alarm: Alarm::default(),
        }
    }

    /// (p, a) at now.
    pub fn mood_at(&self, t: Temper, now: i64, cfg: &MoodConfig) -> (i16, i16) {
        mood::mood_at(&self.mood, t, now, cfg)
    }

    pub fn stress_at(&self, now: i64, cfg: &MoodConfig) -> i16 {
        mood::stress_at(&self.stress, now, cfg)
    }

    /// Shift mood and stress at the action's own minute (fixes s07 7.7). Returns the actual change.
    pub fn apply_mood(
        &mut self,
        t: Temper,
        now: i64,
        dp: i32,
        da: i32,
        dstress: i32,
        cfg: &MoodConfig,
    ) -> MoodChange {
        let (p0, a0) = self.mood_at(t, now, cfg);
        let s0 = self.stress_at(now, cfg);
        if dp != 0 || da != 0 {
            self.mood = mood::shift(&self.mood, t, now, dp, da, cfg);
        }
        if dstress != 0 {
            self.stress = mood::stress_add(&self.stress, now, dstress, cfg);
        }
        let (p1, a1) = self.mood_at(t, now, cfg);
        let s1 = self.stress_at(now, cfg);
        MoodChange {
            dp: i32::from(p1) - i32::from(p0),
            da: i32::from(a1) - i32::from(a0),
            dstress: i32::from(s1) - i32::from(s0),
        }
    }

    /// Apply an action's summed mood deltas and remember it (one memory per affected person, s07 3.3).
    #[allow(clippy::too_many_arguments)]
    pub fn feel(
        &mut self,
        t: Temper,
        now: i64,
        kind: VerbKey,
        who: Option<PersonId>,
        dp: i32,
        da: i32,
        dstress: i32,
        cfg: &MoodConfig,
    ) -> (MoodChange, Option<MemoryEvent>) {
        let ch = self.apply_mood(t, now, dp, da, dstress, cfg);
        if dp == 0 && da == 0 && dstress == 0 {
            return (ch, None);
        }
        let ev = MemoryEvent {
            m: now,
            kind,
            who,
            weight: mood::weight(dp, da, dstress, cfg),
            dp: dp.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16,
        };
        mood::remember(&mut self.events, ev.clone(), now, cfg);
        (ch, Some(ev))
    }

    /// Appraise an emotion and feel it.
    #[allow(clippy::too_many_arguments)]
    pub fn feel_emotion(
        &mut self,
        t: Temper,
        now: i64,
        kind: VerbKey,
        who: Option<PersonId>,
        e: mood::Emotion,
        strength: u8,
        cfg: &MoodConfig,
    ) -> MindResult<(MoodChange, Option<MemoryEvent>)> {
        let a = mood::appraise(e, strength, cfg)?;
        Ok(self.feel(
            t,
            now,
            kind,
            who,
            a.dp.into(),
            a.da.into(),
            a.stress.into(),
            cfg,
        ))
    }

    /// Top-k memories at now.
    pub fn recall(&self, now: i64, k: usize, cfg: &MoodConfig) -> Vec<MemoryEvent> {
        mood::recall(&self.events, now, k, cfg)
    }

    /// \[NEW\] What his memories of `who` make him feel for `who` now (`mood::feeling_for`), -30..=30.
    pub fn feeling_for(&self, who: PersonId, now: i64, cfg: &MoodConfig) -> i16 {
        mood::feeling_for(&self.events, who, now, cfg)
    }

    /// Record a successful use of skill `s` at `now`: a growth mark until the next sleep and the
    /// last-use minute that stops decay (s07 3.2, 8.10). Unknown skill = error, nothing changed.
    pub fn mark_used(&mut self, s: SkillId, now: i64) -> MindResult<()> {
        skills::mark_success(&mut self.marks, s)?;
        let u = self.used.entry(s).or_insert(now);
        *u = (*u).max(now);
        Ok(())
    }

    /// \[NEW\] A day of work done: marks the first skill of the occupation as used at `now`. None = the table has no such
    /// occupation or no skill for it. The one rule of the watched and of the closed-form day.
    pub fn practise(
        &mut self,
        table: &occupations::OccupationTable,
        occupation: &str,
        now: i64,
    ) -> MindResult<Option<SkillId>> {
        let Some(s) = table
            .get(occupation)
            .and_then(|r| r.skills.first())
            .copied()
        else {
            return Ok(None);
        };
        self.mark_used(s, now)?;
        Ok(Some(s))
    }

    /// Skill decay pass up to now (no-op unless enabled) [NEW 8.10]. Only the *unused* span decays:
    /// for each learned skill the decay runs from max(last pass, last use) to now.
    pub fn decay_skills(&mut self, derived: &skills::SkillSheet, now: i64, cfg: &MindConfig) {
        if cfg.skills.decay && now > self.skills_m {
            let keys: Vec<SkillId> = self.learned.keys().copied().collect();
            for s in keys {
                let from = self
                    .skills_m
                    .max(self.used.get(&s).copied().unwrap_or(i64::MIN));
                if now <= from {
                    continue;
                }
                let years = (now - from) as f64 / we_core::time::STD_YEAR_MIN as f64;
                let mut one: BTreeMap<SkillId, u8> = [(s, self.learned[&s])].into_iter().collect();
                skills::decay_learned(&mut one, derived, years, cfg.skills.decay_half_years);
                match one.get(&s) {
                    Some(v) => {
                        self.learned.insert(s, *v);
                    }
                    None => {
                        self.learned.remove(&s);
                    }
                }
            }
        }
        self.skills_m = self.skills_m.max(now);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fresh_and_feel() {
        let cfg = MoodConfig::default();
        let s = WorldSeed(3);
        let p = PersonId(9);
        let t = mood::temper(s, p);
        let mut m = MindState::fresh(s, p, 100);
        assert_eq!(m.mood_at(t, 100, &cfg), (t.p, t.a));
        let (ch, ev) = m.feel(
            t,
            200,
            VerbKey::new("talk").expect("static key"),
            Some(PersonId(2)),
            20,
            0,
            0,
            &cfg,
        );
        assert!(ch.dp > 0);
        let ev = ev.unwrap();
        assert_eq!((ev.weight, ev.dp), (1, 20));
        assert_eq!(
            (
                m.feeling_for(PersonId(2), 200, &cfg),
                m.feeling_for(PersonId(3), 200, &cfg)
            ),
            (1, 0)
        );
        assert_eq!(m.events.len(), 1);
        let (_, none) = m.feel(
            t,
            200,
            VerbKey::new("talk").expect("static key"),
            None,
            0,
            0,
            0,
            &cfg,
        );
        assert!(none.is_none());
        let j = serde_json::to_string(&m).unwrap();
        assert_eq!(serde_json::from_str::<MindState>(&j).unwrap(), m);
    }

    #[test]
    fn a_day_of_work_marks_the_first_skill_of_the_trade() {
        let mut m = MindState::fresh(WorldSeed(3), PersonId(9), 0);
        let table = occupations::OccupationTable::builtin();
        assert_eq!(
            m.practise(table, "smith", 700).unwrap(),
            Some(SkillId::CRAFT)
        );
        assert!(m.marks.contains(&SkillId::CRAFT));
        assert_eq!(m.used[&SkillId::CRAFT], 700);
        assert_eq!(m.practise(table, "no_such_trade", 900).unwrap(), None);
        assert_eq!((m.marks.len(), m.used[&SkillId::CRAFT]), (1, 700));
    }

    #[test]
    fn decay_spares_used_skills() {
        // s07 8.10: optional and off by default; this test turns it on.
        let mut cfg = MindConfig::default();
        cfg.skills.decay = true;
        let s = WorldSeed(3);
        let p = PersonId(9);
        let derived = skills::SkillSheet::base();
        let mut m = MindState::fresh(s, p, 0);
        let base_craft = derived.level(SkillId::CRAFT);
        let base_melee = derived.level(SkillId::MELEE);
        m.learned.insert(SkillId::CRAFT, base_craft + 40);
        m.learned.insert(SkillId::MELEE, base_melee + 40);
        let year = we_core::time::STD_YEAR_MIN;
        // CRAFT is used right before the pass; MELEE lies unused for five years.
        m.mark_used(SkillId::CRAFT, 5 * year).unwrap();
        assert!(m.mark_used(SkillId(99), 5 * year).is_err());
        m.decay_skills(&derived, 5 * year, &cfg);
        assert_eq!(m.learned[&SkillId::CRAFT], base_craft + 40);
        assert_eq!(m.learned[&SkillId::MELEE], base_melee + 20);
        // Disabled decay (the default) changes nothing.
        let off = MindConfig::default();
        assert!(!off.skills.decay);
        let mut m2 = m.clone();
        m2.decay_skills(&derived, 50 * year, &off);
        assert_eq!(m2.learned, m.learned);
    }
}
