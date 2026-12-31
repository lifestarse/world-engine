//! Skills are hours (s07 3.2): hours at the work, hours with a teacher, and the hours that plain living asks for. They halve
//! without use. The level 0..=100 is read off the hours and never stored; the numbers of the 17 skills lie in
//! `data/skills.json`.

use crate::error::{MindError, MindResult};
use crate::mind::nature::Nature;
use serde::{Deserialize, Serialize};
use std::sync::LazyLock;
use we_core::math;
use we_core::scale::SkillId;
use we_core::time::STD_YEAR_MIN;

/// Number of built-in skills.
pub const N_SKILLS: usize = 17;
/// Waking hours of a year: two thirds of it.
const WAKING_H_Y: f64 = 365.25 * 16.0;
/// \[A\] What an hour beside a teacher who knows all is worth, in hours of trying alone.
const TEACHER_WORTH: f64 = 4.0;

/// \[A\] The daily dish by the rule of the table: hours that make half a master of it (the least of the table, a dish is
/// learned sooner than a trade), and the part of the waking day in which plain living asks everybody for it (48 min of
/// 16 h; in the worlds a grown person cooks 1.2 times a day, some 40 min each).
// Its place is `data/skills.json`. That file is under the hash of the saves: it goes there when MODEL_VERSION rises.
const COOKING_H: f64 = 1000.0;
const COOKING_DAILY: f64 = 0.05;

/// What of the way of life asks for a skill.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum AskedBy {
    Hunt,
    Company,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct SkillRow {
    #[serde(rename = "name")]
    _name: String,
    hours: f64,
    daily: f64,
    #[serde(default)]
    by: Option<AskedBy>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct SkillTable {
    #[serde(rename = "about")]
    _about: String,
    half_years: f64,
    letters: [f64; 3],
    skills: Vec<SkillRow>,
}

static TABLE: LazyLock<SkillTable> = LazyLock::new(|| {
    let t: SkillTable = serde_json::from_str(include_str!("../../data/skills.json"))
        .unwrap_or_else(|e| unreachable!("the shipped skill table is valid: {e}"));
    assert_eq!(t.skills.len(), N_SKILLS);
    t
});

/// Every built-in skill in sheet order.
pub fn all_skills() -> impl Iterator<Item = SkillId> {
    (0..N_SKILLS as u16).map(SkillId)
}

/// The place of a skill in the sheet; an unknown one is an error.
pub(crate) fn idx(s: SkillId) -> MindResult<usize> {
    if s.is_builtin() {
        Ok(usize::from(s.0))
    } else {
        Err(MindError::UnknownSkill(s))
    }
}

/// Hours of practice kept in a head: what was left of them at minute `m`.
#[derive(Copy, Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Stock {
    pub h: f64,
    pub m: i64,
}

/// Years in which a man loses half of what he does not use.
pub fn half_years() -> f64 {
    TABLE.half_years
}

/// Years in which this mind loses half of what it does not use.
fn half_y(n: &Nature) -> f64 {
    half_years() * n.card.keeps()
}

impl Stock {
    /// What is left at `now`.
    pub fn at(&self, n: &Nature, now: i64) -> f64 {
        let years = (now - self.m).max(0) as f64 / STD_YEAR_MIN as f64;
        self.h * math::powf(0.5, years / half_y(n))
    }
    pub fn add(&mut self, n: &Nature, now: i64, hours: f64) {
        *self = Stock {
            h: self.at(n, now) + hours,
            m: now.max(self.m),
        };
    }
}

/// What is left of `hours_y` hours a year after `years` of them: practice against forgetting.
pub fn after_years(n: &Nature, hours_y: f64, years: f64) -> f64 {
    let loss = std::f64::consts::LN_2 / half_y(n);
    hours_y * (1.0 - math::exp(-loss * years.max(0.0))) / loss
}

/// The hours of a skill that his years of plain living have left him.
fn lived_hours(row: &SkillRow, n: &Nature, now: i64) -> f64 {
    let man = we_contracts::world::MindCard::default();
    let by = match row.by {
        None => 1.0,
        Some(AskedBy::Hunt) => 0.5 + 0.5 * n.card.hunts / man.hunts,
        Some(AskedBy::Company) => math::ln_1p(n.card.herd) / math::ln_1p(man.herd),
    };
    after_years(n, WAKING_H_Y * row.daily * by, n.age_y(now))
}

/// Level of a skill for hours of practice beyond those of plain living.
pub(crate) fn level(i: usize, practised: f64, n: &Nature, now: i64) -> u8 {
    level_of(&TABLE.skills[i], practised, n, now)
}

/// The same of the daily dish.
pub(crate) fn cooking(practised: f64, n: &Nature, now: i64) -> u8 {
    let row = SkillRow {
        _name: String::new(),
        hours: COOKING_H,
        daily: COOKING_DAILY,
        by: None,
    };
    level_of(&row, practised, n, now)
}

