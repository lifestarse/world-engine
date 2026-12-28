//! Tests of family judges and stored state, day closing, mishaps, refusals, unknown mass, unrolled walking, falls and needs.

use super::*;

#[test]
pub(super) fn interrupting_a_failed_process_keeps_the_mishap() {
    // s11 3.9: the degree decides the effects; stopping early does not hide a spoil.
    let (mut p, fx) = deferred(Degree::BadFailure);
    p.advance(10.0, 1.0);
    let out = p.interrupt();
    assert!(out.contains(&fx[0]), "spoiled stays spoiled");
    assert!(out.contains(&fx[1]), "skill use kept");
    assert!(!out
        .iter()
        .any(|e| matches!(e, ActEffect::StateChange { to, .. } if to.as_str() == HALF_STATE)));
    // Fumble: the wound stands too.
    let (mut q, _) = deferred(Degree::Fumble);
    let wound = ActEffect::Wound {
        who: person(1),
        by: person(1),
        n: 1,
        kind: ActWound::Cut,
        site: WoundSite::Hand,
        severity: Severity::Minor,
    };
    q.effects.push(wound.clone());
    q.advance(5.0, 1.0);
    let out = q.interrupt();
    assert!(out.contains(&wound) && out.iter().any(|e| matches!(e, ActEffect::SkillUsed { .. })));
    // a successful process leaves half, and keeps the skill use.
    let (mut s, _) = deferred(Degree::Great);
    s.advance(5.0, 1.0);
    let out = s.interrupt();
    assert!(out
        .iter()
        .any(|e| matches!(e, ActEffect::StateChange { to, .. } if to.as_str() == HALF_STATE)));
    assert!(out.iter().any(|e| matches!(e, ActEffect::SkillUsed { .. })));
    // nothing done: only the skill use.
    let (mut z, _) = deferred(Degree::Fumble);
    assert_eq!(
        z.interrupt(),
        vec![ActEffect::SkillUsed {
            who: person(1),
            skill: SkillId::CRAFT
        }]
    );
}

#[test]
pub(super) fn class_need_refusal_charges_the_whole_plan() {
    // PY-BUG-11: a class-level need is judged after every step.
    let fam_id = FamilyId::new("haul").unwrap();
    struct Haul(Vec<ClassDef>);
    impl ActFamily for Haul {
        fn id(&self) -> FamilyId {
            FamilyId::new("haul").unwrap()
        }
        fn classes(&self) -> &[ClassDef] {
            &self.0
        }
    }
    let haul = Haul(vec![ClassDef::new(
        "haul_look",
        &fam_id,
        "move_self(destination) > perceive(patient)",
        1.0,
    )
    .unwrap()
    .with_need(Need::Lift(Role::Patient))]);
    let mut fams = Families::new();
    fams.register(&haul).unwrap();
    let c = fams.catalog().unwrap();
    let mut f = kitchen().with_entity(item(5), entity(EntityKind::Thing, &[]));
    f.body.lift_kg = Some(30.0);
    f.entities.get_mut(&item(3)).unwrap().mass_kg = Some(80.0);
    let fr = frame(
        "haul_look",
        &[(Role::Patient, item(3)), (Role::Destination, item(5))],
    );
    let plan = plan_of(&c, &fr);
    let r = judge(&c, &plan, &f);
    assert_eq!(
        (r.reason, r.attempt, r.failed_step),
        (
            Some(RefuseReason::BodyWeak),
            true,
            Some(plan.steps.len() - 1)
        )
    );
    let roller = FixedRoller(Rolled::Degree(Degree::Great));
    let a = ctx(&c, &fams, &roller, None, &[]);
    let rep = ActsStore::new().attempt(&a, &mut IdAlloc::default(), person(1), &f, &fr);
    assert!((rep.ledger.seconds - plan_seconds(&c, &plan, &f)).abs() < 1e-9);
    assert_eq!(rep.ledger.met, plan_met(&c, &plan, &f));
}

#[test]
pub(super) fn nan_mass_is_unknown() {
    let c = cat();
    let mut f = kitchen().with_entity(item(5), entity(EntityKind::Thing, &[]));
    f.body.lift_kg = Some(30.0);
    f.entities.get_mut(&item(3)).unwrap().mass_kg = Some(f64::NAN);
    let p = plan_of(
        &c,
        &frame(
            "carry",
            &[(Role::Patient, item(3)), (Role::Destination, item(5))],
        ),
    );
    let r = judge(&c, &p, &f);
    assert_ne!(r.reason, Some(RefuseReason::BodyWeak));
    let carry = p.steps.iter().find(|s| s.prim == Prim::Carry).unwrap();
    assert_eq!(step_met(&c, carry, &f), c.met_of(MetKey::Carry));
    assert_ne!(step_met(&c, carry, &f), Some(8.0));
}

