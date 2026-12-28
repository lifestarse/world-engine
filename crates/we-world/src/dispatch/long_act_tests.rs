//! Tests of acts in a scene: reach, ways out, captivity, and how long acts go on, break off, end and leave products or state.

use super::*;
use crate::control::ControlMode;
use crate::events::LeftReason;
use we_contracts::control::{Choice, Intent};
use we_contracts::effect::{Effect, ThingSpec, TraceKind};
use we_contracts::keys::{SceneKey, SpecKey, TraceKey};
use we_contracts::scales::{CastTier, Channel, ItemKind, Role, SceneKind};
use we_contracts::scene::{CastRole, SceneSpec};
use we_core::id::{SceneId, WorldSeed};
use we_core::record::MemStore;

/// A daily scene of two controlled persons with a step of `step_s` seconds, both waiting
/// for their first move.
fn scene_of(
    seed: u64,
    step_s: i64,
) -> (Engine<MemStore>, [ControllerId; 2], [PersonId; 2], SceneId) {
    let mut s: we_contracts::genesis::GenesisSpec = serde_json::from_str("{}").unwrap();
    s.persons = 4;
    let mut e = Engine::genesis(
        WorldSeed(seed),
        &s,
        crate::config::EngineConfig::bare(),
        MemStore::new(),
    )
    .unwrap();
    let p: Vec<PersonId> =
        e.st.people
            .iter()
            .filter(|(_, x)| x.core.alive && x.body.is_some())
            .map(|(p, _)| p)
            .collect();
    let place = e.st.whereabouts.place_of(ActorId::Person(p[0])).unwrap();
    crate::engine::put(&mut e.st, ActorId::Person(p[1]), place);
    let role = |p: PersonId| CastRole {
        actor: ActorId::Person(p),
        tier: CastTier::Lead,
        side: None,
        group: None,
        at_m: None,
        face_deg: None,
    };
    let c0 = e.attach(p[0], ControlMode::External).unwrap();
    let c1 = e.attach(p[1], ControlMode::External).unwrap();
    let spec = SceneSpec {
        key: SceneKey::new("t.long_act").unwrap(),
        kind: SceneKind::Daily,
        place,
        start: e.st.now,
        step: Span::seconds(step_s),
        cast: vec![role(p[0]), role(p[1])],
        ends: vec![],
        max_moments: 20,
        beats: vec![],
    };
    let id = e.open_scene(spec).unwrap();
    let mut waiting = e.run_until_decision(Span::minutes(5)).unwrap().waiting;
    waiting.sort();
    let mut want = vec![c0, c1];
    want.sort();
    assert_eq!(waiting, want);
    (e, [c0, c1], [p[0], p[1]], id)
}

/// A 20 s step: a sweep of 90 work-seconds runs several moments.
fn scene(seed: u64) -> (Engine<MemStore>, [ControllerId; 2], [PersonId; 2], SceneId) {
    scene_of(seed, 20)
}

fn sweep() -> Intent {
    free("sweep")
}

/// A free act of a core class on oneself.
fn free(class: &str) -> Intent {
    Intent {
        choice: Choice::Free(Frame {
            class: ClassId::new(class).unwrap(),
            roles: [(Role::Patient, EntityRef::Me)].into_iter().collect(),
            amount: None,
            topic: None,
            due_days: None,
        }),
        ..Intent::wait()
    }
}

fn going(e: &Engine<MemStore>, p: PersonId) -> usize {
    e.going_acts(ActorId::Person(p)).len()
}

/// The world events of the actor in log order, by kind: "stopped"/"done" for a long act's
/// end, "left:<reason>" for leaving the scene.
fn ends(e: &Engine<MemStore>, p: PersonId) -> Vec<String> {
    let me = ActorId::Person(p);
    e.god()
        .events_of::<WorldEvent>()
        .unwrap()
        .into_iter()
        .filter_map(|w| match w {
            WorldEvent::LongAct { actor, end, .. } if actor == me => Some(end),
            WorldEvent::ActorLeft { actor, reason, .. } if actor == me => {
                Some(format!("left:{reason:?}"))
            }
            _ => None,
        })
        .collect()
}

