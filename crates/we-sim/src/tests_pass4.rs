//! Pass-4 tests: the marks store behind door/grab/hidden/lie/signal/text/forced/process effects,
//! burn and frost wounds, the local port handlers, the statistical rollup and
//! the cataclysm food shock.
use crate::action::{self, NoExecutor};
use crate::daily::advance_minutes;
use crate::events::SimEvent;
use crate::oracles::WorldOracles;
use crate::ports::{LocalExecutor, WithLocal};
use crate::state::{PersonInit, Relation, SiteState, WorldState};
use we_contracts::actions::{ActionRequest, TargetRef};
use we_contracts::effect::{Effect, FactRef, ProcessOp, Signature, TextOp, ThingSpec, WoundSpec};
use we_contracts::keys::{ClassId, DoorId, FactId, SpecKey, VerbKey};
use we_contracts::scales::{
    DoorState, ForcedCause, GestureKind, ItemKind, ItemState, Posture, TieScale, WoundKind,
};
use we_contracts::simple::SimpleValue;
use we_core::id::{ActorId, CellId, PersonId, PlaceId, ProcessId, SiteId, WorldSeed};
use we_core::sched::Lod;
use we_core::time::{Instant, Span};
use we_core::units::Permille;

fn site() -> SiteId {
    SiteId {
        cell: CellId(9),
        nth: 1,
    }
}

fn small_world(seed: u64, or: &WorldOracles, n: usize) -> (WorldState, Vec<PersonId>) {
    let now = Instant::at_minute(10_000);
    let mut st = WorldState::new(WorldSeed(seed), now);
    let mut a = SiteState::new(site(), 45.0, 10.0, now, 1440);
    a.lod = Lod::Active;
    a.population = 1200;
    st.add_site(a);
    let mut ids = Vec::new();
    for i in 0..n {
        let mut init = PersonInit::new(format!("q{i}"), site());
        init.relation = Some(Relation::Neighbor);
        init.age = Some(25.0 + i as f64);
        init.occupation = Some("cook".to_string());
        ids.push(st.add_person(or, init).expect("person").0);
    }
    crate::homes::assign(&mut st);
    (st, ids)
}

fn req(actor: PersonId, verb: &str) -> ActionRequest {
    ActionRequest::new(ActorId::Person(actor), VerbKey::new(verb).expect("verb"))
}

#[test]
fn scene_marks_are_applied_by_the_router() {
    let or = WorldOracles::bare();
    let (mut st, ids) = small_world(11, &or, 3);
    let (a, b, c) = (
        ActorId::Person(ids[0]),
        ActorId::Person(ids[1]),
        ActorId::Person(ids[2]),
    );
    let at = st.now;
    let door = DoorId(5);
    let ev = crate::effects::apply_effects(
        &mut st,
        &or,
        &[
            Effect::Door {
                door,
                to: DoorState::Locked,
            },
            Effect::Grab {
                who: a,
                target: b,
                on: true,
            },
            Effect::Hidden {
                who: c,
                from: Some(a),
                hidden: true,
            },
            Effect::Signal {
                from: a,
                signature: Signature {
                    gesture: GestureKind::Wave,
                    to: Some(b),
                },
            },
            Effect::Forced {
                who: b,
                cause: ForcedCause::Fell,
            },
            Effect::Lie {
                speaker: a,
                listener: b,
                believed: false,
                claim: FactRef {
                    fact: FactId::new("well.water").expect("a fact"),
                    value: SimpleValue::of(&serde_json::json!(false)).expect("simple"),
                    topic: None,
                },
            },
        ],
        None,
        at,
    )
    .expect("apply");
    assert!(
        !ev.iter().any(|e| matches!(e, SimEvent::Routed { .. })),
        "nothing is left unrouted"
    );
    assert_eq!(st.marks.door(door), Some(DoorState::Locked));
    assert_eq!(st.marks.held_by(b), vec![a]);
    assert!(st.marks.hidden_from(c, a) && !st.marks.hidden_from(c, b));
    assert_eq!(st.marks.signals.len(), 1);
    assert_eq!(st.marks.forced_of(b, at), Some(ForcedCause::Fell));
    assert_eq!(
        st.people
            .get(ids[1])
            .and_then(|p| p.body.as_ref())
            .map(|b| b.posture),
        Some(Posture::LieDown),
        "a fall leaves the person lying"
    );
    assert_eq!(st.marks.caught_lies(a, b), 1);
    let grudge = st
        .ties
        .get(ids[1], ids[0])
        .and_then(|t| t.sparse.get(&TieScale::Grudge))
        .map(|x| x.0);
    assert!(
        grudge.is_some_and(|g| g > 0),
        "a lie seen through leaves a grudge: {grudge:?}"
    );
    // Forced states lapse; hiding from everyone and showing again.
    assert_eq!(
        st.marks.forced_of(b, at.saturating_add(Span::minutes(30))),
        None
    );
    crate::effects::apply_effects(
        &mut st,
        &or,
        &[Effect::Hidden {
            who: c,
            from: None,
            hidden: true,
        }],
        None,
        at,
    )
    .expect("hide");
    assert!(st.marks.hidden_from(c, b));
    crate::effects::apply_effects(
        &mut st,
        &or,
        &[
            Effect::Hidden {
                who: c,
                from: None,
                hidden: false,
            },
            Effect::Grab {
                who: a,
                target: b,
                on: false,
            },
        ],
        None,
        at,
    )
    .expect("show");
    assert!(!st.marks.hidden_from(c, a) && st.marks.held_by(b).is_empty());
    // The daily sweep drops lapsed rows.
    assert!(st.marks.sweep(at.saturating_add(Span::minutes(2 * 1440))) >= 2);
    assert!(st.marks.signals.is_empty() && st.marks.forced.is_empty());
    assert_eq!(st.marks.lies.len(), 1, "lies are kept for a month");
}

