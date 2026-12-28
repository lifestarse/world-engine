//! Pure rules of the stage (w3): distance bands, the where-view scales, seating, speech budget
//! and truncation, the speech urge, the resolve order, end rules and the day plan.
//! No state, no randomness: every function is a table or a formula with its source.
use crate::config::{SayOverMode, SceneConfig, UrgeWeights};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use we_contracts::scales::{
    CostClass, DayPart, DistBand, EndKind, LightView, PrecipView, SceneKind, SoundKind, SpeechAct,
    SpeechBand, WarmthView, WindView,
};
use we_contracts::scene::{EndRule, SceneSpec};
use we_contracts::simple::IntOrStr;
use we_core::geo::Xy;
use we_core::id::ActorId;

/// Reach of an arm, m (we-space view constant; w3 3.5).
pub const ARM_REACH_M: f64 = 0.7;
/// Conversation distance, m (w3 3.3 `TALK_M`; Hall 1966: personal distance 0.45-1.2 m).
pub const TALK_M: f64 = 1.2;
/// Mean step length, m (w3 3.5: 0.413 x 1.71 m stature, Grieve and Gear 1966) \[unverified\].
pub const STEP_M: f64 = 0.70965;
/// Positions closer than this are the same point (w3 3.3 `INSIDE`).
pub const INSIDE_M: f64 = 1e-3;
/// Shoulder breadth of the reference adult, m (0.259 x 1.71; w3 3.3).
pub const SHOULDER_M: f64 = 0.259 * 1.71;

/// Distance band of a viewer (w3 3.5): Close within reach plus half a shoulder (0.7 + 0.2214 m),
/// then 2, about 5, 10 and 20 steps of 0.70965 m.
pub fn dist_band(d: f64) -> DistBand {
    if !(d > ARM_REACH_M + 0.2214) {
        DistBand::Close
    } else if d <= 2.0 * STEP_M {
        DistBand::TwoSteps
    } else if d <= 3.66 {
        DistBand::FewSteps
    } else if d <= 10.0 * STEP_M {
        DistBand::TenSteps
    } else if d <= 20.0 * STEP_M {
        DistBand::TwentySteps
    } else {
        DistBand::Far
    }
}

/// Cost class of an action from its duration (\[NEW\] mapping onto the contract scale): nothing,
/// up to two minutes, up to an hour, up to a standard day, longer.
pub fn cost_class(minutes: f64) -> CostClass {
    if !(minutes > 0.0) {
        CostClass::Instant
    } else if minutes <= 2.0 {
        CostClass::Moments
    } else if minutes <= 60.0 {
        CostClass::Minutes
    } else if minutes <= 1440.0 {
        CostClass::Hours
    } else {
        CostClass::Days
    }
}

/// Light a person perceives from illuminance, lx (\[NEW\] thresholds, order of magnitude of
/// starlight / full moon 0.3 lx, twilight and interiors up to 50 lx, overcast day 1 000 lx,
/// full daylight 10 000 lx and more; IES Lighting Handbook) \[unverified\].
pub fn light_view(lux: f64) -> LightView {
    if !(lux >= 0.3) {
        LightView::Dark
    } else if lux < 50.0 {
        LightView::Dim
    } else if lux < 1_000.0 {
        LightView::HalfShade
    } else if lux < 10_000.0 {
        LightView::Light
    } else {
        LightView::Bright
    }
}

/// Canopy rule (w3 3.6): light under a canopy share: below 0.2 of the open sky is Dim, below 0.6 HalfShade.
pub fn canopy_light(open: LightView, sky_share: f64) -> LightView {
    if open == LightView::Dark {
        LightView::Dark
    } else if sky_share < 0.2 {
        LightView::Dim
    } else if sky_share < 0.6 {
        LightView::HalfShade.min(open)
    } else {
        open
    }
}

/// Felt warmth of the air, deg C (\[NEW\] bands) \[unverified\].
pub fn warmth_view(air_c: f64) -> WarmthView {
    if air_c < 0.0 {
        WarmthView::Freezing
    } else if air_c < 8.0 {
        WarmthView::Cold
    } else if air_c < 15.0 {
        WarmthView::Cool
    } else if air_c < 22.0 {
        WarmthView::Mild
    } else if air_c < 30.0 {
        WarmthView::Warm
    } else {
        WarmthView::Hot
    }
}

/// Wind by the Beaufort scale: calm below 1.6 m/s (force 0-1), breeze to 8 m/s (force 2-4),
/// wind to 17.2 m/s (force 5-7), gale from force 8.
pub fn wind_view(m_s: f64) -> WindView {
    if !(m_s >= 1.6) {
        WindView::Calm
    } else if m_s < 8.0 {
        WindView::Breeze
    } else if m_s < 17.2 {
        WindView::Wind
    } else {
        WindView::Gale
    }
}

