use super::*;
use crate::contract::*;
use crate::talk::*;
use std::collections::BTreeMap;
use we_contracts::effect::{Effect, StoreOwner};

fn insult() -> (TFrame, Outcome) {
    let mut x = TFacts::new(TActor::person(p(1)));
    x.recipient = Some(TRecipient::near(p(2)));
    let f = TFrame::new(TCls::Insult, p(1), Some(p(2)));
    let phys = FixedPhysics::degree(Degree::Success);
    let (_, o) = run(&f, &x, &phys, &rc("talk", "insult")).unwrap();
    (f, o)
}

#[test]
fn insult_lowers_ties_time_and_offence() {
    let (_, o) = insult();
    let low = lower_outcome(&o);
    assert!(low.effects.iter().any(|e| matches!(e, Effect::Time { .. })));
    assert!(
        low.effects.iter().any(|e| matches!(
            e,
            Effect::Tie {
                scale: we_contracts::scales::TieScale::Grudge,
                ..
            }
        )),
        "{:?}",
        low.effects
    );
    assert!(low.effects.iter().any(|e| matches!(
        e,
        Effect::Offence {
            kind: we_contracts::effect::OffenceKind::Insulted,
            ..
        }
    )));
    // Close-axis ties lower to the contract's Close scale now (requests/we-acts-social.md 4).
    assert!(
        low.effects.iter().any(|e| matches!(
            e,
            Effect::Tie {
                scale: we_contracts::scales::TieScale::Close,
                ..
            }
        )),
        "{:?}",
        low.effects
    );
    assert!(!low.kept.iter().any(|e| matches!(e, SocEffect::Tie { .. })));
    // Lossless: every row is in effects or kept.
    assert_eq!(lower_outcome(&o), low);
}

#[test]
fn money_goods_and_items_lower_double_entry() {
    let a = Ent::Actor(p(1));
    let b = Ent::Actor(p(2));
    let o = Outcome {
        effects: vec![
            SocEffect::Money {
                from: a.clone(),
                to: b.clone(),
                amount: 7,
            },
            SocEffect::Goods {
                from: b.clone(),
                to: a.clone(),
                good: "bread".into(),
                n: 2,
            },
            SocEffect::Item {
                item: Ent::Item(ItemId(4)),
                from: Some(b.clone()),
                to: a.clone(),
                slot: Some("hand".into()),
            },
        ],
        ..Outcome::default()
    };
    let low = lower_outcome(&o);
    assert_eq!(low.effects.len(), 3, "{low:?}");
    assert!(low.kept.is_empty());
    assert_eq!(low.owned_by(StoreOwner::Mind).len(), 2);
}

#[test]
fn apply_mind_shifts_grudge() {
    let (f, o) = insult();
    let low = lower_outcome(&o);
    let src = effect_source("talk.insult", f.actor, Some(&Ent::Actor(p(2)))).unwrap();
    let mut minds: BTreeMap<PersonId, we_mind::MindState> = BTreeMap::new();
    let mut econs: BTreeMap<PersonId, we_mind::Econ> = BTreeMap::new();
    let mut accounts = we_mind::person::money::Accounts::default();
    let mut ties = we_mind::TieBook::default();
    let mut obl = we_mind::ObligationStore::default();
    let mut st = we_mind::MindStores {
        minds: &mut minds,
        econs: &mut econs,
        accounts: &mut accounts,
        ties: &mut ties,
        obligations: &mut obl,
    };
    let ev = apply_mind(
        &low,
        Some(&src),
        &mut st,
        0,
        we_core::id::WorldSeed(1),
        &we_mind::person::ties::NoBases,
        1440,
        &we_mind::MindConfig::default(),
    )
    .unwrap();
    assert!(
        ev.iter()
            .any(|e| matches!(e, we_mind::events::MindEvent::TieChanged(_))),
        "{ev:?}"
    );
}
fn ctx_lower(o: &Outcome, ids: &mut SeqIds, at: Option<we_core::id::PlaceId>) -> Lowered {
    let mut cx = LowerCtx {
        now: we_core::time::Instant::from_minute(we_core::time::Minute(100)),
        at,
        ids,
    };
    lower_outcome_in(o, &mut cx)
}

