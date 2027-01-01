//! The inside of one person: nature, traits, skills, mood, stress, event memory, morale (s07 2.2, 3.1-3.4); and what a
//! settlement of such minds keeps (`lore`).

pub mod lore;
pub mod mood;
pub mod morale;
pub mod nature;
pub mod occupations;
pub mod skills;
pub mod traits;

use crate::config::MoodConfig;
use crate::error::{MindError, MindResult};
use crate::person::literacy::Literacy;
use mood::{MemoryEvent, MoodAnchor, StressAnchor, Temper};
use morale::FearAnchor;
use nature::Nature;
use serde::{Deserialize, Serialize};
use skills::{SkillSheet, Stock};
use std::collections::BTreeMap;
use we_contracts::keys::VerbKey;
use we_core::id::{PersonId, PlaceId, WorldSeed};
use we_core::scale::SkillId;

/// \[A\] What one act that uses a skill, and is no work of hours, is worth of practice, hours.
const ACT_HOURS: f64 = 0.25;
/// The trade whose hours make a better cook.
const COOK: &str = "cook";

/// The only stored mind data per person (s07 2.2). Traits, temper and the skill sheet are read off it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MindState {
    /// How he was born and what life made of him.
    pub nature: Nature,
    /// Hours of practice beyond those of plain living.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub hours: BTreeMap<SkillId, Stock>,
    /// Hours of practice since he slept: the next sleep makes them last.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub today: BTreeMap<SkillId, f64>,
    /// Hours of lessons in letters.
    #[serde(default)]
    pub letters: Stock,
    /// \[NEW\] Hours at the trades he has learned or worked at, and those of today, which the sleep makes last.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub trades: BTreeMap<String, Stock>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub trades_today: BTreeMap<String, f64>,
    pub mood: MoodAnchor,
    pub stress: StressAnchor,
    /// At most EVENTS_MAX, sorted by m.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub events: Vec<MemoryEvent>,
    /// [NEW] stored fear.
    #[serde(default)]
    pub fear: FearAnchor,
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
    /// A man of thirty years without a trade and without known parents.
    pub fn fresh(seed: WorldSeed, pid: PersonId, now: i64) -> MindState {
        let born_m = now - 30 * we_core::time::STD_YEAR_MIN;
        MindState::of(Nature::born(seed, pid, None, born_m, [None; 2]), now)
    }

    /// A mind of this nature at rest: what plain living taught it, no trade, no memories.
    pub fn of(nature: Nature, now: i64) -> MindState {
        let t = mood::temper(&nature);
        MindState {
            nature,
            hours: BTreeMap::new(),
            today: BTreeMap::new(),
            letters: Stock::default(),
            trades: BTreeMap::new(),
            trades_today: BTreeMap::new(),
            mood: MoodAnchor {
                m: now,
                p: t.p,
                a: t.a,
            },
            stress: StressAnchor { m: now, v: 0 },
            events: Vec::new(),
            fear: FearAnchor { m: now, v: 0.0 },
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
        self.nature.live(now, dp, dstress, who.is_some());
        self.note(ev.clone(), now, cfg);
        (ch, Some(ev))
    }

    /// Keeps a memory; of more than his kind keeps the faintest go.
    pub fn note(&mut self, ev: MemoryEvent, now: i64, cfg: &MoodConfig) {
        mood::remember(&mut self.events, ev, now, &self.nature.card, cfg);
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

    /// Current level of a skill; hours practised today count after the sleep.
    pub fn level(&self, s: SkillId, now: i64) -> MindResult<u8> {
        let i = skills::idx(s)?;
        let practised = self.hours.get(&s).map_or(0.0, |x| x.at(&self.nature, now));
        Ok(skills::level(i, practised, &self.nature, now))
    }

    /// \[NEW\] How well he cooks: the years of plain living and the hours at the trade of a cook.
    pub fn cooks(&self, now: i64) -> u8 {
        skills::cooking(self.trade_hours(COOK, now), &self.nature, now)
    }

    /// The whole sheet at `now`. An unknown skill among his hours is an error.
    pub fn sheet(&self, now: i64) -> MindResult<SkillSheet> {
        for s in self.hours.keys() {
            skills::idx(*s)?;
        }
        let mut out = SkillSheet([0; skills::N_SKILLS]);
        for s in skills::all_skills() {
            out.0[usize::from(s.0)] = self.level(s, now)?;
        }
        Ok(out)
    }

    /// Gives him the practice that makes this level now (authored persons, tests).
    pub fn set_level(&mut self, s: SkillId, level: u8, now: i64) {
        let h = skills::idx(s).map_or(0.0, |i| skills::hours_for(i, level, &self.nature, now));
        self.hours.insert(s, Stock { h, m: now });
    }

    /// Hours at a skill. Unknown skill = error, nothing changed.
    pub fn practise_skill(&mut self, s: SkillId, hours: f64) -> MindResult<()> {
        skills::idx(s)?;
        if hours > 0.0 {
            *self.today.entry(s).or_insert(0.0) += hours;
        }
        Ok(())
    }

    /// One act that used the skill.
    pub fn mark_used(&mut self, s: SkillId) -> MindResult<()> {
        self.practise_skill(s, ACT_HOURS)
    }

    /// Hours beside a teacher of this level.
    pub fn lesson(&mut self, s: SkillId, hours: f64, teacher: u8, now: i64) -> MindResult<()> {
        let mine = self.level(s, now)?;
        self.practise_skill(s, skills::taught(hours, teacher, mine, &self.nature))
    }

    /// \[NEW\] The same in the trade of the teacher.
    pub fn trade_lesson(
        &mut self,
        trade: &str,
        s: SkillId,
        hours: f64,
        teacher: u8,
        now: i64,
    ) -> MindResult<()> {
        self.lesson(s, hours, teacher, now)?;
        self.shown(trade, hours);
        Ok(())
    }

    /// \[NEW\] What is left of so many hours in which he was shown something.
    fn gets(&self, hours: f64) -> f64 {
        hours * lore::gets_across(self.nature.card.words) * self.nature.learns()
    }

    /// \[NEW\] So many hours in which others showed him how a thing is done: a trade, or a custom of his people.
    pub fn shown(&mut self, trade: &str, hours: f64) {
        self.at_trade(trade, self.gets(hours));
    }

    /// \[NEW\] The same for the years before anybody looked, at so many hours a year.
    pub fn shown_before(&mut self, trade: &str, hours_y: f64, years: f64, now: i64) {
        let left = skills::after_years(&self.nature, self.gets(hours_y), years);
        if left > 0.0 {
            let stock = self.trades.entry(trade.to_string()).or_default();
            stock.add(&self.nature, now, left);
        }
    }

    fn at_trade(&mut self, trade: &str, hours: f64) {
        if hours > 0.0 {
            *self.trades_today.entry(trade.to_string()).or_insert(0.0) += hours;
        }
    }

    /// \[NEW\] Whether he can do a trade that is learned in so many hours: enough of them are left in his head.
    pub fn knows_trade(&self, trade: &str, whole_h: f64, now: i64) -> bool {
        self.trade_hours(trade, now) >= lore::SITS * whole_h
    }

    /// \[NEW\] Hours of a trade that are left in his head.
    pub fn trade_hours(&self, trade: &str, now: i64) -> f64 {
        let stock = self.trades.get(trade);
        stock.map_or(0.0, |s| s.at(&self.nature, now))
    }

    /// \[NEW\] Hours of work at a trade. The one rule of the watched and of the closed-form day.
    pub fn practise(
        &mut self,
        table: &occupations::OccupationTable,
        occupation: &str,
        hours: f64,
    ) -> MindResult<()> {
        for (s, part) in trade_parts(table, occupation) {
            self.practise_skill(s, hours * part)?;
        }
        self.at_trade(occupation, hours);
        Ok(())
    }

    /// \[NEW\] The years at a trade before anybody looked, at so many hours a year.
    pub fn worked_before(
        &mut self,
        table: &occupations::OccupationTable,
        occupation: &str,
        years: f64,
        hours_y: f64,
        now: i64,
    ) -> MindResult<()> {
        if !(years.is_finite() && years >= 0.0) {
            return Err(MindError::BadYears(years));
        }
        for (s, part) in trade_parts(table, occupation) {
            skills::idx(s)?;
            let left = skills::after_years(&self.nature, hours_y * part, years);
            self.hours
                .entry(s)
                .or_default()
                .add(&self.nature, now, left);
        }
        let left = skills::after_years(&self.nature, hours_y, years);
        self.trades
            .entry(occupation.to_string())
            .or_default()
            .add(&self.nature, now, left);
        // Who lives by letters has learned them of somebody and has used them ever since.
        if table.is_writer(Some(occupation)) {
            self.letters = Stock {
                h: 2.0 * skills::writer_hours(&self.nature),
                m: now,
            };
        }
        Ok(())
    }

    /// The hours of the day are made to last. Returns the levels gained.
    pub fn sleep(&mut self, now: i64) -> Vec<(SkillId, u8)> {
        self.sleep_part(now, 1.0)
    }

    /// \[NEW\] `sleep` for this share of a full night, 0..=1: so much of the hours of the day is made to last, the rest waits
    /// for the next sleep.
    pub fn sleep_part(&mut self, now: i64, share: f64) -> Vec<(SkillId, u8)> {
        let share = if share.is_finite() {
            share.clamp(0.0, 1.0)
        } else {
            0.0
        };
        if share <= 0.0 {
            return Vec::new();
        }
        let left = 1.0 - share;
        let (trades, skills) = (
            std::mem::take(&mut self.trades_today),
            std::mem::take(&mut self.today),
        );
        if left > 0.0 {
            self.trades_today = trades.iter().map(|(t, h)| (t.clone(), h * left)).collect();
            self.today = skills.iter().map(|(s, h)| (*s, h * left)).collect();
        }
        for (trade, hours) in trades {
            let stock = self.trades.entry(trade).or_default();
            stock.add(&self.nature, now, hours * share);
        }
        let mut gains = Vec::new();
        for (s, hours) in skills {
            let hours = hours * share;
            let Ok(before) = self.level(s, now) else {
                continue;
            };
            self.hours
                .entry(s)
                .or_default()
                .add(&self.nature, now, hours);
            let gain = self.level(s, now).map_or(0, |l| l.saturating_sub(before));
            if gain > 0 {
                gains.push((s, gain));
            }
        }
        gains
    }

    /// Hours of lessons in letters with one who writes.
    pub fn letters_lesson(&mut self, hours: f64, now: i64) {
        self.letters.add(&self.nature, now, hours);
    }

    /// How he knows letters: what his lessons have left him.
    pub fn literacy(&self, now: i64) -> Literacy {
        match skills::letters(self.letters.at(&self.nature, now), &self.nature) {
            0 => Literacy::None,
            1 => Literacy::Syllables,
            2 => Literacy::Reads,
            _ => Literacy::Writes,
        }
    }
}

/// \[A\] The skills of a trade with the part of its hours each gets: the first has half of them, the others share the rest.
pub fn trade_parts(table: &occupations::OccupationTable, occupation: &str) -> Vec<(SkillId, f64)> {
    let list: Vec<SkillId> = table
        .get(occupation)
        .map_or_else(Vec::new, |r| r.skills.clone());
    let others = list.len().saturating_sub(1);
    let first = if others == 0 { 1.0 } else { 0.5 };
    let part = |i: usize| {
        if i == 0 {
            first
        } else {
            (1.0 - first) / others as f64
        }
    };
    list.into_iter()
        .enumerate()
        .map(|(i, s)| (s, part(i)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fresh_and_feel() {
        let cfg = MoodConfig::default();
        let s = WorldSeed(3);
        let p = PersonId(9);
        let mut m = MindState::fresh(s, p, 100);
        let t = mood::temper(&m.nature);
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
    fn a_day_of_work_is_kept_by_the_sleep() {
        let mut m = MindState::fresh(WorldSeed(3), PersonId(9), 0);
        let table = occupations::OccupationTable::builtin();
        let before = m.level(SkillId::CRAFT, 0).unwrap();
        m.practise(table, "smith", 400.0).unwrap();
        assert!(m.today[&SkillId::CRAFT] > 0.0);
        assert_eq!(m.level(SkillId::CRAFT, 0).unwrap(), before);
        let gains = m.sleep(0);
        assert!(gains.iter().any(|(s, g)| *s == SkillId::CRAFT && *g > 0));
        assert!(m.today.is_empty() && m.level(SkillId::CRAFT, 0).unwrap() > before);
        assert!(m.knows_trade("smith", 1000.0, 0) && !m.knows_trade("weaver", 1000.0, 0));
        m.practise(table, "no_such_trade", 9.0).unwrap();
        assert!(m.today.is_empty());
        assert!(m.mark_used(SkillId(99)).is_err());
    }

    /// Letters come of lessons and go without use; nobody is born with them.
    #[test]
    fn letters_are_hours_of_lessons() {
        let mut m = MindState::fresh(WorldSeed(3), PersonId(9), 0);
        assert_eq!(m.literacy(0), Literacy::None);
        m.letters_lesson(10_000.0, 0);
        assert_eq!(m.literacy(0), Literacy::Writes);
        assert!(m.literacy(60 * we_core::time::STD_YEAR_MIN) < Literacy::Writes);
    }

    #[test]
    fn an_unknown_skill_among_the_hours_is_an_error() {
        let mut m = MindState::fresh(WorldSeed(3), PersonId(9), 0);
        m.set_level(SkillId(40), 5, 0);
        assert!(m.sheet(0).is_err());
        assert!(m.level(SkillId::CRAFT, 0).is_ok());
    }
}
