//! Recognition of acquaintances (s08 3.17, recognize.py): probabilistic, with mistaken identity.
//! Years use the single standard year (bug B1).

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use we_checks::dice::{DiceSource, RollKey};
use we_contracts::perception::{Percept, PerceptSource};
use we_contracts::scales::{HearLevel, PerceptLevel, SightLevel};
use we_core::id::ActorId;
use we_core::math;
use we_core::time::{Instant, MINUTES_PER_YEAR};

/// Voices are not recognised beyond this distance, m \[REG\].
pub const KNOW_VOICE_M: f64 = 15.0;
/// Meetings scale of familiarity \[REG\].
pub const MEETS_SCALE: f64 = 3.0;
/// Years scale of fading \[REG\].
pub const FORGET_YEARS: f64 = 20.0;
/// Closeness divisor \[REG\].
pub const CLOSE_DIV: f64 = 200.0;
/// Meetings assumed for an acquaintance with a relation (the world keeps no counter) \[REG\].
pub const MEETS_BY_RELATION: u32 = 10;
/// The fixed roll used when no dice are given.
pub const FIXED_ROLL: u8 = 50;

/// Base chance of recognising at a level \[REG\].
pub fn recog_base(level: PerceptLevel) -> f64 {
    match level {
        PerceptLevel::Sight(SightLevel::Detail) => 0.98,
        PerceptLevel::Sight(SightLevel::Face) => 0.95,
        PerceptLevel::Sight(SightLevel::Figure) => 0.35,
        PerceptLevel::Sight(SightLevel::Silhouette) => 0.10,
        PerceptLevel::Hearing(HearLevel::Words) => 0.90,
        PerceptLevel::Hearing(HearLevel::Voice) => 0.60,
        _ => 0.0,
    }
}

/// Chance of mistaking someone for a lookalike \[REG\].
pub fn mistake_p(level: PerceptLevel) -> f64 {
    match level {
        PerceptLevel::Sight(SightLevel::Face) => 0.01,
        PerceptLevel::Sight(SightLevel::Figure) => 0.08,
        PerceptLevel::Sight(SightLevel::Silhouette) => 0.15,
        PerceptLevel::Hearing(HearLevel::Voice) => 0.05,
        PerceptLevel::Hearing(HearLevel::Words) => 0.02,
        _ => 0.0,
    }
}

/// s08 3.17 `chance`.
pub fn chance(level: PerceptLevel, meets: u32, years: f64, close: i32, dist: f64) -> f64 {
    if level == PerceptLevel::Hearing(HearLevel::Voice) && dist > KNOW_VOICE_M {
        return 0.0;
    }
    let base = recog_base(level);
    if base <= 0.0 || meets == 0 {
        return 0.0;
    }
    let p = base * (1.0 - math::exp(-f64::from(meets) / MEETS_SCALE)) * math::exp(-years.max(0.0) / FORGET_YEARS) * (1.0 + f64::from(close.max(0)) / CLOSE_DIV);
    p.clamp(0.0, 1.0)
}

/// One acquaintance of the observer.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Acquaintance {
    pub meets: u32,
    /// Last meeting (from the person record, else the tie).
    pub last: Option<Instant>,
    /// Closeness -100..100.
    pub close: i32,
}

/// The observer's familiar people and who looks like whom.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Familiarity {
    pub people: BTreeMap<ActorId, Acquaintance>,
    pub lookalikes: BTreeMap<ActorId, Vec<ActorId>>,
}

/// Outcome: who the observer takes the source for.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct Recognition {
    pub known: Option<ActorId>,
    pub mistaken: Option<ActorId>,
}

fn roll(dice: Option<&DiceSource>, key: RollKey) -> u8 {
    dice.map_or(FIXED_ROLL, |d| d.d100(&key))
}

/// s08 3.17 `recognize`: `dist` is the distance to the source, `moment` the moment index.
pub fn recognize(percept: &Percept, dist: f64, fam: &Familiarity, now: Instant, dice: Option<&DiceSource>, moment: u64) -> Recognition {
    let PerceptSource::Actor(src) = percept.src else { return Recognition::default() };
    let ch = percept.channel();
    let base = RollKey::new(("recog", src, ch, percept.level.rank() as u64, moment));
    if let Some(acq) = fam.people.get(&src) {
        let last = acq.last.unwrap_or(now);
        let years = now.since(last).as_ms() as f64 / (MINUTES_PER_YEAR as f64 * 60_000.0);
        let p = chance(percept.level, acq.meets, years, acq.close, dist);
        if p > 0.0 && f64::from(roll(dice, base.sub("known"))) <= math::round_half_even(100.0 * p) {
            return Recognition { known: Some(src), mistaken: None };
        }
    }
    let mut looks: Vec<ActorId> = fam.lookalikes.get(&src).map(|v| v.iter().copied().filter(|x| *x != src && fam.people.contains_key(x)).collect()).unwrap_or_default();
    looks.sort();
    looks.dedup();
    let p_err = mistake_p(percept.level);
    if !looks.is_empty() && p_err > 0.0 && f64::from(roll(dice, base.sub("mistake"))) <= math::round_half_even(100.0 * p_err) {
        looks.sort_by(|a, b| fam.people[b].meets.cmp(&fam.people[a].meets).then(a.cmp(b)));
        let idx = if looks.len() == 1 { 0 } else { usize::from(roll(dice, base.sub("who"))) % looks.len() };
        return Recognition { known: None, mistaken: Some(looks[idx]) };
    }
    Recognition::default()
}