/// p1 starts sweeping (p0 waits); the act is still going after the first moment.
fn start(e: &mut Engine<MemStore>, c: [ControllerId; 2], p: [PersonId; 2]) {
    start_with(e, c, p, sweep());
}

fn start_with(e: &mut Engine<MemStore>, c: [ControllerId; 2], p: [PersonId; 2], act: Intent) {
    e.submit(c[0], Intent::wait()).unwrap();
    e.submit(c[1], act).unwrap();
    assert_eq!(
        going(e, p[1]),
        1,
        "the act is longer than the step and runs on"
    );
    assert_eq!(
        e.run_until_decision(Span::minutes(5))
            .unwrap()
            .waiting
            .len(),
        2
    );
}

/// The next moment: p0 waits, p1 goes on with his act.
fn go_on(e: &mut Engine<MemStore>, c: [ControllerId; 2]) {
    e.submit(c[0], Intent::wait()).unwrap();
    e.submit(
        c[1],
        Intent {
            choice: Choice::Continue,
            ..Intent::wait()
        },
    )
    .unwrap();
}

/// P13: in a scene another person is in reach of a free act as far as of the menu touch: an arm between
/// the two bodies, which takes in everybody shown as close. One who died in the scene is not alive.
#[test]
fn a_free_act_reaches_who_is_close_in_a_scene() {
    let (mut e, _, p, id) = scene(63);
    let (me, other) = (ActorId::Person(p[0]), ActorId::Person(p[1]));
    let acts = Arc::clone(&e.acts);
    let patient = TargetRef::Actor(other);
    let roles = BTreeMap::from([(Role::Patient, RoleFill::Entity(patient.clone()))]);
    let mut run = e.scenes.remove(&id).unwrap();
    let bodies = run.scene.actors[&me].r_body() + run.scene.actors[&other].r_body();
    let arm = crate::stage::ARM_REACH_M;
    for (d, near) in [
        (arm - 0.1, true),
        (arm + bodies - 0.01, true),
        (arm + bodies + 0.01, false),
    ] {
        run.scene.actors.get_mut(&me).unwrap().pos = Some(we_core::geo::Xy::new(0.0, 0.0));
        run.scene.actors.get_mut(&other).unwrap().pos = Some(we_core::geo::Xy::new(d, 0.0));
        let facts = e
            .process_facts(&acts.catalog, me, &roles, Some(&run))
            .unwrap();
        assert_eq!(facts.entities[&patient].reach, near, "at {d} m");
    }
    let alive = |e: &mut Engine<MemStore>, run: &crate::scene::SceneRun| {
        let facts = e
            .process_facts(&acts.catalog, me, &roles, Some(run))
            .unwrap();
        facts.entities[&patient]
            .props
            .iter()
            .any(|p| p.as_str() == "alive")
    };
    assert!(alive(&mut e, &run));
    run.scene.actors.get_mut(&other).unwrap().alive = false;
    assert!(!alive(&mut e, &run));
}

