//! Tests of refused and free acts in a scene, fight speeds, scenes opened by a wound, and how often a moment reads the weather.

use super::*;

/// A free act that was refused is no deed for the links: who was refused the flight stands where
/// he would have stood waiting.
#[test]
pub(super) fn a_refused_free_flight_moves_nobody() {
    let after = |kind: MenuKind| {
        let (mut e, id, [me, _]) = driven_scene();
        e.sessions.get_mut(&me.1).unwrap().pending = Some(Pending {
            kind,
            say: None,
            to: None,
        });
        e.resolve_moment(id).unwrap();
        e.commit_input().unwrap();
        let refused = e.god().events_of::<WorldEvent>().unwrap().into_iter().any(|w| {
            matches!(w, WorldEvent::MoveFailed { actor, cause, .. } if actor == me.0 && cause == "act.refused")
        });
        let x = &e.scenes[&id].scene.actors[&me.0];
        assert!(
            x.run_ms.is_some_and(|v| v > 0.0),
            "he could run: {:?}",
            x.run_ms
        );
        (refused, x.pos)
    };
    let flee = MenuKind::Free {
        frame: we_contracts::control::Frame {
            class: we_contracts::keys::ClassId::new("flee").unwrap(),
            roles: BTreeMap::new(),
            amount: None,
            topic: None,
            due_days: None,
        },
    };
    let (refused, stands) = after(flee);
    assert!(refused, "no class of the catalogue is called so");
    assert!(stands.is_some());
    assert_eq!(stands, after(MenuKind::Wait).1);
}

/// Who goes up to somebody in a scene stands beside him then and can touch him. Who lies is told that it
/// is his posture, and who goes up to one who is not on the arena that he does not reach him.
#[test]
pub(super) fn a_free_approach_ends_within_reach() {
    use we_contracts::control::{EntityRef, Frame, Handle};
    for class in ["motion.approach", "motion.walk"] {
        for (hindrance, want) in [
            ("none", (Feel::Done, None)),
            ("lies", (Feel::Refused, Some(RefuseReason::BodyPosture))),
            ("gone", (Feel::Refused, Some(RefuseReason::ThingNoReach))),
        ] {
            let (mut e, id, [me, other]) = driven_scene();
            let h = e
                .sessions
                .get_mut(&me.1)
                .unwrap()
                .handle(crate::control::HKey::Actor(other.0));
            let sc = &mut e.scenes.get_mut(&id).unwrap().scene;
            let (from, far) = (
                we_core::geo::Xy::new(1.0, 1.0),
                we_core::geo::Xy::new(2.2, 1.0),
            );
            sc.set_pos(me.0, from);
            sc.set_pos(other.0, far);
            match hindrance {
                "lies" => sc.actors.get_mut(&me.0).unwrap().posture = Posture::LieDown,
                "gone" => sc.actors.get_mut(&other.0).unwrap().pos = None,
                _ => {}
            }
            let act = |e: &mut Engine<MemStore>, class: &str| {
                let patient = EntityRef::Stranger(Handle(h));
                let frame = Frame {
                    class: we_contracts::keys::ClassId::new(class).unwrap(),
                    roles: [(we_contracts::scales::Role::Patient, patient)]
                        .into_iter()
                        .collect(),
                    amount: None,
                    topic: None,
                    due_days: None,
                };
                e.sessions.get_mut(&me.1).unwrap().pending = Some(Pending {
                    kind: MenuKind::Free { frame },
                    say: None,
                    to: None,
                });
                e.resolve_moment(id).unwrap();
                let view = e.sessions[&me.1].inbox.results.last().unwrap();
                (view.feel, view.refusal)
            };
            assert_eq!(act(&mut e, class), want, "{class}, {hindrance}");
            if hindrance != "none" {
                assert_eq!(
                    e.scenes[&id].scene.pos(me.0),
                    Some(from),
                    "{class}, {hindrance}"
                );
                continue;
            }
            assert!(
                e.scenes[&id].scene.dist(me.0, other.0).unwrap() < 0.7,
                "{class}"
            );
            assert_eq!(
                act(&mut e, "body_care.embrace").1,
                None,
                "{class}: he is in reach"
            );
        }
    }
}

