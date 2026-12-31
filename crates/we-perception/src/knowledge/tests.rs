//! Knowledge tests (s08 6, items 1-23, plus seeding, the port trait and the bridge).

use super::evidence::{EvidenceId, WorldEvidence};
use super::experiment::Query;
use super::ledger::*;
use super::port::{Claim, PortVerdict};
use super::refs::{PersonRef, PortProvenance, Provenance, TellerRef};
use super::rumor::{distort, meet, pass_facts, Meeting};
use super::telling::*;
use super::upkeep::{on_recall, Upkeep};
use super::value::Value;
use crate::config::{KnowledgeConfig, RumorConfig};
use crate::error::KnowledgeError;
use std::cell::Cell;
use we_contracts::keys::FactId;
use we_contracts::scales::{HearLevel, MemorySource, Understand};
use we_core::id::{ActorId, PersonId, PlaceId, WorldSeed};
use we_core::rng::Stream;
use we_core::time::Instant;

fn a(n: u64) -> ActorId {
    ActorId::Person(PersonId(n))
}
fn f(s: &str) -> FactId {
    FactId::new(s).unwrap()
}
fn y(x: f64) -> Instant {
    at_years(x)
}
fn led() -> Ledger {
    Ledger::new(WorldSeed(3))
}
fn teller(n: u64, name: &str) -> Provenance {
    Provenance::One(TellerRef::new(Some(a(n)), PersonRef::name(name)))
}

#[test]
fn truth_is_sealed_and_lies_look_like_hearsay() {
    let mut l = led();
    l.set_truth(f("town.mayor"), Value::text("Ivo"), y(0.0))
        .unwrap();
    l.learn(
        a(1),
        Learn::new(f("town.mayor"), Value::text("Ula"), y(0.0))
            .with_source(MemorySource::Lie)
            .with_from(teller(2, "Bo")),
    )
    .unwrap();
    l.learn(
        a(1),
        Learn::new(f("town.bridge"), Value::text("broken"), y(0.0))
            .with_source(MemorySource::Heard)
            .with_from(teller(2, "Bo")),
    )
    .unwrap();
    let v = l.view(a(1), y(0.1), 40);
    let text = serde_json::to_string(&v).unwrap();
    assert!(!text.contains("Ivo"), "truth leaked: {text}");
    assert!(v.items.iter().all(|i| i.source == MemorySource::Heard));
    assert!(
        !text.contains("lie") && !text.contains("person"),
        "no lie tag and no world id: {text}"
    );
    assert_eq!(l.god().false_beliefs(a(1), y(0.1)), vec![f("town.mayor")]);
}

/// The thresholds drawn for a record are kept beside it: they must be those of who asks, not of who asked first.
#[test]
fn the_kept_thresholds_of_a_record_are_those_of_who_asks() {
    let mut l = led();
    for who in [1, 2] {
        l.learn(a(who), Learn::new(f("x"), Value::Int(1), y(0.0)))
            .unwrap();
    }
    let (one, two) = (l.mind(a(1)).unwrap(), l.mind(a(2)).unwrap());
    let rec = &one.mem.records[&f("x")][0];
    let new = Record {
        holds: Holds::default(),
        ..rec.clone()
    };
    let first = one.fate(rec);
    assert_eq!(one.fate(rec), first);
    assert_ne!(two.fate(rec), first);
    assert_eq!(two.fate(rec), two.fate(&new));
    assert_eq!(*rec, new);
    let told = serde_json::to_string(rec).unwrap();
    assert!(!told.contains("holds"), "{told}");
}

#[test]
fn source_rules() {
    let mut l = led();
    let t = y(0.0);
    assert_eq!(
        l.learn(
            a(1),
            Learn::new(f("x"), Value::Int(1), t).with_source(MemorySource::Heard)
        ),
        Err(KnowledgeError::Source("heard or lie needs a teller"))
    );
    assert!(matches!(
        l.learn(
            a(1),
            Learn::new(f("x"), Value::Int(1), t).with_source(MemorySource::Inferred)
        ),
        Err(KnowledgeError::Source(_))
    ));
    assert!(matches!(
        l.learn(
            a(1),
            Learn::new(f("x"), Value::Int(1), t)
                .with_source(MemorySource::Inferred)
                .with_because(vec![f("nope")])
        ),
        Err(KnowledgeError::Unknown(_))
    ));
    assert!(matches!(
        l.learn(a(1), Learn::new(f("x"), Value::Int(1), t).with_conf(1.5)),
        Err(KnowledgeError::Range(_))
    ));
    assert!(matches!(
        l.learn(a(1), Learn::new(f("x"), Value::Float(f64::NAN), t)),
        Err(KnowledgeError::ValueType(_))
    ));
    l.learn(a(1), Learn::new(f("base"), Value::Int(1), t))
        .unwrap();
    l.believe(a(1), f("x"), Value::Int(2), t, vec![f("base")], 0.5, 0.5)
        .unwrap();
    assert_eq!(
        l.belief(a(1), &f("x"), t).unwrap().record.source,
        MemorySource::Inferred
    );
}

#[test]
fn minds_are_private() {
    let mut l = led();
    l.learn(a(1), Learn::new(f("secret.x"), Value::Int(1), y(0.0)))
        .unwrap();
    assert!(l.view(a(2), y(0.1), 40).items.is_empty());
    assert_eq!(l.view(a(1), y(0.1), 40).items.len(), 1);
}

#[test]
fn unknown_is_uniform_and_differs_reveals_only_own_value() {
    let mut l = led();
    l.set_truth(f("t.only"), Value::Int(1), y(0.0)).unwrap();
    l.learn(a(1), Learn::new(f("later"), Value::Int(1), y(10.0)))
        .unwrap();
    for k in ["absent", "t.only", "later"] {
        assert_eq!(l.can_assert(a(1), k, None, y(5.0)), Verdict::Unknown, "{k}");
    }
    l.set_truth(f("town.mayor"), Value::text("Ivo"), y(0.0))
        .unwrap();
    l.learn(
        a(1),
        Learn::new(f("town.mayor"), Value::text("Ula"), y(0.0)),
    )
    .unwrap();
    assert_eq!(
        l.can_assert(a(1), "town.mayor", Some(&Value::text("Ivo")), y(0.1)),
        Verdict::ValueDiffers {
            held: Value::text("Ula")
        }
    );
    assert_eq!(
        l.can_assert(a(1), "town.mayor", Some(&Value::text("Ula")), y(0.1)),
        Verdict::Ok
    );
    assert_eq!(
        l.can_assert(a(1), "Bad Key", None, y(0.1)),
        Verdict::BadClaim
    );
    let fails = l.check(
        a(1),
        &[Claim::new("town.mayor", None), Claim::new("g", None)],
        y(0.1),
    );
    assert_eq!(fails, vec![(1, Verdict::Unknown)]);
}

#[test]
fn forgotten_is_engine_only() {
    let mut l = led();
    l.learn(
        a(1),
        Learn::new(f("x"), Value::Int(1), y(0.0)).with_imp(0.0),
    )
    .unwrap();
    assert_eq!(l.can_assert(a(1), "x", None, y(1.0e7)), Verdict::Forgotten);
    let gone = l.forget_tick(y(1.0e7), None);
    assert_eq!(gone, vec![(a(1), f("x"))]);
    assert_eq!(l.can_assert(a(1), "x", None, y(1.0e7)), Verdict::Forgotten);
    assert_eq!(l.can_assert(a(1), "x", None, y(2.0e7)), Verdict::Forgotten);
    let p = l.port(a(1), y(1.0e7));
    let q = l.port(a(1), y(0.0));
    assert_eq!(p.can_assert("x", None), PortVerdict::Unknown);
    assert_eq!(p.can_assert("never", None), PortVerdict::Unknown);
    assert_eq!(
        p.can_assert("x", None).code(),
        p.can_assert("never", None).code()
    );
    assert_eq!(q.can_assert("x", Some(&Value::Int(1))), PortVerdict::Ok);
    assert_eq!(
        q.check(&[Claim::new("x", Some(Value::Int(2)))]),
        vec![(
            0,
            PortVerdict::ValueDiffers {
                held: Value::Int(1)
            }
        )]
    );
}

#[test]
fn survivors_grow_with_importance() {
    let mut counts = Vec::new();
    for imp in [0.1, 0.5, 1.0] {
        let mut l = led();
        for i in 0..400 {
            l.learn(
                a(1),
                Learn::new(f(&format!("k.{i}")), Value::Int(i), y(0.0)).with_imp(imp),
            )
            .unwrap();
        }
        counts.push(l.ranked(a(1), y(20.0)).len());
    }
    assert!(counts[0] < counts[1] && counts[1] < counts[2], "{counts:?}");
}

