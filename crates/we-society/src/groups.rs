//! Groups, chain of command and cohesion (s04 K.2).

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use we_contracts::scales::LeaderState;
use we_contracts::social::GroupSpec;
use we_core::id::ActorId;

/// Directed ties: a -> b -> (close, trust), both -100..100.
pub type Ties = BTreeMap<ActorId, BTreeMap<ActorId, (i32, i32)>>;

/// Half-life of the "time together" part, standard days of 24 h (human memory, not the planet) \[unverified, owner's decision\].
pub const TIME_HALF_DAYS: f64 = 30.0;
/// Half-life of the "fights together" part \[unverified, owner's decision\].
pub const FIGHTS_HALF: f64 = 2.0;

/// Weights of the five cohesion parts (s04 7-10: config; default all 1.0).
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CohesionWeights {
    pub bond: f64,
    pub leader: f64,
    pub time: f64,
    pub fights: f64,
    pub seen: f64,
}

impl Default for CohesionWeights {
    fn default() -> Self {
        CohesionWeights { bond: 1.0, leader: 1.0, time: 1.0, fights: 1.0, seen: 1.0 }
    }
}

/// The parts of cohesion, each 0..1.
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CohesionParts {
    pub bond: f64,
    pub leader: f64,
    pub time: f64,
    pub fights: f64,
    pub seen: f64,
    pub alive: f64,
}

/// chain = leader, deputies in order, unit leaders in unit order; duplicates removed.
pub fn chain(g: &GroupSpec) -> Vec<ActorId> {
    let mut out: Vec<ActorId> = Vec::new();
    let it = g.leader.into_iter().chain(g.deputy_chain.iter().copied()).chain(g.units.iter().filter_map(|u| u.leader));
    for a in it {
        if !out.contains(&a) {
            out.push(a);
        }
    }
    out
}

/// First of the chain not in 'fallen'; None = leaderless (the people decide, not the engine).
pub fn successor(g: &GroupSpec, fallen: &[ActorId]) -> Option<ActorId> {
    chain(g).into_iter().find(|a| !fallen.contains(a))
}

/// (clamp(v, -100, 100) + 100) / 200.
pub fn unit01(v: i32) -> f64 {
    f64::from(v.clamp(-100, 100) + 100) / 200.0
}

fn tie(ties: &Ties, a: ActorId, b: ActorId) -> (i32, i32) {
    ties.get(&a).and_then(|m| m.get(&b)).copied().unwrap_or((0, 0))
}

/// Mean over ordered pairs of (unit01(close) + unit01(trust)) / 2; no pairs -> 0.5.
pub fn bond(ties: &Ties, present: &[ActorId]) -> f64 {
    let mut sum = 0.0;
    let mut n = 0u32;
    for a in present {
        for b in present {
            if a != b {
                let (c, t) = tie(ties, *a, *b);
                sum += (unit01(c) + unit01(t)) / 2.0;
                n += 1;
            }
        }
    }
    if n == 0 { 0.5 } else { sum / f64::from(n) }
}

/// The parts of cohesion (s04 K.2). 'present' and 'lost' are restricted to members.
pub fn cohesion_parts(g: &GroupSpec, ties: &Ties, present: &[ActorId], lost: &[ActorId], leader: LeaderState, seen_own: usize) -> CohesionParts {
    let members: BTreeSet<ActorId> = g.members.iter().copied().collect();
    let present: Vec<ActorId> = present.iter().copied().filter(|a| members.contains(a)).collect::<BTreeSet<_>>().into_iter().collect();
    let lost: BTreeSet<ActorId> = lost.iter().copied().filter(|a| members.contains(a)).collect();
    let leader_part = match (leader, g.leader) {
        (LeaderState::Present, Some(l)) => {
            let others: Vec<f64> = present.iter().filter(|a| **a != l).map(|a| unit01(tie(ties, *a, l).1)).collect();
            if others.is_empty() { 0.5 } else { others.iter().sum::<f64>() / others.len() as f64 }
        }
        (LeaderState::Fled, _) => 0.0,
        _ => 0.5,
    };
    let seen = if present.len() > 1 { (seen_own as f64 / (present.len() - 1).max(1) as f64).min(1.0) } else { 0.0 };
    CohesionParts {
        bond: bond(ties, &present),
        leader: leader_part,
        time: 1.0 - we_core::math::powf(0.5, f64::from(g.since_days) / TIME_HALF_DAYS),
        fights: 1.0 - we_core::math::powf(0.5, f64::from(g.fights) / FIGHTS_HALF),
        seen,
        alive: (1.0 - lost.len() as f64 / members.len().max(1) as f64).max(0.0),
    }
}