#[test]
fn ctx_lowering_covers_known_need_move_state_made() {
    use we_contracts::effect::TextOp;
    use we_contracts::scales::{ItemState, MemorySource, NeedKey};
    let o = Outcome {
        effects: vec![
            SocEffect::Known {
                who: p(1),
                key: format!("said.{}.oath", p(2)),
                vals: Vals::new(),
            },
            SocEffect::Known {
                who: p(1),
                key: "reckon:sheep".into(),
                vals: vals(vec![("grade", Val::Text("close".into()))]),
            },
            SocEffect::Need {
                who: p(1),
                key: "hunger".into(),
                delta: 12.4,
            },
            SocEffect::Need {
                who: p(1),
                key: "no_such_need".into(),
                delta: 1.0,
            },
            SocEffect::Move {
                who: p(1),
                cls: "walk".into(),
                metres: 30.0,
                target: Some(Ent::Place(we_core::id::PlaceId(9))),
                up_m: 0.0,
                finished: true,
            },
            SocEffect::Move {
                who: p(1),
                cls: "walk".into(),
                metres: 3.0,
                target: Some(Ent::Place(we_core::id::PlaceId(9))),
                up_m: 0.0,
                finished: false,
            },
            SocEffect::State {
                who: Ent::Item(ItemId(3)),
                key: "broken".into(),
                on: true,
                vals: Vals::new(),
            },
            SocEffect::State {
                who: Ent::Item(ItemId(3)),
                key: "spoiled".into(),
                on: true,
                vals: Vals::new(),
            },
            SocEffect::State {
                who: Ent::Item(ItemId(3)),
                key: "marked".into(),
                on: true,
                vals: Vals::new(),
            },
            SocEffect::State {
                who: Ent::Place(we_core::id::PlaceId(9)),
                key: "festive".into(),
                on: true,
                vals: Vals::new(),
            },
            SocEffect::Made {
                by: p(1),
                spec: "text".into(),
                on: Some(Ent::Item(ItemId(3))),
                vals: Vals::new(),
            },
            SocEffect::Made {
                by: p(1),
                spec: "figurine".into(),
                on: None,
                vals: Vals::new(),
            },
        ],
        ..Outcome::default()
    };
    let mut ids = SeqIds::default();
    let low = ctx_lower(&o, &mut ids, Some(we_core::id::PlaceId(9)));
    let e = &low.effects;
    assert!(e.iter().any(|x| matches!(x, Effect::Learn { source, .. } if source.kind == MemorySource::Heard && source.from == Some(p(2)))), "{e:?}");
    assert!(e.iter().any(
        |x| matches!(x, Effect::Learn { source, .. } if source.kind == MemorySource::Inferred)
    ));
    assert!(e.iter().any(|x| matches!(
        x,
        Effect::Need {
            need: NeedKey::Hunger,
            delta: 12,
            ..
        }
    )));
    assert_eq!(
        e.iter()
            .filter(|x| matches!(x, Effect::Move { .. }))
            .count(),
        1
    );
    assert!(e.iter().any(|x| matches!(
        x,
        Effect::ItemState {
            to: ItemState::Broken,
            ..
        }
    )));
    assert!(e.iter().any(|x| matches!(x, Effect::PlaceState { .. })));
    assert!(e.iter().any(|x| matches!(
        x,
        Effect::Text {
            op: TextOp::Write,
            ..
        }
    )));
    assert!(e.iter().any(|x| matches!(x, Effect::ItemMade { at, spec, .. } if at.0 == 9 && (spec.mass_kg - MADE_MASS_KG).abs() < 1e-12)));
    // "spoiled" is the closed scale's Broken, as in we_acts::lower.
    assert_eq!(
        e.iter()
            .filter(|x| matches!(
                x,
                Effect::ItemState {
                    to: ItemState::Broken,
                    ..
                }
            ))
            .count(),
        2,
        "{e:?}"
    );
    // REQ-ACTS-2: an open key goes to the entity-state store.
    assert!(e.iter().any(|x| matches!(x, Effect::EntityState { entity: Ent::Item(ItemId(3)), to, .. } if to.as_str() == "marked")), "{e:?}");
    // Kept: unknown need, the unfinished move.
    assert_eq!(low.kept.len(), 2, "{:?}", low.kept);
    // Lossless: total rows accounted for.
    assert_eq!(low.effects.len() + low.kept.len(), o.effects.len());
    // Without a place the figurine is kept.
    let low2 = ctx_lower(&o, &mut SeqIds::default(), None);
    assert_eq!(low2.kept.len(), 3);
}

