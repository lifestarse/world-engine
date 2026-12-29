//! The const schedule of the scene systems (w2 8 "links as ECS systems"): which links run at each
//! per-moment point, in order. Every list is a subsequence of `LINK_ORDER`, and the load-bearing
//! dependencies of w2 3.1 are asserted (`check`).

use crate::error::BuildError;
use crate::ids::{LinkId, LINK_ORDER, ORDER_CONSTRAINTS};

/// Lifecycle points of a moment.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Phase {
    SceneStart,
    BeforeInputs,
    /// The sensing pass that opens the perceive point: raw percepts of the moment (hazard cues,
    /// sight, hearing, gestures), before any link of the perceive chain reads them.
    Sense,
    Perceive,
    Resolve,
    End,
}

/// Start of each moment, before agent inputs: fight env and beast info, battle noise, formation hold,
/// clearing of one-moment body actions.
pub const BEFORE_INPUTS: &[LinkId] = &[
    LinkId::Beast,
    LinkId::Fight,
    LinkId::Perception,
    LinkId::Space,
    LinkId::Touch,
];

/// The sensing pass at the start of the perceive point: hazard cues, then the base sight and hearing
/// pass (with the sleepers' wake rolls) and gestures. Everything the perceive chain reads is in the
/// percepts before the chain starts (w2 3.1: wake sees the shouts and the ground shaking).
pub const SENSE: &[LinkId] = &[LinkId::Hazards, LinkId::Perception];

/// The perceive chain: wake -> recognition and attention (hazard cues
/// included, so they are subject to attention) -> side guesses on what was noticed.
pub const PERCEIVE: &[LinkId] = &[LinkId::Body, LinkId::Perception, LinkId::Society];

/// Resolution after the intents: fear from wounds, arena sync, fire physics and fire acts,
/// hazard harm, hearing records, social bookkeeping, crowd / exits / zones, touch events.
pub const RESOLVE: &[LinkId] = &[
    LinkId::Body,
    LinkId::Creatures,
    LinkId::Fight,
    LinkId::Fire,
    LinkId::FireActs,
    LinkId::Hazards,
    LinkId::Knowledge,
    LinkId::Perception,
    LinkId::Society,
    LinkId::Space,
    LinkId::Touch,
];

/// Scene start and end run every link in `LINK_ORDER`.
pub const END: &[LinkId] = &LINK_ORDER;

/// The list of a phase.
pub fn list(p: Phase) -> &'static [LinkId] {
    match p {
        Phase::SceneStart | Phase::End => &LINK_ORDER,
        Phase::BeforeInputs => BEFORE_INPUTS,
        Phase::Sense => SENSE,
        Phase::Perceive => PERCEIVE,
        Phase::Resolve => RESOLVE,
    }
}

fn pos(list: &[LinkId], l: LinkId) -> Option<usize> {
    list.iter().position(|x| *x == l)
}

/// Checks that every phase list follows LINK_ORDER and that the w2 3.1 constraints hold.
pub fn check() -> Result<(), BuildError> {
    for p in [
        Phase::BeforeInputs,
        Phase::Sense,
        Phase::Perceive,
        Phase::Resolve,
    ] {
        let l = list(p);
        for w in l.windows(2) {
            if w[0] >= w[1] {
                return Err(BuildError::Order {
                    before: w[0],
                    after: w[1],
                    why: "phase list out of LINK_ORDER",
                });
            }
        }
    }
    for (a, b, why) in ORDER_CONSTRAINTS {
        let (Some(ia), Some(ib)) = (pos(&LINK_ORDER, a), pos(&LINK_ORDER, b)) else {
            return Err(BuildError::Order {
                before: a,
                after: b,
                why,
            });
        };
        if ia >= ib {
            return Err(BuildError::Order {
                before: a,
                after: b,
                why,
            });
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schedule_is_consistent() {
        check().unwrap();
        assert!(pos(SENSE, LinkId::Hazards) < pos(SENSE, LinkId::Perception));
        assert!(pos(PERCEIVE, LinkId::Body) < pos(PERCEIVE, LinkId::Perception));
        assert!(pos(PERCEIVE, LinkId::Perception) < pos(PERCEIVE, LinkId::Society));
        assert!(pos(RESOLVE, LinkId::Fight) < pos(RESOLVE, LinkId::Space));
        assert!(pos(RESOLVE, LinkId::Perception) < pos(RESOLVE, LinkId::Space));
        assert!(pos(RESOLVE, LinkId::Body) < pos(RESOLVE, LinkId::Fire));
    }
}
