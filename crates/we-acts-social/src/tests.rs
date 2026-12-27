//! Unit tests: spec cases (s13 3.4, 4.4, 5.4, 6.4, 7.4, 8.4), invariants and determinism.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::float_cmp,
    clippy::field_reassign_with_default
)]

use crate::common::*;
use std::collections::{BTreeMap, BTreeSet};
use we_contracts::ports::{BodyTiming, TimedAct};
use we_core::id::{ActorId, ItemId, PersonId, WorldSeed};
use we_core::scale::{Degree, SkillId};

fn p(n: u64) -> ActorId {
    ActorId::Person(PersonId(n))
}

fn rc(fam: &str, cls: &str) -> RollCtx {
    RollCtx::new(fam, cls, p(1), None, 1000, 7)
}

/// A timing port of round seconds that knows person 1 only, whose hands are `.0` times as slow as sound ones.
pub(crate) struct Hands(pub f64);

impl BodyTiming for Hands {
    fn action_seconds(&self, who: ActorId, act: TimedAct) -> Option<f64> {
        (who == p(1)).then_some(match act {
            TimedAct::Take | TimedAct::HandOver => 1.0 * self.0,
            TimedAct::DoorOpen | TimedAct::DoorClose => 2.0 * self.0,
            TimedAct::Bolt => 1.5 * self.0,
            TimedAct::KeyInLock => 3.0 * self.0,
            TimedAct::Round => we_contracts::fight::ROUND_S,
            TimedAct::Step { n } => 0.6 * f64::from(n),
        })
    }
}

// =============================================================================================
// violence
// =============================================================================================
mod violence_t;

// =============================================================================================
// motion
// =============================================================================================
mod motion_t;

// =============================================================================================
// knowledge
// =============================================================================================
mod knowledge_t;

// =============================================================================================
// things and exchange
// =============================================================================================
mod things_t;

// =============================================================================================
// talk and society
// =============================================================================================
mod talk_t;

// =============================================================================================
// play, art and faith
// =============================================================================================
mod paf_t;

// =============================================================================================
// family adapters
// =============================================================================================
mod family_t {
    use crate::family::*;
    use we_acts::ActFamily;

    #[test]
    fn six_families_build_and_register() {
        let fams = SocialFamily::all().unwrap();
        assert_eq!(fams.len(), 6);
        let mut total = 0;
        for f in &fams {
            assert!(!f.classes().is_empty());
            for c in f.classes() {
                assert!(c.id.as_str().starts_with(f.id().as_str()));
                assert!(!c.plan.is_empty());
            }
            total += f.classes().len();
        }
        assert!(total > 200, "{total}");
        let mut reg = we_acts::Families::new();
        register_all(&mut reg, &fams).unwrap();
    }

    #[test]
    fn trace_kinds_map() {
        use we_contracts::effect::TraceKind;
        assert_eq!(trace_kind("footprints"), TraceKind::Footprint);
        assert_eq!(trace_kind("pyre_ash"), TraceKind::Ash);
        assert_eq!(trace_kind("blood_stain"), TraceKind::Blood);
    }
}

// =============================================================================================
// invariants (property tests)
// =============================================================================================
mod props;
