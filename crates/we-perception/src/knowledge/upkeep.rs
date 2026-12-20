//! Daily upkeep of memories (s08 3.20, upkeep.py).

use crate::error::KnowledgeError;
use crate::knowledge::ledger::Ledger;
use serde::{Deserialize, Serialize};
use we_contracts::keys::FactId;
use we_core::id::ActorId;
use we_core::math::div_floor;
use we_core::time::{Instant, STD_DAY_MINUTES};

/// Upkeep state: the last day a forgetting pass ran.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Upkeep {
    pub last_day: Option<i64>,
}

/// What one tick did.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TickReport {
    pub day: i64,
    /// Facts whose memory emptied in this pass.
    pub gone: Vec<(ActorId, FactId)>,
}

impl Upkeep {
    /// One forgetting pass per distinct day (day length `day_min` minutes, default 1440) over each
    /// ledger (exclusive borrows: a ledger can appear only once).
    pub fn daily_tick(&mut self, ledgers: &mut [&mut Ledger], now: Instant, day_min: Option<i64>) -> TickReport {
        let dm = day_min.filter(|d| *d > 0).unwrap_or(STD_DAY_MINUTES);
        let day = div_floor(now.minute().0, dm);
        if let Some(last) = self.last_day {
            if last >= day {
                return TickReport { day: last, gone: Vec::new() };
            }
        }
        let mut gone = Vec::new();
        for l in ledgers.iter_mut() {
            gone.extend(l.forget_tick(now, None));
        }
        self.last_day = Some(day);
        TickReport { day, gone }
    }
}

/// Recall is rehearsal; a suspended knower recalls nothing.
pub fn on_recall(l: &mut Ledger, who: ActorId, key: &FactId, now: Instant) -> bool {
    match l.rehearse(who, key, now) {
        Ok(changed) => changed,
        Err(KnowledgeError::Dead) | Err(_) => false,
    }
}
