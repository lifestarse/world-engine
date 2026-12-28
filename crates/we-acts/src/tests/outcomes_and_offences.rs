//! Tests of offences, frame faults, outcomes and wounds, the process life cycle, traces, noticing and offers.

use super::*;
use we_contracts::items::ItemAt;
use we_contracts::scales::{PersonSlot, PlaceSlot};

#[test]
pub(super) fn social_qualification() {
    let c = cat();
    let b = person(2);
    let mut owned = entity(EntityKind::Thing, &["grabbable"]);
    owned.owner = Some(b);
    let other = EntityId::Actor(b);
    let f = kitchen()
        .with_entity(item(10), owned)
        .with_entity(other.clone(), entity(EntityKind::Person, &["alive"]));
    let grasp = plan_of(&c, &frame("grasp", &[(Role::Patient, item(10))]));
    let r = judge(&c, &grasp, &f);
    assert!(r.ok, "society never forbids");
    assert_eq!(
        r.quals,
        vec![Offence {
            kind: OffenceKind::Stole,
            victim: b,
            item: Some(ItemId(10))
        }]
    );
    let mut consent = f.clone();
    consent.consent.insert(b);
    assert!(judge(&c, &grasp, &consent).quals.is_empty());
    let mut mine = f.clone();
    mine.entities.get_mut(&item(10)).unwrap().mine = true;
    assert!(judge(&c, &grasp, &mine).quals.is_empty());
    assert!(
        judge(
            &c,
            &plan_of(&c, &frame("grasp", &[(Role::Patient, item(3))])),
            &f
        )
        .quals
        .is_empty(),
        "unowned"
    );
    let strike = judge(
        &c,
        &plan_of(&c, &frame("strike", &[(Role::Patient, other.clone())])),
        &f,
    );
    assert_eq!(
        strike.quals,
        vec![Offence {
            kind: OffenceKind::Struck,
            victim: b,
            item: None
        }]
    );
    let express = frame("express", &[(Role::Patient, other.clone())]);
    assert!(quals(&c, &plan_of(&c, &express), &f, &JudgeRules::default()).is_empty());
    // express takes only manner: the patient is not a role of the primitive, so even a hard manner tags nothing.
    assert!(quals(
        &c,
        &plan_of(&c, &with_text(express, Role::Manner, "hard")),
        &f,
        &JudgeRules::default()
    )
    .is_empty());
    // PY-BUG-6: a touch is an insult only when rude, or always under Python parity.
    let touch = frame("body_contact", &[(Role::Patient, other.clone())]);
    assert!(quals(&c, &plan_of(&c, &touch), &f, &JudgeRules::default()).is_empty());
    assert_eq!(
        quals(&c, &plan_of(&c, &touch), &f, &JudgeRules::python_parity()),
        vec![Offence {
            kind: OffenceKind::Insulted,
            victim: b,
            item: None
        }]
    );
    assert_eq!(
        quals(
            &c,
            &plan_of(&c, &with_text(touch, Role::Manner, "insult")),
            &f,
            &JudgeRules::default()
        )
        .len(),
        1
    );
    // bring = grasp > carry > release of an owned thing: one offence, not three.
    let bring = plan_of(
        &c,
        &frame(
            "bring",
            &[(Role::Patient, item(10)), (Role::Destination, other)],
        ),
    );
    assert_eq!(quals(&c, &bring, &f, &JudgeRules::default()).len(), 1);
}

/// A stone in the hand of person 1, person 2 before him, a chest and a bare stone in reach.
fn stone_in_hand() -> Facts {
    kitchen()
        .with_entity(item(10), held(entity(EntityKind::Thing, &["grabbable"])))
        .with_entity(item(11), entity(EntityKind::Thing, &["container"]))
        .with_entity(item(12), entity(EntityKind::Thing, &["grabbable", "hard"]))
        .with_entity(
            EntityId::Actor(person(2)),
            entity(EntityKind::Person, &["alive"]),
        )
        .with_entity(EntityId::Place(PlaceId(3)), entity(EntityKind::Place, &[]))
}

#[test]
pub(super) fn a_throw_at_a_person_is_a_blow_at_him() {
    let c = cat();
    let f = stone_in_hand();
    let at = |f: &Facts, to: EntityId| {
        let r = judge(
            &c,
            &plan_of(
                &c,
                &frame(
                    "throw",
                    &[(Role::Patient, item(10)), (Role::Destination, to)],
                ),
            ),
            f,
        );
        assert!(r.ok, "{r:?}");
        r.quals
    };
    let him = EntityId::Actor(person(2));
    assert_eq!(
        at(&f, him.clone()),
        vec![Offence {
            kind: OffenceKind::Struck,
            victim: person(2),
            item: None
        }]
    );
    let mut game = f.clone();
    game.consent.insert(person(2));
    assert!(at(&game, him).is_empty(), "a game of catch");
    assert!(at(&f, EntityId::Place(PlaceId(3))).is_empty());
    assert!(at(&f, item(11)).is_empty());
}

#[test]
pub(super) fn a_thing_goes_only_into_what_holds_things() {
    let c = cat();
    let f = stone_in_hand();
    let into = |cls: &str, to: EntityId| {
        let r = judge(
            &c,
            &plan_of(
                &c,
                &frame(cls, &[(Role::Patient, item(10)), (Role::Destination, to)]),
            ),
            &f,
        );
        (r.ok, r.reason, r.role)
    };
    let unfit = (
        false,
        Some(RefuseReason::ThingUnfit),
        Some(Role::Destination),
    );
    for cls in ["put_in", "place", "release", "throw"] {
        assert_eq!(into(cls, item(12)), unfit, "{cls}");
        assert_eq!(into(cls, item(11)), (true, None, None), "{cls}");
        assert_eq!(
            into(cls, EntityId::Place(PlaceId(3))),
            (true, None, None),
            "{cls}"
        );
    }
}

