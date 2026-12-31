//! Mood, stress and event memory (s07 3.3; Py mind/mood.py).
//!
//! Mood is PAD (Mehrabian 1996) with two axes, P pleasure and A arousal, in -1000..=1000; dominance is not
//! modelled. Values are lazy: only an anchor is stored and reading never changes state (s07 8.9). Stress is
//! a decaying accumulator (Lazarus & Folkman 1984 as the appraisal scheme). Emotions are OCC (Ortony,
//! Clore & Collins 1988) mapped to PAD by the ALMA table (Gebhard 2005) [UNVERIFIED].

use crate::config::MoodConfig;
use crate::error::{MindError, MindResult};
use crate::mind::nature::Nature;
use crate::mind::traits::Factor;
use serde::{Deserialize, Serialize};
use we_contracts::keys::VerbKey;
use we_contracts::world::MindCard;
use we_core::id::PersonId;
use we_core::math;

/// AXIS = 1000.
pub const AXIS: i16 = 1000;
/// STRESS_MAX = 1000.
pub const STRESS_MAX: i16 = 1000;
/// \[A\] The mood a mean nature comes back to: a little pleased, at rest. One spread of it is as much.
const TEMPER_P: f64 = 100.0;
const TEMPER_STEP: f64 = 100.0;

/// \[NEW\] \[unverified\] Pleasure of a memory that makes one point of feeling for the person it is about.
pub const FEELING_STEP: f64 = 20.0;
/// \[NEW\] \[unverified\] The most that memories make of a feeling, for or against.
pub const FEELING_MAX: f64 = 30.0;
/// \[NEW\] \[unverified\] Memories of a person that come to mind at once.
const FEELING_EVENTS: usize = 8;

/// Stored mood anchor: value at minute `m`.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MoodAnchor {
    pub m: i64,
    pub p: i16,
    pub a: i16,
}

/// Stored stress anchor.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StressAnchor {
    pub m: i64,
    pub v: i16,
}

/// Temperament: the mood baseline, read off the nature, not stored.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Temper {
    pub p: i16,
    pub a: i16,
}

/// The mood a nature comes back to (Mehrabian 1996: who seeks others, yields and does not fret is pleased; who frets is
/// stirred).
pub fn temper(n: &Nature) -> Temper {
    let [o, _, e, a, w] = Factor::ALL.map(|f| n.factor(f));
    let of = |z: f64| math::round_half_even(z * TEMPER_STEP);
    Temper {
        p: clamp_axis((TEMPER_P + of(0.21 * e + 0.59 * a - 0.19 * w)) as i64),
        a: clamp_axis(of(0.15 * o + 0.30 * a + 0.57 * w) as i64),
    }
}

/// `base + round((v - base) * 0.5^(minutes / half))`; unchanged when minutes <= 0 or v == base.
pub fn decay(v: i64, base: i64, minutes: i64, half: f64) -> i64 {
    if minutes <= 0 || v == base || !(half > 0.0) {
        return v;
    }
    base + math::round_half_even((v - base) as f64 * math::powf(0.5, minutes as f64 / half)) as i64
}

fn clamp_axis(x: i64) -> i16 {
    x.clamp(-i64::from(AXIS), i64::from(AXIS)) as i16
}

/// Mood at `now` (pure).
pub fn mood_at(anchor: &MoodAnchor, t: Temper, now: i64, cfg: &MoodConfig) -> (i16, i16) {
    let dt = now - anchor.m;
    (
        clamp_axis(decay(
            i64::from(anchor.p),
            i64::from(t.p),
            dt,
            cfg.mood_half_min,
        )),
        clamp_axis(decay(
            i64::from(anchor.a),
            i64::from(t.a),
            dt,
            cfg.mood_half_min,
        )),
    )
}

/// New anchor after a shift at `now`.
pub fn shift(
    anchor: &MoodAnchor,
    t: Temper,
    now: i64,
    dp: i32,
    da: i32,
    cfg: &MoodConfig,
) -> MoodAnchor {
    let (p, a) = mood_at(anchor, t, now, cfg);
    MoodAnchor {
        m: now,
        p: clamp_axis(i64::from(p) + i64::from(dp)),
        a: clamp_axis(i64::from(a) + i64::from(da)),
    }
}