/// A free act does not carry an actor out of a running scene within one of its moments, at once
/// or as a long act: he leaves by the Leave move, which takes him out of the cast.
#[test]
fn a_free_act_does_not_carry_an_actor_out_of_his_scene() {
    // Steps longer and shorter than the act.
    for step_s in [20, 1] {
        let (mut e, c, p, id) = scene_of(63, step_s);
        let me = ActorId::Person(p[1]);
        let here = e.st.whereabouts.place_of(me).unwrap();
        let site = e.st.people.get(p[1]).unwrap().core.site;
        let to = e.graphs[&site].neighbours(here)[0].0;
        let h = e.sessions.get_mut(&c[1]).unwrap().handle(HKey::Place(to));
        let exit = EntityRef::Place(we_contracts::control::Handle(h));
        let act = Frame {
            class: ClassId::new("climb").unwrap(),
            roles: [(Role::Destination, exit)].into_iter().collect(),
            amount: None,
            topic: None,
            due_days: None,
        };
        let run = e.scenes.remove(&id).unwrap();
        for _ in 0..10 {
            let r = e.dispatch_free_in(c[1], p[1], &act, Some(&run), None);
            assert!(!r.done && !r.going, "step {step_s} s: {r:?}");
            assert!(
                r.by_leave,
                "step {step_s} s: he is told to leave by the Leave move"
            );
            assert_eq!(
                r.refusal,
                Some(we_contracts::scales::RefuseReason::ExitByLeave),
                "step {step_s} s: his body is sound"
            );
            assert_eq!(e.st.whereabouts.place_of(me), Some(here), "step {step_s} s");
            assert_eq!(going(&e, p[1]), 0, "step {step_s} s");
        }
    }
}

/// Whether an act leads out of a scene is asked from the place of the scene, where he acts. A scene
/// may be opened with somebody of its site whom the registry has at another place.
#[test]
fn the_way_out_of_a_scene_starts_at_the_place_of_the_scene() {
    let (mut e, c, p, id) = scene(63);
    let me = ActorId::Person(p[1]);
    let run = e.scenes.remove(&id).unwrap();
    let here = run.scene.place;
    let away = e.graphs[&run.site].neighbours(here)[0].0;
    assert!(crate::engine::put(&mut e.st, me, away));
    for (to, by_leave) in [(away, true), (here, false)] {
        let h = e.sessions.get_mut(&c[1]).unwrap().handle(HKey::Place(to));
        let goal = EntityRef::Place(we_contracts::control::Handle(h));
        let act = Frame {
            class: ClassId::new("climb").unwrap(),
            roles: [(Role::Destination, goal)].into_iter().collect(),
            amount: None,
            topic: None,
            due_days: None,
        };
        let r = e.dispatch_free_in(c[1], p[1], &act, Some(&run), None);
        assert_eq!(r.by_leave, by_leave, "{r:?}");
    }
}

/// A tick of a long act ends with the moment it ran in, and he is on screen until then (w1 3.10).
#[test]
fn a_long_act_keeps_him_on_screen_to_the_end_of_the_moment() {
    let (mut e, c, p, id) = scene(63);
    let at = e.scenes[&id].next_time();
    start(&mut e, c, p);
    assert_eq!(e.scenes[&id].scene.moment, 1);
    let end = at.saturating_add(Span::seconds(20));
    assert_eq!(e.st.people.get(p[1]).unwrap().ext.onscreen, Some(end));
}

#[test]
fn an_actor_who_can_no_longer_act_breaks_off_his_long_act() {
    let (mut e, c, p, id) = scene(63);
    start(&mut e, c, p);
    // He fell asleep between the moments: he can no longer act.
    e.scenes
        .get_mut(&id)
        .unwrap()
        .scene
        .actors
        .get_mut(&ActorId::Person(p[1]))
        .unwrap()
        .asleep = true;
    go_on(&mut e, c);
    assert_eq!(going(&e, p[1]), 0, "the act of a sleeper does not run on");
    assert_eq!(ends(&e, p[1]), vec!["stopped".to_string()]);
    assert!(e.st.acts.processes.is_empty());
}

