//! Tests of whole attempts: commits, refusals, offences, long acts, family hooks, wounds of living patients and determinism.

use super::*;
use we_contracts::effect::Taken;

#[test]
pub(super) fn attempt_commits_at_once() {
    let c = cat();
    let fams = Families::new();
    let roller = FixedRoller(Rolled::Degree(Degree::Great));
    let obs = [ObserverView {
        observer: person(2),
        seen: SightLevel::Detail,
        heard: HearLevel::Words,
        smelt: SmellLevel::None,
        bearing: BearingKey::Ahead,
    }];
    let a = ctx(&c, &fams, &roller, None, &obs);
    let mut store = ActsStore::new();
    let mut ids = IdAlloc::default();
    let f = kitchen();
    let rep = store.attempt(
        &a,
        &mut ids,
        person(1),
        &f,
        &frame("cut", &[(Role::Patient, item(1))]),
    );
    assert!(rep.observation.done);
    assert_eq!(
        (
            rep.observation.feel,
            rep.observation.duration,
            rep.observation.going
        ),
        (Feel::Done, CostClass::Moments, false)
    );
    assert_eq!(
        (
            rep.ledger.n,
            rep.ledger.degree,
            rep.ledger.seconds,
            rep.ledger.skill
        ),
        (1, Some(Degree::Great), 4.0, Some(SkillId::CRAFT))
    );
    assert_eq!(store.n, 1);
    assert_eq!(store.traces.present(PlaceId(9), a.now).len(), 1);
    assert_eq!(store.log.len(), 1);
    assert_eq!(rep.noticed.len(), 1);
    assert!(rep.effects.iter().any(|e| matches!(
        e,
        ActEffect::SkillUsed {
            skill: SkillId::CRAFT,
            ..
        }
    )));
    assert!(rep
        .effects
        .iter()
        .any(|e| matches!(e, ActEffect::Time { seconds, .. } if *seconds == 4.0)));
    // A core trace carries its kind as its exact key, in the contract effect, the store and the event.
    assert!(rep.contract.iter().any(|e| matches!(e, Effect::Trace { kind: TraceKind::Shavings, key, .. } if key.as_str() == "shavings")));
    assert_eq!(
        store.traces.present(PlaceId(9), a.now)[0].key.as_str(),
        "shavings"
    );
    assert!(rep.events.iter().any(|e| matches!(e, ActEvent::TraceLeft { kind: TraceKind::Shavings, key, .. } if key.as_str() == "shavings")));
    assert!(rep
        .contract
        .iter()
        .any(|e| matches!(e, Effect::Skill { .. })));
    assert!(rep
        .contract
        .iter()
        .any(|e| matches!(e, Effect::Time { spent, .. } if *spent == Span::seconds(4))));
    for e in &rep.contract {
        assert!(we_contracts::Record::check(e).is_ok(), "{e:?}");
    }
    // Four seconds of cutting: the rest of the minute is rest, and afterwards nothing is left of it.
    let load = |from: i64, to: i64| {
        store.met_over(
            person(1),
            a.now + Span::seconds(from),
            a.now + Span::seconds(to),
        )
    };
    assert_eq!(load(0, 4), Some(2.3));
    assert!((load(0, 60).unwrap() - (2.3 * 4.0 + 56.0) / 60.0).abs() < 1e-12);
    assert_eq!(load(4, 60), None);
    assert_eq!(load(2, 2), None);
    assert_eq!(
        store.met_over(person(2), a.now, a.now + Span::seconds(60)),
        None
    );
    let kinds: Vec<&str> = rep.events.iter().map(ActEvent::kind).collect();
    assert_eq!(
        kinds,
        vec![
            "acts.attempted",
            "acts.noticed",
            "acts.entity_state_changed",
            "acts.trace_left",
            "acts.energy_spent"
        ]
    );
    we_core::event::check_kinds(&[
        crate::KIND_AUDIENCES,
        we_core::event::KIND_AUDIENCES,
        we_checks::KIND_AUDIENCES,
    ])
    .unwrap();
    for ev in &rep.events {
        let env = ev
            .envelope(a.now, we_core::event::Scope::World, Some(PlaceId(9)))
            .unwrap();
        assert!(crate::KIND_AUDIENCES.iter().any(|(k, _)| *k == env.kind));
        assert!(env.body.is_object());
    }
    // PY-BUG-9: done with difficulty takes 1.5 times longer.
    let slow = FixedRoller(Rolled::Degree(Degree::Success));
    let rep = store.attempt(
        &ctx(&c, &fams, &slow, None, &[]),
        &mut ids,
        person(1),
        &f,
        &frame("cut", &[(Role::Patient, item(1))]),
    );
    assert_eq!(
        (rep.ledger.seconds, rep.observation.feel),
        (6.0, Feel::DoneSlow)
    );
    // no skill, no roll: the roller is never asked.
    let none = FixedRoller(Rolled::NoSheet);
    let rep = store.attempt(
        &ctx(&c, &fams, &none, None, &[]),
        &mut ids,
        person(1),
        &f,
        &frame("grasp", &[(Role::Patient, item(3))]),
    );
    assert!(rep.observation.done && rep.ledger.degree.is_none());
    let rep = store.attempt(
        &ctx(&c, &fams, &none, None, &[]),
        &mut ids,
        person(1),
        &f,
        &frame("cut", &[(Role::Patient, item(1))]),
    );
    assert_eq!(
        rep.observation.refused.unwrap().reason,
        RefuseReason::BodyDown
    );
    // the store round-trips through JSON.
    let json = serde_json::to_string(&store).unwrap();
    assert_eq!(serde_json::from_str::<ActsStore>(&json).unwrap(), store);
    we_core::canon::to_value(&store).unwrap();
    assert_eq!(store.drain_log().len(), 4);
}