/// Stress at `now` (half-life 1440 min toward 0).
pub fn stress_at(s: &StressAnchor, now: i64, cfg: &MoodConfig) -> i16 {
    decay(i64::from(s.v), 0, now - s.m, cfg.stress_half_min).clamp(0, i64::from(STRESS_MAX)) as i16
}

/// New stress anchor after adding `dv` at `now`.
pub fn stress_add(s: &StressAnchor, now: i64, dv: i32, cfg: &MoodConfig) -> StressAnchor {
    StressAnchor {
        m: now,
        v: (i64::from(stress_at(s, now, cfg)) + i64::from(dv)).clamp(0, i64::from(STRESS_MAX))
            as i16,
    }
}

/// OCC emotion, 17 kinds.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Emotion {
    Joy,
    Distress,
    Hope,
    Fear,
    Satisfaction,
    Disappointment,
    Relief,
    Pride,
    Shame,
    Admiration,
    Reproach,
    Gratitude,
    Anger,
    Remorse,
    Liking,
    Disliking,
    Pity,
}

impl Emotion {
    pub const ALL: [Emotion; 17] = [
        Emotion::Joy,
        Emotion::Distress,
        Emotion::Hope,
        Emotion::Fear,
        Emotion::Satisfaction,
        Emotion::Disappointment,
        Emotion::Relief,
        Emotion::Pride,
        Emotion::Shame,
        Emotion::Admiration,
        Emotion::Reproach,
        Emotion::Gratitude,
        Emotion::Anger,
        Emotion::Remorse,
        Emotion::Liking,
        Emotion::Disliking,
        Emotion::Pity,
    ];
    /// (P, A) in milli-units (ALMA, Gebhard 2005) [UNVERIFIED]. Integer storage removes float
    /// representation edge cases such as 0.59 * 50 = 29.4999.. (fixes s07 7.8).
    pub fn pad_milli(self) -> (i64, i64) {
        match self {
            Emotion::Joy => (400, 200),
            Emotion::Distress => (-400, -200),
            Emotion::Hope => (200, 200),
            Emotion::Fear => (-640, 600),
            Emotion::Satisfaction => (300, -200),
            Emotion::Disappointment => (-300, 100),
            Emotion::Relief => (200, -300),
            Emotion::Pride => (400, 300),
            Emotion::Shame => (-300, 100),
            Emotion::Admiration => (500, 300),
            Emotion::Reproach => (-300, -100),
            Emotion::Gratitude => (400, 200),
            Emotion::Anger => (-510, 590),
            Emotion::Remorse => (-300, 100),
            Emotion::Liking => (400, 160),
            Emotion::Disliking => (-400, 200),
            Emotion::Pity => (-400, -200),
        }
    }
    /// Parse a snake_case key.
    pub fn from_key(s: &str) -> MindResult<Emotion> {
        serde_json::from_value(serde_json::Value::String(s.to_string())).map_err(|_| {
            MindError::UnknownKey {
                scale: "Emotion",
                key: s.to_string(),
            }
        })
    }
}

/// Mood and stress deltas of an appraised event.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Appraisal {
    pub dp: i16,
    pub da: i16,
    pub stress: i16,
}

/// Appraisal of an emotion of strength 1..=10: dp = round(P * 50 * strength), da likewise,
/// stress = max(0, -dp) // 2.
pub fn appraise(e: Emotion, strength: u8, cfg: &MoodConfig) -> MindResult<Appraisal> {
    if !(1..=10).contains(&strength) {
        return Err(MindError::BadStrength(strength));
    }
    let (p, a) = e.pad_milli();
    let s = i64::from(strength) * cfg.pad_scale;
    let dp = math::div_half_even_signed(p * s, 1000);
    let da = math::div_half_even_signed(a * s, 1000);
    let stress = (-dp).max(0).div_euclid(cfg.stress_per_pain.max(1));
    Ok(Appraisal {
        dp: dp as i16,
        da: da as i16,
        stress: stress as i16,
    })
}

/// One remembered event.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryEvent {
    pub m: i64,
    /// What happened (verb or event kind).
    pub kind: VerbKey,
    /// The other party.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub who: Option<PersonId>,
    /// 1..=10.
    pub weight: u8,
    /// Change of pleasure asked for, with its sign: the weight has none.
    pub dp: i16,
}

/// weight = clamp(1 + (|dp| + |da| + |ds|) // 40, 1, 10).
pub fn weight(dp: i32, da: i32, ds: i32, cfg: &MoodConfig) -> u8 {
    let sum =
        i64::from(dp.unsigned_abs()) + i64::from(da.unsigned_abs()) + i64::from(ds.unsigned_abs());
    (1 + sum / cfg.weight_step.max(1)).clamp(1, 10) as u8
}