#[test]
fn a_death_breaks_off_the_long_act_before_the_death_is_applied() {
    // Listening (perceive, 3 s at work 2 = 6 s) in a 2 s step: a mind act, which the
    // re-check does not refuse to a worn-out body (a sweep would be refused as tired
    // before the death, and the death path would never be reached).
    let (mut e, c, p, id) = scene_of(63, 2);
    start_with(&mut e, c, p, free("listen"));
    // He is a sip short of a lethal thirst: alive at the long-act step of the next moment,
    // dead after its body tick.
    let r = &mut e
        .st
        .people
        .get_mut(p[1])
        .unwrap()
        .body
        .as_mut()
        .unwrap()
        .needs
        .reserves;
    r.water_def_ml = we_body::needs::LETHAL_TBW_FRAC * r.tbw0_l * 1000.0 - 1e-6;
    go_on(&mut e, c);
    assert!(
        e.st.people.get(p[1]).is_some_and(|x| !x.core.alive),
        "he died"
    );
    assert_eq!(going(&e, p[1]), 0);
    // The act is broken off by the death itself, not by a later moment or the scene's end.
    assert_eq!(
        ends(&e, p[1]),
        vec![
            "stopped".to_string(),
            format!("left:{:?}", LeftReason::Died)
        ]
    );
    assert!(
        e.scenes.contains_key(&id),
        "the scene goes on with the living"
    );
}

#[test]
fn leaving_by_schedule_breaks_off_the_long_act() {
    let (mut e, c, p, id) = scene(63);
    start(&mut e, c, p);
    shift_due(&mut e, p, id);
    go_on(&mut e, c);
    assert_eq!(going(&e, p[1]), 0, "no long act runs on behind a leaver");
    assert_eq!(
        ends(&e, p[1]),
        vec![
            "stopped".to_string(),
            format!("left:{:?}", LeftReason::Schedule)
        ]
    );
    assert!(e.st.acts.processes.is_empty());
}

/// Who leaves the scene takes his captivity as it stands with him at once: one taken in the
/// scene is a captive of the world, one set free in it is none, also after the scene's end.
#[test]
fn a_leaver_takes_his_captivity_as_it_stands_with_him() {
    use we_sim::law::{self, Captor};
    for taken in [true, false] {
        let (mut e, c, p, id) = scene(63);
        let me = ActorId::Person(p[1]);
        let (by, now) = (Captor::Actor(ActorId::Person(p[0])), e.st.now);
        let held = law::accept(by, law::surrender(p[1], by, now), now).unwrap();
        if taken {
            let s = &mut e.scenes.get_mut(&id).unwrap().scene;
            s.society.captives.insert(me, held.clone());
        } else {
            // Brought in as a captive, released here.
            e.st.society.captives.insert(p[1], held.clone());
            let s = &mut e.scenes.get_mut(&id).unwrap().scene;
            s.society
                .captives
                .insert(me, law::release(held, "captor", now).unwrap());
        }
        shift_due(&mut e, p, id);
        for x in c {
            e.submit(x, Intent::wait()).unwrap();
        }
        assert_eq!(
            ends(&e, p[1]),
            vec![format!("left:{:?}", LeftReason::Schedule)]
        );
        assert_eq!(
            law::in_custody(&e.st, p[1]),
            taken,
            "taken {taken}: as he leaves"
        );
        e.close_scene(id, "test", None).unwrap();
        assert_eq!(
            law::in_custody(&e.st, p[1]),
            taken,
            "taken {taken}: after the scene"
        );
    }
}

/// p1 is a second whose shift is due at the next moment, somewhere else.
fn shift_due(e: &mut Engine<MemStore>, p: [PersonId; 2], id: SceneId) {
    e.scenes.get_mut(&id).unwrap().spec.cast[1].tier = CastTier::Second;
    let at = e.scenes[&id].next_time();
    let lt = e.st.clock_of(p[1]).local(at);
    let job: we_mind::person::work::Job = serde_json::from_value(serde_json::json!({
        "person": p[1],
        "occupation": "clerk",
        "hirer": serde_json::to_value(we_contracts::effect::Party::World).unwrap(),
        "shift": {"start": lt.minute, "end": (lt.minute + 300) % lt.day_minutes},
        "workdays": 127,
        "wage": 0, "food": 0,
        "period_days": 7,
        "paid_to": 0,
        "state": "employed"
    }))
    .unwrap();
    e.st.people.get_mut(p[1]).unwrap().econ.job = Some(job);
    assert_eq!(
        e.schedule_leavers(&e.scenes[&id], at).len(),
        1,
        "the set-up: p1 leaves by schedule at the next moment"
    );
}