/// Who is refused a free act is told why: a way out of the scene is left to the Leave move, and
/// his body has no say in it; an act his body refuses names the body.
#[test]
pub(super) fn a_refused_free_act_tells_its_cause_and_its_reason() {
    use we_contracts::control::{EntityRef, Frame, Handle};
    use we_contracts::keys::ClassId;
    for (class, cause, refusal) in [
        ("climb", "exit.by_leave", Some(RefuseReason::ExitByLeave)),
        ("sweep", "act.refused", Some(RefuseReason::BodyDown)),
    ] {
        let (mut e, id, [me, _]) = driven_scene();
        let who = me.0.person().unwrap();
        let here = e.st.whereabouts.place_of(me.0).unwrap();
        let mut roles = BTreeMap::new();
        if class == "climb" {
            let to = e.graphs[&e.scenes[&id].site].neighbours(here)[0].0;
            let s = e.sessions.get_mut(&me.1).unwrap();
            let exit = EntityRef::Place(Handle(s.handle(crate::control::HKey::Place(to))));
            roles.insert(we_contracts::scales::Role::Destination, exit);
        } else {
            roles.insert(we_contracts::scales::Role::Patient, EntityRef::Me);
            // Asleep, though the scene has not seen it yet.
            let body = e.st.people.get_mut(who).unwrap().body.as_mut().unwrap();
            body.needs.sleep = body.needs.sleep.apply_sleep(body.now_min(), 60.0, None);
        }
        let frame = Frame {
            class: ClassId::new(class).unwrap(),
            roles,
            amount: None,
            topic: None,
            due_days: None,
        };
        e.sessions.get_mut(&me.1).unwrap().pending = Some(Pending {
            kind: MenuKind::Free { frame },
            say: None,
            to: None,
        });
        e.resolve_moment(id).unwrap();
        e.commit_input().unwrap();
        let events = e.god().events_of::<WorldEvent>().unwrap();
        let causes: Vec<String> = events
            .into_iter()
            .filter_map(|w| match w {
                WorldEvent::MoveFailed { actor, cause, .. } if actor == me.0 => Some(cause),
                _ => None,
            })
            .collect();
        assert_eq!(causes, [cause], "{class}");
        assert_eq!(e.st.whereabouts.place_of(me.0), Some(here), "{class}");
        let view = e.sessions[&me.1].inbox.results.last().unwrap();
        assert_eq!(
            (view.feel, view.refusal),
            (Feel::Refused, refusal),
            "{class}"
        );
    }
}

/// Who gets out is told that he did: he is on the street, and the row is in what he observes there.
#[test]
pub(super) fn who_leaves_is_told_so_on_the_street() {
    let (mut e, id, [me, _]) = driven_scene();
    let street = e.graphs[&e.scenes[&id].site].street;
    assert!(leave_together(&mut e, id, &[me]).is_empty());
    let p = e.st.people.get(me.0.person().unwrap()).unwrap();
    assert_eq!((p.scene_held, p.on_road()), (None, false));
    assert_eq!(e.st.whereabouts.place_of(me.0), Some(street));
    let results = e.observe(me.1).unwrap().results;
    let told: Vec<_> = results
        .iter()
        .filter(|v| v.verb.as_str() == "leave")
        .collect();
    assert_eq!(told.len(), 1, "{results:?}");
    assert_eq!((told[0].feel, told[0].refusal), (Feel::Done, None));
}

/// Two leave by a door that lets one through in the moment: one is out, the other waits at the door and is
/// told that it is the door.
#[test]
pub(super) fn a_door_for_one_lets_one_of_two_out() {
    let (mut e, id, driven) = driven_scene();
    // The door was not used up in the moment before: one gets through, not two.
    e.scenes.get_mut(&id).unwrap().scene.space.exit_carry = 1.0;
    let failed = leave_together(&mut e, id, &driven);
    let (stay, out): (Vec<_>, Vec<_>) = driven
        .into_iter()
        .partition(|(a, _)| failed.contains_key(a));
    assert_eq!((stay.len(), out.len()), (1, 1), "{failed:?}");
    for ((a, c), held, want) in [
        (
            stay[0],
            Some(id),
            (Feel::Stopped, Some(RefuseReason::ExitHeld)),
        ),
        (out[0], None, (Feel::Done, None)),
    ] {
        let p = e.st.people.get(a.person().unwrap()).unwrap();
        assert_eq!(p.scene_held, held, "{a:?}");
        let view = e.sessions[&c].inbox.results.last().expect("a view");
        assert_eq!(view.verb.as_str(), "leave");
        assert_eq!((view.feel, view.refusal), want, "{a:?}");
    }
    assert_eq!(failed[&stay[0].0], "exit.held");
}