#[test]
fn texts_and_external_processes_are_checked_before_writing() {
    let or = WorldOracles::bare();
    let (mut st, ids) = small_world(12, &or, 1);
    let me = ActorId::Person(ids[0]);
    let at = st.now;
    let place = PlaceId(31);
    let spec = ThingSpec {
        spec: SpecKey::new("note").expect("key"),
        kind: ItemKind::Text,
        mass_kg: 0.01,
        from: vec![],
        state: ItemState::Whole,
    };
    crate::effects::apply_effects(
        &mut st,
        &or,
        &[Effect::ItemMade {
            spec,
            by: me,
            at: place,
        }],
        None,
        at,
    )
    .expect("made");
    let item = st
        .items
        .at_place(place)
        .first()
        .map(|i| i.id)
        .expect("note");
    crate::effects::apply_effects(
        &mut st,
        &or,
        &[
            Effect::Text {
                who: me,
                item,
                op: TextOp::Write,
            },
            Effect::Text {
                who: me,
                item,
                op: TextOp::Read,
            },
        ],
        None,
        at,
    )
    .expect("text");
    let t = st.marks.texts.get(&item).expect("marks");
    assert_eq!(t.writers.len(), 1);
    assert!(t.readers.contains(&me));
    let pid = ProcessId(900);
    let class = ClassId::new("craft.carve").expect("class");
    let start = Effect::Process {
        op: ProcessOp::Start {
            id: pid,
            actor: me,
            class,
            until: at.saturating_add(Span::minutes(60)),
        },
    };
    crate::effects::apply_effects(&mut st, &or, &[start], None, at).expect("start");
    crate::effects::apply_effects(
        &mut st,
        &or,
        &[Effect::Process {
            op: ProcessOp::Progress {
                id: pid,
                done: Permille(400),
            },
        }],
        None,
        at,
    )
    .expect("progress");
    assert_eq!(
        st.marks.processes.get(&pid).map(|p| p.done),
        Some(Permille(400))
    );
    crate::effects::apply_effects(
        &mut st,
        &or,
        &[Effect::Process {
            op: ProcessOp::Finish { id: pid },
        }],
        None,
        at,
    )
    .expect("finish");
    assert_eq!(
        st.marks.processes.get(&pid).map(|p| p.state),
        Some(crate::marks::ExtProcState::Finished)
    );
    // An unknown process refuses the whole batch: the posture is not changed.
    let bad = [
        Effect::Posture {
            who: me,
            to: Posture::Kneel,
        },
        Effect::Process {
            op: ProcessOp::Finish { id: ProcessId(901) },
        },
    ];
    assert!(crate::effects::apply_effects(&mut st, &or, &bad, None, at).is_err());
    assert_eq!(
        st.people
            .get(ids[0])
            .and_then(|p| p.body.as_ref())
            .map(|b| b.posture),
        Some(Posture::Stand)
    );
}