#[test]
fn suspension_removes_age() {
    let views: Vec<_> = [1.0, 5.0e9]
        .iter()
        .map(|gap| {
            let mut l = led();
            l.learn(
                a(1),
                Learn::new(f("x"), Value::Int(1), y(0.0)).with_imp(1.0),
            )
            .unwrap();
            l.suspend(a(1), y(1.0)).unwrap();
            l.resume(a(1), y(1.0 + gap)).unwrap();
            l.view(a(1), y(2.0 + gap), 40)
        })
        .collect();
    assert_eq!(views[0], views[1]);
    let mut l = led();
    l.learn(
        a(1),
        Learn::new(f("x"), Value::Int(1), y(0.0)).with_imp(1.0),
    )
    .unwrap();
    l.suspend(a(1), y(1.0)).unwrap();
    l.resume(a(1), y(1.0e9)).unwrap();
    let v = l.view(a(1), y(1.0e9 + 1.0), 40);
    assert_eq!(v.items[0].age_years, 2.0);
    assert!(!serde_json::to_string(&v).unwrap().contains("\"t\""));
}

#[test]
fn rehearsal_helps_and_is_order_free() {
    let survivors = |rehearse: bool| {
        let mut l = led();
        for i in 0..300 {
            let k = f(&format!("k.{i}"));
            l.learn(
                a(1),
                Learn::new(k.clone(), Value::Int(1), y(0.0)).with_imp(0.3),
            )
            .unwrap();
            if rehearse {
                for m in [0.02, 0.1, 0.5, 2.0] {
                    l.rehearse(a(1), &k, y(m)).unwrap();
                }
            }
        }
        l.ranked(a(1), y(10.0)).len()
    };
    assert!(survivors(true) > survivors(false));
    for seed in 0..200u64 {
        let run = |order: [f64; 3]| {
            let mut l = Ledger::new(WorldSeed(seed));
            l.learn(
                a(1),
                Learn::new(f("x"), Value::Int(1), y(0.0)).with_imp(0.2),
            )
            .unwrap();
            for m in order {
                let _ = l.rehearse(a(1), &f("x"), y(m));
            }
            l.can_assert(a(1), "x", None, y(12.0))
        };
        assert_eq!(run([1.0, 3.0, 9.0]), run([9.0, 3.0, 1.0]), "seed {seed}");
    }
}

#[test]
fn distortion_shapes() {
    let mut l = led();
    for i in 0..300 {
        l.learn(
            a(1),
            Learn::new(f(&format!("n.{i}")), Value::Int(1000), y(0.0)).with_imp(0.4),
        )
        .unwrap();
        l.learn(
            a(1),
            Learn::new(f(&format!("z.{i}")), Value::Int(0), y(0.0)).with_imp(0.4),
        )
        .unwrap();
        l.learn(
            a(1),
            Learn::new(f(&format!("name.{i}")), Value::text("Anna"), y(0.0))
                .with_imp(0.4)
                .with_alts(vec![Value::text("Anja"), Value::text("Hanna")]),
        )
        .unwrap();
        l.learn(
            a(1),
            Learn::new(f(&format!("s.{i}")), Value::text("blue"), y(0.0)).with_imp(0.4),
        )
        .unwrap();
    }
    let v = l.view(a(1), y(3.0), 200);
    let items = l.ranked(a(1), y(3.0));
    // The short ranking is the head of the whole one.
    for n in [1, 8, 1000] {
        let keep = |x: &FactId| !x.as_str().starts_with("z.");
        let whole: Vec<Ranked> = items
            .iter()
            .filter(|r| keep(&r.item.fact) && !r.item.value.is_blurred())
            .take(n)
            .cloned()
            .collect();
        assert_eq!(l.ranked_first(a(1), y(3.0), n, keep), whole);
    }
    let changed: Vec<&Value> = items
        .iter()
        .filter(|r| r.item.fact.as_str().starts_with("n.") && r.item.value != Value::Int(1000))
        .map(|r| &r.item.value)
        .collect();
    assert!(!changed.is_empty());
    assert!(changed.iter().all(|x| **x != Value::Int(1000)));
    assert!(items
        .iter()
        .any(|r| r.item.fact.as_str().starts_with("z.") && r.item.value != Value::Int(0)));
    assert!(items
        .iter()
        .any(|r| r.item.fact.as_str().starts_with("name.") && r.item.value != Value::text("Anna")));
    assert!(items
        .iter()
        .filter(|r| r.item.fact.as_str().starts_with("name."))
        .all(|r| ["Anna", "Anja", "Hanna"].contains(&r.item.value.as_str().unwrap())));
    assert!(items
        .iter()
        .any(|r| r.item.fact.as_str().starts_with("s.") && r.item.value == Value::Blurred));
    let stored = &l.memory(a(1)).unwrap().records[&f("n.0")][0];
    assert_eq!(stored.value, Value::Int(1000));
    assert!(!serde_json::to_string(&v).unwrap().contains("distort"));
}

#[test]
fn many_suspensions_stay_bounded() {
    let mut l = led();
    let mut k = 0;
    for g in 0..300 {
        let t0 = g as f64 * 2.0;
        for _ in 0..50 {
            l.learn(
                a(1),
                Learn::new(f(&format!("k.{k}")), Value::text("some value"), y(t0)).with_imp(0.9),
            )
            .unwrap();
            k += 1;
        }
        l.suspend(a(1), y(t0 + 0.5)).unwrap();
        l.resume(a(1), y(t0 + 1.5)).unwrap();
    }
    let t = y(700.0);
    let v = l.view(a(1), t, 1000);
    assert!(v.items.len() <= 200);
    let chars: usize = v
        .items
        .iter()
        .map(|i| we_core::canon::to_canon_string(i).unwrap().chars().count())
        .sum();
    assert!(chars <= 8000);
    l.forget_tick(t, None);
    assert_eq!(l.view(a(1), t, 1000), v);
}

#[test]
fn determinism_of_order() {
    let facts: Vec<(String, f64, f64)> = (0..40)
        .map(|i| (format!("k.{i}"), (i % 7) as f64 * 0.3, (i % 5) as f64 * 0.2))
        .collect();
    let build = |order: &[usize]| {
        let mut l = led();
        for &i in order {
            let (k, t, imp) = &facts[i];
            l.learn(
                a(1),
                Learn::new(f(k), Value::Int(i as i64), y(*t)).with_imp(*imp),
            )
            .unwrap();
        }
        l
    };
    let fwd: Vec<usize> = (0..40).collect();
    let mut shuffled = fwd.clone();
    Stream::root(WorldSeed(9))
        .sub("shuffle")
        .seq()
        .shuffle(&mut shuffled);
    let (l1, l2) = (build(&fwd), build(&shuffled));
    assert_eq!(
        serde_json::to_string(&l1).unwrap(),
        serde_json::to_string(&l2).unwrap()
    );
    // forget ticks at shuffled times give identical views
    let (mut t1, mut t2) = (l1.clone(), l1.clone());
    for x in [1.0, 5.0, 20.0] {
        t1.forget_tick(y(x), None);
    }
    for x in [20.0, 1.0, 5.0] {
        t2.forget_tick(y(x), None);
    }
    for q in [0.5, 3.0, 30.0] {
        assert_eq!(t1.view(a(1), y(q), 200), l1.view(a(1), y(q), 200));
        assert_eq!(t2.view(a(1), y(q), 200), l1.view(a(1), y(q), 200));
    }
    // two importances, either order
    let two = |first: f64, second: f64| {
        let mut l = led();
        l.learn(
            a(1),
            Learn::new(f("x"), Value::Int(1), y(0.0)).with_imp(first),
        )
        .unwrap();
        l.learn(
            a(1),
            Learn::new(f("x"), Value::Int(1), y(0.0)).with_imp(second),
        )
        .unwrap();
        serde_json::to_string(&l).unwrap()
    };
    assert_eq!(two(0.2, 0.8), two(0.8, 0.2));
}