impl ActFamily for Gate {
    fn id(&self) -> FamilyId {
        FamilyId::new("gate").unwrap()
    }
    fn classes(&self) -> &[ClassDef] {
        &self.0
    }
    fn judge_extra(&self, _: &Plan, _: &Facts, core: &ActRuling) -> Option<ActRuling> {
        if self.1.load(std::sync::atomic::Ordering::SeqCst) {
            Some(ActRuling::refuse(RefuseReason::ThingNoMaterial, None))
        } else {
            Some(core.clone())
        }
    }
}

#[test]
pub(super) fn mid_process_recheck_runs_family_judge_and_energy_is_wall_time() {
    let fam_id = FamilyId::new("gate").unwrap();
    let gate = Gate(
        vec![ClassDef::new("vigil", &fam_id, "wait", 5.0)
            .unwrap()
            .durative()],
        std::sync::atomic::AtomicBool::new(false),
    );
    let mut fams = Families::new();
    fams.register(&gate).unwrap();
    let c = fams.catalog().unwrap();
    let roller = FixedRoller(Rolled::Degree(Degree::Great));
    let a = ctx(&c, &fams, &roller, Some(60.0), &[]);
    let f = kitchen();
    let mut store = ActsStore::new();
    let mut ids = IdAlloc::default();
    let rules = JudgeRules::default();
    // tempo 0.5: the work takes twice the wall time, and energy is charged for the wall time.
    let rep = store.attempt(&a, &mut ids, person(1), &f, &frame("vigil", &[]));
    let pid = rep.process.expect("durative");
    let need = store.processes[&pid].need_s;
    let slow = World {
        facts: f.clone(),
        tempo: 0.5,
        obs: vec![],
    };
    let mut wall = 0.0;
    let mut energy = None;
    for _ in 0..1000 {
        let reps = store.advance_processes_with(&c, &rules, Some(&fams), &slow, a.now, 60.0);
        if reps.is_empty() {
            break;
        }
        let r = &reps[0];
        for e in &r.effects {
            if let ActEffect::Time { seconds, .. } = e {
                wall += seconds;
            }
        }
        for e in &r.events {
            if let ActEvent::EnergySpent { seconds, .. } = e {
                energy = Some(*seconds);
            }
        }
        if r.state == ProcState::Done {
            break;
        }
    }
    assert!((wall - need * 2.0).abs() < 1e-6, "wall {wall} need {need}");
    let e = energy.expect("waiting has a MET");
    assert!(
        (e - need * 2.0).abs() < 1e-6,
        "energy is charged for wall time"
    );
    // the family gate closes mid-way: the re-check with families interrupts.
    let rep = store.attempt(&a, &mut ids, person(1), &f, &frame("vigil", &[]));
    let pid2 = rep.process.unwrap();
    let world = World {
        facts: f.clone(),
        tempo: 1.0,
        obs: vec![],
    };
    store.advance_processes_with(&c, &rules, Some(&fams), &world, a.now, 60.0);
    gate.1.store(true, std::sync::atomic::Ordering::SeqCst);
    let reps = store.advance_processes(&c, &rules, &world, a.now, 60.0);
    assert_eq!(
        reps[0].state,
        ProcState::Going,
        "without families only the core judge runs"
    );
    let reps = store.advance_processes_with(&c, &rules, Some(&fams), &world, a.now, 60.0);
    assert_eq!((reps[0].id, reps[0].state), (pid2, ProcState::Stopped));
    assert_eq!(
        reps[0].refused.as_ref().unwrap().reason,
        RefuseReason::ThingNoMaterial
    );
}

impl Alone {
    pub(super) fn new(alone: bool) -> Alone {
        let fam = FamilyId::new("alone").unwrap();
        Alone(
            vec![
                ClassDef::new("till", &fam, "deform(patient=instrument)", 5.0)
                    .unwrap()
                    .durative(),
            ],
            alone,
        )
    }
}

