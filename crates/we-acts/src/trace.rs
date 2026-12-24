//! Traces (s11 3.11): footprints, ash, stains, holes with environment-dependent lifetimes.

use crate::catalog::FamilyId;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use we_contracts::effect::TraceKind;
use we_contracts::keys::{ActorId, PlaceId, TraceKey};
use we_contracts::scales::Channel;
use we_contracts::simple::SimpleValue;
use we_core::time::{Instant, Span};

/// Environment of a trace when it is left.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct TraceEnv {
    pub indoors: bool,
    pub rain: bool,
    pub wind: bool,
}

/// Indoor traces last this many times longer.
pub const INDOOR_FACTOR: i64 = 4;
/// Rain washes footprints, smells, ash and stains to a tenth of their life.
pub const RAIN_DIVISOR: i64 = 10;
/// Wind leaves smells, ash and shavings three tenths of their life.
pub const WIND_NUM: i64 = 3;
pub const WIND_DEN: i64 = 10;

/// Base lifetime of a trace kind (order of magnitude, \[unverified\]): footprint 6 h, stain 7 d, ash 3 d,
/// shavings 14 d, debris 30 d, dug 60 d, hole 90 d, planted 120 d, smell 2 h; other kinds 1 h.
/// Blood is a stain. \[NEW\]
pub fn base_life(kind: TraceKind) -> Span {
    match kind {
        TraceKind::Footprint => Span::hours(6),
        TraceKind::Stain | TraceKind::Blood => Span::std_days(7),
        TraceKind::Ash => Span::std_days(3),
        TraceKind::Shavings => Span::std_days(14),
        TraceKind::Debris => Span::std_days(30),
        TraceKind::Dug => Span::std_days(60),
        TraceKind::Hole => Span::std_days(90),
        TraceKind::Planted => Span::std_days(120),
        TraceKind::Smell => Span::hours(2),
        TraceKind::Other => Span::hours(1),
    }
}

/// The sense that finds a trace whose maker gives none (s11 3.11): a smell is smelled, everything else is
/// seen. A family trace carries the sense of its own trace table instead ('TraceRec.channel').
pub fn channel_of(kind: TraceKind) -> Channel {
    if kind == TraceKind::Smell {
        Channel::Smell
    } else {
        Channel::Sight
    }
}

fn washed(kind: TraceKind) -> bool {
    matches!(kind, TraceKind::Footprint | TraceKind::Smell | TraceKind::Ash | TraceKind::Stain | TraceKind::Blood)
}
fn blown(kind: TraceKind) -> bool {
    matches!(kind, TraceKind::Smell | TraceKind::Ash | TraceKind::Shavings)
}

/// Lifetime of a trace: base x 4 indoors (rain and wind ignored), else base x 0.1 in rain for washable
/// kinds and x 0.3 in wind for light kinds.
pub fn life_of(kind: TraceKind, env: TraceEnv) -> Span {
    let mut ms = base_life(kind).as_ms();
    if env.indoors {
        return Span::ms(ms * INDOOR_FACTOR);
    }
    if env.rain && washed(kind) {
        ms /= RAIN_DIVISOR;
    }
    if env.wind && blown(kind) {
        ms = ms * WIND_NUM / WIND_DEN;
    }
    Span::ms(ms)
}

/// One trace at a place.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TraceRec {
    pub kind: TraceKind,
    /// The exact trace key (a family key, or the kind's own key for a core trace).
    pub key: TraceKey,
    /// The sense that finds it; the coarse kind does not tell it (vomit is 'Other' and is smelled).
    pub channel: Channel,
    pub by: ActorId,
    pub at: Instant,
    /// None = permanent (family traces).
    pub life: Option<Span>,
    pub family: FamilyId,
    /// Family fields; they sit beside the core fields and cannot override them.
    #[serde(default, skip_serializing_if = "SimpleValue::is_null")]
    pub extra: SimpleValue,
}

impl TraceRec {
    /// Freshness 1..0 at 'now'; None when not yet left or gone.
    pub fn fresh(&self, now: Instant) -> Option<f64> {
        let age = now.since(self.at).as_ms();
        if age < 0 {
            return None;
        }
        match self.life {
            None => Some(1.0),
            Some(l) if age < l.as_ms() => Some(1.0 - age as f64 / l.as_ms() as f64),
            Some(_) => None,
        }
    }
}

/// A trace as an observer may find it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TraceSeen {
    pub kind: TraceKind,
    /// What exactly lies there ("lock_scratches"), for perception to render.
    pub key: TraceKey,
    pub channel: Channel,
    pub fresh: f64,
}

/// All traces, by place, in insertion order per place.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct TraceStore {
    pub by_place: BTreeMap<PlaceId, Vec<TraceRec>>,
}

impl TraceStore {
    /// Leave a trace. 'life' None = the lifetime of the kind in this environment; Some(None) = permanent.
    #[allow(clippy::too_many_arguments)]
    pub fn add(&mut self, place: PlaceId, kind: TraceKind, key: TraceKey, channel: Channel, by: ActorId, at: Instant, env: TraceEnv, family: FamilyId, life: Option<Option<Span>>, extra: SimpleValue) {
        let life = match life {
            Some(l) => l.map(|s| if s.is_negative() { Span::ZERO } else { s }),
            None => Some(life_of(kind, env)),
        };
        self.by_place.entry(place).or_default().push(TraceRec { kind, key, channel, by, at, life, family, extra });
    }
    /// Drop expired traces and empty places. Traces dated in the future are kept (they are not yet
    /// present, PY-BUG-13 made explicit).
    pub fn decay(&mut self, now: Instant) {
        for list in self.by_place.values_mut() {
            list.retain(|t| t.at > now || t.fresh(now).is_some());
        }
        self.by_place.retain(|_, l| !l.is_empty());
    }
    /// Full records alive at a place with their freshness, insertion order; optionally one family only.
    pub fn alive(&self, place: PlaceId, now: Instant, family: Option<&FamilyId>) -> Vec<(TraceRec, f64)> {
        self.by_place
            .get(&place)
            .map(|l| l.iter().filter(|t| family.is_none_or(|f| &t.family == f)).filter_map(|t| t.fresh(now).map(|f| (t.clone(), f))).collect())
            .unwrap_or_default()
    }
    /// (kind, exact key, channel, freshness) of the traces present at a place.
    pub fn present(&self, place: PlaceId, now: Instant) -> Vec<TraceSeen> {
        self.by_place
            .get(&place)
            .map(|l| l.iter().filter_map(|t| t.fresh(now).map(|fresh| TraceSeen { kind: t.kind, key: t.key.clone(), channel: t.channel, fresh })).collect())
            .unwrap_or_default()
    }
    pub fn len(&self) -> usize {
        self.by_place.values().map(Vec::len).sum()
    }
    pub fn is_empty(&self) -> bool {
        self.by_place.is_empty()
    }
}
