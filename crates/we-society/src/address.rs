//! Group address: hearten, hold, charge, intimidate, incite (s04b E.4). Results are adjustments for
//! morale and ties, not commands. The persuasion check itself belongs to we-checks (p6 'persuade'),
//! which this crate does not depend on: it arrives through the 'Persuader' trait.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use we_contracts::scales::TieScale;
use we_core::id::ActorId;

#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AddressKind {
    Hearten,
    Hold,
    Charge,
    Intimidate,
    Incite,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GroundKind {
    Argument,
    Pressure,
}

/// One ground of a persuasion attempt with its strength 0..1.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Ground {
    pub kind: GroundKind,
    pub source: &'static str,
    pub strength: f64,
}

impl AddressKind {
    pub fn ground(self) -> GroundKind {
        if self == AddressKind::Intimidate { GroundKind::Pressure } else { GroundKind::Argument }
    }
    /// Persuasion ask cost 0..100.
    pub fn cost(self) -> u32 {
        match self {
            AddressKind::Hearten => 20,
            AddressKind::Hold => 40,
            AddressKind::Charge => 60,
            AddressKind::Intimidate => 50,
            AddressKind::Incite => 40,
        }
    }
    /// Fear change per success degree (degree capped at 3).
    pub fn fear_effect(self) -> f64 {
        match self {
            AddressKind::Hearten => -10.0,
            AddressKind::Hold => -6.0,
            AddressKind::Charge => -8.0,
            AddressKind::Intimidate => 10.0,
            AddressKind::Incite => -4.0,
        }
    }
    /// Tie changes on agreement.
    pub fn tie_effect(self) -> &'static [(TieScale, i32)] {
        match self {
            AddressKind::Hearten | AddressKind::Charge => &[(TieScale::Respect, 3)],
            AddressKind::Hold => &[(TieScale::Respect, 2)],
            AddressKind::Intimidate => &[(TieScale::Fear, 5), (TieScale::Grudge, 3)],
            AddressKind::Incite => &[],
        }
    }
    /// Trust change on agreement (Incite: trust +2).
    pub fn trust_effect(self) -> i32 {
        if self == AddressKind::Incite { 2 } else { 0 }
    }
}

/// A listener. \[NEW\] (bug E-5) 'refusals' threads the listener's attitude: repeated exhortations wear out.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Hearer {
    pub id: ActorId,
    /// -100..100 toward the speaker.
    pub trust: i32,
    /// Conformity as a T-score (mean 50, sd 10).
    pub conformity_t: f64,
    pub heard: bool,
    pub understood: bool,
    #[serde(default)]
    pub refusals: u32,
}

/// What the persuasion check answered.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersuadeVerdict {
    pub agreed: bool,
    /// Degrees of success (0 = unknown).
    pub degree: i32,
}

