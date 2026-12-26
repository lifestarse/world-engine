//! \[NEW\] Glue the spec places around the pure functions (s08 3.8, 3.10, 3.11, 3.20): gesture
//! delivery, scene-end rumor passing from the "heard in words" graph, and the `Minds` container.
//! Everything here is deterministic: keyed streams, BTreeMap/BTreeSet iteration, no system time.

use crate::config::{KnowledgeConfig, RumorConfig};
use crate::error::{KResult, KnowledgeError, PResult};
use crate::events::RumorPassed;
use crate::knowledge::ledger::Ledger;
use crate::knowledge::refs::PersonRef;
use crate::knowledge::rumor::{meet, Meeting};
use crate::knowledge::telling::Tie;
use crate::knowledge::upkeep::{TickReport, Upkeep};
use crate::senses::bearing::{bearing, in_cone, relative_deg};
use crate::senses::core::{heard_ids, SenseCtx};
use crate::senses::light::{gesture_seen_in, lux_at, smoke_contrast, visibility_contrast, GestureSize, WATER_SIGHT_M};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use we_contracts::perception::{sort_percepts, Observer, Percept, PerceptSource, Pos3, WhatKey};
use we_contracts::scales::{HearLevel, Medium, PerceptFlag, PerceptLevel, SightLevel};
use we_core::id::{ActorId, WorldSeed};
use we_core::math;
use we_core::rng::Stream;
use we_core::time::Instant;

// ---------------------------------------------------------------------------------------------
// s08 3.10 gesture glue

/// A gesture made in one moment.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GestureMade {
    pub by: ActorId,
    pub pos: Pos3,
    pub moment: u64,
    pub size: GestureSize,
    /// The gesture key (`gesture.wave`, `gesture.point`).
    pub gesture: WhatKey,
    /// Optional conventional meaning (`meaning.come_here`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub meaning: Option<WhatKey>,
}

/// Gestures waiting for delivery. s08 3.10: a gesture made in moment m is delivered in moment m+1
/// as a sight percept (level Figure, flag Moving, what = [gesture, optional meaning]) to each observer
/// who sees it; once.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct GestureBoard {
    pub pending: Vec<GestureMade>,
}

impl GestureBoard {
    pub fn make(&mut self, g: GestureMade) {
        self.pending.push(g);
    }

    /// Deliver every gesture made in `moment - 1` (and drop gestures older than that, which were
    /// either delivered already or missed their moment). Gestures of later moments stay pending.
    /// Sight follows the core sight percept: no sight, a sight-blocking barrier, outside the cone or
    /// past the water edge -> unseen; light is the scene light at the gesture (with lamps) times the
    /// observer's `lux_factor`; contrast is smoke x fog/haze.
    pub fn deliver(&mut self, moment: u64, observers: &[Observer], lights: &[(Pos3, f64)], ctx: &SenseCtx<'_>) -> PResult<BTreeMap<ActorId, Vec<Percept>>> {
        let due: Vec<GestureMade> = self.pending.iter().filter(|g| g.moment + 1 == moment).cloned().collect();
        self.pending.retain(|g| g.moment + 1 > moment);
        let mut obs: Vec<&Observer> = observers.iter().collect();
        obs.sort_by_key(|o| o.id);
        let vis = ctx.visibility_m();
        let mut out: BTreeMap<ActorId, Vec<Percept>> = BTreeMap::new();
        for o in obs {
            let mut got = Vec::new();
            for g in &due {
                if g.by == o.id || o.senses.sight <= 0.0 {
                    continue;
                }
                let d = ctx.geo.dist(o.pos, g.pos);
                let barrier = ctx.geo.barrier(o.pos, g.pos).or_else(|| ctx.field.barrier(o.pos, g.pos));
                let blocked = barrier.as_ref().is_some_and(|b| b.sight_blocked);
                let rel = relative_deg(ctx.geo, o.pos, o.facing, g.pos);
                let cone = in_cone(rel, o.senses.cone_deg);
                let water = (o.medium == Medium::Water || o.senses.medium == Medium::Water) && d > WATER_SIGHT_M;
                let lux = lux_at(g.pos, ctx.env.lux, lights) * o.senses.lux_factor;
                let contrast = smoke_contrast(ctx.field.smoke_g_m3(g.pos.xy(), o.pos.xy()), d) * visibility_contrast(d, vis);
                if water || !gesture_seen_in(d, g.size, lux, contrast, o.senses.sight, blocked, cone) {
                    continue;
                }
                let mut what = vec![g.gesture.clone()];
                what.extend(g.meaning.clone());
                let b = bearing(ctx.geo, o.pos, o.facing, g.pos, barrier.as_ref(), Some(ctx.cfg.near_m)).key();
                got.push(Percept {
                    src: PerceptSource::Actor(g.by),
                    level: PerceptLevel::Sight(SightLevel::Figure),
                    bearing: b,
                    what,
                    traits: Vec::new(),
                    flags: vec![PerceptFlag::Moving],
                    strength: math::round_to(crate::senses::light::sight_strength(d, g.size.metres(), lux, contrast, o.senses.sight), 3),
                    dist_m: Some(math::round_to(d, 3)),
                    place: None,
                });
            }
            if !got.is_empty() {
                sort_percepts(&mut got);
                out.insert(o.id, got);
            }
        }
        Ok(out)
    }
}

// ---------------------------------------------------------------------------------------------
// s08 3.8 / 3.11 rumor glue