/// The offence of a class is tagged once, whatever the primitives it is made of.
#[test]
pub(super) fn the_offence_of_a_class_is_tagged_once() {
    let fam = FamilyId::new("rude").unwrap();
    let class = |id: &str, plan: &str, kind: OffenceKind| {
        ClassDef::new(id, &fam, plan, 1.0)
            .unwrap()
            .with_contact_offence(kind)
    };
    let classes = vec![
        class("mock", "say(recipient)", OffenceKind::Insulted),
        class("cuff", "strike(patient)", OffenceKind::Struck),
    ];
    let c = ActsCatalog::load(
        &CoreData::embedded(),
        &[FamilyData {
            id: Some(fam.clone()),
            classes,
            ..FamilyData::default()
        }],
    )
    .unwrap();
    let f = stone_in_hand();
    let mut willing = f.clone();
    willing.consent.insert(person(2));
    for (cls, role, kind) in [
        ("mock", Role::Recipient, OffenceKind::Insulted),
        ("cuff", Role::Patient, OffenceKind::Struck),
    ] {
        let plan = plan_of(&c, &frame(cls, &[(role, EntityId::Actor(person(2)))]));
        assert_eq!(
            quals(&c, &plan, &f, &JudgeRules::default()),
            vec![Offence {
                kind,
                victim: person(2),
                item: None
            }],
            "{cls}"
        );
        assert!(
            quals(&c, &plan, &willing, &JudgeRules::default()).is_empty(),
            "{cls}"
        );
    }
}

#[test]
pub(super) fn an_owner_who_gets_his_thing_back_is_not_robbed() {
    // DECISIONS.md 68 (s11 3.5 tags every 'transfer_possession' of a thing that is not the actor's): given to
    // its owner it is no theft; given to anybody else, or to nobody known, it is one.
    let c = cat();
    let (owner, other) = (person(2), person(3));
    let mut loan = held(entity(EntityKind::Thing, &["grabbable"]));
    loan.owner = Some(owner);
    let mut f = kitchen().with_entity(item(10), loan);
    for who in [owner, other] {
        f = f.with_entity(EntityId::Actor(who), entity(EntityKind::Person, &["alive"]));
    }
    let stolen = vec![Offence {
        kind: OffenceKind::Stole,
        victim: owner,
        item: Some(ItemId(10)),
    }];
    for (to, want) in [
        (Some(owner), vec![]),
        (Some(other), stolen.clone()),
        (None, stolen),
    ] {
        let mut roles = vec![(Role::Patient, item(10))];
        roles.extend(to.map(|who| (Role::Recipient, EntityId::Actor(who))));
        let plan = plan_of(&c, &frame("transfer_possession", &roles));
        assert_eq!(
            quals(&c, &plan, &f, &JudgeRules::default()),
            want,
            "to {to:?}"
        );
    }
    // Taking it out of the owner's hands stays a theft, whoever is named beside it.
    let grasp = plan_of(
        &c,
        &frame(
            "grasp",
            &[
                (Role::Patient, item(10)),
                (Role::Recipient, EntityId::Actor(owner)),
            ],
        ),
    );
    assert_eq!(quals(&c, &grasp, &f, &JudgeRules::default()).len(), 1);
}

#[test]
pub(super) fn putting_on_what_another_owns_takes_it() {
    // DECISIONS.md 28 (s11 3.5 does not list 'wear'): a cloak that is not in the hand is taken before it is
    // put on, so it is a theft like 'grasp'.
    let c = cat();
    let dress = plan_of(&c, &frame("dress", &[(Role::Patient, item(10))]));
    let ruled = |change: fn(&mut EntityFacts), consent: bool| {
        let mut cloak = entity(EntityKind::Thing, &["grabbable", "wearable"]);
        cloak.owner = Some(person(2));
        change(&mut cloak);
        let mut f = kitchen().with_entity(item(10), cloak);
        if consent {
            f.consent.insert(person(2));
        }
        let r = judge(&c, &dress, &f);
        assert!(r.ok, "society never forbids: {r:?}");
        r.quals
    };
    assert_eq!(
        ruled(|_| {}, false),
        vec![Offence {
            kind: OffenceKind::Stole,
            victim: person(2),
            item: Some(ItemId(10))
        }]
    );
    assert_eq!(
        ruled(|e| e.held = true, false),
        vec![],
        "held: whoever took it took it before"
    );
    assert_eq!(ruled(|e| e.mine = true, false), vec![]);
    assert_eq!(ruled(|e| e.owner = None, false), vec![]);
    assert_eq!(ruled(|_| {}, true), vec![]);
}

#[test]
pub(super) fn frame_validation() {
    let c = cat();
    let f = kitchen();
    assert!(frame_faults(&c, &frame("cut", &[(Role::Patient, item(1))]), &f).is_empty());
    let unseen = frame_faults(&c, &frame("cut", &[(Role::Patient, item(50))]), &f);
    assert_eq!(unseen[0].refusal().reason, RefuseReason::ThingNotSeen);
    assert_eq!(
        frame_faults(&c, &frame("dance", &[]), &f)[0]
            .refusal()
            .reason,
        RefuseReason::Unclear
    );
    // a thing cannot be a recipient.
    assert_eq!(
        frame_faults(
            &c,
            &frame(
                "feed",
                &[(Role::Patient, item(1)), (Role::Recipient, item(3))]
            ),
            &f
        ),
        vec![FrameFault::Kind(Role::Recipient)]
    );
    assert_eq!(
        frame_faults(&c, &with_text(frame("wait", &[]), Role::Amount, "soon"), &f),
        vec![FrameFault::Amount]
    );
    let mut bad = frame("cut", &[]);
    bad.roles
        .insert(Role::Patient, RoleFill::Text("bread".into()));
    assert_eq!(
        frame_faults(&c, &bad, &f)[0].refusal().reason,
        RefuseReason::Unclear
    );
}