impl ActFamily for Alone {
    fn id(&self) -> FamilyId {
        FamilyId::new("alone").unwrap()
    }
    fn classes(&self) -> &[ClassDef] {
        &self.0
    }
    fn judges_alone(&self, _: &Plan, _: &Facts) -> bool {
        self.1
    }
}

/// DECISIONS 43: a plan the family judges itself is not refused by the needs of the core primitives, but
/// the body gate and the presence of the named things still hold, at the start and while it runs.
#[test]
pub(super) fn a_family_that_judges_alone_keeps_the_core_gate() {
    let roller = FixedRoller(Rolled::Degree(Degree::Great));
    let f = kitchen();
    let fr = frame("till", &[(Role::Instrument, item(2))]);
    let try_it = |alone: bool, f: &Facts, fr: &ActFrame| {
        let fam = Alone::new(alone);
        let mut fams = Families::new();
        fams.register(&fam).unwrap();
        let c = fams.catalog().unwrap();
        let a = ctx(&c, &fams, &roller, None, &[]);
        let priced = ActsStore::price(&a, f, fr).is_some();
        let rep = ActsStore::new().attempt(&a, &mut IdAlloc::default(), person(1), f, fr);
        assert_eq!(
            priced, rep.ledger.ok,
            "the price and the attempt judge alike"
        );
        rep.ledger.refusal.map(|r| r.reason)
    };
    assert_eq!(
        try_it(false, &f, &fr),
        Some(RefuseReason::ThingUnfit),
        "a knife is not deformable"
    );
    assert_eq!(try_it(true, &f, &fr), None);
    let mut asleep = f.clone();
    asleep.body.asleep = true;
    assert_eq!(try_it(true, &asleep, &fr), Some(RefuseReason::BodyDown));
    let mut spent = f.clone();
    spent.body.tired = 4;
    assert_eq!(try_it(true, &spent, &fr), Some(RefuseReason::BodyTired));
    let mut far = f.clone();
    let knife = far.entities.get_mut(&item(2)).unwrap();
    (knife.held, knife.reach) = (false, false);
    assert_eq!(try_it(true, &far, &fr), Some(RefuseReason::ThingNoReach));

    // while it runs the family no longer answers for the plan (its typed facts are used up): the process
    // remembers how it was judged, also after a save.
    let fam = Alone::new(true);
    let later = Alone::new(false);
    let (mut fams, mut fams_later) = (Families::new(), Families::new());
    fams.register(&fam).unwrap();
    fams_later.register(&later).unwrap();
    let c = fams.catalog().unwrap();
    let mut store = ActsStore::new();
    let rep = store.attempt(
        &ctx(&c, &fams, &roller, Some(60.0), &[]),
        &mut IdAlloc::default(),
        person(1),
        &f,
        &fr,
    );
    let pid = rep.process.expect("a durative class is a process");
    store.processes.get_mut(&pid).unwrap().need_s = 600.0;
    let mut store: ActsStore =
        serde_json::from_str(&serde_json::to_string(&store).unwrap()).unwrap();
    let rules = JudgeRules::default();
    let world = World {
        facts: f.clone(),
        tempo: 1.0,
        obs: vec![],
    };
    let reps = store.advance_processes_with(
        &c,
        &rules,
        Some(&fams_later),
        &world,
        Instant::at_minute(101),
        60.0,
    );
    assert_eq!((reps[0].id, reps[0].state), (pid, ProcState::Going));
    let mut gone = f;
    gone.entities.remove(&item(2));
    let world = World {
        facts: gone,
        tempo: 1.0,
        obs: vec![],
    };
    let reps = store.advance_processes_with(
        &c,
        &rules,
        Some(&fams_later),
        &world,
        Instant::at_minute(102),
        60.0,
    );
    assert_eq!(reps[0].state, ProcState::Stopped);
    assert_eq!(
        reps[0].refused.as_ref().unwrap().reason,
        RefuseReason::ThingNotSeen
    );
}

impl Garden {
    pub(super) fn new() -> Garden {
        let fam = FamilyId::new("garden").unwrap();
        Garden(
            vec![ClassDef::new("plow", &fam, "wait", 1.0).unwrap()],
            std::sync::Mutex::new(GardenState::default()),
        )
    }
}