#[test]
fn known_value_names_entities_by_their_id_text_and_refuses_what_is_no_number() {
    use we_contracts::control::has_id_text;
    let (a, i) = (Ent::Actor(p(2)), Ent::Item(ItemId(3)));
    let v = known_value(&vals(vec![
        ("by", Val::Ent(a.clone())),
        ("things", Val::Ents(vec![i.clone(), a.clone()])),
    ]))
    .expect("simple data");
    assert_eq!(
        v.get(),
        &serde_json::json!({"by": a.fact_word(), "things": [i.fact_word(), a.fact_word()]})
    );
    assert!(has_id_text(&a.fact_word()) && has_id_text(&i.fact_word()));
    assert_eq!(
        known_value(&Vals::new()).expect("no fields").get(),
        &serde_json::json!(true)
    );
    // A non-finite number is no knowledge: the row is kept, not lowered to a bare "true" or a null.
    let bad = SocEffect::Known {
        who: p(1),
        key: "reckon:sheep".into(),
        vals: vals(vec![("n", Val::Num(f64::NAN))]),
    };
    let low = ctx_lower(
        &Outcome {
            effects: vec![bad],
            ..Outcome::default()
        },
        &mut SeqIds::default(),
        None,
    );
    assert!(low.effects.is_empty() && low.kept.len() == 1, "{low:?}");
}

#[test]
fn ctx_lowering_obligations_settle_and_process() {
    use we_contracts::effect::{ObligationOp, Party, ProcessOp};
    let (a, b) = (Ent::Actor(p(1)), Ent::Actor(p(2)));
    let o = Outcome {
        effects: vec![
            SocEffect::Obligation {
                kind: "debt".into(),
                debtor: b.clone(),
                creditor: a.clone(),
                good: None,
                amount: 5,
                due_min: Some(1000),
            },
            SocEffect::Obligation {
                kind: "debt".into(),
                debtor: b.clone(),
                creditor: a.clone(),
                good: Some("t7".into()),
                amount: 1,
                due_min: None,
            },
            SocEffect::Settle {
                debtor: b.clone(),
                creditor: a.clone(),
                good: None,
                amount: 5,
            },
        ],
        process: Some(ProcessState {
            cls: "violence.guard".into(),
            actor: p(1),
            target: None,
            seconds: 90.0,
            done_m: 0.0,
            total_m: 0.0,
            finished: false,
            passive: false,
        }),
        ..Outcome::default()
    };
    let mut ids = SeqIds::starting_at(40, 7);
    // No open obligation known: the settle row is kept.
    let low = ctx_lower(&o, &mut ids, None);
    let creates: Vec<_> = low
        .effects
        .iter()
        .filter_map(|x| match x {
            Effect::Obligation {
                op: ObligationOp::Create { id, due, .. },
            } => Some((*id, *due)),
            _ => None,
        })
        .collect();
    assert_eq!(creates.len(), 1);
    assert_eq!(creates[0].0 .0, 40);
    assert_eq!(creates[0].1.map(|d| d.minute().0), Some(1000));
    assert_eq!(low.kept.len(), 2, "{:?}", low.kept);
    assert_eq!(low.started.map(|p| p.0), Some(7));
    assert!(low.effects.iter().any(|x| matches!(x, Effect::Process { op: ProcessOp::Start { until, .. } } if until.minute().0 == 101 && until.ms_in_minute() == 30_000)));
    // With the open debt registered the settle closes it.
    let mut ids2 = SeqIds::starting_at(40, 7);
    ids2.open.insert(
        (Party::Person(PersonId(2)), Party::Person(PersonId(1))),
        vec![we_contracts::keys::ObligationId(3)],
    );
    let low2 = ctx_lower(&o, &mut ids2, None);
    assert!(low2
        .effects
        .iter()
        .any(|x| matches!(x, Effect::Obligation { op: ObligationOp::Close { id } } if id.0 == 3)));
    assert_eq!(low2.kept.len(), 1);
    // Determinism: same ids in, same lowering out.
    assert_eq!(ctx_lower(&o, &mut SeqIds::starting_at(40, 7), None), low);
    // Context-free lowering keeps all of them and starts nothing.
    assert!(lower_outcome(&o).started.is_none());
}