#[test]
fn burn_and_frost_wounds_reach_the_body() {
    let or = WorldOracles::bare();
    let (mut st, ids) = small_world(13, &or, 1);
    let me = ActorId::Person(ids[0]);
    let before = st
        .people
        .get(ids[0])
        .and_then(|p| p.body.as_ref())
        .map(|b| b.wounds.len())
        .expect("body");
    let burn = WoundSpec {
        id: None,
        part: Some(we_core::scale::BodyPart::LeftArm),
        kind: WoundKind::Burn,
        severity: 2,
        bleed_ml_min: 0.0,
        dirty_water: false,
    };
    let frost = WoundSpec {
        id: None,
        part: Some(we_core::scale::BodyPart::RightLeg),
        kind: WoundKind::Frost,
        severity: 1,
        bleed_ml_min: 0.0,
        dirty_water: false,
    };
    let now = st.now;
    let ev = crate::effects::apply_effects(
        &mut st,
        &or,
        &[
            Effect::Wound {
                who: me,
                wound: burn,
            },
            Effect::Wound {
                who: me,
                wound: frost,
            },
        ],
        None,
        now,
    )
    .expect("wounds");
    assert!(!ev.iter().any(|e| matches!(e, SimEvent::Routed { .. })));
    let b = st
        .people
        .get(ids[0])
        .and_then(|p| p.body.as_ref())
        .expect("body");
    assert_eq!(b.wounds.len(), before + 2);
    assert!(b
        .wounds
        .iter()
        .any(|w| w.kind == WoundKind::Burn && w.severity == 2));
    assert!(b.wounds.iter().any(|w| w.kind == WoundKind::Frost));
}

/// REQ-BODY-10: the aid port passes on the degree that was rolled, and the world's body applies its factor.
#[test]
fn a_bandage_slows_the_body_by_the_degree_rolled() {
    use we_core::scale::{BodyPart, Degree};
    let or = WorldOracles::bare();
    let (mut st, ids) = small_world(13, &or, 2);
    let patient = ActorId::Person(ids[1]);
    let at = st.now;
    let mut r = req(ids[0], "bandage");
    r.target = Some(TargetRef::Actor(patient));
    let entry = action::entry("bandage").expect("a verb of the catalogue");
    for (rolled, degree) in [
        (Some(Degree::Great), Degree::Great),
        (Some(Degree::BadFailure), Degree::BadFailure),
        (None, Degree::Success),
    ] {
        // one bleeding wound at a time, so the port's choice of the worst bleeder is this one
        st.people
            .get_mut(ids[1])
            .and_then(|p| p.body.as_mut())
            .expect("body")
            .wounds
            .clear();
        let cut = WoundSpec {
            id: None,
            part: Some(BodyPart::LeftArm),
            kind: WoundKind::Cut,
            severity: 3,
            bleed_ml_min: 60.0,
            dirty_water: false,
        };
        crate::effects::apply_effects(
            &mut st,
            &or,
            &[Effect::Wound {
                who: patient,
                wound: cut,
            }],
            None,
            at,
        )
        .expect("wound");
        let bleeding = |st: &WorldState| {
            let b = st
                .people
                .get(ids[1])
                .and_then(|p| p.body.as_ref())
                .expect("body");
            assert_eq!(b.wounds.len(), 1);
            (
                b.wounds[0].id,
                b.wounds[0].severity,
                b.wounds[0].bleed_ml_min,
            )
        };
        let (id, severity, before) = bleeding(&st);
        assert!(before > 0.0);
        let helper_a = ActorId::Person(ids[0]);
        crate::tests::empty_handed(&mut st, ids[0]);
        let bid = st.items.create(
            &mut st.ids,
            ItemKind::Misc,
            we_contracts::keys::SpecKey::new("bandage").unwrap(),
            0.1,
            we_contracts::scales::ItemSize::Small,
            we_contracts::items::ItemAt::Person {
                slot: we_contracts::scales::PersonSlot::Bag,
                holder: helper_a,
            },
            Some(helper_a),
        );
        st.whereabouts
            .relocate(helper_a, we_core::id::PlaceId(77), None, at);
        st.whereabouts
            .relocate(patient, we_core::id::PlaceId(77), None, at);
        let call = action::PortCall {
            req: &r,
            entry,
            port: "aid",
            fixed: "bandage",
            degree: rolled,
            start: at,
        };
        let done = crate::ports::local_port(&mut st, &or, &call).expect("a local port");
        assert!(done.ok, "{:?}", done.reason);
        assert!(
            matches!(done.effects[..], [Effect::Aid { who, wound, degree: d, .. }, Effect::ConsumeItem { item, kg: None }] if who == patient && wound == id && d == degree && item == bid),
            "{:?}",
            done.effects
        );
        crate::effects::apply_effects(&mut st, &or, &done.effects, None, at).expect("aid");
        let after = bleeding(&st).2;
        assert!(
            (after - before * we_body::bleeding::bandage_bleed_factor(severity, degree)).abs()
                < 1e-9,
            "{degree:?}: {before} -> {after}"
        );
    }
}