// ------------------------------------------------------------------------------------------- outcome

pub(super) fn cut_outcome(d: Option<i8>) -> ActResult {
    let c = cat();
    let f = kitchen();
    let p = plan_of(
        &c,
        &frame(
            "cut",
            &[(Role::Patient, item(1)), (Role::Instrument, item(2))],
        ),
    );
    outcome(
        &OutcomeCtx {
            cat: &c,
            actor: person(1),
            facts: &f,
            ruling: None,
            place: Some(PlaceId(9)),
            n: 7,
        },
        &p,
        d.map(|v| Degree::from_value(v).unwrap()),
        4.0,
    )
}

#[test]
pub(super) fn outcome_table_cut() {
    let cut = StateKey::new("cut").unwrap();
    for d in [None, Some(3), Some(2)] {
        let r = cut_outcome(d);
        assert_eq!((r.done, r.feel), (true, Feel::Done));
        assert_eq!(r.effects.len(), 2);
        assert_eq!(
            r.effects[0],
            ActEffect::StateChange {
                entity: item(1),
                from: None,
                to: cut.clone()
            }
        );
        assert!(
            matches!(&r.effects[1], ActEffect::Trace { place: Some(PlaceId(9)), kind: TraceKind::Shavings, life: Some(l), .. } if *l == Span::std_days(14))
        );
    }
    let r = cut_outcome(Some(1));
    assert_eq!((r.done, r.feel, r.effects.len()), (true, Feel::DoneSlow, 2));
    let r = cut_outcome(Some(-1));
    assert_eq!((r.done, r.feel, r.effects.len()), (false, Feel::Partial, 0));
    let r = cut_outcome(Some(-2));
    assert_eq!(r.feel, Feel::Spoiled);
    assert_eq!(
        r.effects,
        vec![ActEffect::StateChange {
            entity: item(1),
            from: None,
            to: StateKey::new("spoiled").unwrap()
        }]
    );
    let r = cut_outcome(Some(-3));
    assert_eq!(r.feel, Feel::Hurt);
    assert_eq!(
        r.effects,
        vec![ActEffect::Wound {
            who: person(1),
            by: person(1),
            n: 7,
            kind: ActWound::Cut,
            site: WoundSite::Hand,
            severity: Severity::Minor
        }]
    );
    let r = cut_outcome(Some(-4));
    assert_eq!(
        r.effects,
        vec![ActEffect::Wound {
            who: person(1),
            by: person(1),
            n: 7,
            kind: ActWound::Cut,
            site: WoundSite::Hand,
            severity: Severity::Moderate
        }]
    );
    assert!(!r.done);
}

#[test]
pub(super) fn a_fumbled_cut_wounds_the_living_patient_not_the_actor() {
    // spec-acts ACTS-2: the core mishap wound names the body it lands on.
    let c = cat();
    let other = person(2);
    let f = kitchen().with_entity(
        EntityId::Actor(other),
        entity(EntityKind::Person, &["alive"]),
    );
    let p = plan_of(
        &c,
        &frame(
            "cut",
            &[
                (Role::Patient, EntityId::Actor(other)),
                (Role::Instrument, item(2)),
            ],
        ),
    );
    let ctx = OutcomeCtx {
        cat: &c,
        actor: person(1),
        facts: &f,
        ruling: None,
        place: Some(PlaceId(9)),
        n: 5,
    };
    let r = outcome(&ctx, &p, Some(Degree::Fumble), 4.0);
    assert_eq!(
        r.effects,
        vec![ActEffect::Wound {
            who: other,
            by: person(1),
            n: 5,
            kind: ActWound::Cut,
            site: WoundSite::Body,
            severity: Severity::Minor
        }]
    );
    assert_eq!(r.feel, Feel::Spoiled, "the actor himself is not hurt");
    // Lowered onto the patient's body, not onto the actor's working arm.
    let low = lower(&r.effects, &f);
    assert!(
        matches!(&low[..], [Effect::Wound { who, wound }] if *who == other && wound.part == Some(BodyPart::Chest)),
        "{low:?}"
    );
    // Cutting a thing stays a cut to the actor's own hand; a strain (break) on a person stays the actor's.
    assert!(
        matches!(&cut_outcome(Some(-3)).effects[..], [ActEffect::Wound { who, by, site: WoundSite::Hand, .. }] if *who == person(1) && *by == person(1))
    );
    let brk = plan_of(
        &c,
        &frame("break", &[(Role::Patient, EntityId::Actor(other))]),
    );
    let r = outcome(&ctx, &brk, Some(Degree::Fumble), 4.0);
    assert!(
        r.effects
            .iter()
            .all(|e| !matches!(e, ActEffect::Wound { who, .. } if *who == other)),
        "{:?}",
        r.effects
    );
    // Cutting oneself (Myself patient) wounds the actor.
    let me = kitchen().with_entity(EntityId::Actor(person(1)), entity(EntityKind::Myself, &[]));
    let own = plan_of(
        &c,
        &frame(
            "cut",
            &[
                (Role::Patient, EntityId::Actor(person(1))),
                (Role::Instrument, item(2)),
            ],
        ),
    );
    let r = outcome(
        &OutcomeCtx { facts: &me, ..ctx },
        &own,
        Some(Degree::Fumble),
        4.0,
    );
    assert!(
        matches!(&r.effects[..], [ActEffect::Wound { who, .. }] if *who == person(1)),
        "{:?}",
        r.effects
    );
    assert_eq!(r.feel, Feel::Hurt);
}