/// What a family re-check of a long act leaves in the engine's cached adapters is state a
/// save would lose (ACTS-10): the long-act step records it as a gap, as a free act does.
#[test]
fn state_left_in_the_adapters_after_a_long_act_step_is_a_gap() {
    use we_acts_material::food::{FoodActor, FoodFacts, FoodFrame};
    use we_acts_material::Typed;
    let (mut e, c, p, _) = scene(63);
    start(&mut e, c, p);
    let held = gaps(&e, "world.dispatch.held_state");
    let acts = Arc::clone(&e.acts);
    let food = acts
        .registry
        .material
        .iter()
        .find(|m| family_key(&m.id()) == "food")
        .unwrap();
    let cook = ClassId::new("food.cook").unwrap();
    let me = ActorId::Person(p[1]);
    let typed = Typed::Food {
        frame: FoodFrame::new("cook"),
        facts: FoodFacts::new(FoodActor::human(me)),
    };
    food.stage(&cook, typed).unwrap();
    // The next moment has no free act: only the long-act step can see the staging.
    go_on(&mut e, c);
    assert!(!acts.held_state(&e.st.acts).is_empty());
    assert_eq!(gaps(&e, "world.dispatch.held_state"), held + 1);
}

/// The step of a long act of another family does not load the land store: the empty land adapter
/// is no state a save would lose, and the stored fields stay.
#[test]
fn a_long_act_in_a_world_with_fields_holds_no_state() {
    let (mut e, c, p, _) = scene(63);
    start(&mut e, c, p);
    let id = FamilyId::new(we_acts_material::common::LAND).unwrap();
    let mut land = we_acts_material::land::LandStore::default();
    land.plot(&TargetRef::Place(PlaceId(1))).tilled = 0.5;
    let stored = SimpleValue::of(&land).unwrap();
    e.st.acts.family_state.insert(id.clone(), stored.clone());
    go_on(&mut e, c);
    assert_eq!(gaps(&e, "world.dispatch.held_state"), 0, "{:?}", e.st.gaps);
    assert_eq!(e.st.acts.family_state.get(&id), Some(&stored));
}

/// A long act that needs a fire goes on at the one an act lit at the place: the re-check of every moment
/// sees it, as the start did. When it is out, the act is broken off.
#[test]
fn a_long_heating_goes_on_while_the_fire_of_the_place_burns() {
    use we_contracts::items::ItemAt;
    use we_contracts::scales::{ItemSize, PersonSlot};
    let (mut e, c, p, _) = scene(63);
    let me = ActorId::Person(p[1]);
    let place = e.st.whereabouts.place_of(me).unwrap();
    let at = ItemAt::Person {
        slot: PersonSlot::Bag,
        holder: me,
    };
    let meat = e.st.items.create(
        &mut e.st.ids,
        ItemKind::Food,
        SpecKey::new("meat").unwrap(),
        0.5,
        ItemSize::Small,
        at,
        Some(me),
    );
    let handle = e.sessions.get_mut(&c[1]).unwrap().handle(HKey::Item(meat));
    let source = we_links::fire::acts::new_source(
        we_environ::fire::sources::SourceKind::Campfire,
        5.0,
        15.0,
        true,
    );
    e.acts_ext.elements.fires.insert(
        place,
        ActFire {
            source,
            smoulder: false,
            by: me,
        },
    );
    let cook = Frame {
        class: ClassId::new("cook").unwrap(),
        roles: [(
            Role::Patient,
            EntityRef::Thing(we_contracts::control::Handle(handle)),
        )]
        .into_iter()
        .collect(),
        amount: None,
        topic: None,
        due_days: None,
    };
    // Five minutes of heating in steps of 20 s.
    start_with(
        &mut e,
        c,
        p,
        Intent {
            choice: Choice::Free(cook),
            ..Intent::wait()
        },
    );
    go_on(&mut e, c);
    assert_eq!(
        going(&e, p[1]),
        1,
        "log {:?}, gaps {:?}",
        e.st.acts.log.last(),
        e.st.gaps
    );
    assert!(ends(&e, p[1]).is_empty());
    assert_eq!(
        e.run_until_decision(Span::minutes(5))
            .unwrap()
            .waiting
            .len(),
        2
    );
    e.acts_ext.elements = ElementStore::default();
    go_on(&mut e, c);
    assert_eq!(going(&e, p[1]), 0);
    assert_eq!(ends(&e, p[1]), vec!["stopped".to_string()]);
}