fn level_of(row: &SkillRow, practised: f64, n: &Nature, now: i64) -> u8 {
    let h = (lived_hours(row, n, now) + practised).max(0.0);
    (100.0 * h / (h + row.hours / n.learns())).floor() as u8
}

/// Hours of practice beyond plain living that make this level (less than none = he was kept from it).
pub(crate) fn hours_for(i: usize, level: u8, n: &Nature, now: i64) -> f64 {
    let row = &TABLE.skills[i];
    let share = (f64::from(level.min(99)) + 0.5) / 100.0;
    share / (1.0 - share) * row.hours / n.learns() - lived_hours(row, n, now)
}

/// What `hours` beside a teacher are worth in hours of trying alone: the more he is above the pupil the more, and more in a
/// kind that can say what it does than in one that can only show it. Who knows no more teaches nothing.
pub fn taught(hours: f64, teacher: u8, pupil: u8, n: &Nature) -> f64 {
    let above = f64::from(teacher.saturating_sub(pupil)) / 100.0;
    hours * TEACHER_WORTH * above * super::lore::gets_across(n.card.words)
}

/// How well one knows letters after so many hours of lessons: 0 nothing, 1 spells, 2 reads, 3 writes.
pub(crate) fn letters(hours: f64, n: &Nature) -> usize {
    let h = hours * n.learns();
    TABLE.letters.iter().take_while(|need| h >= **need).count()
}

/// Hours of lessons a writer had at least.
pub(crate) fn writer_hours(n: &Nature) -> f64 {
    TABLE.letters[2] / n.learns()
}

/// A full sheet of current levels (read off the hours, never stored).
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct SkillSheet(pub [u8; N_SKILLS]);

impl SkillSheet {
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

/// Skill tier (CoC 7e anchors [UNVERIFIED]); the words are dropped.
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
    use crate::mind::MindState;
    use we_core::id::{PersonId, WorldSeed};

    /// Of the mean of man, `years` old at minute 0.
    fn mean(years: i64) -> Nature {
        Nature {
            genes: [0; 5],
            chance: [0; 5],
            ..Nature::born(
                WorldSeed(1),
                PersonId(1),
                None,
                -years * STD_YEAR_MIN,
                [None; 2],
            )
        }
    }

    /// The check against the old table of untrained men: every level within two of it.
    #[test]
    fn plain_living_teaches_a_little_of_all() {
        const OLD: [u8; N_SKILLS] = [
            20, 5, 20, 25, 25, 10, 20, 20, 20, 1, 1, 5, 25, 10, 5, 10, 20,
        ];
        let n = mean(30);
        for (i, old) in OLD.iter().enumerate() {
            let l = level(i, 0.0, &n, 0);
            assert!(l.abs_diff(*old) <= 2, "skill {i}: {l} for {old}");
            assert_eq!(level(i, 0.0, &mean(0), 0), 0, "nothing is born with one");
        }
    }

    #[test]
    fn years_at_the_work_make_a_master_and_idle_years_unmake_him() {
        let n = mean(40);
        let craft = SkillId::CRAFT.0 as usize;
        // A year of full days are the 2500 hours of half a master (`skills.json`), less what he forgot in it.
        let after = |y: f64| level(craft, after_years(&n, 2500.0, y), &n, 0);
        assert!(
            (40..50).contains(&after(1.0)) && after(1.0) < after(3.0) && after(3.0) < after(10.0),
            "{}",
            after(1.0)
        );
        assert!((70..=90).contains(&after(10.0)), "{}", after(10.0));
        let mut s = Stock {
            h: after_years(&n, 2500.0, 10.0),
            m: 0,
        };
        let whole = s.h;
        assert!((s.at(&n, 5 * STD_YEAR_MIN) - whole / 2.0).abs() < 1e-6 * whole);
        s.add(&n, 5 * STD_YEAR_MIN, 10.0);
        assert!((s.h - whole / 2.0 - 10.0).abs() < 1e-6 * whole);
    }

    #[test]
    fn a_teacher_is_worth_more_than_trying_alone_while_he_is_above() {
        let n = mean(20);
        assert!(taught(1.0, 80, 5, &n) > 2.0);
        assert_eq!(taught(1.0, 30, 30, &n), 0.0);
        let mute = Nature {
            card: we_contracts::world::MindCard {
                words: 0.15,
                ..n.card
            },
            ..n
        };
        assert!(taught(1.0, 80, 5, &mute) < taught(1.0, 80, 5, &n));
    }

    #[test]
    fn a_level_asked_for_is_the_level_read() {
        let m = MindState::fresh(WorldSeed(7), PersonId(1), 0);
        for l in [0, 1, 5, 40, 77, 97] {
            for i in 0..N_SKILLS {
                let h = hours_for(i, l, &m.nature, 0);
                assert_eq!(level(i, h, &m.nature, 0), l);
            }
        }
        assert_eq!(
            (tier(0), tier(20)),
            (SkillTier::Novice, SkillTier::Apprentice)
        );
        assert_eq!(
            (tier(74), tier(90)),
            (SkillTier::Skilled, SkillTier::Master)
        );
    }
}