#[test]
fn idempotent_learn_and_snapshot_round_trip() {
    let mut l = led();
    let id1 = l
        .learn(a(1), Learn::new(f("x"), Value::Int(1), y(0.0)))
        .unwrap();
    let id2 = l
        .learn(a(1), Learn::new(f("x"), Value::Int(1), y(0.0)))
        .unwrap();
    assert_eq!(id1, id2);
    assert_eq!(id1.0.len(), 20);
    assert_eq!(l.memory(a(1)).unwrap().records[&f("x")].len(), 1);
    l.learn(
        a(1),
        Learn::new(f("old"), Value::Int(1), y(0.0)).with_imp(0.0),
    )
    .unwrap();
    l.set_truth(f("x"), Value::Int(2), y(0.0)).unwrap();
    l.god()
        .plant(
            WorldEvidence::new(EvidenceId(1), y(0.0), PlaceId(5))
                .with(f("ev.x"), Value::Bool(true)),
            vec![(f("ev.cause"), Value::text("fox"))],
        )
        .unwrap();
    l.suspend(a(1), y(1.0)).unwrap();
    l.resume(a(1), y(2.0)).unwrap();
    l.forget_tick(y(50.0), None);
    let text = serde_json::to_string(&l).unwrap();
    let back: Ledger = serde_json::from_str(&text).unwrap();
    assert_eq!(back, l);
    assert_eq!(serde_json::to_string(&back).unwrap(), text);
    for q in [0.0, 3.0, 60.0] {
        assert_eq!(back.view(a(1), y(q), 40), l.view(a(1), y(q), 40));
    }
    let s = l.to_snapshot();
    assert_eq!(Ledger::from_snapshot(s.clone()).unwrap(), l);
    assert_eq!(
        Ledger::from_snapshot(LedgerSnapshot { version: 9, ..s }),
        Err(KnowledgeError::Version(9))
    );
}

#[test]
fn seen_repeats_merge_into_rehearsals() {
    let mut l = led();
    let id = l
        .learn(a(1), Learn::new(f("x"), Value::Int(1), y(0.0)))
        .unwrap();
    let id2 = l
        .learn(a(1), Learn::new(f("x"), Value::Int(1), y(0.1)))
        .unwrap();
    assert_eq!(id, id2);
    let recs = &l.memory(a(1)).unwrap().records[&f("x")];
    assert_eq!((recs.len(), recs[0].rehearsals.len()), (1, 1));
    let mut off = Ledger::with_config(
        WorldSeed(3),
        KnowledgeConfig {
            merge_seen_repeats: false,
            ..Default::default()
        },
    );
    off.learn(a(1), Learn::new(f("x"), Value::Int(1), y(0.0)))
        .unwrap();
    off.learn(a(1), Learn::new(f("x"), Value::Int(1), y(0.1)))
        .unwrap();
    assert_eq!(off.memory(a(1)).unwrap().records[&f("x")].len(), 2);
}

/// The same said again by the same people is one memory heard again; from others or another word it is a new one.
#[test]
fn hearing_the_same_again_is_a_rehearsal() {
    let mut l = led();
    let from = |s: &str| Provenance::One(TellerRef::known(PersonRef::name(s)));
    let mut hear = |who: &str, v: i64, t: f64| {
        l.learn(
            a(1),
            Learn::new(f("x"), Value::Int(v), y(t))
                .with_source(MemorySource::Heard)
                .with_from(from(who)),
        )
        .unwrap();
        l.memory(a(1)).unwrap().records[&f("x")].len()
    };
    let n: Vec<usize> = (0..50).map(|i| hear("Anna", 1, i as f64 * 0.003)).collect();
    assert!(n.iter().all(|n| *n == 1), "{n:?}");
    assert_eq!((hear("Bo", 1, 0.2), hear("Anna", 2, 0.2)), (2, 3));
}

/// A pass drops the rehearsals that tell nothing any more: the list stays short, the memory stays what it was.
#[test]
fn a_pass_thins_the_rehearsals_and_changes_no_answer() {
    for seed in 0..40u64 {
        let mut l = Ledger::new(WorldSeed(seed));
        l.learn(
            a(1),
            Learn::new(f("x"), Value::Int(100), y(0.0)).with_imp(0.3),
        )
        .unwrap();
        let mut whole = l.clone();
        for i in 1..1000 {
            let t = y(i as f64 * 0.003);
            l.rehearse(a(1), &f("x"), t).unwrap();
            whole.rehearse(a(1), &f("x"), t).unwrap();
            if i % 7 == 0 {
                l.forget_tick(t, None);
            }
        }
        let n = l.memory(a(1)).unwrap().records[&f("x")][0].rehearsals.len();
        assert!(n < 150, "seed {seed}: {n}");
        for q in [3.0, 4.0, 10.0, 40.0, 200.0] {
            let (x, z) = (
                l.belief(a(1), &f("x"), y(q)),
                whole.belief(a(1), &f("x"), y(q)),
            );
            assert_eq!(x.is_some(), z.is_some(), "seed {seed} at {q}");
            if let (Some(x), Some(z)) = (x, z) {
                assert_eq!(x.value, z.value);
                assert!((x.r - z.r).abs() < 1e-9, "{} {}", x.r, z.r);
            }
        }
    }
}

fn oracle_json(obs: &[(&str, serde_json::Value)]) -> serde_json::Value {
    serde_json::json!({"observations": obs.iter().map(|(k, v)| serde_json::json!({"fact": k, "value": v})).collect::<Vec<_>>()})
}

#[test]
fn experiments() {
    let mut l = led();
    let t0 = y(0.0);
    l.learn(
        a(1),
        Learn::new(f("theory.heavy_falls_faster"), Value::Bool(true), t0)
            .with_source(MemorySource::Guess)
            .with_conf(0.5)
            .with_imp(1.0),
    )
    .unwrap();
    let q = Query {
        theory: Some(f("theory.heavy_falls_faster")),
        predicts: [(f("obs.heavy_first"), Value::Bool(true))]
            .into_iter()
            .collect(),
        importance: None,
        setup: Value::text("drop two stones"),
    };
    let calls = Cell::new(0);
    let ok = |_: &Query| {
        calls.set(calls.get() + 1);
        oracle_json(&[("obs.heavy_first", serde_json::json!(true))])
    };
    let r = l.experiment(a(1), &q, &ok, t0).unwrap();
    assert_eq!(r.matched, Some(true));
    assert_eq!(r.theory_confidence, Some(0.75));
    let keys: Vec<String> = serde_json::to_value(&r)
        .unwrap()
        .as_object()
        .unwrap()
        .keys()
        .cloned()
        .collect();
    assert_eq!(keys, vec!["matched", "observed", "theory_confidence"]);
    let again = l.experiment(a(1), &q, &ok, t0).unwrap();
    assert_eq!((again, calls.get()), (r, 1));
    // mismatch
    let mut l2 = led();
    l2.learn(
        a(1),
        Learn::new(f("theory.heavy_falls_faster"), Value::Bool(true), t0)
            .with_source(MemorySource::Guess)
            .with_conf(0.5)
            .with_imp(1.0),
    )
    .unwrap();
    let bad = |_: &Query| oracle_json(&[("obs.heavy_first", serde_json::json!(false))]);
    let r2 = l2.experiment(a(1), &q, &bad, t0).unwrap();
    assert_eq!(r2.theory_confidence, Some(0.25));
    let it = l2
        .view(a(1), y(0.01), 40)
        .items
        .into_iter()
        .find(|i| i.fact.as_str() == "theory.heavy_falls_faster")
        .unwrap();
    assert!(it.confidence < 0.5 && it.value == Value::Bool(true));
    // leaks
    let mut l3 = led();
    for raw in [
        serde_json::json!({"observations": [], "truth": 1}),
        serde_json::json!({"observations": [{"fact": "a.b", "value": 1, "why": "x"}]}),
        serde_json::json!({"observations": [{"fact": "a.b", "value": {"nested": 1}}]}),
        serde_json::json!({"observations": [{"fact": "a.b", "value": "undeclared"}]}),
    ] {
        let o = move |_: &Query| raw.clone();
        assert!(matches!(
            l3.experiment(a(1), &Query::default(), &o, t0),
            Err(KnowledgeError::OracleLeak(_))
        ));
    }
    assert!(l3.memory(a(1)).is_none(), "nothing written");
    l3.declare_observable(f("a.b"), ["green".to_string()]);
    let o = |_: &Query| oracle_json(&[("a.b", serde_json::json!("green"))]);
    assert_eq!(
        l3.experiment(a(1), &Query::default(), &o, t0)
            .unwrap()
            .observed,
        vec![f("a.b")]
    );
}

#[test]
fn refuted_theory_stays_down() {
    for seed in 0..60u64 {
        let mut l = Ledger::new(WorldSeed(seed));
        l.learn(
            a(1),
            Learn::new(f("th"), Value::Bool(true), y(0.0))
                .with_source(MemorySource::Guess)
                .with_conf(0.5)
                .with_imp(0.6),
        )
        .unwrap();
        let q = Query {
            theory: Some(f("th")),
            predicts: [(f("o.x"), Value::Bool(true))].into_iter().collect(),
            importance: Some(0.2),
            setup: Value::Null,
        };
        let bad = |_: &Query| oracle_json(&[("o.x", serde_json::json!(false))]);
        l.experiment(a(1), &q, &bad, y(0.1)).unwrap();
        let mut last = 1.0;
        for t in [0.2, 0.5, 1.0, 3.0, 8.0] {
            if let Some(b) = l.belief(a(1), &f("th"), y(t)) {
                assert!(b.eff <= last + 1e-12 && b.stated <= 0.25, "seed {seed}");
                last = b.eff;
            }
        }
    }
}