#[test]
pub(super) fn attempt_refusals_and_time() {
    let c = cat();
    let fams = Families::new();
    let roller = FixedRoller(Rolled::Degree(Degree::Critical));
    let a = ctx(&c, &fams, &roller, None, &[]);
    let mut store = ActsStore::new();
    let mut ids = IdAlloc::default();
    let mut f = kitchen();
    let rep = store.attempt(&a, &mut ids, person(1), &f, &frame("dance", &[]));
    assert_eq!(
        (
            rep.observation.feel,
            rep.ledger.seconds,
            rep.observation.duration
        ),
        (Feel::Refused, 0.0, CostClass::Instant)
    );
    assert_eq!(
        rep.observation.refused.as_ref().unwrap().reason,
        RefuseReason::Unclear
    );
    let rep = store.attempt(
        &a,
        &mut ids,
        person(1),
        &f,
        &frame("cut", &[(Role::Patient, item(40))]),
    );
    assert_eq!(
        rep.observation.refused.as_ref().unwrap().reason,
        RefuseReason::ThingNotSeen
    );
    assert_eq!(store.n, 0, "refusals do not consume roll numbers");
    // PY-BUG-11: too heavy to carry: the grasp was tried, its time is charged.
    f.body.lift_kg = Some(10.0);
    f.entities.get_mut(&item(3)).unwrap().mass_kg = Some(50.0);
    let f = f.with_entity(EntityId::Place(PlaceId(9)), entity(EntityKind::Place, &[]));
    let rep = store.attempt(
        &a,
        &mut ids,
        person(1),
        &f,
        &frame(
            "fetch",
            &[
                (Role::Patient, item(3)),
                (Role::Source, EntityId::Place(PlaceId(9))),
            ],
        ),
    );
    let r = rep.observation.refused.unwrap();
    assert_eq!(
        (r.reason, r.role),
        (RefuseReason::BodyWeak, Some(Role::Patient))
    );
    assert!((rep.ledger.seconds - 1.75).abs() < 1e-12);
    assert!(rep
        .contract
        .iter()
        .any(|e| matches!(e, Effect::Time { .. })));
    assert!(matches!(
        rep.events[0],
        ActEvent::Refused { attempt: true, .. }
    ));
    assert_eq!(
        ActsStore::price(&a, &kitchen(), &frame("cook", &[(Role::Patient, item(1))])),
        None,
        "no fire"
    );
    assert_eq!(
        ActsStore::price(&a, &kitchen(), &frame("cut", &[(Role::Patient, item(1))])),
        Some(4.0)
    );
}

#[test]
pub(super) fn offences_reach_the_contract() {
    let c = cat();
    let fams = Families::new();
    let roller = FixedRoller(Rolled::Degree(Degree::Critical));
    let obs = [ObserverView {
        observer: person(3),
        seen: SightLevel::Figure,
        heard: HearLevel::None,
        smelt: SmellLevel::None,
        bearing: BearingKey::Ahead,
    }];
    let a = ctx(&c, &fams, &roller, None, &obs);
    let mut owned = entity(EntityKind::Thing, &["grabbable"]);
    owned.owner = Some(person(2));
    let f = kitchen().with_entity(item(10), owned);
    let mut store = ActsStore::new();
    let rep = store.attempt(
        &a,
        &mut IdAlloc::default(),
        person(1),
        &f,
        &frame("grasp", &[(Role::Patient, item(10))]),
    );
    assert!(rep.observation.done, "theft is possible");
    assert_eq!(
        rep.contract[0],
        Effect::Offence {
            kind: OffenceKind::Stole,
            actor: PersonId(1),
            victim: Some(PersonId(2)),
            taken: vec![Taken::Item(ItemId(10))]
        }
    );
    assert!(rep.events.iter().any(|e| matches!(e, ActEvent::OffenceCommitted { witnesses, .. } if witnesses == &vec![person(3)])));
}