/// The grain lying in the lots of the land store, kg.
fn lots_kg(e: &Engine<MemStore>) -> f64 {
    let id = FamilyId::new(we_acts_material::common::LAND).unwrap();
    let land: we_acts_material::land::LandStore =
        serde_json::from_value(e.st.acts.family_state[&id].get().clone()).unwrap();
    land.lots.values().map(|l| l.grain_kg).sum()
}

/// The mass of the sheaves of the world, kg.
fn sheaves_kg(e: &Engine<MemStore>) -> f64 {
    e.st.items
        .iter()
        .filter(|it| it.spec.as_str() == "sheaves")
        .map(|it| it.mass_kg)
        .sum()
}

/// DECISIONS 47: land work is done on the plot when its step starts, and what it took from the plot
/// comes at the end of the step. Broken off, or done and followed by another act before that time,
/// the reaped grain still becomes sheaves: the plot and the things of the world agree.
#[test]
fn what_a_land_act_took_from_the_plot_is_made_however_it_ends() {
    use we_acts_material::land::{self, LandStore};
    use we_contracts::items::ItemAt;
    use we_contracts::scales::{ItemSize, PersonSlot};
    let land_id = FamilyId::new(we_acts_material::common::LAND).unwrap();
    let of = |class: &str, roles: BTreeMap<Role, EntityRef>| Frame {
        class: ClassId::new(class).unwrap(),
        roles,
        amount: None,
        topic: None,
        due_days: None,
    };
    for finish in [true, false] {
        let (mut e, c, p, id) = scene(63);
        let (c, who) = (c[0], p[0]);
        let me = ActorId::Person(who);
        let site = e.st.people.get(who).unwrap().core.site;
        let field = e.graphs[&site].keys["field"];
        assert!(crate::engine::put(&mut e.st, me, field));
        let carried: Vec<_> = e.st.items.on(me).iter().map(|it| it.id).collect();
        for i in carried {
            e.st.items.get_mut(i).unwrap().at = ItemAt::Person {
                slot: PersonSlot::Bag,
                holder: me,
            };
        }
        let hand = ItemAt::Person {
            slot: PersonSlot::Hand,
            holder: me,
        };
        e.st.items.create(
            &mut e.st.ids,
            ItemKind::Tool,
            SpecKey::new("sickle").unwrap(),
            0.5,
            ItemSize::Small,
            hand,
            Some(me),
        );
        let mut store = LandStore::default();
        let plot = store.plot(&TargetRef::Place(field));
        (plot.crop, plot.tilled, plot.sown, plot.density, plot.ripe) =
            (Some("wheat".to_string()), 1.0, 1.0, 1.0, true);
        let ripe = SimpleValue::of(&store).unwrap();
        let run = e.scenes.remove(&id).unwrap();
        // Reaping lasts one step and is done at once. Only a bare success, half as long again, runs
        // on past the step: he reaps the same ripe field until the roll is one.
        let mut before = 0.0;
        let going = (0..60).any(|_| {
            // A fumble cuts the hand, and a hurt hand reaps nothing more.
            e.st.people
                .get_mut(who)
                .unwrap()
                .body
                .as_mut()
                .unwrap()
                .wounds
                .clear();
            e.st.acts.family_state.insert(land_id.clone(), ripe.clone());
            before = sheaves_kg(&e);
            e.dispatch_free_in(c, who, &of("land.reap", BTreeMap::new()), Some(&run), None)
                .going
        });
        assert!(
            going,
            "log {:?}, gaps {:?}",
            e.st.acts.log.last(),
            e.st.gaps
        );
        let now = e.st.now;
        assert!(lots_kg(&e) > 0.0, "the plot is cut: {:?}", e.st.gaps);
        assert_eq!(
            sheaves_kg(&e),
            before,
            "the sheaves wait for the end of the work"
        );
        assert_eq!(e.acts_ext.router.pending(), 1);
        let pid = e.going_acts(me)[0];
        let work = e.st.acts.processes.get_mut(&pid).unwrap();
        if finish {
            work.done_s = work.need_s;
            let reports = e.advance_acts(&run, now);
            assert!(
                reports
                    .iter()
                    .any(|r| r.id == pid && r.state == ProcState::Done),
                "{reports:?}"
            );
        } else {
            work.done_s = 1.0;
            assert_eq!(e.interrupt_acts_of(me, None, now), 1);
        }
        // He turns to something else at once.
        e.dispatch_free(
            c,
            who,
            &of(
                "sweep",
                [(Role::Patient, EntityRef::Me)].into_iter().collect(),
            ),
            None,
        );
        assert_eq!(
            e.acts_ext.router.pending(),
            1,
            "finish {finish}: the reaped grain is lost"
        );
        e.st.now = due_instant(e.acts_ext.router.next_due().unwrap());
        e.residue_due();
        assert_eq!(e.acts_ext.router.pending(), 0);
        let want = lots_kg(&e) * (1.0 + land::data().crops.crops["wheat"].straw);
        let made = sheaves_kg(&e) - before;
        assert!(
            (made - want).abs() < 1e-9,
            "{made} kg, want {want} kg: {:?}",
            e.st.gaps
        );
    }
}