/// What was rehearsed for twenty years has a higher R than what replaced it a day ago, yet it does not
/// come back while the new value is remembered (DECISIONS.md 34).
#[test]
fn a_replaced_value_does_not_come_back_while_its_successor_lives() {
    let day = |n: i64| y(0.0).saturating_add(we_core::time::Span::std_days(n));
    let (fact, old, new) = (
        f("home.address"),
        Value::text("s1.h1"),
        Value::text("s2.h2"),
    );
    let mut held = 0;
    for seed in 0..30u64 {
        let mut l = Ledger::new(WorldSeed(seed));
        l.learn(
            a(1),
            Learn::new(fact.clone(), old.clone(), day(0)).with_imp(0.85),
        )
        .unwrap();
        let mut last = 0;
        while last < 20 * 365 {
            last += 30;
            l.rehearse(a(1), &fact, day(last)).unwrap();
        }
        // Some forget the address, or remember it wrong, in spite of all.
        let Some(b) = l.belief(a(1), &fact, day(last)).filter(|b| b.value == old) else {
            continue;
        };
        held += 1;
        l.learn(
            a(1),
            Learn::new(fact.clone(), new.clone(), day(last + 1))
                .with_imp(0.85)
                .with_supersedes(b.record.id),
        )
        .unwrap();
        for n in [1, 2, 20] {
            let now = l.belief(a(1), &fact, day(last + 1 + n)).map(|b| b.value);
            assert_eq!(
                now,
                Some(new.clone()),
                "seed {seed}, {n} days after the change"
            );
        }
    }
    assert!(held > 0, "no seed kept the former address");
}

#[test]
fn evidence() {
    let mut l = led();
    let place = PlaceId(5);
    let ev = WorldEvidence {
        salience: 1.0,
        hidden_cause: Some(Value::text("the miller")),
        ..WorldEvidence::new(EvidenceId(1), y(6.0), place)
            .with(f("mill.door"), Value::text("forced"))
    };
    l.god()
        .plant(
            ev.clone(),
            vec![(f("mill.door"), Value::text("opened with a key"))],
        )
        .unwrap();
    assert!(matches!(
        l.god().plant(ev, vec![]),
        Err(KnowledgeError::Event(_))
    ));
    assert!(l.view(a(1), y(7.0), 40).items.is_empty());
    assert!(l
        .perceive_evidence(a(1), y(7.0), PlaceId(6), 1.0)
        .unwrap()
        .is_empty());
    assert!(l
        .perceive_evidence(a(1), y(5.0), place, 1.0)
        .unwrap()
        .is_empty());
    assert_eq!(
        l.perceive_evidence(a(1), y(7.0), place, 1.0).unwrap(),
        vec![f("mill.door")]
    );
    assert_eq!(
        l.can_assert(a(1), "mill.door", None, y(5.5)),
        Verdict::Unknown
    );
    assert!(!serde_json::to_string(&l.view(a(1), y(8.0), 40))
        .unwrap()
        .contains("miller"));
    assert_eq!(
        l.god().peek(&f("mill.door"), y(7.0)),
        Some(Value::text("opened with a key"))
    );
    // a second visit rehearses instead of adding records (B8)
    l.perceive_evidence(a(1), y(7.5), place, 1.0).unwrap();
    assert_eq!(l.memory(a(1)).unwrap().records[&f("mill.door")].len(), 1);
    // salience 0.3 x 100
    let mut m = led();
    for i in 0..100 {
        m.god()
            .plant(
                WorldEvidence {
                    salience: 0.3,
                    ..WorldEvidence::new(EvidenceId(100 + i), y(0.0), place)
                        .with(f(&format!("c.{i}")), Value::Bool(true))
                },
                vec![],
            )
            .unwrap();
    }
    let n = m.perceive_evidence(a(1), y(1.0), place, 1.0).unwrap().len();
    assert!((10..=55).contains(&n), "{n}");
    // B7: revisits find more
    let n2 = m.perceive_evidence(a(1), y(1.1), place, 1.0).unwrap().len();
    assert!(n2 > 0);
}

#[test]
fn suspended_agents_cannot_write() {
    let mut l = led();
    l.learn(a(1), Learn::new(f("x"), Value::Int(1), y(0.0)))
        .unwrap();
    assert!(matches!(
        l.suspend(a(1), y(-1.0)),
        Err(KnowledgeError::Gap(_))
    ));
    l.suspend(a(1), y(1.0)).unwrap();
    assert_eq!(
        l.suspend(a(1), y(2.0)),
        Err(KnowledgeError::Gap("already suspended"))
    );
    assert_eq!(
        l.learn(a(1), Learn::new(f("y"), Value::Int(1), y(2.0))),
        Err(KnowledgeError::Dead)
    );
    assert_eq!(l.rehearse(a(1), &f("x"), y(2.0)), Err(KnowledgeError::Dead));
    assert_eq!(
        l.perceive_evidence(a(1), y(2.0), PlaceId(1), 1.0),
        Err(KnowledgeError::Dead)
    );
    let o = |_: &Query| oracle_json(&[]);
    assert_eq!(
        l.experiment(a(1), &Query::default(), &o, y(2.0)),
        Err(KnowledgeError::Dead)
    );
    assert!(
        l.check_alive(a(1), y(1.0)).is_ok(),
        "the start instant is alive"
    );
    l.resume(a(1), y(3.0)).unwrap();
    assert!(l.check_alive(a(1), y(3.0)).is_ok());
    assert!(l.perceive_evidence(a(1), y(3.0), PlaceId(1), 1.0).is_ok());
    assert!(matches!(
        l.resume(a(1), y(4.0)),
        Err(KnowledgeError::Gap(_))
    ));
}

#[test]
fn views_are_copies_and_budgeted() {
    let mut l = led();
    l.learn(
        a(1),
        Learn::new(f("big"), Value::text("x".repeat(9000)), y(0.0)).with_imp(1.0),
    )
    .unwrap();
    for i in 0..10 {
        l.learn(
            a(1),
            Learn::new(f(&format!("s.{i}")), Value::Int(i), y(0.0)),
        )
        .unwrap();
    }
    let p = l.port(a(1), y(0.01));
    let mut v = p.view(40);
    assert_eq!((v.items.len(), v.omitted), (10, 1));
    v.items.clear();
    assert_eq!(p.view(40).items.len(), 10);
    assert_eq!(p.view(3).items.len(), 3);
    assert_eq!(p.view(500).items.len(), 10);
}