#[test]
pub(super) fn outcome_dig_and_feel_fallbacks() {
    let c = cat();
    let f = kitchen();
    let ctx = OutcomeCtx {
        cat: &c,
        actor: person(1),
        facts: &f,
        ruling: None,
        place: Some(PlaceId(9)),
        n: 3,
    };
    let dig = plan_of(&c, &frame("dig", &[]));
    let r = outcome(&ctx, &dig, None, 120.0);
    let kinds: Vec<TraceKind> = r
        .effects
        .iter()
        .filter_map(|e| {
            if let ActEffect::Trace { kind, .. } = e {
                Some(*kind)
            } else {
                None
            }
        })
        .collect();
    assert_eq!(kinds, vec![TraceKind::Hole, TraceKind::Dug]);
    let r = outcome(&ctx, &dig, Some(Degree::Fumble), 120.0);
    assert_eq!(
        r.effects,
        vec![ActEffect::Wound {
            who: person(1),
            by: person(1),
            n: 3,
            kind: ActWound::Strain,
            site: WoundSite::Hand,
            severity: Severity::Minor
        }]
    );
    // -2 without a state effect: partial. -3 without a risk: spoiled if a thing was spoiled, else partial.
    assert_eq!(
        outcome(&ctx, &dig, Some(Degree::BadFailure), 1.0).feel,
        Feel::Partial
    );
    let say = plan_of(&c, &frame("say", &[]));
    assert_eq!(
        outcome(&ctx, &say, Some(Degree::Fumble), 1.0).feel,
        Feel::Partial
    );
    let f2 = kitchen().with_entity(item(4), entity(EntityKind::Thing, &["deformable"]));
    let ctx2 = OutcomeCtx { facts: &f2, ..ctx };
    let deform = plan_of(&c, &frame("deform", &[(Role::Patient, item(4))]));
    assert_eq!(
        outcome(&ctx2, &deform, Some(Degree::Fumble), 1.0).feel,
        Feel::Spoiled
    );
    // [NEW] a spill is a stain, never a bruise.
    let f3 = kitchen().with_entity(item(4), held(entity(EntityKind::Substance, &["liquid"])));
    let ctx3 = OutcomeCtx { facts: &f3, ..ctx };
    let pour = plan_of(&c, &frame("pour", &[(Role::Patient, item(4))]));
    let r = outcome(&ctx3, &pour, Some(Degree::Impossible), 3.0);
    assert!(r
        .effects
        .iter()
        .all(|e| !matches!(e, ActEffect::Wound { .. })));
    assert!(r.effects.iter().any(|e| matches!(
        e,
        ActEffect::Trace {
            kind: TraceKind::Stain,
            ..
        }
    )));
    assert_eq!(r.feel, Feel::Spoiled);
}

