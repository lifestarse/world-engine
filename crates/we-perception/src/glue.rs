//! \[NEW\] Glue the spec places around the pure functions (s08 3.8, 3.11, 3.20): scene-end
//! rumor passing from the "heard in words" graph, and the `Minds` container.
//! Everything here is deterministic: keyed streams, BTreeMap/BTreeSet iteration, no system time.

use crate::config::{KnowledgeConfig, RumorConfig};
use crate::error::{KResult, KnowledgeError};
use crate::events::RumorPassed;
use crate::knowledge::ledger::Ledger;
use crate::knowledge::refs::PersonRef;
use crate::knowledge::rumor::{meet, Meeting};
use crate::knowledge::telling::Tie;
use crate::knowledge::upkeep::{TickReport, Upkeep};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use we_core::id::{ActorId, WorldSeed};
use we_core::rng::Stream;
use we_core::time::Instant;

// ---------------------------------------------------------------------------------------------
// s08 3.8 / 3.11 rumor glue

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
pub fn scene_end(
    l: &mut Ledger,
    heard: &BTreeMap<ActorId, BTreeSet<ActorId>>,
    world: WorldSeed,
    scene_key: &str,
    now: Instant,
    cfg: &RumorConfig,
    pair: &mut dyn FnMut(ActorId, ActorId) -> Option<PairInfo>,
) -> KResult<Vec<RumorPassed>> {
    let rng = rumor_stream(world, scene_key, now.minute().0);
    let mut out = Vec::new();
    for (a, hearers) in heard {
        for b in hearers {
            if a == b {
                continue;
            }
            let Some(p) = pair(*a, *b) else { continue };
            let m = Meeting {
                teller: *a,
                hearer: *b,
                teller_ref: p.teller_ref.clone(),
                hearer_ref: p.hearer_ref.clone(),
                tie_ab: p.tie_ab.as_ref(),
                tie_ba: p.tie_ba.as_ref(),
                talk_share: p.talk_share,
                hearer_salience: p.hearer_salience,
            };
            match meet(l, &m, now, rng, cfg) {
                Ok(facts) if !facts.is_empty() => out.push(RumorPassed {
                    from: *a,
                    to: *b,
                    facts,
                }),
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
    PerActor {
        world: WorldSeed,
        cfg: KnowledgeConfig,
        ledgers: BTreeMap<ActorId, Ledger>,
    },
}

impl Minds {
    pub fn shared(world: WorldSeed, cfg: KnowledgeConfig) -> Minds {
        Minds::Shared(Ledger::with_config(world, cfg))
    }
    pub fn per_actor(world: WorldSeed, cfg: KnowledgeConfig) -> Minds {
        Minds::PerActor {
            world,
            cfg,
            ledgers: BTreeMap::new(),
        }
    }
    /// The ledger seed of one actor in per-actor mode.
    pub fn actor_seed(world: WorldSeed, a: ActorId) -> WorldSeed {
        WorldSeed(Stream::root(world).sub("minds").u64(a))
    }
    /// The ledger holding `a` (created lazily in per-actor mode).
    pub fn ledger_mut(&mut self, a: ActorId) -> &mut Ledger {
        match self {
            Minds::Shared(l) => l,
            Minds::PerActor {
                world,
                cfg,
                ledgers,
            } => {
                let (w, c) = (*world, cfg.clone());
                ledgers
                    .entry(a)
                    .or_insert_with(|| Ledger::with_config(Minds::actor_seed(w, a), c))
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
    pub fn daily_tick(&mut self, up: &mut Upkeep, now: Instant, day_min: i64) -> TickReport {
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