/// rank = RECENCY ^ (max(0, now - m) / 60) + weight / 10 (Park et al. 2023) [UNVERIFIED].
pub fn rank(e: &MemoryEvent, now: i64, cfg: &MoodConfig) -> f64 {
    math::powf(cfg.recency, (now - e.m).max(0) as f64 / 60.0) + f64::from(e.weight) / 10.0
}

/// Insert keeping events sorted by m, then drop the lowest-ranked while over what a mind of this card keeps where a man
/// keeps `cfg.events_max` (argmin by (rank, m, index)).
pub fn remember(
    events: &mut Vec<MemoryEvent>,
    e: MemoryEvent,
    now: i64,
    card: &MindCard,
    cfg: &MoodConfig,
) {
    let most = math::round(cfg.events_max as f64 * card.keeps()).max(1.0) as usize;
    let pos = events.partition_point(|x| x.m <= e.m);
    events.insert(pos, e);
    while events.len() > most {
        let mut worst = 0usize;
        for i in 1..events.len() {
            let (ri, rw) = (rank(&events[i], now, cfg), rank(&events[worst], now, cfg));
            if ri < rw || (ri == rw && events[i].m < events[worst].m) {
                worst = i;
            }
        }
        events.remove(worst);
    }
}

/// Top k events by (-rank, -m, index).
pub fn recall(events: &[MemoryEvent], now: i64, k: usize, cfg: &MoodConfig) -> Vec<MemoryEvent> {
    let top = foremost(events.iter().collect(), now, k, cfg);
    top.into_iter().cloned().collect()
}

/// `recall` without the copies.
fn foremost<'a>(
    events: Vec<&'a MemoryEvent>,
    now: i64,
    k: usize,
    cfg: &MoodConfig,
) -> Vec<&'a MemoryEvent> {
    let mut ranked: Vec<(f64, &MemoryEvent)> =
        events.into_iter().map(|e| (rank(e, now, cfg), e)).collect();
    // The sort is stable: of equals the first stays first.
    ranked.sort_by(|a, b| b.0.total_cmp(&a.0).then(b.1.m.cmp(&a.1.m)));
    ranked.into_iter().take(k).map(|(_, e)| e).collect()
}

/// \[NEW\] What the memories of `who` make him feel for `who` now, -30..=30: pleasant ones draw, unpleasant ones repel, and
/// both fade as they grow old.
pub fn feeling_for(events: &[MemoryEvent], who: PersonId, now: i64, cfg: &MoodConfig) -> i16 {
    let of_him: Vec<&MemoryEvent> = events
        .iter()
        .filter(|e| e.who == Some(who) && e.m <= now)
        .collect();
    let sum: f64 = foremost(of_him, now, FEELING_EVENTS, cfg)
        .into_iter()
        .map(|e| {
            f64::from(e.dp) / FEELING_STEP * math::powf(cfg.recency, (now - e.m) as f64 / 60.0)
        })
        .sum();
    math::round_half_even(sum.clamp(-FEELING_MAX, FEELING_MAX)) as i16
}

#[cfg(test)]
mod tests {
    use super::*;

    fn c() -> MoodConfig {
        MoodConfig::default()
    }

    #[test]
    fn decay_values() {
        assert_eq!(decay(500, 0, 480, 480.0), 250);
        assert_eq!(decay(500, 100, 960, 480.0), 200);
        assert_eq!(decay(-300, 0, 0, 60.0), -300);
    }

    #[test]
    fn shift_spec() {
        let t = Temper { p: 0, a: 0 };
        let a0 = MoodAnchor { m: 0, p: 900, a: 0 };
        let a1 = shift(&a0, t, 0, 500, -50, &c());
        assert_eq!(
            a1,
            MoodAnchor {
                m: 0,
                p: 1000,
                a: -50
            }
        );
        let a2 = shift(&a1, t, 480, -100, 0, &c());
        assert_eq!(
            a2,
            MoodAnchor {
                m: 480,
                p: 400,
                a: -25
            }
        );
        let before = a2;
        for _ in 0..50 {
            let _ = mood_at(&a2, t, 1000, &c());
        }
        assert_eq!(a2, before);
    }