#[test]
fn telling_rules() {
    assert_eq!(heard_confidence_share(1.0), 0.7);
    assert_eq!(heard_confidence(None), 0.35);
    assert_eq!(
        heard_confidence(Some(&Tie {
            trust: -100,
            ..Default::default()
        })),
        0.0
    );
    let mut l = led();
    let (anna, bo) = (a(1), a(2));
    let t = y(0.0);
    l.learn(anna, Learn::new(f("town.bridge"), Value::text("broken"), t))
        .unwrap();
    l.learn(anna, Learn::new(f("town.mayor"), Value::text("Ivo"), t))
        .unwrap();
    let base = HeardUtterance {
        speaker: TellerRef::new(Some(anna), PersonRef::name("Anna")),
        text: Some("the bridge is broken".into()),
        level: HearLevel::Words,
        understood: Understand::Full,
        about: vec![],
        claims: Default::default(),
        gist: None,
        addressed: true,
        importance: None,
    };
    let now = y(0.1);
    assert!(from_utterance(
        &mut l,
        bo,
        &HeardUtterance {
            level: HearLevel::Voice,
            ..base.clone()
        },
        0.5,
        now
    )
    .unwrap()
    .is_empty());
    assert!(from_utterance(
        &mut l,
        bo,
        &HeardUtterance {
            understood: Understand::Foreign,
            ..base.clone()
        },
        0.5,
        now
    )
    .unwrap()
    .is_empty());
    assert!(from_utterance(
        &mut l,
        bo,
        &HeardUtterance {
            understood: Understand::None,
            ..base.clone()
        },
        0.5,
        now
    )
    .unwrap()
    .is_empty());
    assert!(from_utterance(
        &mut l,
        bo,
        &HeardUtterance {
            understood: Understand::Gist,
            ..base.clone()
        },
        0.5,
        now
    )
    .unwrap()
    .is_empty());
    let g = from_utterance(
        &mut l,
        bo,
        &HeardUtterance {
            understood: Understand::Gist,
            gist: Some(Value::text("bridge")),
            ..base.clone()
        },
        0.5,
        now,
    )
    .unwrap();
    assert_eq!(
        l.belief(bo, &g[0], now).unwrap().value,
        Value::text("bridge")
    );
    let u = HeardUtterance {
        about: vec![f("town.bridge"), f("town.unknown")],
        claims: [(f("town.mayor"), Value::text("Ula"))]
            .into_iter()
            .collect(),
        ..base.clone()
    };
    let keys = from_utterance(&mut l, bo, &u, 0.0, now).unwrap();
    assert!(keys.iter().any(|k| k.as_str().starts_with("heard.anna.")));
    assert!(keys.contains(&f("about.anna.town.bridge")));
    assert!(!keys.iter().any(|k| k.as_str().contains("unknown")));
    let mayor = l.belief(bo, &f("about.anna.town.mayor"), now).unwrap();
    assert_eq!(
        (mayor.record.source, mayor.record.conf),
        (MemorySource::Lie, 0.0)
    );
    let it = l
        .view(bo, now, 40)
        .items
        .into_iter()
        .find(|i| i.fact.as_str() == "about.anna.town.mayor")
        .unwrap();
    assert_eq!(it.source, MemorySource::Heard);
    assert_eq!(it.from, PortProvenance::One(PersonRef::name("Anna")));
    // B2: a stated own name never becomes the listener's self.name
    let named = HeardUtterance {
        claims: [(f("self.name"), Value::text("Anna"))]
            .into_iter()
            .collect(),
        ..base.clone()
    };
    from_utterance(&mut l, bo, &named, 0.5, now).unwrap();
    assert!(l.belief(bo, &f("self.name"), now).is_none());
    // note_told, seen_by, reading
    let told = note_told(
        &mut l,
        anna,
        &PersonRef::name("Anna"),
        &[f("town.bridge")],
        y(0.2),
        None,
    )
    .unwrap();
    assert_eq!(told, vec![f("told.anna.town.bridge")]);
    assert!(l.memory(anna).unwrap().records[&f("town.bridge")][0]
        .rehearsals
        .contains(&y(0.2)));
    assert_eq!(
        note_seen_by(
            &mut l,
            anna,
            &[PersonRef::name("Bo")],
            &f("act.steal"),
            y(0.2)
        )
        .unwrap(),
        vec![f("seen_by.bo.act.steal")]
    );
    let author = TellerRef::known(PersonRef::name("Scribe"));
    assert_eq!(
        from_reading(
            &mut l,
            bo,
            &Reading::Text("one line\n\n".into()),
            &author,
            now,
            None,
            None
        )
        .unwrap()
        .len(),
        1
    );
    let m = Reading::Facts(
        [(f("map.river"), Value::text("east"))]
            .into_iter()
            .collect(),
    );
    assert_eq!(
        from_reading(&mut l, bo, &m, &author, now, None, None).unwrap(),
        vec![f("map.river")]
    );
    assert!(contradiction(
        &l,
        anna,
        &f("town.mayor"),
        &Value::text("Ula"),
        now
    ));
    assert!(!contradiction(
        &l,
        anna,
        &f("town.nothing"),
        &Value::text("Ula"),
        now
    ));
}

fn rumor_cfg() -> RumorConfig {
    RumorConfig {
        w_close: 1.0,
        w_importance: 0.0,
        w_novelty: 0.0,
        w_talk: 0.0,
        distort: 0.0,
        ..Default::default()
    }
}

#[test]
fn rumor_passing() {
    let mut l = led();
    let (anna, bo, cy) = (a(1), a(2), a(3));
    let t = y(0.0);
    l.learn(
        anna,
        Learn::new(f("self.name"), Value::text("Anna"), t).with_imp(1.0),
    )
    .unwrap();
    l.learn(anna, Learn::new(f("town.bridge"), Value::text("broken"), t))
        .unwrap();
    let tie = Tie {
        close: 100,
        trust: 100,
        last: None,
    };
    let cfg = rumor_cfg();
    let rng = Stream::root(WorldSeed(1)).sub("meet");
    let m = Meeting {
        teller: anna,
        hearer: bo,
        teller_ref: PersonRef::name("Anna"),
        hearer_ref: PersonRef::name("Bo"),
        tie_ab: Some(&tie),
        tie_ba: Some(&tie),
        talk_share: None,
        hearer_salience: None,
    };
    let now = y(0.01);
    let mut l_copy = l.clone();
    let passed = pass_facts(&mut l, &m, now, rng, &cfg).unwrap();
    assert_eq!(
        passed,
        vec![f("about.anna.self.name"), f("about.anna.town.bridge")]
    );
    assert_eq!(
        pass_facts(&mut l_copy, &m, now, rng, &cfg).unwrap(),
        passed,
        "deterministic"
    );
    let b = l.belief(bo, &f("about.anna.self.name"), now).unwrap();
    assert!(b.record.conf <= 0.7);
    assert_eq!(
        b.record.from.view(),
        PortProvenance::One(PersonRef::name("Anna"))
    );
    assert!(l.belief(bo, &f("self.name"), now).is_none());
    assert!(l.belief(anna, &f("told.bo.town.bridge"), now).is_some());
    let m2 = Meeting {
        teller: bo,
        hearer: cy,
        teller_ref: PersonRef::name("Bo"),
        hearer_ref: PersonRef::name("Cy"),
        ..m.clone()
    };
    let p2 = pass_facts(&mut l, &m2, y(0.02), rng, &cfg).unwrap();
    assert!(p2.contains(&f("about.anna.town.bridge")));
    let c = l.belief(cy, &f("about.anna.town.bridge"), y(0.02)).unwrap();
    assert_eq!(
        c.record.from.view(),
        PortProvenance::Chain(vec![PersonRef::name("Bo"), PersonRef::name("Anna")])
    );
    assert!(c.record.conf < b.record.conf, "hop decay and trust");
    let zero = RumorConfig {
        w_close: 0.0,
        ..cfg.clone()
    };
    let mut l3 = l_copy.clone();
    assert!(pass_facts(
        &mut l3,
        &Meeting {
            hearer: a(9),
            ..m.clone()
        },
        now,
        rng,
        &zero
    )
    .unwrap()
    .is_empty());
    // lazy memory creation
    let mut l4 = led();
    assert!(meet(
        &mut l4,
        &Meeting {
            teller: a(7),
            hearer: a(8),
            ..m.clone()
        },
        now,
        rng,
        &cfg
    )
    .unwrap()
    .is_empty());
    assert!(l4.memory(a(8)).is_none());
    assert_ne!(distort(&Value::Int(10), 0.9), Value::Int(10));
    assert_eq!(distort(&Value::Bool(true), 0.3), Value::Bool(false));
    assert_eq!(distort(&Value::text("x"), 0.3), Value::text("x"));
}

#[test]
fn nobody_is_told_his_own_news() {
    let mut l = led();
    let (anna, bo, cy) = (a(1), a(2), a(3));
    l.learn(
        anna,
        Learn::new(f("town.bridge"), Value::text("broken"), y(0.0)).with_imp(1.0),
    )
    .unwrap();
    let tie = Tie {
        close: 100,
        trust: 100,
        last: None,
    };
    let (cfg, rng) = (rumor_cfg(), Stream::root(WorldSeed(1)).sub("meet"));
    let m = |teller: ActorId, hearer: ActorId| Meeting {
        teller,
        hearer,
        teller_ref: PersonRef::actor(teller),
        hearer_ref: PersonRef::actor(hearer),
        tie_ab: Some(&tie),
        tie_ba: Some(&tie),
        talk_share: None,
        hearer_salience: None,
    };
    let key = f(&format!(
        "about.{}.town.bridge",
        PersonRef::actor(anna).slug()
    ));
    assert_eq!(
        pass_facts(&mut l, &m(anna, bo), y(0.01), rng, &cfg).unwrap(),
        vec![key.clone()]
    );
    assert!(
        pass_facts(&mut l, &m(bo, anna), y(0.02), rng, &cfg)
            .unwrap()
            .is_empty(),
        "she told him"
    );
    assert_eq!(
        pass_facts(&mut l, &m(bo, cy), y(0.02), rng, &cfg).unwrap(),
        vec![key.clone()]
    );
    // also when it went through another mouth
    assert!(pass_facts(&mut l, &m(cy, anna), y(0.03), rng, &cfg)
        .unwrap()
        .is_empty());
    assert!(l.belief(anna, &key, y(0.03)).is_none());
}