impl ActFamily for Garden {
    fn id(&self) -> FamilyId {
        FamilyId::new("garden").unwrap()
    }
    fn classes(&self) -> &[ClassDef] {
        &self.0
    }
    fn outcome_extra(
        &self,
        _: &Plan,
        _: Degree,
        _: &Facts,
        _: ActorId,
        _: u64,
        _: &mut Vec<ActEffect>,
    ) {
        self.1.lock().unwrap().plots += 1;
    }
    fn state(&self) -> Option<SimpleValue> {
        let s = self.1.lock().unwrap();
        Some(if *s == GardenState::default() {
            SimpleValue::NULL
        } else {
            SimpleValue::of(&*s).unwrap()
        })
    }
    fn load_state(&self, state: &SimpleValue) {
        *self.1.lock().unwrap() = if state.is_null() {
            GardenState::default()
        } else {
            serde_json::from_value(state.get().clone()).unwrap()
        };
    }
    fn daily(&self, ctx: &DailyCtx<'_>) {
        let mut s = self.1.lock().unwrap();
        if s.last_day.is_some_and(|d| d >= ctx.day) {
            return;
        }
        let Some(w) = ctx
            .world
            .weather(&EntityId::Place(PlaceId(9)), ctx.day, SnowPack::default())
        else {
            return;
        };
        s.growth_mm += f64::from(s.plots) * w.rain_mm;
        s.last_day = Some(ctx.day);
    }
}

impl DailyWorld for Rainy {
    fn weather(&self, _: &EntityId, day: i64, snow: SnowPack) -> Option<DayWeatherView> {
        Some(DayWeatherView {
            t_c: 12.0,
            rain_mm: if day % 2 == 0 { 3.0 } else { 1.0 },
            snow,
            density: BTreeMap::new(),
        })
    }
}

pub(super) fn garden_of(store: &ActsStore) -> GardenState {
    store
        .family_state
        .get(&FamilyId::new("garden").unwrap())
        .map_or_else(GardenState::default, |s| {
            serde_json::from_value(s.get().clone()).unwrap()
        })
}

#[test]
pub(super) fn family_state_lives_in_the_store_and_ticks_daily() {
    let roller = FixedRoller(Rolled::Degree(Degree::Great));
    let f = kitchen();
    let mut store = ActsStore::new();
    let mut ids = IdAlloc::default();
    // an empty state is not written: the save of a world without stateful families is unchanged.
    let empty = serde_json::to_value(&store).unwrap();
    assert!(empty.get("family_state").is_none(), "{empty}");
    // each act gets a freshly built family (as the world rebuilds its registry per act): the state
    // still accumulates, because it lives in the store.
    for want in 1..=2u32 {
        let g = Garden::new();
        let mut fams = Families::new();
        fams.register(&g).unwrap();
        let c = fams.catalog().unwrap();
        let rep = store.attempt(
            &ctx(&c, &fams, &roller, None, &[]),
            &mut ids,
            person(1),
            &f,
            &frame("plow", &[]),
        );
        assert!(rep.observation.done, "{:?}", rep.observation);
        assert_eq!(garden_of(&store).plots, want);
    }
    // save and restore, then two world days with a new family instance.
    let json = serde_json::to_string(&store).unwrap();
    let mut back: ActsStore = serde_json::from_str(&json).unwrap();
    assert_eq!(back, store);
    let g = Garden::new();
    let mut fams = Families::new();
    fams.register(&g).unwrap();
    for day in [10, 11] {
        back.daily(
            &fams,
            &DailyCtx {
                day,
                now: Instant::at_minute(day * 1440),
                world: &Rainy,
            },
        );
    }
    let st = garden_of(&back);
    assert_eq!(
        (st.plots, st.growth_mm, st.last_day),
        (2, 2.0 * 3.0 + 2.0 * 1.0, Some(11))
    );
    // the same day again does nothing; the next one ticks.
    back.daily(
        &fams,
        &DailyCtx {
            day: 11,
            now: Instant::at_minute(11 * 1440),
            world: &Rainy,
        },
    );
    assert_eq!(garden_of(&back).growth_mm, 8.0);
    // a family instance holding another world's state is reset to this store's state.
    let stale = Garden::new();
    *stale.1.lock().unwrap() = GardenState {
        plots: 7,
        growth_mm: 1.0,
        last_day: Some(99),
    };
    let mut fams = Families::new();
    fams.register(&stale).unwrap();
    let c = fams.catalog().unwrap();
    let mut fresh = ActsStore::new();
    fresh.attempt(
        &ctx(&c, &fams, &roller, None, &[]),
        &mut ids,
        person(1),
        &f,
        &frame("plow", &[]),
    );
    assert_eq!(
        garden_of(&fresh),
        GardenState {
            plots: 1,
            growth_mm: 0.0,
            last_day: None
        }
    );
    // a stateless family leaves no entry.
    let fam_id = FamilyId::new("craft").unwrap();
    let smithy = Smithy {
        classes: vec![ClassDef::new("forge", &fam_id, "deform(patient,instrument)", 2.0).unwrap()],
    };
    let mut fams = Families::new();
    fams.register(&smithy).unwrap();
    let c = fams.catalog().unwrap();
    let mut plain = ActsStore::new();
    let f4 = kitchen().with_entity(item(4), entity(EntityKind::Thing, &["deformable"]));
    plain.attempt(
        &ctx(&c, &fams, &roller, None, &[]),
        &mut ids,
        person(1),
        &f4,
        &frame(
            "forge",
            &[(Role::Patient, item(4)), (Role::Instrument, item(2))],
        ),
    );
    plain.daily(
        &fams,
        &DailyCtx {
            day: 1,
            now: Instant::at_minute(1440),
            world: &Rainy,
        },
    );
    assert!(plain.family_state.is_empty());
}