/// cohesion = round(clamp(weighted mean of the five parts, 0, 1) * alive, 6).
pub fn cohesion_with(g: &GroupSpec, ties: &Ties, present: &[ActorId], lost: &[ActorId], leader: LeaderState, seen_own: usize, w: &CohesionWeights) -> f64 {
    let p = cohesion_parts(g, ties, present, lost, leader, seen_own);
    let ws = w.bond + w.leader + w.time + w.fights + w.seen;
    let mean = if ws > 0.0 { (p.bond * w.bond + p.leader * w.leader + p.time * w.time + p.fights * w.fights + p.seen * w.seen) / ws } else { 0.0 };
    we_core::math::round_to(mean.clamp(0.0, 1.0) * p.alive, 6)
}

/// Cohesion with the default equal weights.
pub fn cohesion(g: &GroupSpec, ties: &Ties, present: &[ActorId], lost: &[ActorId], leader: LeaderState, seen_own: usize) -> f64 {
    cohesion_with(g, ties, present, lost, leader, seen_own, &CohesionWeights::default())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use we_contracts::keys::{GroupId, SideId, UnitId};
    use we_contracts::social::UnitSpec;
    use we_core::id::PersonId;

    pub fn a(n: u64) -> ActorId {
        ActorId::Person(PersonId(n))
    }

    pub fn g1() -> GroupSpec {
        GroupSpec {
            id: GroupId(1),
            side: SideId(1),
            members: vec![a(1), a(2), a(3), a(4)],
            leader: Some(a(1)),
            deputy_chain: vec![a(2)],
            units: vec![UnitSpec { id: UnitId(1), members: vec![a(3), a(4)], leader: Some(a(3)) }],
            since_days: 30,
            fights: 2,
        }
    }

    fn ties_all(v: i32) -> Ties {
        let mut t = Ties::new();
        for x in 1..=4 {
            for y in 1..=4 {
                if x != y {
                    t.entry(a(x)).or_default().insert(a(y), (v, v));
                }
            }
        }
        t
    }

    #[test]
    fn succession() {
        let g = g1();
        assert_eq!(chain(&g), vec![a(1), a(2), a(3)]);
        assert_eq!(successor(&g, &[]), Some(a(1)));
        assert_eq!(successor(&g, &[a(1)]), Some(a(2)));
        assert_eq!(successor(&g, &[a(1), a(2)]), Some(a(3)));
        assert_eq!(successor(&g, &[a(1), a(2), a(3)]), None);
    }

    #[test]
    fn cohesion_cases() {
        let g = g1();
        let all = [a(1), a(2), a(3), a(4)];
        let hi = cohesion(&g, &ties_all(80), &all, &[], LeaderState::Present, 3);
        let lo = cohesion(&g, &ties_all(-80), &all, &[], LeaderState::Present, 3);
        assert!(hi > lo && (0.0..=1.0).contains(&hi) && (0.0..=1.0).contains(&lo));
        let t = ties_all(50);
        let full = cohesion(&g, &t, &all, &[], LeaderState::Present, 3);
        assert_eq!(full, 0.7);
        let parts = cohesion_parts(&g, &t, &all, &[], LeaderState::Present, 3);
        assert_eq!((parts.bond, parts.leader, parts.time, parts.fights, parts.seen, parts.alive), (0.75, 0.75, 0.5, 0.5, 1.0, 1.0));
        assert!(cohesion(&g, &t, &[a(1), a(2)], &[a(3), a(4)], LeaderState::Present, 1) < full);
        assert!(cohesion(&g, &t, &[a(2), a(3), a(4)], &[], LeaderState::Fled, 2) < full);
        let back: GroupSpec = serde_json::from_str(&serde_json::to_string(&g).unwrap()).unwrap();
        assert_eq!(back, g);
    }
}