/// The persuasion check (implemented above this crate with we-checks; see 'KeyedPersuader' for the
/// self-contained fallback).
pub trait Persuader {
    fn persuade(&self, hearer: &Hearer, grounds: &[Ground], topic: &str, cost: u32) -> PersuadeVerdict;
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AddressOutcome {
    Agreed,
    Refused,
    NotHeard,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AddressResult {
    pub fear: f64,
    pub ties: BTreeMap<TieScale, i32>,
    pub trust: i32,
    pub outcome: AddressOutcome,
    pub agreed: bool,
    /// The listener's refusal count after this address (write back to the person).
    pub refusals: u32,
}

/// address_group: reached = heard && understood; a crowd (> 1 reached) adds the social-proof ground
/// Phi((conformity - 50) / 10) (Cialdini 1984).
pub fn address_group(status_weight: f64, hearers: &[Hearer], kind: AddressKind, persuader: &dyn Persuader) -> BTreeMap<ActorId, AddressResult> {
    let reached = hearers.iter().filter(|h| h.heard && h.understood).count();
    let crowd = reached > 1;
    let topic = match kind {
        AddressKind::Hearten => "address:hearten",
        AddressKind::Hold => "address:hold",
        AddressKind::Charge => "address:charge",
        AddressKind::Intimidate => "address:intimidate",
        AddressKind::Incite => "address:incite",
    };
    let mut out = BTreeMap::new();
    for h in hearers {
        if !(h.heard && h.understood) {
            out.insert(h.id, AddressResult { fear: 0.0, ties: BTreeMap::new(), trust: 0, outcome: AddressOutcome::NotHeard, agreed: false, refusals: h.refusals });
            continue;
        }
        let mut grounds = vec![Ground { kind: kind.ground(), source: "status", strength: status_weight.clamp(0.0, 1.0) }];
        if crowd {
            grounds.push(Ground { kind: GroundKind::Argument, source: "crowd", strength: we_core::math::norm_cdf((h.conformity_t - 50.0) / 10.0) });
        }
        let v = persuader.persuade(h, &grounds, topic, kind.cost());
        let degree = if v.degree != 0 { v.degree } else { i32::from(v.agreed) };
        let k = if v.agreed { degree.clamp(1, 3) } else { 0 };
        let ties = if k > 0 { kind.tie_effect().iter().copied().collect() } else { BTreeMap::new() };
        out.insert(
            h.id,
            AddressResult {
                fear: kind.fear_effect() * f64::from(k),
                ties,
                trust: if k > 0 { kind.trust_effect() } else { 0 },
                outcome: if v.agreed { AddressOutcome::Agreed } else { AddressOutcome::Refused },
                agreed: v.agreed,
                refusals: if v.agreed { h.refusals } else { h.refusals + 1 },
            },
        );
    }
    out
}

/// \[NEW\] Self-contained deterministic persuader used when no we-checks adapter is supplied:
/// margin = 50 + trust / 2 + 40 * mean(ground strengths) - cost - 10 * refusals, against a keyed d100;
/// degree = margin over the roll in tens \[unverified\].
#[derive(Copy, Clone, Debug)]
pub struct KeyedPersuader {
    pub seed: u64,
    /// Distinguishes addresses (minute, speaker...).
    pub nonce: u64,
}

impl Persuader for KeyedPersuader {
    fn persuade(&self, h: &Hearer, grounds: &[Ground], topic: &str, cost: u32) -> PersuadeVerdict {
        let g = if grounds.is_empty() { 0.0 } else { grounds.iter().map(|x| x.strength).sum::<f64>() / grounds.len() as f64 };
        let target = 50.0 + f64::from(h.trust.clamp(-100, 100)) / 2.0 + 40.0 * g - f64::from(cost) - 10.0 * f64::from(h.refusals);
        let roll = 1.0 + (crate::stream(self.seed, crate::DOM_ADDRESS).unit((self.nonce, h.id, topic)) * 100.0).floor();
        let agreed = roll <= target;
        PersuadeVerdict { agreed, degree: if agreed { 1 + ((target - roll) / 10.0).floor() as i32 } else { 0 } }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::groups::tests::a;

    struct Always(bool, i32);
    impl Persuader for Always {
        fn persuade(&self, _: &Hearer, g: &[Ground], _: &str, _: u32) -> PersuadeVerdict {
            assert!(g.iter().all(|x| (0.0..=1.0).contains(&x.strength)));
            PersuadeVerdict { agreed: self.0, degree: self.1 }
        }
    }
    fn hearer(n: u64, heard: bool) -> Hearer {
        Hearer { id: a(n), trust: 40, conformity_t: 60.0, heard, understood: true, refusals: 0 }
    }

    #[test]
    fn effects() {
        let hs = [hearer(1, true), hearer(2, true), hearer(3, false)];
        let r = address_group(0.9, &hs, AddressKind::Hearten, &Always(true, 5));
        assert_eq!(r[&a(1)].fear, -30.0);
        assert_eq!(r[&a(1)].ties[&TieScale::Respect], 3);
        assert_eq!(r[&a(3)].outcome, AddressOutcome::NotHeard);
        let r = address_group(0.9, &hs, AddressKind::Intimidate, &Always(true, 0));
        assert_eq!((r[&a(2)].fear, r[&a(2)].ties[&TieScale::Fear], r[&a(2)].ties[&TieScale::Grudge]), (10.0, 5, 3));
        let r = address_group(0.9, &hs, AddressKind::Charge, &Always(false, 0));
        assert_eq!((r[&a(1)].fear, r[&a(1)].refusals, r[&a(1)].agreed), (0.0, 1, false));
        assert_eq!(address_group(0.5, &hs, AddressKind::Incite, &Always(true, 1))[&a(1)].trust, 2);
    }

    #[test]
    fn keyed_persuader_is_deterministic_and_wears_out() {
        let p = KeyedPersuader { seed: 3, nonce: 1 };
        let hs: Vec<Hearer> = (0..200).map(|i| hearer(i, true)).collect();
        let r1 = address_group(0.8, &hs, AddressKind::Hearten, &p);
        assert_eq!(r1, address_group(0.8, &hs, AddressKind::Hearten, &p));
        let tired: Vec<Hearer> = hs.iter().cloned().map(|mut h| { h.refusals = 5; h }).collect();
        let n = |r: &BTreeMap<ActorId, AddressResult>| r.values().filter(|x| x.agreed).count();
        assert!(n(&r1) > n(&address_group(0.8, &tired, AddressKind::Hearten, &p)));
        assert!(n(&r1) > n(&address_group(0.8, &hs, AddressKind::Charge, &p)));
    }
}