/// The "heard in words" graph of a scene: speaker -> hearers at Words or better, from the
/// per-utterance `who_hears` levels.
pub fn heard_in_words(levels: &[(ActorId, BTreeMap<ActorId, HearLevel>)]) -> BTreeMap<ActorId, BTreeSet<ActorId>> {
    let mut g: BTreeMap<ActorId, BTreeSet<ActorId>> = BTreeMap::new();
    for (speaker, lv) in levels {
        for h in heard_ids(lv, HearLevel::Words) {
            if h != *speaker {
                g.entry(*speaker).or_default().insert(h);
            }
        }
    }
    g
}

/// Glue seed "<world_seed>:rumor:<scene_key>:<minute>" as a keyed stream.
pub fn rumor_stream(world: WorldSeed, scene_key: &str, minute: i64) -> Stream {
    Stream::root(world).sub("rumor").sub(scene_key).sub(minute)
}

/// What the glue knows about one (teller, hearer) pair. Missing ties are neutral.
#[derive(Clone, Debug, PartialEq)]
pub struct PairInfo {
    /// How the hearer knows the teller.
    pub teller_ref: PersonRef,
    /// How the teller knows the hearer.
    pub hearer_ref: PersonRef,
    pub tie_ab: Option<Tie>,
    pub tie_ba: Option<Tie>,
    pub talk_share: Option<f64>,
    pub hearer_salience: Option<f64>,
}

/// s08 3.8 glue `scene_end`: one `meet` per (teller A, hearer B) pair where B heard A's words,
/// pairs in (A, B) order, all with the stream `rumor_stream(world, scene_key, now.minute)`.
/// `pair` returns None to skip a pair (e.g. a hearer that cannot refer to the teller). A dead
/// hearer passes nothing; other errors stop the pass. Returns one `RumorPassed` per pair that
/// passed at least one fact.
pub fn scene_end(l: &mut Ledger, heard: &BTreeMap<ActorId, BTreeSet<ActorId>>, world: WorldSeed, scene_key: &str, now: Instant, cfg: &RumorConfig, pair: &mut dyn FnMut(ActorId, ActorId) -> Option<PairInfo>) -> KResult<Vec<RumorPassed>> {
    let rng = rumor_stream(world, scene_key, now.minute().0);
    let mut out = Vec::new();
    for (a, hearers) in heard {
        for b in hearers {
            if a == b {
                continue;
            }
            let Some(p) = pair(*a, *b) else { continue };
            let m = Meeting { teller: *a, hearer: *b, teller_ref: p.teller_ref.clone(), hearer_ref: p.hearer_ref.clone(), tie_ab: p.tie_ab.as_ref(), tie_ba: p.tie_ba.as_ref(), talk_share: p.talk_share, hearer_salience: p.hearer_salience };
            match meet(l, &m, now, rng, cfg) {
                Ok(facts) if !facts.is_empty() => out.push(RumorPassed { from: *a, to: *b, facts }),
                Ok(_) | Err(KnowledgeError::Dead) => {}
                Err(e) => return Err(e),
            }
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------------------------------------
// s08 3.20 Minds

/// s08 3.20 `Minds`: one shared ledger keyed by actor, or one ledger per actor created lazily with
/// seed "<world_seed>:<actor>" (here the keyed stream root(world).sub("minds").sub(actor)).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Minds {
    Shared(Ledger),
    PerActor { world: WorldSeed, cfg: KnowledgeConfig, ledgers: BTreeMap<ActorId, Ledger> },
}

impl Minds {
    pub fn shared(world: WorldSeed, cfg: KnowledgeConfig) -> Minds {
        Minds::Shared(Ledger::with_config(world, cfg))
    }
    pub fn per_actor(world: WorldSeed, cfg: KnowledgeConfig) -> Minds {
        Minds::PerActor { world, cfg, ledgers: BTreeMap::new() }
    }
    /// The ledger seed of one actor in per-actor mode.
    pub fn actor_seed(world: WorldSeed, a: ActorId) -> WorldSeed {
        WorldSeed(Stream::root(world).sub("minds").u64(a))
    }
    /// The ledger holding `a` (created lazily in per-actor mode).
    pub fn ledger_mut(&mut self, a: ActorId) -> &mut Ledger {
        match self {
            Minds::Shared(l) => l,
            Minds::PerActor { world, cfg, ledgers } => {
                let (w, c) = (*world, cfg.clone());
                ledgers.entry(a).or_insert_with(|| Ledger::with_config(Minds::actor_seed(w, a), c))
            }
        }
    }
    /// The ledger holding `a`, without creating one (None in per-actor mode for an unseen actor).
    pub fn ledger(&self, a: ActorId) -> Option<&Ledger> {
        match self {
            Minds::Shared(l) => Some(l),
            Minds::PerActor { ledgers, .. } => ledgers.get(&a),
        }
    }
    /// Number of distinct ledgers.
    pub fn len(&self) -> usize {
        match self {
            Minds::Shared(_) => 1,
            Minds::PerActor { ledgers, .. } => ledgers.len(),
        }
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    /// s08 3.20 `tick`: one forget pass per day over each distinct ledger (in actor order).
    pub fn daily_tick(&mut self, up: &mut Upkeep, now: Instant, day_min: Option<i64>) -> TickReport {
        match self {
            Minds::Shared(l) => up.daily_tick(&mut [l], now, day_min),
            Minds::PerActor { ledgers, .. } => {
                let mut v: Vec<&mut Ledger> = ledgers.values_mut().collect();
                let mut r = up.daily_tick(&mut v, now, day_min);
                r.gone.sort();
                r
            }
        }
    }
}