#[test]
fn local_ports_run_posture_doors_drink_and_loans() {
    let or = WorldOracles::bare();
    let (mut st, ids) = small_world(15, &or, 2);
    let me = ids[0];
    let mut ex = LocalExecutor;
    let (out, _) = action::run(&mut st, &or, &mut ex, &req(me, "kneel"), None);
    assert!(out.done, "{:?}", out.verdict);
    assert_eq!(
        st.people
            .get(me)
            .and_then(|p| p.body.as_ref())
            .map(|b| b.posture),
        Some(Posture::Kneel)
    );
    // Doors: an untouched door is open, so it is closed first; lock needs a key.
    let mut close = req(me, "close");
    close.target = Some(TargetRef::Door(DoorId(3)));
    let (c, _) = action::run(&mut st, &or, &mut ex, &close, None);
    assert!(c.done, "{:?}", c.verdict);
    assert_eq!(st.marks.door(DoorId(3)), Some(DoorState::Closed));
    let mut open = req(me, "open");
    open.target = Some(TargetRef::Door(DoorId(3)));
    let (o, _) = action::run(&mut st, &or, &mut ex, &open, None);
    assert!(o.done, "{:?}", o.verdict);
    assert_eq!(st.marks.door(DoorId(3)), Some(DoorState::Open));
    let mut lock = req(me, "lock");
    lock.target = Some(TargetRef::Door(DoorId(3)));
    let (l, _) = action::run(&mut st, &or, &mut ex, &lock, None);
    assert!(!l.done, "no key, no lock");
    // Drinking (a real alcoholic drink item, used up by the drink).
    st.items.create(
        &mut st.ids,
        ItemKind::Food,
        we_contracts::keys::SpecKey::new("mead").unwrap(),
        1.0,
        we_contracts::scales::ItemSize::Medium,
        we_contracts::items::ItemAt::Person {
            slot: we_contracts::scales::PersonSlot::Bag,
            holder: ActorId::Person(me),
        },
        Some(ActorId::Person(me)),
    );
    let before = st
        .people
        .get(me)
        .and_then(|p| p.body.as_ref())
        .map(|b| serde_json::to_string(b).unwrap_or_default());
    let (d, _) = action::run(&mut st, &or, &mut ex, &req(me, "drink_alcohol"), None);
    assert!(d.done, "{:?}", d.verdict);
    let after = st
        .people
        .get(me)
        .and_then(|p| p.body.as_ref())
        .map(|b| serde_json::to_string(b).unwrap_or_default());
    assert_ne!(before, after, "the body took the ethanol");
    // Lending money creates a debt the borrower can repay.
    if let Some(p) = st.people.get_mut(me) {
        p.econ.wallet.cash = we_core::units::Money(1000);
    }
    let mut lend = req(me, "lend");
    lend.target = Some(TargetRef::Actor(ActorId::Person(ids[1])));
    lend.args = SimpleValue::of(&serde_json::json!({"amount": 300})).expect("args");
    let (ln, _) = action::run(&mut st, &or, &mut ex, &lend, None);
    assert!(ln.done, "{:?}", ln.verdict);
    let open_debts = st.obligations.open_of(ids[1]).len();
    assert_eq!(open_debts, 1);
    let mut repay = req(ids[1], "repay");
    repay.target = Some(TargetRef::Actor(ActorId::Person(me)));
    let (rp, _) = action::run(&mut st, &or, &mut ex, &repay, None);
    assert!(rp.done, "{:?}", rp.verdict);
    assert!(st
        .obligations
        .open_of(ids[1])
        .iter()
        .all(|o| o.debtor != ids[1] || o.paid >= o.amount));
    // An upper executor without an engine falls back to the local handlers.
    let mut wrapped = WithLocal(NoExecutor);
    let (s, _) = action::run(&mut st, &or, &mut wrapped, &req(me, "stand"), None);
    assert!(s.done);
    assert_eq!(
        st.people
            .get(me)
            .and_then(|p| p.body.as_ref())
            .map(|b| b.posture),
        Some(Posture::Stand)
    );
    // Scene ports stay with the upper crates.
    let (st_run, _) = action::run(&mut st, &or, &mut ex, &req(me, "run"), None);
    assert!(!st_run.done);
}