#[test]
fn rumor_secrets_need_trust() {
    let mut l = led();
    l.learn(
        a(1),
        Learn::new(f("secret.cache"), Value::text("under the oak"), y(0.0)),
    )
    .unwrap();
    let cfg = rumor_cfg();
    let close = Tie {
        close: 100,
        trust: 0,
        last: None,
    };
    let m = Meeting {
        teller: a(1),
        hearer: a(2),
        teller_ref: PersonRef::name("Anna"),
        hearer_ref: PersonRef::name("Bo"),
        tie_ab: Some(&close),
        tie_ba: Some(&close),
        talk_share: None,
        hearer_salience: None,
    };
    assert!(
        pass_facts(&mut l, &m, y(0.01), Stream::root(WorldSeed(1)), &cfg)
            .unwrap()
            .is_empty()
    );
    let trusted = Tie {
        close: 100,
        trust: 100,
        last: None,
    };
    let m2 = Meeting {
        tie_ba: Some(&trusted),
        ..m
    };
    assert_eq!(
        pass_facts(&mut l, &m2, y(0.01), Stream::root(WorldSeed(1)), &cfg)
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn upkeep_runs_once_a_day() {
    let mut l = led();
    l.learn(
        a(1),
        Learn::new(f("x"), Value::Int(1), y(0.0)).with_imp(0.0),
    )
    .unwrap();
    let mut u = Upkeep::default();
    let r = u.daily_tick(&mut [&mut l], y(100.0), 1440);
    assert_eq!(r.gone, vec![(a(1), f("x"))]);
    let again = u.daily_tick(&mut [&mut l], y(100.0), 1440);
    assert!(again.gone.is_empty() && again.day == r.day);
    l.learn(
        a(1),
        Learn::new(f("y"), Value::Int(1), y(100.0)).with_imp(1.0),
    )
    .unwrap();
    assert!(on_recall(&mut l, a(1), &f("y"), y(100.5)));
    assert!(l.memory(a(1)).unwrap().records[&f("y")][0]
        .rehearsals
        .contains(&y(100.5)));
}

mod port_trait {
    use super::*;
    use crate::knowledge::seed::{first_life_rows, ingest, KnowledgeService};
    use we_contracts::consistency::memory_topic_errors;
    use we_contracts::genesis::{GenesisSpec, TechTier};
    use we_contracts::keys::*;
    use we_contracts::ports::Knowledge;
    use we_contracts::scales::Sex;
    use we_contracts::simple::SimpleValue;
    use we_contracts::world::*;
    use we_core::units::Money;

    fn home() -> HomeSetup {
        let site = SiteId {
            cell: CellId(1),
            nth: 0,
        };
        HomeSetup {
            city_id: site,
            city_kind: TierKey::new("town").unwrap(),
            housing: PropKey::new("house").unwrap(),
            occupation: PropKey::new("miller").unwrap(),
            workplace: PropKey::new("mill").unwrap(),
            address: "3 River Lane".into(),
            currency: CurrencyKey::new("crown").unwrap(),
            monthly_income: Money(1200),
            monthly_rent: Money(300),
            savings: Money(50),
            people: vec![KnownPerson {
                person_id: PersonId(77),
                name: "Ivo".into(),
                relation: RelationKey::new("brother").unwrap(),
                settlement_id: site,
                city: "Oakford".into(),
                sex: None,
                occupation: None,
                in_town: false,
                age_years: None,
                lives_in: None,
                mother: None,
                father: None,
            }],
            belongings: vec![GoodId::new("knife").unwrap()],
            point: ScenePoint {
                planet: PlanetRef {
                    seed: WorldSeed(1),
                    path: [0, 0, 0, 0, 1],
                    planet_id: PlanetId(9),
                },
                year: CosmicYear(0.0),
                lat: 10.0,
                lon: 20.0,
                cell: CellId(1),
                biome: BiomeKey::new("forest").unwrap(),
                elev_m: 100.0,
                t_mean_c: 10.0,
                is_land: true,
                settlement_id: site,
                settlement_name: "Oakford".into(),
                province_id: ProvinceId(2),
                province_name: "Vale".into(),
                country_id: None,
                country_name: Some("Arden".into()),
                local_people: 900,
                tech: TechTier::DEFAULT,
            },
            in_town: false,
            holder: None,
            land: None,
            store: None,
            houses: Vec::new(),
        }
    }

    #[test]
    fn genesis_rows_cover_topics_and_leak_nothing() {
        let spec = GenesisSpec {
            name: Some("Mara".into()),
            sex: Some(Sex::Female),
            age_years: Some(30.0),
            ..Default::default()
        };
        let rows = first_life_rows(&spec, &home(), a(1), Instant::ZERO);
        assert!(memory_topic_errors(&rows).is_empty());
        let text = serde_json::to_string(
            &rows
                .iter()
                .map(|r| (&r.fact_id, &r.value))
                .collect::<Vec<_>>(),
        )
        .unwrap();
        assert!(!text.contains("forest") && !text.contains("77"), "{text}");
        let k = KnowledgeService;
        let mut l = k.new_ledger(WorldSeed(1));
        assert_eq!(k.ingest(&mut l, &rows), rows.len());
        assert_eq!(k.ingest(&mut l, &rows), 0, "idempotent");
        let top = k.top(&l, a(1), Instant::at_minute(10), 5);
        assert_eq!(top.len(), 5);
        assert_eq!(top[0].fact_id.as_str(), "self.name");
        let dumped = k.dump(&l);
        assert_eq!(k.load(&dumped).unwrap(), l);
        assert!(k.load("{").is_err());
        k.body_lost(&mut l, a(1), Instant::at_minute(20));
        assert_eq!(
            l.check_alive(a(1), Instant::at_minute(30)),
            Err(KnowledgeError::Dead)
        );
        k.body_gained(&mut l, a(1), Instant::at_minute(40));
        assert!(l.check_alive(a(1), Instant::at_minute(40)).is_ok());
    }

    #[test]
    fn batch_is_all_or_nothing() {
        let good = MemoryRow::new(
            a(1),
            f("x.y"),
            SimpleValue::int(1),
            Instant::ZERO,
            MemorySource::Seen,
        );
        let mut bad = good.clone();
        bad.source = MemorySource::Heard;
        let mut l = led();
        assert!(matches!(
            ingest(&mut l, &[good.clone(), bad]),
            Err(KnowledgeError::Row(_))
        ));
        assert!(l.memory(a(1)).is_none());
        let mut heard = good.clone();
        heard.source = MemorySource::Heard;
        heard.frm = Some(a(2));
        heard.fact_id = f("x.z");
        assert_eq!(ingest(&mut l, &[good, heard]).unwrap(), 2);
    }
}

mod bridge {
    use super::*;
    use crate::knowledge::bridge::{learn_percepts, SceneNoticed};
    use crate::senses::attention::Noticed;
    use we_contracts::perception::{Percept, PerceptSource, WhatKey};
    use we_contracts::scales::{BearingKey, PerceptFlag, PerceptLevel, SightLevel};

    #[test]
    fn noticed_percepts_become_seen_facts() {
        let mut l = led();
        let src = PerceptSource::Actor(a(5));
        let p = Percept {
            src,
            level: PerceptLevel::Sight(SightLevel::Face),
            bearing: BearingKey::AheadLeft,
            what: vec![WhatKey::new("posture.sit").unwrap()],
            traits: vec![],
            flags: vec![PerceptFlag::Threat],
            strength: 10.0,
            dist_m: None,
            place: None,
        };
        let stale = Noticed {
            percept: Percept {
                src: PerceptSource::Actor(a(6)),
                ..p.clone()
            },
            stale: true,
        };
        let keys = learn_percepts(
            &mut l,
            a(1),
            &[
                Noticed {
                    percept: p,
                    stale: false,
                },
                stale,
            ],
            &mut |s| (*s == src).then(|| "n1".to_string()),
            y(0.0),
        )
        .unwrap();
        assert!(
            keys.contains(&f("about.n1.seen"))
                && keys.contains(&f("about.n1.where"))
                && keys.contains(&f("about.n1.what.posture.sit"))
        );
        let b = l.belief(a(1), &f("about.n1.seen"), y(0.0)).unwrap();
        assert_eq!((b.value, b.record.conf), (Value::text("face"), 0.9));
        assert!(b.record.imp > 0.5, "threat is salient");
    }

    fn figure(n: u64, lvl: SightLevel, b: BearingKey) -> Percept {
        Percept {
            src: PerceptSource::Actor(a(n)),
            level: PerceptLevel::Sight(lvl),
            bearing: b,
            what: vec![],
            traits: vec![],
            flags: vec![],
            strength: 1.0,
            dist_m: None,
            place: None,
        }
    }

    /// REQ-SPACE-4: the metres and the place id of a percept are internal; no memory holds them.
    #[test]
    fn the_distance_of_a_percept_never_reaches_the_memory() {
        let learned = |dist_m: Option<f64>, place: Option<PlaceId>| {
            let mut l = led();
            let p = Percept {
                dist_m,
                place,
                ..figure(5, SightLevel::Figure, BearingKey::Ahead)
            };
            let row = Noticed {
                percept: p,
                stale: false,
            };
            let keys = learn_percepts(
                &mut l,
                a(1),
                &[row],
                &mut |_| Some("n1".to_string()),
                y(0.0),
            )
            .unwrap();
            assert!(keys.contains(&f("about.n1.seen")), "{keys:?}");
            l
        };
        assert_eq!(learned(Some(3.217), Some(PlaceId(7))), learned(None, None));
    }

    #[test]
    fn a_percept_flagged_stale_is_not_a_current_sighting() {
        // attention returns plain percepts; a carried one carries PerceptFlag::Stale (s08 3.14, B12)
        let mut l = led();
        let mut p = figure(5, SightLevel::Figure, BearingKey::Ahead);
        p.flags.push(PerceptFlag::Stale);
        let keys = learn_percepts(
            &mut l,
            a(1),
            &[Noticed {
                percept: p,
                stale: false,
            }],
            &mut |_| Some("n1".to_string()),
            y(0.0),
        )
        .unwrap();
        assert!(keys.is_empty(), "{keys:?}");
        assert!(l.belief(a(1), &f("about.n1.seen"), y(0.0)).is_none());
    }

    #[test]
    fn what_a_scene_noticed_is_saved_and_taken_out_by_observer() {
        let mut sc = SceneNoticed::default();
        let t = Instant::at_minute(1);
        sc.note(
            a(1),
            &[
                figure(5, SightLevel::Figure, BearingKey::Ahead),
                figure(6, SightLevel::Face, BearingKey::Behind),
            ],
            t,
        );
        sc.note(a(2), &[figure(5, SightLevel::Face, BearingKey::Ahead)], t);
        let text = serde_json::to_string(&sc).unwrap();
        assert_eq!(serde_json::from_str::<SceneNoticed>(&text).unwrap(), sc);
        let whole = sc.clone();
        let mut one = sc.take(Some(a(1)));
        assert_eq!((one.by.len(), sc.by.len()), (2, 1));
        assert!(one.by.keys().all(|k| k.0 == a(1)) && sc.by.keys().all(|k| k.0 == a(2)));
        one.by.append(&mut sc.take(None).by);
        assert!(sc.is_empty());
        assert_eq!(one, whole);
    }

    #[test]
    fn a_scene_keeps_the_best_look_and_learns_it_once() {
        let mut sc = SceneNoticed::default();
        let t = |m: i64| Instant::at_minute(m);
        sc.note(
            a(1),
            &[figure(5, SightLevel::Silhouette, BearingKey::Ahead)],
            t(0),
        );
        sc.note(
            a(1),
            &[figure(5, SightLevel::Figure, BearingKey::AheadLeft)],
            t(1),
        );
        sc.note(
            a(1),
            &[figure(5, SightLevel::Motion, BearingKey::Behind)],
            t(2),
        );
        let mut stale = figure(6, SightLevel::Face, BearingKey::Ahead);
        stale.flags.push(PerceptFlag::Stale);
        sc.note(a(1), &[stale], t(2));
        sc.note(
            a(2),
            &[figure(5, SightLevel::Face, BearingKey::Ahead)],
            t(2),
        );
        let mut l = led();
        let got = sc
            .learn_into(&mut l, &mut |obs, s| match s {
                PerceptSource::Actor(x) if *x == a(5) => Some(if obs == a(1) {
                    "n3".to_string()
                } else {
                    "bob".to_string()
                }),
                PerceptSource::Actor(x) if *x == a(6) => Some("n4".to_string()),
                _ => None,
            })
            .unwrap();
        assert!(sc.is_empty());
        assert_eq!(got.keys().copied().collect::<Vec<_>>(), vec![a(1), a(2)]);
        let b = l.belief(a(1), &f("about.n3.seen"), t(3)).unwrap();
        assert_eq!(
            (b.value, b.record.conf, b.record.t),
            (Value::text("figure"), 0.7, t(1))
        );
        assert_eq!(
            l.belief(a(1), &f("about.n3.where"), t(3)).unwrap().value,
            Value::text("ahead_left")
        );
        assert!(
            l.belief(a(1), &f("about.n4.seen"), t(3)).is_none(),
            "stale is not a sighting"
        );
        assert_eq!(
            l.belief(a(2), &f("about.bob.seen"), t(3))
                .unwrap()
                .record
                .conf,
            0.9
        );
    }
}

#[test]
fn seen_repeats_merge_is_order_independent() {
    // invariant 13 with repeated learns of the same fact and value
    let times = [0.0, 0.01, 0.3, 0.02, 2.5, 6.0, 0.5];
    let orders: Vec<Vec<usize>> = vec![
        (0..times.len()).collect(),
        (0..times.len()).rev().collect(),
        vec![3, 6, 0, 5, 1, 4, 2],
        vec![4, 2, 6, 0, 3, 5, 1],
    ];
    for seed in [3u64, 7, 11] {
        let mut snaps = Vec::new();
        let mut views = Vec::new();
        for ord in &orders {
            let mut l = Ledger::new(WorldSeed(seed));
            for &i in ord {
                l.learn(
                    a(1),
                    Learn::new(f("x"), Value::Int(1), y(times[i])).with_imp(0.5),
                )
                .unwrap();
                l.learn(
                    a(1),
                    Learn::new(f("x"), Value::Int(2), y(times[i] + 0.001)).with_imp(0.5),
                )
                .unwrap();
            }
            snaps.push(serde_json::to_string(&l.to_snapshot()).unwrap());
            views.push(
                (1..400)
                    .map(|k| l.view(a(1), y(k as f64 * 0.02), 40))
                    .collect::<Vec<_>>(),
            );
        }
        for i in 1..orders.len() {
            assert_eq!(snaps[0], snaps[i], "seed {seed} order {i}");
            assert_eq!(views[0], views[i], "seed {seed} order {i}");
        }
    }
    // reverse pair from the review: one record either way
    for ts in [[0.0, 0.01], [0.01, 0.0]] {
        let mut l = Ledger::new(WorldSeed(3));
        for t in ts {
            l.learn(a(1), Learn::new(f("x"), Value::Int(1), y(t)).with_imp(0.5))
                .unwrap();
        }
        let recs = &l.memory(a(1)).unwrap().records[&f("x")];
        assert_eq!((recs.len(), recs[0].rehearsals.len()), (1, 1));
    }
}

#[test]
fn private_rows_take_no_place_in_the_view() {
    let mut l = led();
    for i in 0..12 {
        l.learn(
            a(1),
            Learn::new(f(&format!("told.p_{i}.town.x")), Value::text("p"), y(0.0)).with_imp(1.0),
        )
        .unwrap();
    }
    l.learn(
        a(1),
        Learn::new(f("town.x"), Value::text("burnt"), y(0.0)).with_imp(0.5),
    )
    .unwrap();
    let p = l.port(a(1), y(0.01));
    let v = p.knowledge_view(12, &mut |_| None);
    assert_eq!(
        v.facts.iter().map(|k| k.key.as_str()).collect::<Vec<_>>(),
        ["town.x"]
    );
    // the port still answers for them
    assert_eq!(p.can_assert("told.p_3.town.x", None), PortVerdict::Ok);
}

#[test]
fn knowledge_view_names_only_exact_shapes() {
    use we_contracts::control::{EntityRef, Handle};
    let mut l = led();
    let t = y(0.0);
    let from = teller(2, "Anna");
    l.learn(
        a(1),
        Learn::new(f("about.anna.person.n0.name"), Value::text("Bo"), t)
            .with_source(MemorySource::Heard)
            .with_from(from.clone()),
    )
    .unwrap();
    l.learn(
        a(1),
        Learn::new(f("about.anna.horse.name"), Value::text("Star"), t)
            .with_source(MemorySource::Heard)
            .with_from(from.clone()),
    )
    .unwrap();
    let p = l.port(a(1), y(0.01));
    let mut slug = |s: &str| {
        if s == "anna" {
            Some(EntityRef::Known(Handle(1)))
        } else if s == "n0" {
            Some(EntityRef::Known(Handle(2)))
        } else {
            None
        }
    };
    assert!(p.knowledge_view(40, &mut slug).names.is_empty());
    l.learn(
        a(1),
        Learn::new(f("about.anna.self.name"), Value::text("Anna"), t)
            .with_source(MemorySource::Heard)
            .with_from(from),
    )
    .unwrap();
    l.learn(a(1), Learn::new(f("person.n0.name"), Value::text("Ula"), t))
        .unwrap();
    let names = l.port(a(1), y(0.01)).knowledge_view(40, &mut slug).names;
    assert_eq!(names.get(&Handle(1)).map(String::as_str), Some("Anna"));
    assert_eq!(names.get(&Handle(2)).map(String::as_str), Some("Ula"));
}

#[test]
fn oracle_duplicate_observations_are_refused() {
    let mut l = led();
    let t0 = y(0.0);
    l.learn(
        a(1),
        Learn::new(f("th"), Value::Bool(true), t0)
            .with_source(MemorySource::Guess)
            .with_conf(0.5)
            .with_imp(1.0),
    )
    .unwrap();
    let q = Query {
        theory: Some(f("th")),
        predicts: [(f("o.x"), Value::Bool(true))].into_iter().collect(),
        importance: None,
        setup: Value::Null,
    };
    let both = |_: &Query| {
        oracle_json(&[
            ("o.x", serde_json::json!(true)),
            ("o.x", serde_json::json!(false)),
        ])
    };
    assert!(l.experiment(a(1), &q, &both, t0).is_err());
    assert!(l.belief(a(1), &f("o.x"), t0).is_none(), "nothing written");
    assert_eq!(l.belief(a(1), &f("th"), t0).unwrap().record.conf, 0.5);
}

#[test]
fn logged_writers_emit_events() {
    use crate::events::PerceptionEvent as E;
    let mut l = led();
    let mut ev = Vec::new();
    let id = l
        .learn_logged(
            a(1),
            Learn::new(f("x"), Value::Int(1), y(0.0)).with_imp(0.0),
            &mut ev,
        )
        .unwrap();
    assert!(matches!(&ev[0], E::FactLearned(x) if x.record == id && x.agent == a(1)));
    let gone = l.forget_tick_logged(y(200.0), None, &mut ev);
    assert_eq!(gone, vec![(a(1), f("x"))]);
    assert!(matches!(&ev[1], E::FactForgotten(x) if x.fact == f("x")));
    let q = Query {
        theory: None,
        predicts: Default::default(),
        importance: None,
        setup: Value::Null,
    };
    let o = |_: &Query| oracle_json(&[("o.y", serde_json::json!(3))]);
    l.experiment_logged(a(1), &q, &o, y(201.0), &mut ev)
        .unwrap();
    assert_eq!(ev.last().unwrap().kind(), "perception.experiment_run");
    let place = PlaceId(5);
    l.god()
        .plant(
            WorldEvidence::new(EvidenceId(1), y(201.0), place)
                .with(f("ev.blood"), Value::Bool(true)),
            vec![],
        )
        .unwrap();
    let mut got = Vec::new();
    for k in 0..30 {
        got = l
            .perceive_evidence_logged(a(1), y(201.0 + k as f64 * 0.001), place, 1.0, &mut ev)
            .unwrap();
        if !got.is_empty() {
            break;
        }
    }
    assert_eq!(got, vec![f("ev.blood")]);
    assert!(ev
        .iter()
        .any(|e| matches!(e, E::EvidenceNoticed(x) if x.evidence == EvidenceId(1))));
}

#[test]
fn upkeep_follows_the_day_of_the_planet() {
    // ten hours apart: the same day of 24 h, two days of 8 h
    let ticks = |day_min: i64| {
        let mut l = led();
        let mut u = Upkeep::default();
        [60, 660].map(|m| {
            u.daily_tick(&mut [&mut l], Instant::at_minute(m), day_min)
                .day
        })
    };
    assert_eq!(ticks(1440), [0, 0]);
    assert_eq!(ticks(480), [0, 1]);
}

#[test]
fn minds_per_actor_are_lazy_and_seeded() {
    use crate::glue::Minds;
    let mut m = Minds::per_actor(WorldSeed(9), KnowledgeConfig::default());
    assert!(m.ledger(a(1)).is_none());
    m.ledger_mut(a(1))
        .learn(
            a(1),
            Learn::new(f("x"), Value::Int(1), y(0.0)).with_imp(0.0),
        )
        .unwrap();
    m.ledger_mut(a(2))
        .learn(
            a(2),
            Learn::new(f("x"), Value::Int(1), y(0.0)).with_imp(0.0),
        )
        .unwrap();
    assert_eq!(m.len(), 2);
    assert_eq!(
        m.ledger(a(1)).unwrap().seed(),
        Minds::actor_seed(WorldSeed(9), a(1))
    );
    assert_ne!(
        Minds::actor_seed(WorldSeed(9), a(1)),
        Minds::actor_seed(WorldSeed(9), a(2))
    );
    let mut up = Upkeep::default();
    let r = m.daily_tick(&mut up, y(150.0), 1440);
    assert_eq!(r.gone, vec![(a(1), f("x")), (a(2), f("x"))]);
    assert!(m.daily_tick(&mut up, y(150.0), 1440).gone.is_empty());
    let mut s = Minds::shared(WorldSeed(9), KnowledgeConfig::default());
    s.ledger_mut(a(1));
    assert_eq!(s.len(), 1);
}

#[test]
fn scene_end_passes_rumor_along_the_words_graph() {
    use crate::glue::{scene_end, PairInfo};
    use std::collections::{BTreeMap, BTreeSet};
    let g: BTreeMap<ActorId, BTreeSet<ActorId>> = [(a(1), BTreeSet::from([a(2)]))].into();
    let run = || {
        let mut l = led();
        for i in 0..6 {
            l.learn(
                a(1),
                Learn::new(f(&format!("town.fact{i}")), Value::Int(i), y(0.0)).with_imp(0.9),
            )
            .unwrap();
        }
        let close = Tie {
            close: 100,
            trust: 100,
            last: None,
        };
        let mut pair = |_: ActorId, _: ActorId| {
            Some(PairInfo {
                teller_ref: PersonRef::name("Anna"),
                hearer_ref: PersonRef::name("Bo"),
                tie_ab: Some(close.clone()),
                tie_ba: Some(close.clone()),
                talk_share: Some(1.0),
                hearer_salience: None,
            })
        };
        let out = scene_end(
            &mut l,
            &g,
            WorldSeed(3),
            "scene.1",
            y(0.001),
            &rumor_cfg(),
            &mut pair,
        )
        .unwrap();
        (out, serde_json::to_string(&l.to_snapshot()).unwrap())
    };
    let (o1, s1) = run();
    let (o2, s2) = run();
    assert_eq!((o1.clone(), s1), (o2, s2), "same seed, same result");
    assert!(
        o1.len() <= 1
            && o1
                .iter()
                .all(|r| r.from == a(1) && r.to == a(2) && !r.facts.is_empty())
    );
}

#[test]
fn a_blurred_value_is_not_an_empty_text() {
    use super::port::fact_value;
    use we_contracts::control::FactValue;
    assert_eq!(fact_value(&Value::Blurred), FactValue::Blurred);
    assert_eq!(
        fact_value(&Value::Str(String::new())),
        FactValue::Text(String::new())
    );
}

/// An evidence id is world-id text: the leak guard finds it and hides it.
#[test]
fn evidence_id_text_is_caught_by_the_leak_guard() {
    use we_contracts::control::{has_id_text, redact_ids};
    let e = EvidenceId(0xa1).to_string();
    assert!(has_id_text(&e), "{e}");
    assert_eq!(
        redact_ids(&format!("saw {e}, then left")),
        "saw ?, then left"
    );
}

#[test]
fn a_held_rehearsal_touches_only_the_record_the_belief_stands_on() {
    let mut l = led();
    let fact = f("home.address");
    let old = l
        .learn(
            a(1),
            Learn::new(fact.clone(), Value::text("s1.h1"), y(0.0)).with_imp(0.85),
        )
        .unwrap();
    let new = l
        .learn(
            a(1),
            Learn::new(fact.clone(), Value::text("s2.h2"), y(0.01))
                .with_imp(0.85)
                .with_supersedes(old.clone()),
        )
        .unwrap();
    assert!(l.rehearse_held(a(1), &fact, y(0.011)).unwrap());
    assert!(
        !l.rehearse_held(a(1), &fact, y(0.011)).unwrap(),
        "once for one instant"
    );
    let bucket = &l.memory(a(1)).unwrap().records[&fact];
    let times = |id: &RecordId| {
        bucket
            .iter()
            .find(|r| r.id == *id)
            .unwrap()
            .rehearsals
            .clone()
    };
    assert_eq!((times(&old), times(&new)), (vec![], vec![y(0.011)]));
    assert!(
        !l.rehearse_held(a(1), &f("home.city"), y(0.02)).unwrap(),
        "nothing known, nothing rehearsed"
    );
}