#[test]
pub(super) fn declared_effects_are_emitted() {
    // PY-BUG-1 and PY-BUG-2.
    let c = cat();
    let b = EntityId::Actor(person(2));
    let room = EntityId::Place(PlaceId(3));
    let mut crop = entity(EntityKind::Thing, &["ripe"]);
    crop.mass_kg = Some(2.0);
    let f = kitchen()
        .with_entity(b.clone(), entity(EntityKind::Person, &["alive"]))
        .with_entity(room.clone(), entity(EntityKind::Place, &[]))
        .with_entity(item(6), crop);
    let ctx = OutcomeCtx {
        cat: &c,
        actor: person(1),
        facts: &f,
        ruling: None,
        place: Some(PlaceId(9)),
        n: 1,
    };
    let run = |fr: ActFrame| outcome(&ctx, &plan_of(&c, &fr), None, 1.0).effects;
    let fx = run(frame(
        "bring",
        &[(Role::Patient, item(1)), (Role::Destination, room.clone())],
    ));
    assert!(matches!(&fx[0], ActEffect::Hold { entity, .. } if *entity == item(1)));
    assert!(fx.iter().any(|e| matches!(
        e,
        ActEffect::MoveEntity {
            to: MoveTo::WithActor(_),
            ..
        }
    )));
    assert!(fx
        .iter()
        .any(|e| matches!(e, ActEffect::Drop { at: Some(at), .. } if *at == room)));
    assert!(fx.iter().any(|e| matches!(
        e,
        ActEffect::Trace {
            kind: TraceKind::Footprint,
            ..
        }
    )));
    let fx = run(frame("move_self", &[(Role::Destination, room.clone())]));
    assert!(matches!(&fx[0], ActEffect::MoveSelf { to, .. } if *to == room));
    assert_eq!(
        lower(&fx, &f)
            .iter()
            .filter(|e| matches!(e, Effect::Move { .. }))
            .count(),
        1
    );
    let fx = run(frame("ingest", &[(Role::Patient, item(1))]));
    assert!(matches!(
        &fx[0],
        ActEffect::Need {
            need: BodyNeed::Food,
            source: Some(_),
            ..
        }
    ));
    let fx = run(with_text(
        frame("say", &[(Role::Recipient, b.clone())]),
        Role::Topic,
        "weather",
    ));
    assert!(
        matches!(&fx[0], ActEffect::Signal { kind: SignalKind::Say, to: Some(_), topic: Some(t), .. } if t == "weather")
    );
    let fx = run(frame("look", &[(Role::Patient, item(3))]));
    assert_eq!(
        fx,
        vec![ActEffect::Learn {
            who: person(1),
            about: KnowRef::Entity(item(3))
        }]
    );
    // REQ-ACTS-2: handed over means into the hand; the other's by the item record only when it was the
    // actor's to give, not when it is someone else's.
    let feed = frame(
        "feed",
        &[(Role::Patient, item(2)), (Role::Recipient, b.clone())],
    );
    let hand_over = ActEffect::MoveEntity {
        entity: item(2),
        to: MoveTo::At(b.clone()),
    };
    let fed = |mine: bool, owner: ActorId| {
        let mut facts = f.clone();
        let e = facts.entities.get_mut(&item(2)).unwrap();
        (e.mine, e.owner) = (mine, Some(owner));
        let ctx = OutcomeCtx {
            cat: &c,
            actor: person(1),
            facts: &facts,
            ruling: None,
            place: Some(PlaceId(9)),
            n: 1,
        };
        (outcome(&ctx, &plan_of(&c, &feed), None, 1.0).effects, facts)
    };
    let (fx, theirs) = fed(false, person(3));
    assert_eq!(fx, vec![hand_over.clone()]);
    assert!(matches!(
        &lower(&fx, &theirs)[..],
        [Effect::ItemMoved {
            item: ItemId(2),
            ..
        }]
    ));
    let (fx, own) = fed(true, person(1));
    assert_eq!(
        fx,
        vec![
            hand_over,
            ActEffect::OwnerChange {
                entity: item(2),
                to: b.clone()
            }
        ]
    );
    assert!(
        matches!(&lower(&fx, &own)[..], [Effect::ItemMoved { .. }, Effect::ItemOwner { to: Some(o), .. }] if Some(*o) == b.actor())
    );
    let fx = run(with_text(frame("posture", &[]), Role::Manner, "sit"));
    assert_eq!(
        lower(&fx, &f),
        vec![Effect::Posture {
            who: person(1),
            to: we_contracts::scales::Posture::Sit
        }]
    );
    assert!(matches!(
        run(frame("bind", &[(Role::Recipient, b.clone())]))[0],
        ActEffect::Obligation { .. }
    ));
    assert!(matches!(
        run(frame("search", &[]))[0],
        ActEffect::Found { .. }
    ));
    assert!(matches!(
        run(frame("stop", &[]))[0],
        ActEffect::ProcessControl {
            ask: ProcessAsk::Stop,
            ..
        }
    ));
    assert!(matches!(
        run(with_text(frame("practice", &[]), Role::Topic, "lute"))[0],
        ActEffect::Practice { .. }
    ));
    // harvest: rule sets "picked" and yields produce exactly once.
    let fx = run(frame("harvest", &[(Role::Patient, item(6))]));
    assert_eq!(
        fx.iter()
            .filter(|e| matches!(e, ActEffect::Made { .. }))
            .count(),
        1
    );
    assert!(fx
        .iter()
        .any(|e| matches!(e, ActEffect::StateChange { to, .. } if to.as_str() == "picked")));
    let low = lower(&fx, &f);
    // The open state goes to the entity-state store, then the thing is used up by the product.
    assert!(
        matches!(&low[0], Effect::EntityState { entity, from: None, to } if *entity == item(6) && to.as_str() == "picked"),
        "{low:?}"
    );
    assert!(
        matches!(&low[1], Effect::ItemMade { spec, .. } if spec.mass_kg == 2.0 && spec.kind == ItemKind::Food),
        "{low:?}"
    );
    // a strike on a person leaves the state to the fight family; on a thing it marks it.
    assert!(run(frame("strike", &[(Role::Patient, b)])).is_empty());
    assert!(
        matches!(&run(frame("strike", &[(Role::Patient, item(3))]))[0], ActEffect::StateChange { to, .. } if to.as_str() == "struck")
    );
    for e in lower(&run(frame("break", &[(Role::Patient, item(3))])), &f) {
        assert!(we_contracts::Record::check(&e).is_ok());
    }
}

/// What is thrown at somebody strikes him and lies on the ground; it never lands in his hand.
#[test]
pub(super) fn a_thrown_thing_leaves_the_hand_and_strikes() {
    let c = cat();
    let f = stone_in_hand();
    let him = EntityId::Actor(person(2));
    let ctx = OutcomeCtx {
        cat: &c,
        actor: person(1),
        facts: &f,
        ruling: None,
        place: Some(PlaceId(9)),
        n: 4,
    };
    let thrown = |to: EntityId, degree: Degree| {
        outcome(
            &ctx,
            &plan_of(
                &c,
                &frame(
                    "throw",
                    &[(Role::Patient, item(10)), (Role::Destination, to)],
                ),
            ),
            Some(degree),
            1.0,
        )
        .effects
    };
    let hits = |fx: &[ActEffect]| {
        fx.iter()
            .filter(|e| matches!(e, ActEffect::Hit { .. }))
            .cloned()
            .collect::<Vec<_>>()
    };
    let lies = |at: u64| Effect::ItemMoved {
        item: ItemId(10),
        to: ItemAt::Place {
            slot: PlaceSlot::Place,
            holder: PlaceId(at),
            pos: None,
        },
    };

    let fx = thrown(him.clone(), Degree::Success);
    assert_eq!(
        hits(&fx),
        [ActEffect::Hit {
            who: person(2),
            by: person(1),
            thing: item(10),
            n: 4,
            degree: Degree::Success
        }]
    );
    let low = lower(&fx, &f);
    assert_eq!(
        low.iter()
            .filter(|e| matches!(e, Effect::ItemMoved { .. }))
            .cloned()
            .collect::<Vec<_>>(),
        [lies(9)]
    );
    assert!(!low.iter().any(|e| matches!(
        e,
        Effect::ItemMoved {
            to: ItemAt::Person {
                slot: PersonSlot::Hand,
                ..
            },
            ..
        }
    )));
    // A miss: the stone is gone from the hand and nobody is struck.
    for degree in [Degree::Failure, Degree::Fumble] {
        let fx = thrown(him.clone(), degree);
        assert!(hits(&fx).is_empty(), "{fx:?}");
        assert_eq!(lower(&fx, &f), [lies(9)], "{degree:?}");
    }
    // At a place it lies there, well thrown or not.
    for degree in [Degree::Success, Degree::Failure] {
        assert_eq!(
            lower(&thrown(EntityId::Place(PlaceId(3)), degree), &f),
            [lies(3)]
        );
    }
}