/// The fight moves a person by his body: what the scene walks and runs at, spent effort and a tied
/// leg included.
#[test]
pub(super) fn the_fight_moves_at_the_speeds_of_the_body() {
    use we_contracts::fight::FightPorts;
    use we_contracts::scales::MoveMode;
    let (mut e, mut run, me) = rainy_scene(true);
    let (pid, at) = (me.person().unwrap(), run.next_time());
    dry_day(&mut run);
    // Walk, run and sprint of the fight, after checking them against the scene.
    let speeds = |e: &Engine<MemStore>, run: &mut SceneRun| {
        e.load_speeds(&mut run.scene, run.site, at);
        let x = &run.scene.actors[&me];
        let ports = we_links::fight::ScenePorts::of(&run.scene);
        let v = [MoveMode::Walk, MoveMode::Run, MoveMode::Sprint].map(|m| {
            ports
                .move_speed_m_s(&x.sheet, m)
                .value()
                .expect("a known speed")
        });
        for (fought, walked) in [(v[0], x.walk_ms), (v[1], x.run_ms)] {
            let walked = walked.unwrap();
            assert!(
                (fought - walked).abs() < 1e-9,
                "fight {fought}, scene {walked}"
            );
        }
        v
    };
    let rested = speeds(&e, &mut run);
    fn body(e: &mut Engine<MemStore>, who: PersonId) -> &mut we_body::body::Body {
        e.st.people.get_mut(who).unwrap().body.as_mut().unwrap()
    }
    let effort = body(&mut e, pid).effort.clone();
    body(&mut e, pid).effort.w_bal_j = 0.0;
    let spent = speeds(&e, &mut run);
    for i in 0..3 {
        assert!(
            spent[i] > 0.0 && spent[i] < rested[i],
            "{spent:?} vs {rested:?}"
        );
    }
    body(&mut e, pid).effort = effort;
    let mut tied = we_body::types::Wound::new(
        we_core::id::WoundId(1),
        we_core::scale::BodyPart::LeftLeg,
        we_contracts::scales::WoundKind::Cut,
        2,
        0.0,
        at,
    );
    tied.tourniquet_s = Some(0.0);
    body(&mut e, pid).wounds.push(tied);
    assert_eq!(speeds(&e, &mut run), [0.0; 3]);
}

/// requests:REQ-SIM-29: a wound outside the schema does not bleed, so it is no death risk and
/// opens no scene; a valid one that bleeds does.
#[test]
pub(super) fn an_unfit_wound_opens_no_death_risk_scene() {
    for (severity, opens) in [(9, false), (3, true)] {
        let mut e = bare(65, 2, |_| {});
        let p = people(&e);
        let here = e.st.whereabouts.place_of(ActorId::Person(p[0])).unwrap();
        assert!(crate::engine::put(&mut e.st, ActorId::Person(p[1]), here));
        let now = e.st.now;
        let mut w = we_body::types::Wound::new(
            we_core::id::WoundId(1),
            we_core::scale::BodyPart::LeftArm,
            we_contracts::scales::WoundKind::Cut,
            3,
            50.0,
            now,
        );
        (w.severity, w.age_s) = (severity, 10.0);
        e.st.people
            .get_mut(p[0])
            .unwrap()
            .body
            .as_mut()
            .unwrap()
            .wounds
            .push(w);
        assert!(e.scenes.is_empty());
        e.auto_scenes();
        assert_eq!(!e.scenes.is_empty(), opens, "severity {severity}");
    }
}

