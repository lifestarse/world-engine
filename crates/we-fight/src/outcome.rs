//! Fight outcome (s10 5.12): who still fights, how the others left, the end reason, losses, zones.

use crate::ctx::Cx;
use crate::predicates::*;
use std::collections::{BTreeMap, BTreeSet};
use we_contracts::fight::*;
use we_contracts::keys::SideId;
use we_contracts::scales::{FightEndReason, FightStatus, VitalStatus};
use we_core::id::ActorId;

/// How a body on a stopped side left the fight.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum BodyExit {
    Fled,
    Force,
}

/// Exit of one body: None if still willing.
pub fn body_exit(cx: &Cx, st: &FightState, a: ActorId) -> Option<BodyExit> {
    if willing(cx, st, a) {
        return None;
    }
    if [
        FightStatus::Captive,
        FightStatus::Surrendered,
        FightStatus::Drowned,
    ]
    .iter()
    .any(|s| st.has_status(a, *s))
        || !st.has_status(a, FightStatus::Fled)
    {
        return Some(BodyExit::Force);
    }
    if able(cx, st, a) {
        return Some(BodyExit::Fled);
    }
    let conscious = !matches!(
        vital(cx, st, a),
        Some(VitalStatus::Dead | VitalStatus::Unconscious)
    ) && !fainted(st, a);
    if st.has_status(a, FightStatus::Out) && conscious {
        return Some(BodyExit::Fled);
    }
    Some(BodyExit::Force)
}

/// Losses so far.
pub fn losses(cx: &Cx, st: &FightState) -> Losses {
    let mut l = Losses::default();
    for (a, s) in &st.bodies {
        let sd = side(st, *a);
        let v = vital(cx, st, *a);
        let drowned = st.has_status(*a, FightStatus::Drowned);
        let mut row = |f: &mut dyn FnMut(&mut SideLosses)| {
            if let Some(sd) = sd {
                f(l.by_side.entry(sd).or_default());
            }
        };
        if drowned {
            row(&mut |x| x.drowned += 1);
        } else if v == Some(VitalStatus::Dead) {
            row(&mut |x| x.killed += 1);
        } else if !s.wounds.is_empty() {
            row(&mut |x| x.wounded += 1);
        }
        if st.has_status(*a, FightStatus::Fled) {
            row(&mut |x| x.fled += 1);
        }
        if st.has_status(*a, FightStatus::Captive) || st.has_status(*a, FightStatus::Surrendered) {
            row(&mut |x| x.captive += 1);
        }
        if drowned {
            l.drowned.push(*a);
        } else if v == Some(VitalStatus::Dead) {
            l.killed.push(*a);
        } else if !s.wounds.is_empty() {
            l.wounded.push(*a);
        }
        if st.has_status(*a, FightStatus::Fled) {
            l.fled.push(*a);
        }
        if st.has_status(*a, FightStatus::Captive) || st.has_status(*a, FightStatus::Surrendered) {
            l.captive.push(*a);
        }
    }
    l
}

/// \[NEW\] Nobody goes for anybody any more: after a moment in which every willing fighter stood on his guard or froze,
/// and nobody holds a foe.
pub fn at_rest(cx: &Cx, st: &FightState) -> bool {
    let mut any = false;
    for a in st.bodies.keys().filter(|a| willing(cx, st, **a)) {
        any = true;
        let still =
            st.has_status(*a, FightStatus::Holding) || st.has_status(*a, FightStatus::Frozen);
        if !still || st.grabbed.contains_key(a) || st.aid_work.contains_key(a) {
            return false;
        }
    }
    any
}

/// The outcome, or None while the fight goes on. 'hits' unknown = 1 if anyone is wounded, killed or
/// drowned, else 0.
pub fn outcome(cx: &Cx, st: &FightState, hits: Option<u32>) -> Option<FightOutcome> {
    let mut fighting: BTreeMap<SideId, Vec<ActorId>> = BTreeMap::new();
    for a in st.bodies.keys() {
        let Some(sd) = side(st, *a) else { continue };
        if willing(cx, st, *a) {
            fighting.entry(sd).or_default().push(*a);
        }
    }
    let standing: Vec<SideId> = fighting.keys().copied().collect();
    let l = losses(cx, st);
    if standing.len() <= 1 {
        let holder = standing.first().copied();
        let exits: Vec<BodyExit> = st
            .bodies
            .keys()
            .filter(|a| side(st, **a).is_some_and(|s| Some(s) != holder))
            .filter_map(|a| body_exit(cx, st, *a))
            .collect();
        let hits = hits.unwrap_or_else(|| {
            u32::from(!(l.wounded.is_empty() && l.killed.is_empty() && l.drowned.is_empty()))
        });
        let (reason, h) = if exits.is_empty() {
            (FightEndReason::Parted, None)
        } else if holder.is_some() && exits.contains(&BodyExit::Force) {
            (FightEndReason::Won, holder)
        } else if holder.is_some() && exits.iter().all(|e| *e == BodyExit::Fled) {
            (FightEndReason::Fled, holder)
        } else if hits == 0 {
            (FightEndReason::Parted, None)
        } else {
            (FightEndReason::BothOut, None)
        };
        return Some(FightOutcome::End(FightEnd {
            holder: h,
            reason,
            side_stopped: true,
            losses: l,
            carried: st.carried.clone(),
        }));
    }
    if at_rest(cx, st) {
        return Some(FightOutcome::End(FightEnd {
            holder: None,
            reason: FightEndReason::Parted,
            side_stopped: true,
            losses: l,
            carried: st.carried.clone(),
        }));
    }
    // zones
    for (z, hold) in &st.zones {
        let mut present: BTreeSet<SideId> = BTreeSet::new();
        for (sd, ids) in &fighting {
            for a in ids {
                let Some(p) = pos(st, *a) else { continue };
                if hold
                    .places
                    .iter()
                    .filter_map(|pl| st.arena.places.get(pl))
                    .any(|pl| p.dist(pl.pos) <= pl.r_m)
                {
                    present.insert(*sd);
                }
            }
        }
        let holder_in = hold.holder.is_some_and(|h| present.contains(&h));
        let others: Vec<SideId> = present
            .iter()
            .copied()
            .filter(|s| Some(*s) != hold.holder)
            .collect();
        if !holder_in && others.len() == 1 {
            return Some(FightOutcome::ZoneTaken(ZoneTaken {
                holder: others[0],
                zone: *z,
                losses: l,
                carried: st.carried.clone(),
            }));
        }
    }
    None
}