#[test]
pub(super) fn what_is_put_down_lies_where_it_was_put() {
    let c = cat();
    let f = stone_in_hand();
    let ctx = OutcomeCtx {
        cat: &c,
        actor: person(1),
        facts: &f,
        ruling: None,
        place: Some(PlaceId(9)),
        n: 4,
    };
    let put = |cls: &str, to: Option<EntityId>| {
        let mut roles = vec![(Role::Patient, item(10))];
        roles.extend(to.map(|e| (Role::Destination, e)));
        lower(
            &outcome(&ctx, &plan_of(&c, &frame(cls, &roles)), None, 1.0).effects,
            &f,
        )
    };
    let within = Effect::ItemMoved {
        item: ItemId(10),
        to: ItemAt::In {
            container: ItemId(11),
        },
    };
    assert_eq!(put("place", Some(item(11))), [within.clone()]);
    assert_eq!(put("release", Some(item(11))), [within]);
    assert_eq!(
        put("place", None),
        [Effect::ItemMoved {
            item: ItemId(10),
            to: ItemAt::Place {
                slot: PlaceSlot::Place,
                holder: PlaceId(9),
                pos: None
            }
        }]
    );
}

#[test]
pub(super) fn wound_mapping() {
    let w = body_wound(ActWound::Cut, WoundSite::Hand, Severity::Minor).unwrap();
    assert_eq!(
        (w.kind, w.part, w.severity),
        (WoundKind::Cut, Some(BodyPart::RightArm), 1)
    );
    let w = body_wound(ActWound::Strain, WoundSite::Body, Severity::Moderate).unwrap();
    assert_eq!(
        (w.kind, w.part, w.severity),
        (WoundKind::Blunt, Some(BodyPart::Chest), 2)
    );
    assert!(body_wound(ActWound::Choke, WoundSite::Body, Severity::Minor).is_none());
}

// ---------------------------------------------------------------------------------- process, traces

#[test]
pub(super) fn process_lifecycle() {
    let c = cat();
    let p0 = plan_of(&c, &frame("cook", &[(Role::Patient, item(1))]));
    let fx = vec![
        ActEffect::StateChange {
            entity: item(1),
            from: None,
            to: StateKey::new("cooked").unwrap(),
        },
        ActEffect::Wait {
            who: person(1),
            seconds: 1.0,
        },
    ];
    let data = SimpleValue::text("recipe");
    let mut p = Process::start(
        we_contracts::keys::ProcessId(1),
        person(1),
        p0.clone(),
        100.0,
        None,
        fx.clone(),
        FamilyId::new("food").unwrap(),
        data.clone(),
        Instant::ZERO,
    );
    assert!(!p.advance(40.0, 1.0));
    assert_eq!(
        (p.left_s(), p.state, &p.data),
        (60.0, ProcState::Going, &data)
    );
    let half = p.interrupt();
    assert_eq!(
        half,
        vec![ActEffect::StateChange {
            entity: item(1),
            from: None,
            to: StateKey::new("half").unwrap()
        }]
    );
    assert_eq!((p.state, p.left_s()), (ProcState::Stopped, 0.0));
    assert!(p.interrupt().is_empty() && !p.advance(100.0, 1.0));
    let mut q = Process::start(
        we_contracts::keys::ProcessId(2),
        person(1),
        p0.clone(),
        100.0,
        None,
        fx.clone(),
        FamilyId::core(),
        SimpleValue::NULL,
        Instant::ZERO,
    );
    assert!(q.interrupt().is_empty(), "nothing done, nothing half-made");
    let mut r = Process::start(
        we_contracts::keys::ProcessId(3),
        person(1),
        p0,
        100.0,
        None,
        fx,
        FamilyId::core(),
        SimpleValue::NULL,
        Instant::ZERO,
    );
    assert!(!r.advance(1000.0, 0.0), "tempo floor 0.05: 50 work-seconds");
    assert_eq!(r.done_s, 50.0);
    assert!(!r.advance(-5.0, 1.0));
    assert!(r.advance(50.0, 1.0));
    assert_eq!(r.state, ProcState::Done);
    assert_eq!(r.current_step(&[1.0, 1.0]), 1);
}