#[test]
pub(super) fn close_day_bounds_the_log_and_keeps_going_processes() {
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
    let cook = store.attempt(
        &a,
        &mut ids,
        person(1),
        &f,
        &frame("cook", &[(Role::Patient, item(1))]),
    );
    let pid = cook.process.unwrap();
    const N: usize = 20;
    for _ in 0..N {
        assert!(
            store
                .attempt(
                    &a,
                    &mut ids,
                    person(1),
                    &f,
                    &frame("grasp", &[(Role::Patient, item(3))])
                )
                .observation
                .done
        );
    }
    let d0 = store.close_day(&c, 0);
    assert_eq!((d0.day, d0.rows.len(), d0.time_use.acts), (0, N, N as u64));
    assert!(d0.rows.iter().all(|r| r.process.is_none()));
    assert_eq!(store.log.len(), 1, "the row of the going process stays");
    assert_eq!(store.log[0].process, Some(pid));
    // the process finishes after the boundary and still fills its row in.
    let world = World {
        facts: f.clone(),
        tempo: 1.0,
        obs: vec![],
    };
    let reps = store.advance_processes(
        &c,
        &JudgeRules::default(),
        &world,
        a.now + Span::seconds(300),
        300.0,
    );
    assert_eq!(reps[0].state, ProcState::Done);
    assert!(!store.log[0].effects.is_empty());
    store.sweep_processes();
    let d1 = store.close_day(&c, 1);
    assert_eq!(d1.rows.len(), 1);
    assert_eq!(d1.rows[0].process, Some(pid));
    assert!(
        (d1.time_use.total_s - cook.ledger.seconds).abs() < 1e-9,
        "the process time is counted once, when it closes"
    );
    assert!(store.log.is_empty());
    // the save does not grow with the number of acts across days.
    let size = |s: &ActsStore| serde_json::to_string(s).unwrap().len();
    for _ in 0..N {
        store.attempt(
            &a,
            &mut ids,
            person(1),
            &f,
            &frame("grasp", &[(Role::Patient, item(3))]),
        );
    }
    store.close_day(&c, 2);
    let after_n = size(&store);
    for _ in 0..(10 * N) {
        store.attempt(
            &a,
            &mut ids,
            person(1),
            &f,
            &frame("grasp", &[(Role::Patient, item(3))]),
        );
    }
    assert!(size(&store) > after_n + 1000, "the open day holds its rows");
    store.close_day(&c, 3);
    assert!(store.log.is_empty());
    assert!(
        size(&store) <= after_n + 4,
        "only the roll counter may gain digits: {} vs {after_n}",
        size(&store)
    );
}

