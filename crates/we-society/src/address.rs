//! Group address: hearten, hold, charge, intimidate, incite (s04b E.4). Results are adjustments for
//! morale and ties, not commands. The persuasion check itself belongs to we-checks (p6 'persuade'),
//! which this crate does not depend on: it arrives through the 'Persuader' trait (implemented in
//! we-links over the we-checks persuasion check).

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
            AddressKind::Incite => &[(TieScale::Trust, 2)],
        }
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
    /// The listener refused, so the refusal stands and is counted. False on agreement, and also when
    /// no words could pass between the two (p6 'CannotCommunicate' records no refusal).
    pub refused: bool,
    /// Degrees of success (0 = unknown).
    pub degree: i32,
}

/// Why the persuasion check gave no answer.
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum PersuadeError {
    /// The check has no sheet for this listener (or the speaker).
    #[error("no check sheet for {0:?}")]
    NoSheet(ActorId),
    /// The check rejected its input.
    #[error("persuasion check failed: {0}")]
    Check(String),
}

/// The persuasion check (p6 'persuade'; implemented above this crate with we-checks, in we-links).
pub trait Persuader {
    fn persuade(&self, hearer: &Hearer, grounds: &[Ground], topic: &str, cost: u32) -> Result<PersuadeVerdict, PersuadeError>;
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AddressOutcome {
    Agreed,
    Refused,
    /// Heard, but no words could pass between the two, so nothing was refused (p6 'CannotCommunicate').
    NoWords,
    NotHeard,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AddressResult {
    pub fear: f64,
    /// Changes of the listener's ties toward the speaker.
    pub ties: BTreeMap<TieScale, i32>,
    pub outcome: AddressOutcome,
    pub agreed: bool,
    /// How often this listener has refused this speaker's address of this kind, this address included.
    /// The caller keeps the count per (speaker, hearer, kind) for the scene, not in the person state
    /// (DECISIONS.md 41).
    pub refusals: u32,
}

/// address_group: reached = heard && understood; a crowd (> 1 reached) adds the social-proof ground
/// Phi((conformity - 50) / 10) (Cialdini 1984). A check that cannot answer for some listener fails
/// the whole address (no listener gets a made-up verdict).
pub fn address_group(status_weight: f64, hearers: &[Hearer], kind: AddressKind, persuader: &dyn Persuader) -> Result<BTreeMap<ActorId, AddressResult>, PersuadeError> {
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
            out.insert(h.id, AddressResult { fear: 0.0, ties: BTreeMap::new(), outcome: AddressOutcome::NotHeard, agreed: false, refusals: h.refusals });
            continue;
        }
        let mut grounds = vec![Ground { kind: kind.ground(), source: "status", strength: status_weight.clamp(0.0, 1.0) }];
        if crowd {
            grounds.push(Ground { kind: GroundKind::Argument, source: "crowd", strength: we_core::math::norm_cdf((h.conformity_t - 50.0) / 10.0) });
        }
        let v = persuader.persuade(h, &grounds, topic, kind.cost())?;
        let degree = if v.degree != 0 { v.degree } else { i32::from(v.agreed) };
        let k = if v.agreed { degree.clamp(1, 3) } else { 0 };
        let ties = if k > 0 { kind.tie_effect().iter().copied().collect() } else { BTreeMap::new() };
        out.insert(
            h.id,
            AddressResult {
                fear: kind.fear_effect() * f64::from(k),
                ties,
                outcome: if v.agreed {
                    AddressOutcome::Agreed
                } else if v.refused {
                    AddressOutcome::Refused
                } else {
                    AddressOutcome::NoWords
                },
                agreed: v.agreed,
                refusals: h.refusals + u32::from(v.refused),
            },
        );
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::groups::tests::a;

    struct Always(bool, i32);
    impl Persuader for Always {
        fn persuade(&self, _: &Hearer, g: &[Ground], _: &str, _: u32) -> Result<PersuadeVerdict, PersuadeError> {
            assert!(g.iter().all(|x| (0.0..=1.0).contains(&x.strength)));
            Ok(PersuadeVerdict { agreed: self.0, refused: !self.0, degree: self.1 })
        }
    }
    fn hearer(n: u64, heard: bool) -> Hearer {
        Hearer { id: a(n), trust: 40, conformity_t: 60.0, heard, understood: true, refusals: 0 }
    }

    #[test]
    fn effects() {
        let hs = [hearer(1, true), hearer(2, true), hearer(3, false)];
        let r = address_group(0.9, &hs, AddressKind::Hearten, &Always(true, 5)).unwrap();
        assert_eq!(r[&a(1)].fear, -30.0);
        assert_eq!(r[&a(1)].ties[&TieScale::Respect], 3);
        assert_eq!(r[&a(3)].outcome, AddressOutcome::NotHeard);
        let r = address_group(0.9, &hs, AddressKind::Intimidate, &Always(true, 0)).unwrap();
        assert_eq!((r[&a(2)].fear, r[&a(2)].ties[&TieScale::Fear], r[&a(2)].ties[&TieScale::Grudge]), (10.0, 5, 3));
        let r = address_group(0.9, &hs, AddressKind::Charge, &Always(false, 0)).unwrap();
        assert_eq!((r[&a(1)].fear, r[&a(1)].refusals, r[&a(1)].agreed), (0.0, 1, false));
        // Incite: trust +2 (s04b E.4), once per agreement and not per degree
        let r = address_group(0.5, &hs, AddressKind::Incite, &Always(true, 3)).unwrap();
        assert_eq!((r[&a(1)].fear, &r[&a(1)].ties), (-12.0, &BTreeMap::from([(TieScale::Trust, 2)])));
        let r = address_group(0.5, &hs, AddressKind::Incite, &Always(false, 0)).unwrap();
        assert!(r[&a(1)].ties.is_empty());
    }

    /// Agrees to everything and keeps what it was asked.
    #[derive(Default)]
    struct Recording(std::cell::RefCell<Vec<(String, u32, Vec<Ground>)>>);
    impl Persuader for Recording {
        fn persuade(&self, _: &Hearer, g: &[Ground], topic: &str, cost: u32) -> Result<PersuadeVerdict, PersuadeError> {
            self.0.borrow_mut().push((topic.to_string(), cost, g.to_vec()));
            Ok(PersuadeVerdict { agreed: true, refused: false, degree: 1 })
        }
    }

    #[test]
    fn each_kind_asks_with_its_own_topic_cost_and_grounds() {
        use GroundKind::{Argument, Pressure};
        let asked = |hs: &[Hearer], kind: AddressKind| {
            let p = Recording::default();
            address_group(0.9, hs, kind, &p).unwrap();
            p.0.into_inner()
        };
        let status = |kind| Ground { kind, source: "status", strength: 0.9 };
        // conformity T 60 is one sd above the mean
        let crowd = Ground { kind: Argument, source: "crowd", strength: we_core::math::norm_cdf(1.0) };
        for (kind, topic, cost, ground) in [
            (AddressKind::Hearten, "address:hearten", 20, Argument),
            (AddressKind::Hold, "address:hold", 40, Argument),
            (AddressKind::Charge, "address:charge", 60, Argument),
            (AddressKind::Intimidate, "address:intimidate", 50, Pressure),
            (AddressKind::Incite, "address:incite", 40, Argument),
        ] {
            let in_crowd = (topic.to_string(), cost, vec![status(ground), crowd.clone()]);
            assert_eq!(asked(&[hearer(1, true), hearer(2, true)], kind), [in_crowd.clone(), in_crowd], "{kind:?}");
            // one listener reached is no crowd, however many stand out of hearing
            let alone = (topic.to_string(), cost, vec![status(ground)]);
            assert_eq!(asked(&[hearer(1, true), hearer(2, false)], kind), [alone], "{kind:?}");
        }
    }

    struct Mute;
    impl Persuader for Mute {
        fn persuade(&self, _: &Hearer, _: &[Ground], _: &str, _: u32) -> Result<PersuadeVerdict, PersuadeError> {
            Ok(PersuadeVerdict { agreed: false, refused: false, degree: 0 })
        }
    }

    #[test]
    fn only_a_real_refusal_is_counted() {
        let hs = [Hearer { refusals: 2, ..hearer(1, true) }];
        let after = |p: &dyn Persuader| {
            let r = address_group(0.9, &hs, AddressKind::Hearten, p).unwrap();
            (r[&a(1)].outcome, r[&a(1)].refusals)
        };
        assert_eq!(after(&Always(true, 1)), (AddressOutcome::Agreed, 2));
        assert_eq!(after(&Always(false, 0)), (AddressOutcome::Refused, 3));
        assert_eq!(after(&Mute), (AddressOutcome::NoWords, 2));
    }

    struct NoSheets;
    impl Persuader for NoSheets {
        fn persuade(&self, h: &Hearer, _: &[Ground], _: &str, _: u32) -> Result<PersuadeVerdict, PersuadeError> {
            Err(PersuadeError::NoSheet(h.id))
        }
    }

    #[test]
    fn a_check_without_an_answer_fails_the_address() {
        let hs = [hearer(1, true), hearer(2, true)];
        assert_eq!(address_group(0.9, &hs, AddressKind::Hearten, &NoSheets), Err(PersuadeError::NoSheet(a(1))));
        // Nobody reached: no check is asked for.
        let deaf = [hearer(1, false)];
        assert_eq!(address_group(0.9, &deaf, AddressKind::Hearten, &NoSheets).unwrap()[&a(1)].outcome, AddressOutcome::NotHeard);
    }
}