#[test]
pub(super) fn trace_lifetimes_and_store() {
    let out = TraceEnv::default();
    assert_eq!(
        life_of(TraceKind::Footprint, TraceEnv { rain: true, ..out }),
        Span::seconds(2160)
    );
    assert_eq!(
        life_of(
            TraceKind::Smell,
            TraceEnv {
                rain: true,
                wind: true,
                ..out
            }
        ),
        Span::seconds(216)
    );
    assert_eq!(life_of(TraceKind::Other, out), Span::seconds(3600));
    assert_eq!(
        life_of(
            TraceKind::Footprint,
            TraceEnv {
                indoors: true,
                rain: true,
                wind: true
            }
        ),
        Span::hours(24)
    );
    assert_eq!(
        life_of(
            TraceKind::Hole,
            TraceEnv {
                rain: true,
                wind: true,
                ..out
            }
        ),
        Span::std_days(90)
    );
    assert_eq!(channel_of(TraceKind::Smell), Channel::Smell);
    assert_eq!(channel_of(TraceKind::Ash), Channel::Sight);
    let mut s = TraceStore::default();
    let pl = PlaceId(1);
    let t0 = Instant::ZERO;
    let fam = FamilyId::new("elements").unwrap();
    s.add(
        pl,
        TraceKind::Ash,
        TraceKey::from(TraceKind::Ash),
        Channel::Sight,
        person(1),
        t0,
        fam.clone(),
        Some(Span::seconds(600)),
        SimpleValue::text("on"),
    );
    let alive = s.alive(pl, t0 + Span::seconds(300), None);
    assert_eq!(alive.len(), 1);
    assert_eq!(alive[0].1, 0.5);
    assert_eq!((alive[0].0.kind, alive[0].0.at), (TraceKind::Ash, t0));
    assert!(s.alive(pl, t0 + Span::seconds(700), None).is_empty());
    assert!(s
        .alive(pl, t0 + Span::seconds(300), Some(&FamilyId::core()))
        .is_empty());
    assert_eq!(s.alive(pl, t0 + Span::seconds(300), Some(&fam)).len(), 1);
    // future-dated: hidden now, kept by decay; expired: dropped with its place.
    s.add(
        PlaceId(2),
        TraceKind::Smell,
        TraceKey::new("smoke_smell").unwrap(),
        Channel::Smell,
        person(1),
        t0 + Span::hours(1),
        FamilyId::core(),
        Some(life_of(TraceKind::Smell, out)),
        SimpleValue::NULL,
    );
    assert!(s.present(PlaceId(2), t0).is_empty());
    s.decay(t0 + Span::seconds(700));
    assert_eq!(s.len(), 1);
    assert!(!s.by_place.contains_key(&pl));
    let seen = s.present(PlaceId(2), t0 + Span::hours(2));
    assert_eq!(
        (seen[0].kind, seen[0].channel, seen[0].fresh),
        (TraceKind::Smell, Channel::Smell, 0.5)
    );
    // The exact key survives next to the coarse kind (REQ-TRACEKEY).
    assert_eq!(seen[0].key.as_str(), "smoke_smell");
    // permanent family trace.
    s.add(
        pl,
        TraceKind::Other,
        TraceKey::new("pyre_ash").unwrap(),
        Channel::Sight,
        person(1),
        t0,
        fam,
        None,
        SimpleValue::NULL,
    );
    s.decay(t0 + Span::std_days(10_000));
    assert_eq!(s.alive(pl, t0 + Span::std_days(10_000), None)[0].1, 1.0);
    // The sense is the trace's own, not the one of its coarse kind (s12 trace tables).
    let far = PlaceId(3);
    for (kind, key, channel) in [
        (TraceKind::Other, "vomit", Channel::Smell),
        (TraceKind::Smell, "steam", Channel::Sight),
    ] {
        s.add(
            far,
            kind,
            TraceKey::new(key).unwrap(),
            channel,
            person(1),
            t0,
            FamilyId::core(),
            Some(life_of(kind, out)),
            SimpleValue::NULL,
        );
    }
    let senses: Vec<(String, Channel)> = s
        .present(far, t0)
        .into_iter()
        .map(|t| (t.key.as_str().to_string(), t.channel))
        .collect();
    assert_eq!(
        senses,
        [
            ("vomit".to_string(), Channel::Smell),
            ("steam".to_string(), Channel::Sight)
        ]
    );
}

// -------------------------------------------------------------------------------------------- notice

#[test]
pub(super) fn notice_examples() {
    let sig = ActSignature {
        sight: SightSig::Figure,
        sound: SoundSig::Quiet,
        smell: SmellSig::Clear,
    };
    assert_eq!(
        noticed(&sig, SightLevel::Motion, HearLevel::Voice, SmellLevel::None),
        Some(Channel::Hearing)
    );
    assert_eq!(
        noticed(&sig, SightLevel::Motion, HearLevel::Noise, SmellLevel::None),
        None
    );
    assert_eq!(
        noticed(&sig, SightLevel::Face, HearLevel::None, SmellLevel::None),
        Some(Channel::Sight)
    );
    assert_eq!(
        noticed(&sig, SightLevel::None, HearLevel::None, SmellLevel::Clear),
        Some(Channel::Smell)
    );
    assert_eq!(
        noticed(&sig, SightLevel::None, HearLevel::None, SmellLevel::Faint),
        None
    );
    let c = cat();
    let f = frame("ignite", &[(Role::Patient, item(1))]);
    assert_eq!(
        signature(&c, &plan_of(&c, &f)),
        ActSignature {
            sight: SightSig::Figure,
            sound: SoundSig::Quiet,
            smell: SmellSig::Clear
        }
    );
    // strongest per channel over the steps; [NEW] manner shifts the sound.
    let wash = plan_of(&c, &frame("wash", &[(Role::Patient, item(1))]));
    assert_eq!(signature(&c, &wash).sight, SightSig::Figure);
    let brk = frame("exert_force", &[(Role::Patient, item(1))]);
    assert_eq!(signature(&c, &plan_of(&c, &brk)).sound, SoundSig::Noise);
    assert_eq!(
        signature(
            &c,
            &plan_of(&c, &with_text(brk.clone(), Role::Manner, "covert"))
        )
        .sound,
        SoundSig::Quiet
    );
    assert_eq!(
        signature(&c, &plan_of(&c, &with_text(brk, Role::Manner, "loud"))).sound,
        SoundSig::Loud
    );
    let obs = [
        ObserverView {
            observer: person(3),
            seen: SightLevel::Figure,
            heard: HearLevel::None,
            smelt: SmellLevel::None,
            bearing: BearingKey::Left,
        },
        ObserverView {
            observer: person(2),
            seen: SightLevel::None,
            heard: HearLevel::None,
            smelt: SmellLevel::None,
            bearing: BearingKey::Ahead,
        },
        ObserverView {
            observer: person(1),
            seen: SightLevel::Detail,
            heard: HearLevel::Words,
            smelt: SmellLevel::Clear,
            bearing: BearingKey::Near,
        },
    ];
    let n = notices(
        &sig,
        person(1),
        &ClassId::new("ignite").unwrap(),
        Some("torch"),
        &obs,
    );
    assert_eq!(n.len(), 1);
    assert_eq!(
        (n[0].observer, n[0].channel, n[0].bearing),
        (person(3), Channel::Sight, BearingKey::Left)
    );
}