/// Owner, 26 Dec 2026: plain going and carrying are not rolled. The roller has no sheet, so an act that asked it
/// would be refused. What stops the actor is a cause, and the refusal names it.
#[test]
pub(super) fn an_able_person_arrives_without_a_roll() {
    let c = cat();
    let fams = Families::new();
    let none = FixedRoller(Rolled::NoSheet);
    let a = ctx(&c, &fams, &none, None, &[]);
    let room = EntityId::Place(PlaceId(3));
    let mut f = kitchen().with_entity(room.clone(), entity(EntityKind::Place, &[]));
    f.body.lift_kg = Some(30.0);
    f.entities.get_mut(&item(1)).unwrap().mass_kg = Some(20.0);
    let going = frame("move_self", &[(Role::Destination, room.clone())]);
    let fetch = frame(
        "fetch",
        &[(Role::Patient, item(1)), (Role::Source, room.clone())],
    );
    let carry = frame(
        "carry",
        &[(Role::Patient, item(1)), (Role::Destination, room.clone())],
    );
    let bring = frame(
        "bring",
        &[(Role::Patient, item(1)), (Role::Destination, room.clone())],
    );
    let mut store = ActsStore::new();
    let mut ids = IdAlloc::default();
    let mut run = |f: &Facts, fr: &ActFrame| store.attempt(&a, &mut ids, person(1), f, fr);
    let mut dark = f.clone();
    dark.place.lux_ok = false;
    for facts in [&f, &dark] {
        for fr in [&going, &fetch, &carry, &bring] {
            let rep = run(facts, fr);
            assert_eq!(
                (
                    rep.observation.done,
                    rep.observation.feel,
                    rep.ledger.degree
                ),
                (true, Feel::Done, None),
                "{}: {rep:?}",
                fr.cls
            );
        }
    }
    assert!(run(&f, &going)
        .contract
        .iter()
        .any(|e| matches!(e, Effect::Move { .. })));
    let why = |rep: AttemptReport| rep.observation.refused.map(|r| r.reason);
    let mut tired = f.clone();
    tired.body.tired = 4;
    assert_eq!(why(run(&tired, &going)), Some(RefuseReason::BodyTired));
    f.entities.get_mut(&item(1)).unwrap().mass_kg = Some(50.0);
    for fr in [&fetch, &carry, &bring] {
        assert_eq!(why(run(&f, fr)), Some(RefuseReason::BodyWeak), "{}", fr.cls);
    }
}

/// Climbing is still rolled, and who falls hurts a leg, not the chest.
#[test]
pub(super) fn a_fall_hurts_a_leg() {
    let c = cat();
    let fams = Families::new();
    let fumble = FixedRoller(Rolled::Degree(Degree::Fumble));
    let a = ctx(&c, &fams, &fumble, None, &[]);
    let mut store = ActsStore::new();
    let mut ids = IdAlloc::default();
    let mut parts = Vec::new();
    for _ in 0..2 {
        let rep = store.attempt(&a, &mut ids, person(1), &kitchen(), &frame("climb", &[]));
        assert_eq!(
            (rep.observation.done, rep.observation.feel),
            (false, Feel::Hurt)
        );
        assert!(
            rep.effects.iter().any(|e| matches!(
                e,
                ActEffect::Wound {
                    kind: ActWound::Bruise,
                    site: WoundSite::Leg,
                    ..
                }
            )),
            "{:?}",
            rep.effects
        );
        parts.extend(rep.contract.iter().filter_map(|e| {
            if let Effect::Wound { wound, .. } = e {
                wound.part
            } else {
                None
            }
        }));
    }
    assert_eq!(parts, [BodyPart::LeftLeg, BodyPart::RightLeg]);
}

/// The need of an act lasts as long as the act, not as the base time of its step: a family makes a sleep 8 h long.
#[test]
pub(super) fn a_need_is_served_for_the_length_of_the_act() {
    let c = cat();
    let f = kitchen();
    let ctx = OutcomeCtx {
        cat: &c,
        actor: person(1),
        facts: &f,
        ruling: None,
        place: None,
        n: 1,
    };
    let slept = |plan: &Plan, seconds: f64| -> Vec<f64> {
        let fx = outcome(&ctx, plan, None, seconds).effects;
        fx.iter()
            .filter_map(|e| {
                if let ActEffect::Need {
                    need: BodyNeed::Sleep,
                    seconds,
                    ..
                } = e
                {
                    Some(*seconds)
                } else {
                    None
                }
            })
            .collect()
    };
    let mut plan = plan_of(&c, &frame("sleep", &[]));
    assert_eq!(slept(&plan, 600.0), [600.0]);
    assert_eq!(slept(&plan, 28_800.0), [28_800.0]);
    // Lying down takes its own 1.5 s of it.
    plan.steps
        .insert(0, plan_of(&c, &frame("posture", &[])).steps.remove(0));
    let s = slept(&plan, 28_800.0);
    assert!(s.len() == 1 && (s[0] - 28_798.5).abs() < 1e-6, "{s:?}");
}