/// Precipitation words (w3 3.7): `pr = snow + rain`; `pr <= 0` none; air at or below 0 C snow;
/// else sleet when `snow / pr >= 0.5`, else rain. Unknown air: snow when any snow fell, else rain
/// when any rain fell. (Physics splits snow from rain by wet bulb, so snow above 0 C happens:
/// hence the air rule.) Non-finite amounts count as none.
pub fn precip_view(snow_mm: f64, rain_mm: f64, air_c: Option<f64>) -> Option<PrecipView> {
    let f = |x: f64| if x.is_finite() { x.max(0.0) } else { 0.0 };
    let (snow, rain) = (f(snow_mm), f(rain_mm));
    let pr = snow + rain;
    if pr <= 0.0 {
        return None;
    }
    match air_c.filter(|a| a.is_finite()) {
        Some(a) if a <= 0.0 => Some(PrecipView::Snow),
        Some(_) if snow / pr >= 0.5 => Some(PrecipView::Sleet),
        Some(_) => Some(PrecipView::Rain),
        None if snow > 0.0 => Some(PrecipView::Snow),
        None => Some(PrecipView::Rain),
    }
}

/// Part of the local day from the local minute (quarters of the day starting at midnight).
pub fn day_part(minute: u32, day_minutes: u32) -> DayPart {
    let q = (u64::from(minute) * 4 / u64::from(day_minutes.max(1))).min(3);
    match q {
        0 => DayPart::Night,
        1 => DayPart::Morning,
        2 => DayPart::Day,
        _ => DayPart::Evening,
    }
}

// ---- seating (w3 3.3) -----------------------------------------------------------------------

/// How two cast members stand to each other at the start.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Standing {
    /// Same side or household: conversation distance.
    Own,
    /// Opposing sides: apart.
    Apart,
    Unknown,
}

/// One cast member to seat.
#[derive(Clone, Debug, PartialEq)]
pub struct Seat {
    pub actor: ActorId,
    /// Side label; None = unaligned.
    pub side: Option<u64>,
    /// A fixed point of the spec wins.
    pub fixed: Option<Xy>,
}

/// Distance between opposing sides at the start, m: half the arena, at most 10 steps and at
/// least two conversation distances (w3 3.3: sides start out of reach and inside detection).
pub fn apart_m(side_m: f64) -> f64 {
    (side_m * 0.5).clamp(2.0 * TALK_M, 10.0 * STEP_M)
}

/// Seats the cast on a square arena of `side_m` (w3 3.3). Fixed points stay (clamped to the
/// arena). The others stand in rows per side: the row of a side is centred, members
/// one conversation distance apart (never closer than a shoulder breadth), rows of different sides
/// `apart_m` from each other along y, unaligned members in the middle row. Order inside a row is by id.
/// Returns position and the facing in compass degrees (towards the arena centre).
pub fn seat(cast: &[Seat], side_m: f64) -> BTreeMap<ActorId, (Xy, f64)> {
    let side_m = if side_m.is_finite() && side_m > 0.0 {
        side_m
    } else {
        10.0
    };
    let c = Xy {
        x: side_m / 2.0,
        y: side_m / 2.0,
    };
    let mut rows: BTreeMap<Option<u64>, Vec<ActorId>> = BTreeMap::new();
    let mut out = BTreeMap::new();
    for s in cast {
        match s.fixed {
            Some(p) => {
                let q = Xy {
                    x: p.x.clamp(0.0, side_m),
                    y: p.y.clamp(0.0, side_m),
                };
                out.insert(s.actor, (q, facing(q, c)));
            }
            None => rows.entry(s.side).or_default().push(s.actor),
        }
    }
    let sides: Vec<Option<u64>> = rows.keys().copied().collect();
    let n_rows = sides.len();
    let gap = apart_m(side_m);
    for (ri, key) in sides.iter().enumerate() {
        let Some(row) = rows.get_mut(key) else {
            continue;
        };
        row.sort();
        let n = row.len();
        // Rows are spread around the centre line.
        let y = c.y + (ri as f64 - (n_rows as f64 - 1.0) / 2.0) * gap;
        let spacing = if n > 1 {
            TALK_M
                .min((side_m - 2.0 * SHOULDER_M) / (n as f64 - 1.0))
                .max(SHOULDER_M)
        } else {
            0.0
        };
        for (i, a) in row.iter().enumerate() {
            let x = c.x + (i as f64 - (n as f64 - 1.0) / 2.0) * spacing;
            let p = Xy {
                x: x.clamp(0.0, side_m),
                y: y.clamp(0.0, side_m),
            };
            let f = if n_rows > 1 {
                facing(p, c)
            } else if n > 1 {
                facing(
                    p,
                    Xy {
                        x: c.x,
                        y: p.y + 1.0,
                    },
                )
            } else {
                0.0
            };
            out.insert(*a, (p, f));
        }
    }
    out
}

/// Radius of a group ring of `n` people, m (w3 3.3): 0 alone, else at least half a conversation
/// distance and wide enough for `n` shoulder breadths on the circle.
pub fn ring_r(n: usize) -> f64 {
    if n <= 1 {
        0.0
    } else {
        (TALK_M / 2.0).max(n as f64 * SHOULDER_M / (2.0 * std::f64::consts::PI))
    }
}