// --------------------------------------------------------------------------------------------- offer

#[test]
pub(super) fn offer_ranks_feasible_rows() {
    let c = cat();
    let mut bread = entity(
        EntityKind::Thing,
        &["grabbable", "edible", "cuttable", "cookable"],
    );
    bread.words = vec!["bread".into()];
    let mut torch = held(entity(EntityKind::Thing, &["grabbable", "flammable"]));
    torch.words = vec!["torch".into()];
    let mut far = entity(EntityKind::Thing, &["grabbable", "edible"]);
    far.words = vec!["apple".into()];
    far.reach = false;
    let mut f = human_facts()
        .with_entity(item(1), bread)
        .with_entity(item(2), torch)
        .with_entity(item(3), far)
        .with_entity(
            EntityId::Actor(person(2)),
            entity(EntityKind::Person, &["alive"]),
        );
    f.entities.get_mut(&item(1)).unwrap().item_kind = Some(ItemKind::Food);
    f.needs.hunger = 1.0;
    let rows = offer(&c, &f, 10, &PlainUtility, &JudgeRules::default());
    // ingest bread: reach 1 + hunger 3 = 4; ignite torch is infeasible (no fire) and dropped; cook needs fire too.
    assert_eq!(rows[0].class.as_str(), "ingest");
    assert_eq!((rows[0].label.as_str(), rows[0].weight), ("bread", 4.0));
    assert!(rows
        .iter()
        .all(|r| r.class.as_str() != "ignite" && r.class.as_str() != "cook"));
    assert!(
        rows.iter().all(|r| r.target != Some(item(3))),
        "out of reach things are skipped"
    );
    assert!(rows
        .iter()
        .any(|r| r.class.as_str() == "body_contact" && r.weight == 1.0));
    let mut far_person = entity(EntityKind::Person, &["alive"]);
    far_person.reach = false;
    let crowd = f
        .clone()
        .with_entity(EntityId::Actor(person(5)), far_person);
    assert_eq!(
        offer(&c, &crowd, 10, &PlainUtility, &JudgeRules::default()),
        rows,
        "a far person is a candidate, but a touch out of reach is not feasible"
    );
    assert_eq!(
        rows.iter().filter(|r| r.class.as_str() == "ingest").count(),
        1,
        "one row per (class, label)"
    );
    assert_eq!(
        offer(&c, &f, 1, &PlainUtility, &JudgeRules::default()).len(),
        1
    );
    for r in &rows {
        assert!(judge(&c, &plan_of(&c, &r.frame()), &f).ok);
    }
    // fire at hand: the torch can be lit, held things weigh 3.
    let lit = f
        .clone()
        .with_entity(item(9), entity(EntityKind::Thing, &["heat_source"]));
    let rows2 = offer_default(&c, &lit);
    assert_eq!(rows2.len(), OFFER_LIMIT);
    assert!(rows2
        .iter()
        .any(|r| r.class.as_str() == "ignite" && r.weight == 3.0));
    // [NEW] own needs offer acts on oneself; a utility hook can reorder.
    f.needs.sleep = 0.9;
    let rows3 = offer(&c, &f, 10, &PlainUtility, &JudgeRules::default());
    assert!(rows3
        .iter()
        .any(|r| r.class.as_str() == "sleep" && r.target.is_none()));
    struct Sleepy;
    impl OfferUtility for Sleepy {
        fn score(&self, class: &ClassId, _: Option<&EntityId>, _: &Facts, base: f64) -> f64 {
            if class.as_str() == "sleep" {
                100.0
            } else {
                base
            }
        }
    }
    assert_eq!(
        offer(&c, &f, 10, &Sleepy, &JudgeRules::default())[0]
            .class
            .as_str(),
        "sleep"
    );
    assert_eq!(
        rows,
        offer(
            &c,
            &{
                let mut g = f.clone();
                g.needs.sleep = 0.0;
                g
            },
            10,
            &PlainUtility,
            &JudgeRules::default()
        ),
        "deterministic"
    );
}

impl ProcessWorld for World {
    fn tempo(&self, _: ActorId) -> f64 {
        self.tempo
    }
    fn facts(&self, _: ActorId) -> Option<Facts> {
        Some(self.facts.clone())
    }
    fn observers(&self, _: ActorId) -> Vec<ObserverView> {
        self.obs.clone()
    }
}

pub(super) fn ctx<'a>(
    c: &'a ActsCatalog,
    fams: &'a Families<'a>,
    roller: &'a dyn SkillPort,
    step_s: Option<f64>,
    obs: &'a [ObserverView],
) -> AttemptCtx<'a> {
    AttemptCtx {
        cat: c,
        families: fams,
        rules: JudgeRules::default(),
        now: Instant::at_minute(100),
        step_s,
        roller,
        observers: obs,
    }
}