#[test]
pub(super) fn long_acts_run_as_processes() {
    // PY-BUG-7 and s11 8.6.
    let c = cat();
    let fams = Families::new();
    let roller = FixedRoller(Rolled::Degree(Degree::Great));
    let a = ctx(&c, &fams, &roller, Some(60.0), &[]);
    let mut store = ActsStore::new();
    let mut ids = IdAlloc::default();
    let mut f = kitchen().with_entity(item(8), entity(EntityKind::Thing, &["heat_source"]));
    f.entities
        .get_mut(&item(1))
        .unwrap()
        .props
        .push(pk("cookable"));
    let rep = store.attempt(
        &a,
        &mut ids,
        person(1),
        &f,
        &frame("cook", &[(Role::Patient, item(1))]),
    );
    let pid = rep.process.unwrap();
    assert_eq!(
        (
            rep.observation.done,
            rep.observation.feel,
            rep.observation.going
        ),
        (false, Feel::Going, true)
    );
    assert!(rep.effects.is_empty(), "the outcome is deferred");
    assert!(
        matches!(&rep.contract[0], Effect::Process { op: we_contracts::effect::ProcessOp::Start { until, .. } } if *until == a.now + Span::seconds(300))
    );
    let world = World {
        facts: f.clone(),
        tempo: 1.0,
        obs: vec![ObserverView {
            observer: person(2),
            seen: SightLevel::Figure,
            heard: HearLevel::None,
            smelt: SmellLevel::None,
            bearing: BearingKey::Ahead,
        }],
    };
    let rules = JudgeRules::default();
    let reps = store.advance_processes(&c, &rules, &world, a.now + Span::seconds(60), 60.0);
    assert_eq!(
        (reps.len(), reps[0].state, reps[0].feel),
        (1, ProcState::Going, Feel::Going)
    );
    assert_eq!(reps[0].noticed.len(), 1, "visible to others each step");
    assert!(
        matches!(&reps[0].contract[0], Effect::Process { op: we_contracts::effect::ProcessOp::Progress { done, .. } } if done.0 == 200)
    );
    assert_eq!(
        store.met_over(
            person(1),
            a.now + Span::seconds(60),
            a.now + Span::seconds(120)
        ),
        Some(2.0)
    );
    assert_eq!(
        store.met_over(
            person(1),
            a.now + Span::seconds(90),
            a.now + Span::seconds(150)
        ),
        Some(1.5)
    );
    // a short act in the same scene commits at once.
    let quick = store.attempt(
        &a,
        &mut ids,
        person(1),
        &f,
        &frame("grasp", &[(Role::Patient, item(3))]),
    );
    assert!(quick.process.is_none() && quick.observation.done);
    // four more minutes finish it and commit the deferred effects.
    let reps = store.advance_processes(&c, &rules, &world, a.now + Span::seconds(300), 240.0);
    assert_eq!((reps[0].state, reps[0].feel), (ProcState::Done, Feel::Done));
    assert!(reps[0]
        .effects
        .iter()
        .any(|e| matches!(e, ActEffect::StateChange { to, .. } if to.as_str() == "cooked")));
    assert!(reps[0]
        .events
        .iter()
        .any(|e| e.kind() == "acts.process_finished"));
    // The last tick is work like the others.
    assert_eq!(
        store.met[&person(1)],
        MetRec {
            met: 2.0,
            seconds: 240.0,
            at: a.now + Span::seconds(300)
        }
    );
    assert!(store
        .advance_processes(&c, &rules, &world, a.now + Span::seconds(360), 60.0)
        .is_empty());
    assert_eq!(store.procs_of(None, Some(person(1)), false).len(), 1);
    assert_eq!(store.sweep_processes(), 1);
    assert!(!store
        .log
        .iter()
        .find(|r| r.process == Some(pid))
        .unwrap()
        .effects
        .is_empty());
    // the fire goes out mid-way: the re-check refuses, the food is left half-cooked.
    let rep = store.attempt(
        &a,
        &mut ids,
        person(1),
        &f,
        &frame("cook", &[(Role::Patient, item(1))]),
    );
    let pid2 = rep.process.unwrap();
    assert_ne!(pid, pid2);
    store.advance_processes(&c, &rules, &world, a.now + Span::seconds(60), 60.0);
    let mut cold = world.facts.clone();
    cold.entities.remove(&item(8));
    let world2 = World {
        facts: cold,
        tempo: 1.0,
        obs: vec![],
    };
    let reps = store.advance_processes(&c, &rules, &world2, a.now + Span::seconds(120), 60.0);
    assert_eq!(
        (reps[0].state, reps[0].feel),
        (ProcState::Stopped, Feel::Stopped)
    );
    assert_eq!(
        reps[0].refused.as_ref().unwrap().reason,
        RefuseReason::PlaceNoFire
    );
    assert!(
        matches!(&reps[0].effects[0], ActEffect::StateChange { to, .. } if to.as_str() == "half")
    );
    assert!(store.interrupt(pid2, a.now, None).is_none());
    assert!(
        !store.met.contains_key(&person(1)),
        "he works at it no longer"
    );
    // a slow body takes longer: tempo 0.5 halves the progress.
    let rep = store.attempt(
        &a,
        &mut ids,
        person(1),
        &f,
        &frame("cook", &[(Role::Patient, item(1))]),
    );
    let slow = World {
        facts: f.clone(),
        tempo: 0.5,
        obs: vec![],
    };
    store.advance_processes(&c, &rules, &slow, a.now + Span::seconds(60), 60.0);
    assert_eq!(store.processes[&rep.process.unwrap()].done_s, 30.0);
}