/// Part of a sight range kept when seating, so that the pair stands just inside it (w3 3.3
/// `(1 - INSIDE)`).
pub const SEAT_INSIDE: f64 = 1e-3;

/// Result of the full seating rule.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Seating {
    /// Position and compass facing of every cast member.
    pub at: BTreeMap<ActorId, (Xy, f64)>,
    /// Groups of free members (connected over `Own` pairs), in order of first appearance.
    pub groups: Vec<Vec<ActorId>>,
    /// The legacy diagonal was used (every free pair Unknown).
    pub diagonal: bool,
    /// A detection range was unknown (no light of the place): groups stand across the arena
    /// (gap `seat.lux`).
    pub lux_gap: bool,
}

/// Least centre distance of two seated bodies (w3 8.4 (2)): two body radii, which is one shoulder
/// breadth of the reference body (we-links `geom::body_radius_m`).
pub const SEAT_MIN_M: f64 = SHOULDER_M;

/// Thresholds of near-duplicate lines (`talk.repeat_ratio`, `talk.repeat_head`,
/// `talk.repeat_min_words`; owner defaults 0.8 / 2 / 3 from `sim/stage/repeats.py`).
pub const REPEAT_RATIO: f64 = 0.8;
pub const REPEAT_HEAD: usize = 2;
pub const REPEAT_MIN_WORDS: usize = 3;

/// \[NEW\] [unverified] Mean seconds between the noises one awake neighbour makes that carry
/// through a wall or a door (a step, a voice, a dropped thing): ten minutes.
pub const NOISE_MEAN_S: f64 = 600.0;
/// \[NEW\] [unverified] Precipitation from which rain is heard on a roof or the ground, mm/h
/// (light rain starts at 0.1 mm/h, AMS glossary).
pub const RAIN_HEARD_MM_H: f64 = 0.1;

/// Inputs of the speech urge (\[NEW\], w3 8.3), each 0..1.
#[derive(Copy, Clone, Debug, PartialEq, Default)]
pub struct UrgeIn {
    pub threat: f64,
    pub goal: f64,
    pub rank: f64,
    pub relation: f64,
    pub talkative: f64,
    pub breath_pain: f64,
    pub exposure: f64,
    /// Own utterances in a row to the same addressee just before this one (ping-pong damping,
    /// w3 8.3: weighted by the count).
    pub ping_pong: u32,
}

// ---- end rules (w3 3.17) ------------------------------------------------------------------------

/// What the end rules read after a moment.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct EndFacts {
    /// Moments resolved so far.
    pub moments: u32,
    /// 1 while the lead (the first Lead role, else the first cast role) is present, else 0.
    pub leads_present: u32,
    pub present: u32,
    /// Consecutive moments without any move but waiting.
    pub idle: u32,
    /// Seconds since the start.
    pub seconds: f64,
    /// Codes of the events of the scene so far.
    pub codes: Vec<String>,
    /// A fight was opened and is over, with its reason.
    pub fight_end: Option<EndKind>,
    /// The objective of the scene is reached (water: nobody in water any more; chase: the quarry
    /// caught or lost).
    pub objective_done: bool,
    /// Codes of the reached objectives (`ashore`, `caught`, `lost`), matched by a rule arg.
    pub objectives: Vec<String>,
    /// One side stopped acting (all down, bound, fled or surrendered).
    pub side_stopped: bool,
    /// Ids of the sides that stopped, matched by a rule arg.
    pub stopped_sides: Vec<u64>,
    /// Person ids still present (rule `left` with an arg).
    pub present_persons: Vec<u64>,
}

// ---- the day plan (w3 3.19) -------------------------------------------------------------------

/// A block of a person's day.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BlockKind {
    Sleep,
    Road,
    Work,
    Home,
    Meal,
    Rest,
    Other,
}

/// A planned scene of a day.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PlannedScene {
    /// `d<day>:<i:02>:<kind>`.
    pub key: String,
    pub kind: BlockKind,
    pub start_min: u32,
    pub minutes: u32,
    pub step_min: u32,
    pub max_moments: u32,
}

/// Sampling step of the life agent's schedule for the day plan, local minutes (\[NEW\]).
pub const SCHEDULE_STEP_MIN: u32 = 10;

/// Hours of sleep in a standard day (\[NEW\] \[unverified\]: the usual adult 8 h).
pub const SLEEP_STD_MIN: u32 = 480;
/// Minutes from waking to leaving for work (\[NEW\] \[unverified\]).
pub const MORNING_STD_MIN: u32 = 60;
/// Wake-up on a free day, standard minute (\[NEW\] \[unverified\]: 07:00).
pub const FREE_WAKE_STD: u32 = 420;

#[cfg(test)]
mod tests;

mod seating;
pub use seating::*;

mod speech_and_timing;
pub use speech_and_timing::*;

mod day_plan;
pub use day_plan::*;

mod scene_ends;
pub use scene_ends::*;