#[test]
fn stress_mood_lowers_and_moves_stress() {
    // spec-mind-perc:F1: a family stress row reaches mood.stress_add (it used to be kept).
    let o = Outcome {
        effects: vec![SocEffect::Mood {
            who: Ent::Actor(p(1)),
            axis: MoodAxis::Stress,
            delta: 250,
        }],
        ..Outcome::default()
    };
    let low = lower_outcome(&o);
    assert!(low.kept.is_empty(), "{:?}", low.kept);
    assert_eq!(
        low.effects,
        vec![Effect::Mood {
            who: PersonId(1),
            axis: we_contracts::scales::MoodAxis::Stress,
            delta: 250
        }]
    );
    let mut minds: BTreeMap<PersonId, we_mind::MindState> = [(
        PersonId(1),
        we_mind::MindState::fresh(we_core::id::WorldSeed(1), PersonId(1), 0),
    )]
    .into_iter()
    .collect();
    let mut econs: BTreeMap<PersonId, we_mind::Econ> = BTreeMap::new();
    let mut accounts = we_mind::person::money::Accounts::default();
    let mut ties = we_mind::TieBook::default();
    let mut obl = we_mind::ObligationStore::default();
    let mut st = we_mind::MindStores {
        minds: &mut minds,
        econs: &mut econs,
        accounts: &mut accounts,
        ties: &mut ties,
        obligations: &mut obl,
    };
    let cfg = we_mind::MindConfig::default();
    apply_mind(
        &low,
        None,
        &mut st,
        0,
        we_core::id::WorldSeed(1),
        &we_mind::person::ties::NoBases,
        1440,
        &cfg,
    )
    .unwrap();
    assert!(minds[&PersonId(1)].stress_at(0, &cfg.mood) > 0);
}

#[test]
fn owner_rows_lower_to_item_owner() {
    // REQ-ACTS-2: an owner change becomes the Space-owned ItemOwner effect (it used to be kept).
    let o = Outcome {
        effects: vec![
            SocEffect::Owner {
                item: Ent::Item(ItemId(4)),
                to: Some(p(2)),
            },
            SocEffect::Owner {
                item: Ent::Item(ItemId(5)),
                to: None,
            },
        ],
        ..Outcome::default()
    };
    let low = lower_outcome(&o);
    assert!(low.kept.is_empty(), "{:?}", low.kept);
    assert_eq!(
        low.effects,
        vec![
            Effect::ItemOwner {
                item: ItemId(4),
                to: Some(p(2))
            },
            Effect::ItemOwner {
                item: ItemId(5),
                to: None
            }
        ]
    );
    assert!(low.effects.iter().all(|e| e.owner() == StoreOwner::Space));
}

#[test]
fn traces_keep_their_exact_key() {
    // REQ-TRACEKEY: the family key survives next to the coarse kind; a key that is no TraceKey is kept.
    let pl = Some(we_core::id::PlaceId(4));
    let tr = |kind: &str| Trace {
        place: pl,
        kind: kind.into(),
        on: None,
        by: p(1),
        fade_min: 60.0,
        strength: 1.0,
        meaning: None,
    };
    let o = Outcome {
        traces: vec![tr("lock_scratches"), tr("smoke_smell"), tr("Not A Key")],
        ..Outcome::default()
    };
    let low = lower_outcome(&o);
    use we_contracts::effect::TraceKind;
    use we_contracts::scales::Channel;
    let laid: Vec<_> = low
        .effects
        .iter()
        .map(|e| match e {
            Effect::Trace {
                kind, key, channel, ..
            } => (*kind, key.as_str(), *channel),
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(
        laid,
        [
            (TraceKind::Debris, "lock_scratches", Channel::Sight),
            (TraceKind::Smell, "smoke_smell", Channel::Smell)
        ]
    );
    assert_eq!(low.kept_traces.len(), 1);
    assert_eq!(low.kept_traces[0].kind, "Not A Key");
}

#[test]
fn lowering_takes_the_contract_id_allocator() {
    // REQ-ACTS-2: one allocator type for the world, we_acts::lower and the families.
    let o = Outcome {
        process: Some(ProcessState {
            cls: "violence.guard".into(),
            actor: p(1),
            target: None,
            seconds: 90.0,
            done_m: 0.0,
            total_m: 0.0,
            finished: false,
            passive: false,
        }),
        ..Outcome::default()
    };
    let mut ids: we_contracts::effect::SeqIds = we_contracts::effect::SeqIds::starting_at(1, 5);
    let low = ctx_lower(&o, &mut ids, None);
    assert_eq!(low.started.map(|p| p.0), Some(5));
    assert_eq!(we_contracts::effect::IdSource::process(&mut ids).0, 6);
}

#[test]
fn ctx_lowering_real_insult_superset_of_plain() {
    let (_, o) = insult();
    let plain = lower_outcome(&o);
    let rich = ctx_lower(&o, &mut SeqIds::default(), None);
    assert!(rich.kept.len() <= plain.kept.len());
    for e in &plain.effects {
        assert!(rich.effects.contains(e), "{e:?}");
    }
    assert_eq!(
        rich.effects.len() + rich.kept.len() + rich.kept_traces.len() + rich.kept_law.len(),
        plain.effects.len()
            + plain.kept.len()
            + plain.kept_traces.len()
            + plain.kept_law.len()
            + usize::from(rich.started.is_some())
    );
}