#[test]
pub(super) fn an_offence_that_first_arises_at_the_end_of_a_long_act_is_tagged_then() {
    // DECISIONS.md 28: the owner takes his cloak back while person 1 is dressing in it; at the end person 1
    // takes it from him.
    let c = cat();
    let fams = Families::new();
    let roller = FixedRoller(Rolled::NoSheet);
    let obs = [ObserverView {
        observer: person(3),
        seen: SightLevel::Figure,
        heard: HearLevel::None,
        smelt: SmellLevel::None,
        bearing: BearingKey::Ahead,
    }];
    let a = ctx(&c, &fams, &roller, Some(10.0), &obs);
    let stole = Offence {
        kind: OffenceKind::Stole,
        victim: person(2),
        item: Some(ItemId(10)),
    };
    let tagged = |es: &[Effect]| {
        es.iter()
            .filter(|e| matches!(e, Effect::Offence { .. }))
            .cloned()
            .collect::<Vec<_>>()
    };
    let theft = Effect::Offence {
        kind: OffenceKind::Stole,
        actor: PersonId(1),
        victim: Some(PersonId(2)),
        taken: vec![Taken::Item(ItemId(10))],
    };
    let with = |held: bool, reach: bool| {
        let mut cloak = entity(EntityKind::Thing, &["grabbable", "wearable"]);
        (cloak.owner, cloak.held, cloak.reach) = (Some(person(2)), held, reach);
        World {
            facts: kitchen().with_entity(item(10), cloak),
            tempo: 1.0,
            obs: obs.to_vec(),
        }
    };
    // Held at the start, then at the end: held and in reach; thefts at the start and at the end.
    for (first, last, at_start, at_end) in [
        (true, (false, true), 0, 1),
        (true, (true, true), 0, 0),
        (false, (false, true), 1, 0),
        // Carried off: the act is broken off and takes nothing.
        (true, (false, false), 0, 0),
    ] {
        let mut store = ActsStore::new();
        let start = with(first, true);
        let rep = store.attempt(
            &a,
            &mut IdAlloc::default(),
            person(1),
            &start.facts,
            &frame("dress", &[(Role::Patient, item(10))]),
        );
        let pid = rep.process.expect("longer than the step");
        assert_eq!(tagged(&rep.contract), vec![theft.clone(); at_start]);
        let rules = JudgeRules::default();
        let reps = store.advance_processes(&c, &rules, &start, a.now + Span::seconds(5), 5.0);
        assert_eq!(
            (reps[0].state, tagged(&reps[0].contract)),
            (ProcState::Going, vec![])
        );
        let reps = store.advance_processes(
            &c,
            &rules,
            &with(last.0, last.1),
            a.now + Span::seconds(65),
            60.0,
        );
        assert_eq!(
            reps[0].state,
            if last.0 || last.1 {
                ProcState::Done
            } else {
                ProcState::Stopped
            }
        );
        assert_eq!(
            tagged(&reps[0].contract),
            vec![theft.clone(); at_end],
            "held {first}, then {last:?}"
        );
        let seen_by: Vec<&Vec<ActorId>> = reps[0]
            .events
            .iter()
            .filter_map(|e| {
                if let ActEvent::OffenceCommitted { witnesses, .. } = e {
                    Some(witnesses)
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(seen_by, vec![&vec![person(3)]; at_end]);
        let row = store
            .log
            .iter()
            .find(|r| r.process == Some(pid))
            .expect("logged");
        assert_eq!(row.quals, vec![stole; at_start + at_end]);
    }
}

/// A family that calls the cutting of another's thing a damage, as the craft engine does.
struct Carver(Vec<ClassDef>);

impl ActFamily for Carver {
    fn id(&self) -> FamilyId {
        FamilyId::new("carver").unwrap()
    }
    fn classes(&self) -> &[ClassDef] {
        &self.0
    }
    fn judge_extra(&self, _: &Plan, _: &Facts, core: &ActRuling) -> Option<ActRuling> {
        let quals = core
            .quals
            .iter()
            .map(|o| Offence {
                kind: OffenceKind::Damaged,
                item: None,
                ..*o
            })
            .collect();
        Some(ActRuling {
            quals,
            ..core.clone()
        })
    }
}

/// One deed against one man is told once: the damage tagged at the start is not a theft at the end.
#[test]
pub(super) fn a_deed_told_as_damage_is_not_told_again_as_theft() {
    let carver = Carver(vec![ClassDef::new(
        "whittle",
        &FamilyId::new("carver").unwrap(),
        "cut(patient,instrument)",
        1.0,
    )
    .unwrap()]);
    let mut fams = Families::new();
    fams.register(&carver).unwrap();
    let c = fams.catalog().unwrap();
    let mut stick = entity(EntityKind::Thing, &["grabbable", "cuttable"]);
    stick.owner = Some(person(2));
    let f = kitchen().with_entity(item(10), stick);
    let roller = FixedRoller(Rolled::Degree(Degree::Great));
    let a = ctx(&c, &fams, &roller, Some(1.0), &[]);
    let mut store = ActsStore::new();
    let rep = store.attempt(
        &a,
        &mut IdAlloc::default(),
        person(1),
        &f,
        &frame("whittle", &[(Role::Patient, item(10))]),
    );
    let told = |es: &[Effect]| {
        es.iter()
            .filter_map(|e| {
                if let Effect::Offence { kind, .. } = e {
                    Some(*kind)
                } else {
                    None
                }
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(told(&rep.contract), [OffenceKind::Damaged]);
    let world = World {
        facts: f,
        tempo: 1.0,
        obs: vec![],
    };
    let reps = store.advance_processes_with(
        &c,
        &JudgeRules::default(),
        Some(&fams),
        &world,
        a.now + Span::seconds(60),
        60.0,
    );
    assert_eq!(reps[0].state, ProcState::Done);
    assert!(told(&reps[0].contract).is_empty(), "{:?}", reps[0].contract);
}

#[test]
pub(super) fn advance_processes_of_moves_only_the_named_actors() {
    // [NEW] One scene clock per scene: a moment advances the long acts of its own cast only.
    let c = cat();
    let fams = Families::new();
    let roller = FixedRoller(Rolled::Degree(Degree::Great));
    let a = ctx(&c, &fams, &roller, Some(60.0), &[]);
    let mut store = ActsStore::new();
    let mut ids = IdAlloc::default();
    let mut f = kitchen().with_entity(item(8), entity(EntityKind::Thing, &["heat_source"]));
    f.entities
        .get_mut(&item(1))
        .unwrap()
        .props
        .push(pk("cookable"));
    let mine = store
        .attempt(
            &a,
            &mut ids,
            person(1),
            &f,
            &frame("cook", &[(Role::Patient, item(1))]),
        )
        .process
        .unwrap();
    let other = store
        .attempt(
            &a,
            &mut ids,
            person(2),
            &f,
            &frame("cook", &[(Role::Patient, item(1))]),
        )
        .process
        .unwrap();
    let world = World {
        facts: f.clone(),
        tempo: 1.0,
        obs: vec![],
    };
    let only: std::collections::BTreeSet<ActorId> = [person(1)].into_iter().collect();
    let reps = store.advance_processes_of(
        &c,
        &JudgeRules::default(),
        None,
        &world,
        &only,
        a.now + Span::seconds(60),
        60.0,
    );
    assert_eq!(reps.iter().map(|r| r.id).collect::<Vec<_>>(), vec![mine]);
    assert_eq!(store.processes[&mine].done_s, 60.0);
    assert_eq!(
        store.processes[&other].done_s, 0.0,
        "another scene's act is not advanced"
    );
}

impl ActFamily for Smithy {
    fn id(&self) -> FamilyId {
        FamilyId::new("craft").unwrap()
    }
    fn classes(&self) -> &[ClassDef] {
        &self.classes
    }
    fn judge_extra(&self, plan: &Plan, _: &Facts, core: &ActRuling) -> Option<ActRuling> {
        plan.steps[0]
            .entity(Role::Instrument)
            .is_none()
            .then(|| ActRuling {
                failed_step: Some(0),
                ..ActRuling::refuse(RefuseReason::ThingNoMaterial, Some(Role::Instrument))
            })
            .or_else(|| Some(core.clone()))
    }
    fn cost_extra(&self, _: &Plan, _: &Facts, base_s: f64) -> f64 {
        base_s * 2.0
    }
    fn difficulty_shift(&self, _: &Plan, _: &Facts) -> i8 {
        2
    }
    fn outcome_extra(
        &self,
        _: &Plan,
        degree: Degree,
        facts: &Facts,
        actor: ActorId,
        _: u64,
        out: &mut Vec<ActEffect>,
    ) {
        if degree.is_success() {
            out.push(ActEffect::Practice {
                who: actor,
                topic: Some("smithing".into()),
                seconds: 1.0,
            });
            out.push(ActEffect::Trace {
                place: facts.place.id,
                kind: TraceKind::Debris,
                key: TraceKey::new("lock_scratches").unwrap(),
                channel: Channel::Sight,
                by: actor,
                life: Some(Span::seconds(3600)),
            });
        }
    }
}

impl SkillPort for Spy {
    fn roll(&self, spec: &RollSpec) -> Rolled {
        self.0.lock().unwrap().push(spec.clone());
        Rolled::Degree(Degree::Great)
    }
}

#[test]
pub(super) fn family_hooks() {
    let fam_id = FamilyId::new("craft").unwrap();
    let smithy = Smithy {
        classes: vec![ClassDef::new("forge", &fam_id, "deform(patient,instrument)", 2.0).unwrap()],
    };
    let mut fams = Families::new();
    fams.register(&smithy).unwrap();
    assert!(fams.register(&smithy).is_err());
    let c = fams.catalog().unwrap();
    assert!(c.families().contains(&fam_id));
    let spy = Spy(std::sync::Mutex::new(Vec::new()));
    let a = ctx(&c, &fams, &spy, None, &[]);
    let f = kitchen().with_entity(item(4), entity(EntityKind::Thing, &["deformable"]));
    let mut store = ActsStore::new();
    let mut ids = IdAlloc::default();
    let rep = store.attempt(
        &a,
        &mut ids,
        person(1),
        &f,
        &frame("forge", &[(Role::Patient, item(4))]),
    );
    assert_eq!(
        rep.observation.refused.unwrap().reason,
        RefuseReason::ThingNoMaterial
    );
    let rep = store.attempt(
        &a,
        &mut ids,
        person(1),
        &f,
        &frame(
            "forge",
            &[(Role::Patient, item(4)), (Role::Instrument, item(2))],
        ),
    );
    assert!(rep.observation.done);
    assert_eq!(rep.ledger.seconds, 30.0 * 2.0 * 2.0);
    assert_eq!(rep.ledger.family, fam_id);
    let rolls = spy.0.lock().unwrap();
    assert_eq!(
        (rolls[0].difficulty, rolls[0].family.as_str(), rolls[0].n),
        (Difficulty::VeryHard, "craft", 1)
    );
    assert!(rep
        .effects
        .iter()
        .any(|e| matches!(e, ActEffect::Practice { .. })));
    // REQ-TRACEKEY: a family trace keeps its exact key, not its coarse kind, in the event, the contract
    // effect and the store.
    let exact = |kind: TraceKind, key: &TraceKey| {
        kind == TraceKind::Debris && key.as_str() == "lock_scratches"
    };
    assert!(
        rep.events
            .iter()
            .any(|e| matches!(e, ActEvent::TraceLeft { kind, key, .. } if exact(*kind, key))),
        "{:?}",
        rep.events
    );
    assert!(
        rep.contract
            .iter()
            .any(|e| matches!(e, Effect::Trace { kind, key, .. } if exact(*kind, key))),
        "{:?}",
        rep.contract
    );
    assert!(store
        .traces
        .present(PlaceId(9), a.now)
        .iter()
        .any(|t| exact(t.kind, &t.key)));
    assert_eq!(
        ActsStore::price(
            &a,
            &f,
            &frame(
                "forge",
                &[(Role::Patient, item(4)), (Role::Instrument, item(2))]
            )
        ),
        Some(120.0)
    );
}

impl ActFamily for Clumsy {
    fn id(&self) -> FamilyId {
        FamilyId::new("clumsy").unwrap()
    }
    fn classes(&self) -> &[ClassDef] {
        &self.0
    }
    fn outcome_extra(
        &self,
        _: &Plan,
        degree: Degree,
        _: &Facts,
        actor: ActorId,
        n: u64,
        out: &mut Vec<ActEffect>,
    ) {
        if !degree.is_success() {
            out.push(ActEffect::Wound {
                who: actor,
                by: actor,
                n,
                kind: ActWound::Bruise,
                site: WoundSite::Body,
                severity: Severity::Minor,
            });
        }
    }
}

#[test]
pub(super) fn a_family_hook_is_told_the_actor_and_the_act_number() {
    // spec-acts ACTS-2: a family wound names the acting actor and carries the number of its act.
    let clumsy = Clumsy(vec![ClassDef::new(
        "whittle",
        &FamilyId::new("clumsy").unwrap(),
        "cut(patient,instrument)",
        1.0,
    )
    .unwrap()]);
    let mut fams = Families::new();
    fams.register(&clumsy).unwrap();
    let c = fams.catalog().unwrap();
    let f = kitchen();
    assert_eq!(f.myself(), None, "nothing in the facts names the actor");
    let mut store = ActsStore::new();
    let mut ids = IdAlloc::default();
    let whittle = frame("whittle", &[(Role::Patient, item(1))]);
    let family_wound = |actor: ActorId, n: u64| ActEffect::Wound {
        who: actor,
        by: actor,
        n,
        kind: ActWound::Bruise,
        site: WoundSite::Body,
        severity: Severity::Minor,
    };
    // A plain failure has no core effect the hook could read the actor or the number from.
    let fail = FixedRoller(Rolled::Degree(Degree::Failure));
    let rep = store.attempt(
        &ctx(&c, &fams, &fail, None, &[]),
        &mut ids,
        person(1),
        &f,
        &whittle,
    );
    assert_eq!(rep.ledger.n, 1);
    assert_eq!(rep.effects[0], family_wound(person(1), rep.ledger.n));
    // The next act, by another actor: a fumble. The core wound and the family wound agree.
    let fumble = FixedRoller(Rolled::Degree(Degree::Fumble));
    let rep = store.attempt(
        &ctx(&c, &fams, &fumble, None, &[]),
        &mut ids,
        person(5),
        &f,
        &whittle,
    );
    assert_eq!(rep.ledger.n, 2);
    assert_eq!(
        rep.effects[0],
        ActEffect::Wound {
            who: person(5),
            by: person(5),
            n: rep.ledger.n,
            kind: ActWound::Cut,
            site: WoundSite::Hand,
            severity: Severity::Minor
        }
    );
    assert_eq!(rep.effects[1], family_wound(person(5), rep.ledger.n));
    assert_eq!(rep.events.iter().filter(|e| matches!(e, ActEvent::WoundInflicted { actor, victim, .. } if *actor == person(5) && *victim == person(5))).count(), 2, "{:?}", rep.events);
}

impl ActFamily for Reckless {
    fn id(&self) -> FamilyId {
        FamilyId::new("reckless").unwrap()
    }
    fn classes(&self) -> &[ClassDef] {
        &self.0
    }
    fn outcome_extra(
        &self,
        _: &Plan,
        _: Degree,
        _: &Facts,
        actor: ActorId,
        n: u64,
        out: &mut Vec<ActEffect>,
    ) {
        out.push(ActEffect::Wound {
            who: self.1,
            by: actor,
            n,
            kind: ActWound::Cut,
            site: WoundSite::Hand,
            severity: Severity::Minor,
        });
    }
}

#[test]
pub(super) fn a_wound_by_the_family_hook_is_felt_as_hurt() {
    // s11 3.9: the actor's own wound is felt as hurt. The last step of the plan (a release) has no risk, so
    // the wound comes from the family alone, after the core has judged the feeling.
    let me = person(1);
    for (victim, degree, want) in [
        (me, Degree::Fumble, Feel::Hurt),
        (me, Degree::Failure, Feel::Partial),
        (person(2), Degree::Fumble, Feel::Partial),
    ] {
        let plan = "cut(patient,instrument) > release(patient=instrument)";
        let reckless = Reckless(
            vec![ClassDef::new("hack", &FamilyId::new("reckless").unwrap(), plan, 1.0).unwrap()],
            victim,
        );
        let mut fams = Families::new();
        fams.register(&reckless).unwrap();
        let c = fams.catalog().unwrap();
        let f = kitchen();
        let roller = FixedRoller(Rolled::Degree(degree));
        let hack = frame(
            "hack",
            &[(Role::Patient, item(1)), (Role::Instrument, item(2))],
        );
        let wounded = |es: &[ActEffect]| {
            es.iter()
                .any(|e| matches!(e, ActEffect::Wound { who, .. } if *who == victim))
        };
        // At once.
        let rep = ActsStore::new().attempt(
            &ctx(&c, &fams, &roller, None, &[]),
            &mut IdAlloc::default(),
            me,
            &f,
            &hack,
        );
        assert!(wounded(&rep.effects), "{:?}", rep.effects);
        assert_eq!(
            (rep.observation.feel, rep.observation.done),
            (want, false),
            "{victim:?} {degree:?}"
        );
        // As a long act he feels it when it ends.
        let mut store = ActsStore::new();
        let a = ctx(&c, &fams, &roller, Some(1.0), &[]);
        let rep = store.attempt(&a, &mut IdAlloc::default(), me, &f, &hack);
        assert_eq!(rep.observation.feel, Feel::Going);
        let world = World {
            facts: f,
            tempo: 1.0,
            obs: vec![],
        };
        let reps = store.advance_processes(
            &c,
            &JudgeRules::default(),
            &world,
            a.now + Span::seconds(60),
            60.0,
        );
        assert!(wounded(&reps[0].effects), "{:?}", reps[0].effects);
        assert_eq!(
            (reps[0].state, reps[0].feel),
            (ProcState::Done, want),
            "{victim:?} {degree:?}"
        );
    }
}

#[test]
pub(super) fn an_attempt_that_burns_a_living_patient_wounds_the_patient() {
    // spec-acts ACTS-2 through the whole pipeline: effects, event and contract name the patient's body.
    let c = cat();
    let fams = Families::new();
    let roller = FixedRoller(Rolled::Degree(Degree::Fumble));
    let (me, other) = (person(1), person(2));
    let mut f = kitchen().with_entity(
        EntityId::Actor(other),
        entity(EntityKind::Person, &["alive"]),
    );
    f.place.props = vec![pk("fire")];
    let mut store = ActsStore::new();
    let rep = store.attempt(
        &ctx(&c, &fams, &roller, None, &[]),
        &mut IdAlloc::default(),
        me,
        &f,
        &frame("heat", &[(Role::Patient, EntityId::Actor(other))]),
    );
    assert_eq!(
        (rep.observation.refused.as_ref(), rep.ledger.degree),
        (None, Some(Degree::Fumble))
    );
    assert_eq!(
        rep.observation.feel,
        Feel::Spoiled,
        "the actor is not told that he is hurt"
    );
    let wounds: Vec<&ActEffect> = rep
        .effects
        .iter()
        .filter(|e| matches!(e, ActEffect::Wound { .. }))
        .collect();
    assert_eq!(
        wounds,
        vec![&ActEffect::Wound {
            who: other,
            by: me,
            n: rep.ledger.n,
            kind: ActWound::Burn,
            site: WoundSite::Body,
            severity: Severity::Minor
        }]
    );
    let told: Vec<(ActorId, ActorId)> = rep
        .events
        .iter()
        .filter_map(|e| {
            if let ActEvent::WoundInflicted { actor, victim, .. } = e {
                Some((*actor, *victim))
            } else {
                None
            }
        })
        .collect();
    assert_eq!(told, vec![(me, other)]);
    let hurt: Vec<(ActorId, WoundKind)> = rep
        .contract
        .iter()
        .filter_map(|e| {
            if let Effect::Wound { who, wound } = e {
                Some((*who, wound.kind))
            } else {
                None
            }
        })
        .collect();
    assert_eq!(
        hurt,
        vec![(other, WoundKind::Burn)],
        "the patient is wounded and the actor is not"
    );
}

#[test]
pub(super) fn an_attempt_that_sews_a_living_patient_wounds_the_patient() {
    // spec-acts ACTS-2: 'sew' (assemble) is how a cut of the rule reaches a living body.
    let c = cat();
    let fams = Families::new();
    let roller = FixedRoller(Rolled::Degree(Degree::Fumble));
    let (me, other) = (person(1), person(2));
    let f = kitchen().with_entity(
        EntityId::Actor(other),
        entity(EntityKind::Person, &["alive"]),
    );
    let mut store = ActsStore::new();
    let rep = store.attempt(
        &ctx(&c, &fams, &roller, None, &[]),
        &mut IdAlloc::default(),
        me,
        &f,
        &frame("sew", &[(Role::Patient, EntityId::Actor(other))]),
    );
    assert_eq!(
        (rep.observation.refused.as_ref(), rep.ledger.degree),
        (None, Some(Degree::Fumble))
    );
    assert_eq!(
        rep.observation.feel,
        Feel::Spoiled,
        "the actor is not told that he is hurt"
    );
    let wounds: Vec<&ActEffect> = rep
        .effects
        .iter()
        .filter(|e| matches!(e, ActEffect::Wound { .. }))
        .collect();
    assert_eq!(
        wounds,
        vec![&ActEffect::Wound {
            who: other,
            by: me,
            n: rep.ledger.n,
            kind: ActWound::Cut,
            site: WoundSite::Body,
            severity: Severity::Minor
        }]
    );
    let hurt: Vec<(ActorId, WoundKind)> = rep
        .contract
        .iter()
        .filter_map(|e| {
            if let Effect::Wound { who, wound } = e {
                Some((*who, wound.kind))
            } else {
                None
            }
        })
        .collect();
    assert_eq!(
        hurt,
        vec![(other, WoundKind::Cut)],
        "the patient is wounded and the actor is not"
    );
}

/// DECISIONS 39: a living body has none of the props these primitives need, so no attempt gets as far as a
/// mishap (`a_fumbled_cut_wounds_the_living_patient_not_the_actor` tests the rule without the judge).
#[test]
pub(super) fn the_judge_refuses_to_cut_a_living_body() {
    let c = cat();
    let other = EntityId::Actor(person(2));
    let mut f = kitchen().with_entity(other.clone(), entity(EntityKind::Person, &["alive"]));
    f.place.props = vec![pk("fire")];
    for class in ["cut", "ignite", "extinguish", "dismantle"] {
        let r = judge(
            &c,
            &plan_of(&c, &frame(class, &[(Role::Patient, other.clone())])),
            &f,
        );
        assert_eq!(
            (r.ok, r.reason, r.role),
            (false, Some(RefuseReason::ThingUnfit), Some(Role::Patient)),
            "{class}"
        );
    }
}

#[test]
pub(super) fn same_seed_same_outcome() {
    let c = cat();
    let fams = Families::new();
    let judge_k = Judge::standard();
    let mut sheets = BTreeMap::new();
    sheets.insert(
        person(1),
        we_checks::actor::sheet(person(1), 30.0, &[(SkillId::CRAFT, 40)], &[]).unwrap(),
    );
    let run = |seed: u64| {
        let roller = SheetRoller {
            judge: &judge_k,
            dice: DiceSource::new(WorldSeed(seed), DiceScope::Act),
            sheets: &sheets,
        };
        let a = ctx(&c, &fams, &roller, None, &[]);
        let mut store = ActsStore::new();
        let mut ids = IdAlloc::default();
        let f = kitchen();
        let reps: Vec<AttemptReport> = (0..40)
            .map(|_| {
                store.attempt(
                    &a,
                    &mut ids,
                    person(1),
                    &f,
                    &frame("cut", &[(Role::Patient, item(1))]),
                )
            })
            .collect();
        (reps, store)
    };
    let (r1, s1) = run(7);
    let (r2, s2) = run(7);
    assert_eq!(r1, r2);
    assert_eq!(s1, s2);
    assert_eq!(
        serde_json::to_string(&s1).unwrap(),
        serde_json::to_string(&s2).unwrap()
    );
    let (r3, _) = run(8);
    let degs = |r: &[AttemptReport]| {
        r.iter()
            .map(|x| x.ledger.degree.unwrap().value())
            .collect::<Vec<_>>()
    };
    assert_ne!(degs(&r1), degs(&r3), "another seed, other dice");
    assert!(
        degs(&r1).iter().any(|d| *d > 0) && degs(&r1).iter().any(|d| *d < 0),
        "a level-40 crafter both succeeds and fails"
    );
    // each attempt has its own roll number, so repeated attempts are independent draws.
    assert_eq!(s1.n, 40);
    // an actor without a sheet cannot roll.
    let roller = SheetRoller {
        judge: &judge_k,
        dice: DiceSource::new(WorldSeed(7), DiceScope::Act),
        sheets: &sheets,
    };
    assert_eq!(
        roller.roll(&RollSpec {
            actor: person(9),
            skill: SkillId::CRAFT,
            difficulty: Difficulty::Easy,
            family: FamilyId::core(),
            n: 1,
            tool: None
        }),
        Rolled::NoSheet
    );
    let p = roller
        .expect(&RollSpec {
            actor: person(1),
            skill: SkillId::CRAFT,
            difficulty: Difficulty::Easy,
            family: FamilyId::core(),
            n: 1,
            tool: None,
        })
        .unwrap();
    assert!(p > 0.0 && p < 1.0);
}