    #[test]
    fn temper_ranges() {
        let of = |i| {
            let who = Nature::born(we_core::id::WorldSeed(1), PersonId(i), None, 0, [None; 2]);
            i32::from(temper(&who).p)
        };
        let mean = (0..400).map(of).sum::<i32>() / 400;
        assert!((85..=115).contains(&mean), "{mean}");
    }

    #[test]
    fn stress_spec() {
        let s0 = StressAnchor { m: 0, v: 0 };
        let s = stress_add(&s0, 0, 800, &c());
        assert_eq!(stress_at(&s, 1440, &c()), 400);
        assert_eq!(stress_add(&s0, 0, 5000, &c()).v, 1000);
        assert_eq!(stress_add(&s, 0, -5000, &c()).v, 0);
    }

    #[test]
    fn appraise_spec() {
        assert_eq!(
            appraise(Emotion::Joy, 5, &c()).unwrap(),
            Appraisal {
                dp: 100,
                da: 50,
                stress: 0
            }
        );
        assert_eq!(
            appraise(Emotion::Fear, 10, &c()).unwrap(),
            Appraisal {
                dp: -320,
                da: 300,
                stress: 160
            }
        );
        assert!(appraise(Emotion::Joy, 11, &c()).is_err());
        assert!(appraise(Emotion::Joy, 0, &c()).is_err());
        assert!(Emotion::from_key("bliss").is_err());
        assert_eq!(Emotion::from_key("anger").unwrap(), Emotion::Anger);
        // anger 0.59 * 50 * 1 = 29.5 exactly in integers: half-even gives 30 (float gave 29).
        assert_eq!(appraise(Emotion::Anger, 1, &c()).unwrap().da, 30);
        let t = Temper { p: 0, a: 0 };
        let d = appraise(Emotion::Distress, 10, &c()).unwrap();
        let a = shift(
            &MoodAnchor { m: 0, p: 0, a: 0 },
            t,
            0,
            d.dp.into(),
            d.da.into(),
            &c(),
        );
        let a = shift(&a, t, 0, d.dp.into(), d.da.into(), &c());
        assert!(a.p < crate::agency::choose::SAD);
    }

    fn ev(m: i64, w: u8) -> MemoryEvent {
        MemoryEvent {
            m,
            kind: VerbKey::new("talk").expect("static key"),
            who: None,
            weight: w,
            dp: 0,
        }
    }

    #[test]
    fn an_unpleasant_memory_counts_and_fades() {
        let with = |dp: i16| {
            [MemoryEvent {
                who: Some(PersonId(2)),
                dp,
                ..ev(0, 6)
            }]
        };
        let of =
            |evs: &[MemoryEvent], who: u64, now: i64| feeling_for(evs, PersonId(who), now, &c());
        let bad = with(-200);
        assert_eq!(
            (of(&bad, 2, 0), of(&bad, 2, 1440), of(&bad, 2, 30 * 1440)),
            (-10, -9, 0)
        );
        assert_eq!(of(&with(200), 2, 0), 10);
        assert_eq!(of(&bad, 3, 0), 0, "a memory of somebody else");
        assert_eq!(of(&bad, 2, -1), 0, "not yet lived through");
        assert_eq!(of(&with(-1000), 2, 0), -30, "bounded");
    }

    #[test]
    fn memory_spec() {
        assert_eq!(weight(0, 0, 0, &c()), 1);
        assert_eq!(weight(1000, 1000, 1000, &c()), 10);
        let mut evs: Vec<MemoryEvent> = (0..32).map(|m| ev(m, 1)).collect();
        let mut few = evs.clone();
        let small = MindCard {
            quotient: 3.0,
            ..MindCard::default()
        };
        remember(&mut few, ev(50, 9), 100, &small, &c());
        assert_eq!(few.len(), 22, "a smaller brain keeps less");
        remember(&mut evs, ev(50, 9), 100, &MindCard::default(), &c());
        assert_eq!(evs.len(), 32);
        assert!(evs.iter().all(|e| e.m != 0));
        assert_eq!(recall(&evs, 100, 1, &c())[0].weight, 9);
        assert!(evs.windows(2).all(|w| w[0].m <= w[1].m));
        let evs = vec![ev(0, 5), ev(6000, 5)];
        let r = recall(&evs, 6000, 5, &c());
        assert_eq!(r.iter().map(|e| e.m).collect::<Vec<_>>(), vec![6000, 0]);
    }
}