/// An act refused before it began costs the body what waiting costs: nobody walked, ran or went
/// up to anyone.
#[test]
pub(super) fn a_refused_act_costs_the_body_what_waiting_costs() {
    use we_links::ids::ActionId;
    // The moment of a lame person who picks this: the causes of his failed moves, then the
    // effort and the food store of his body.
    let after = |pick: &dyn Fn(PlaceId) -> MenuKind| {
        let (mut e, id, [me, _]) = driven_scene();
        let who = me.0.person().unwrap();
        lame_leg(&mut e, who);
        let kind = pick(e.graphs[&e.scenes[&id].site].street);
        e.sessions.get_mut(&me.1).unwrap().pending = Some(Pending {
            kind,
            say: None,
            to: None,
        });
        e.resolve_moment(id).unwrap();
        e.commit_input().unwrap();
        let events = e.god().events_of::<WorldEvent>().unwrap();
        let failed: Vec<String> = events
            .into_iter()
            .filter_map(|w| match w {
                WorldEvent::MoveFailed { actor, cause, .. } if actor == me.0 => Some(cause),
                _ => None,
            })
            .collect();
        let body = e.st.people.get(who).unwrap().body.as_ref().unwrap();
        (failed, (body.effort.met, body.needs.reserves.store_kcal))
    };
    let (failed, waited) = after(&|_| MenuKind::Wait);
    assert!(failed.is_empty(), "{failed:?}");
    assert_eq!(Some(waited.0), moment::met_of_verb("wait"));
    let flee = |_: PlaceId| MenuKind::Free {
        frame: we_contracts::control::Frame {
            class: we_contracts::keys::ClassId::new("flee").unwrap(),
            roles: BTreeMap::new(),
            amount: None,
            topic: None,
            due_days: None,
        },
    };
    // Up to nobody: the link refuses it.
    let approach = |_: PlaceId| MenuKind::Link {
        action: ActionId::Approach,
        target: Target::None,
    };
    let picks: [(&str, &dyn Fn(PlaceId) -> MenuKind); 3] = [
        ("leave", &|to| MenuKind::Leave { to }),
        ("flee", &flee),
        ("approach", &approach),
    ];
    for (verb, pick) in picks {
        assert!(moment::met_of_verb(verb) > Some(waited.0), "{verb} is work");
        let (failed, spent) = after(pick);
        assert_eq!(failed.len(), 1, "{verb}: {failed:?}");
        assert_eq!(spent, waited, "{verb}");
    }
}

/// A scene without a point of its own reads the weather outside once for its whole cast, and
/// one with a point not at all.
#[test]
pub(super) fn a_moment_reads_the_ground_outside_once_for_the_cast() {
    use std::sync::atomic::{AtomicU32, Ordering};
    use we_sim::oracles::{WeatherOracle, WeatherSample};
    struct Counted(AtomicU32, WeatherSample);
    impl WeatherOracle for Counted {
        fn at(&self, _lat: f64, _lon: f64, _at: Instant) -> Option<WeatherSample> {
            self.0.fetch_add(1, Ordering::Relaxed);
            Some(self.1)
        }
    }
    for on_street in [true, false] {
        let (mut e, mut run, _) = rainy_scene(on_street);
        assert!(run.scene.actors.len() > 1);
        let sky = std::sync::Arc::new(Counted(AtomicU32::new(0), e.cfg.bare_weather.unwrap()));
        e.or.weather = Some(sky.clone());
        let read = || sky.0.swap(0, Ordering::Relaxed);
        let at = run.next_time();
        e.load_speeds(&mut run.scene, run.site, at);
        idle_tick(&mut e, &mut run);
        assert_eq!(read(), 0, "the scene has its own point");
        run.scene.env = None;
        let env = we_sim::sky::outside_body_env_at(&e.st, &e.or, run.site, run.spec.place, at);
        assert!(env.air_c.is_some());
        let once = read();
        assert!(once > 0);
        e.load_speeds(&mut run.scene, run.site, at);
        assert_eq!(read(), once, "the speeds of the cast");
        idle_tick(&mut e, &mut run);
        assert_eq!(read(), once, "the body tick");
        // The order of the moment: every present person has decided.
        let present = run.scene.present();
        assert!(present.len() > 1);
        let order = |act: Pending| {
            let decided: BTreeMap<ActorId, Pending> =
                present.iter().map(|a| (*a, act.clone())).collect();
            assert_eq!(e.moment_order(&run, &decided, at).len(), present.len());
            read()
        };
        assert_eq!(order(act("step")), once, "the timed acts of the cast");
        let wait = Pending {
            kind: MenuKind::Wait,
            say: None,
            to: None,
        };
        assert_eq!(order(wait), 0, "nobody does anything timed");
        assert_eq!(
            order(act("no_such_verb")),
            0,
            "a verb without a timed action"
        );
    }
}