/// A long act staged on a material family is known as such while it goes, so its end does
/// not make the residue's things again, and it is forgotten when it ends.
#[test]
fn a_staged_long_act_is_known_until_it_ends() {
    let (mut e, _, p, _) = scene(64);
    let pid = ProcessId(7);
    let rep = |state| ProcessReport {
        id: pid,
        actor: ActorId::Person(p[0]),
        state,
        refused: None,
        feel: we_contracts::scales::Feel::Going,
        effects: Vec::new(),
        contract: Vec::new(),
        events: Vec::new(),
        noticed: Vec::new(),
    };
    assert!(!e.staged_end(&rep(ProcState::Done)), "not staged");
    e.acts_ext.staged_procs.insert(pid);
    assert!(e.staged_end(&rep(ProcState::Going)));
    assert!(e.acts_ext.staged_procs.contains(&pid), "still going");
    assert!(e.staged_end(&rep(ProcState::Stopped)));
    assert!(
        e.acts_ext.staged_procs.is_empty(),
        "the ended act is forgotten"
    );
    assert!(e.acts_ext.is_empty());
}

/// Gives the going long act of `p` a trace among its deferred effects and returns its id.
fn defer_trace(e: &mut Engine<MemStore>, p: PersonId, key: &TraceKey) -> ProcessId {
    let me = ActorId::Person(p);
    let place = e.st.whereabouts.place_of(me).unwrap();
    let pid = e.going_acts(me)[0];
    e.st.acts
        .processes
        .get_mut(&pid)
        .unwrap()
        .effects
        .push(we_acts::ActEffect::Trace {
            place: Some(place),
            kind: TraceKind::Debris,
            key: key.clone(),
            channel: Channel::Sight,
            by: me,
            life: Some(Span::hours(1)),
        });
    pid
}

mod end_effects;
use end_effects::*;

mod scene_things;
use scene_things::*;