#[test]
fn long_skip_rollup_moves_cash_and_population_deterministically() {
    let mut or = WorldOracles::bare();
    or.cfg.max_catchup_days = 10;
    let run = || {
        let (mut st, _) = small_world(16, &or, 4);
        let ev = advance_minutes(&mut st, &or, &mut NoExecutor, 1440 * 380).expect("advance");
        (st, ev)
    };
    let (a, ev) = run();
    let rolled: Vec<&SimEvent> = ev
        .iter()
        .filter(|e| matches!(e, SimEvent::RolledUp { .. }))
        .collect();
    assert_eq!(rolled.len(), 1, "one site, one rollup");
    if let SimEvent::RolledUp {
        days, population, ..
    } = rolled[0]
    {
        assert!(*days >= 360);
        assert!(
            population.1 > population.0,
            "the settlement grew: {population:?}"
        );
    }
    assert!(a.sites.get(site()).map(|s| s.population).unwrap_or(0) > 1200);
    let (b, _) = run();
    assert_eq!(a.fingerprint().expect("fp"), b.fingerprint().expect("fp"));
}

#[test]
fn cataclysm_food_shock_raises_grain_prices() {
    use we_hazards::cataclysm::HazardChannel;
    assert_eq!(crate::hazards::cataclysm_grain_factor(0.0), 1.0);
    assert_eq!(crate::hazards::cataclysm_grain_factor(f64::NAN), 1.0);
    let (lo, hi) = (
        crate::hazards::cataclysm_grain_factor(0.2),
        crate::hazards::cataclysm_grain_factor(3.0),
    );
    assert!(1.0 < lo && lo < hi && hi <= 1.0 + crate::hazards::CATACLYSM_GRAIN_MAX);
    assert!(crate::hazards::is_food_channel(HazardChannel::CropFailure));
    assert!(!crate::hazards::is_food_channel(HazardChannel::Shaking));
    let or = WorldOracles::bare();
    let (mut st, _) = small_world(17, &or, 0);
    let (now, epoch) = (st.now, st.epoch);
    assert_eq!(crate::hazards::grain_price_factor(&st, site(), now), 1.0);
    if let Some(s) = st.sites.get_mut(site()) {
        s.cataclysm_price = 1.5;
        // A bad harvest next door at the same time: one market pays the higher price, not the product of both.
        let since = s.ledger_minute(epoch, now);
        s.hazards.prices.insert(
            we_hazards::local::Good::Grain,
            we_hazards::local::PriceShock {
                good: we_hazards::local::Good::Grain,
                from: 1.3,
                factor: 1.3,
                since,
            },
        );
    }
    assert!((crate::hazards::grain_price_factor(&st, site(), now) - 1.5).abs() < 1e-12);
}
