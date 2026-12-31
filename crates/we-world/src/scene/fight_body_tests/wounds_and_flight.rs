//! Tests of wounds, aid and bleeding in a scene, of the last of a side who flees a fight, and of items used up in a scene.

use super::*;

/// REQ-BODY-10: the foe strikes the patient in the moment of the bandage and the helper dresses the
/// new wound. The world's body gets that wound under the id of the fight, so the aid reaches it.
#[test]
pub(super) fn a_fight_bandage_reaches_a_wound_struck_in_the_same_moment() {
    use we_contracts::body::Wound;
    use we_contracts::effect::Effect;
    use we_contracts::keys::ItemId;
    use we_contracts::scales::{AidKind, ItemKind};
    use we_core::scale::SkillId;
    const SWORD: ItemId = ItemId(1_000_001);
    // The old cut bleeds so little that a fresh one is the worst bleeder.
    const OLD: f64 = 0.5;
    for n in 0..60 {
        let (mut e, id, h, c, foe) = bandager_patient_foe(n, OLD);
        let (ca, fa) = (ActorId::Person(c), ActorId::Person(foe));
        let sc = &mut e.scenes.get_mut(&id).unwrap().scene;
        let mid = sc.side_m / 2.0;
        let x = sc.actors.get_mut(&fa).unwrap();
        x.pos = Some(Xy {
            x: mid + 1.0,
            y: mid,
        });
        x.hands = vec![Some(SWORD), None];
        x.sheet.skills.insert(SkillId::MELEE, 90);
        let mut it = we_links::SceneItem::new(SWORD, "sword", ItemKind::Weapon, 1.5);
        it.holder = Some(fa);
        assert!(sc.items.insert(SWORD, it).is_none());
        side_by_side(&mut e, id, h, c);
        all_wait(&mut e, &[c]);
        set_wait_all(&mut e, &[h, c, foe]);
        set_fight(&mut e, h, "bandage", c);
        set_fight(&mut e, foe, "strike", c);
        let mut blow_info: Option<(WoundId, u8, f64)> = None;
        let mut got_aid: Option<(WoundId, we_core::scale::Degree)> = None;
        for m in 0..25 {
            if !e.scenes.contains_key(&id) {
                // The blow or the fright ended the fight before the wound was dressed: another scene.
                break;
            }
            if m > 0 {
                set_wait_all(&mut e, &[h, c, foe]);
                threatens(&mut e, id, foe, c);
            }
            e.resolve_moment(id).unwrap();
            e.commit(false, false).unwrap();
            if m == 0 {
                blow_info = body(&e, c)
                    .wounds
                    .iter()
                    .find(|w| w.id != WoundId(1))
                    .map(|w| (w.id, w.severity, w.bleed_ml_min));
            }
            let aids_now: Vec<(WoundId, we_core::scale::Degree)> = e
                .god()
                .events_of::<SimEvent>()
                .unwrap()
                .into_iter()
                .filter_map(|ev| match ev {
                    SimEvent::Applied { effect, .. } => match *effect {
                        Effect::Aid {
                            who,
                            wound,
                            kind: AidKind::Bandage,
                            degree,
                        } if who == ca => Some((wound, degree)),
                        _ => None,
                    },
                    _ => None,
                })
                .collect();
            if !aids_now.is_empty() {
                got_aid = aids_now.first().copied();
                break;
            }
        }
        let Some((blow_id, blow_sev, blow_bleed)) = blow_info else {
            continue;
        };
        let Some((treated, degree)) = got_aid else {
            continue;
        };
        let factor = we_body::bleeding::bandage_bleed_factor(blow_sev, degree);
        assert_eq!(
            treated, blow_id,
            "scene {n}: the bandage dressed the fresh wound of moment 1"
        );
        // Whether the body took the aid, and of which wound.
        let aids: Vec<(bool, WoundId)> = e
            .god()
            .events_of::<SimEvent>()
            .unwrap()
            .into_iter()
            .filter_map(|ev| {
                let (taken, effect) = match ev {
                    SimEvent::Applied { effect, .. } => (true, effect),
                    SimEvent::Routed { effect, .. } => (false, effect),
                    _ => return None,
                };
                match *effect {
                    Effect::Aid { who, wound, .. } if who == ca => Some((taken, wound)),
                    _ => None,
                }
            })
            .collect();
        assert_eq!(aids, vec![(true, treated)], "scene {n}");
        assert_eq!(gap_subjects(&e, "sim.effects.aid"), Vec::<String>::new());
        let own: Vec<Wound> = body(&e, c).wounds.iter().map(Wound::from).collect();
        let bleed = |ws: &[Wound], id: WoundId| {
            ws.iter()
                .find(|w| w.id == id)
                .map(|w| w.bleed_ml_min)
                .unwrap()
        };
        let synced = &e.scenes[&id].scene.fight.as_ref().unwrap().bodies[&ca].wounds;
        for (whose, ws) in [("body", &own), ("synced fight sheet", synced)] {
            let got = bleed(ws, treated);
            let want = blow_bleed * factor;
            assert!(
                (got - want).abs() < 1e-9,
                "scene {n}, {whose}, {degree:?}: {got}, not {want}"
            );
            assert_eq!(
                bleed(ws, WoundId(1)),
                OLD,
                "scene {n}, {whose}: the old cut"
            );
        }
        assert!(
            !e.scenes[&id].scene.items.contains_key(&BANDAGE),
            "the bandage is used up"
        );
        return;
    }
    panic!("no scene had a hit and a bandage of its wound");
}

/// w3 3.17, w2 3.9: the last fighter of a side walks out of a live fight. The fight ends in flight in
/// that very moment, and the engagement record counts him as fled, with the wound he got in it.
#[test]
pub(super) fn the_last_of_a_side_who_walks_out_of_a_fight_fled_it() {
    for hurt in [false, true] {
        let (mut e, id, a, b) = pair(SceneKind::Fight);
        let (stays, leaves) = (ActorId::Person(a), ActorId::Person(b));
        let to = e.graphs[&e.scenes[&id].site].street;
        all_wait(&mut e, &[a]);
        let run = e.scenes.get_mut(&id).unwrap();
        // The open door is a step away, and his foe is not.
        let door = run.scene.door_xy.expect("a door");
        assert!(run.scene.door_open, "the set-up");
        for (who, off) in [(leaves, 0.5), (stays, 3.0)] {
            let at = Xy {
                x: door.x - off,
                y: door.y,
            };
            run.scene.set_pos(who, at);
        }
        we_links::Link::before_inputs(&we_links::fight::FightLink, &mut run.scene).unwrap();
        assert!(run.fight_opened && run.scene.fight_live());
        if hurt {
            let new = we_contracts::body::Wound::new(
                WoundId(9_001),
                Some(BodyPart::LeftArm),
                WoundKind::Cut,
                1,
                run.spec.start,
            );
            run.scene
                .actors
                .get_mut(&leaves)
                .unwrap()
                .sheet
                .wounds
                .push(new.clone());
            run.scene
                .fight
                .as_mut()
                .unwrap()
                .bodies
                .get_mut(&leaves)
                .unwrap()
                .wounds
                .push(new);
            let mut own = leg_cut(0.0, e.st.now);
            (own.id, own.part, own.severity) = (WoundId(9_001), BodyPart::LeftArm, 1);
            e.st.people
                .get_mut(b)
                .unwrap()
                .body
                .as_mut()
                .unwrap()
                .wounds
                .push(own);
        }
        let ctrl = e.attach(b, ControlMode::External).unwrap();
        e.sessions.get_mut(&ctrl).unwrap().pending = Some(Pending {
            kind: MenuKind::Leave { to },
            say: None,
            to: None,
        });
        e.resolve_moment(id).unwrap();
        // Who stays is asked for one moment whether he goes after him.
        assert!(e.scenes.contains_key(&id), "he may follow");
        set_next(&mut e, a, MenuKind::Wait);
        e.resolve_moment(id).unwrap();
        assert!(
            !e.scenes.contains_key(&id),
            "the fight is over when nobody follows"
        );
        e.commit(false, false).unwrap();
        let events = e.god().events_of::<WorldEvent>().unwrap();
        assert!(events.iter().any(|w| matches!(
            w,
            WorldEvent::ActorLeft { actor, reason: LeftReason::Go, .. } if *actor == leaves
        )));
        let ends: Vec<(String, Option<FightEndReason>)> = events
            .into_iter()
            .filter_map(|w| match w {
                WorldEvent::SceneClosed {
                    scene,
                    end,
                    fight_reason,
                    ..
                } if scene == id => Some((end, fight_reason)),
                _ => None,
            })
            .collect();
        assert_eq!(ends, vec![("fled".to_string(), Some(FightEndReason::Fled))]);
        let sides = &e.link.engagements.last().unwrap().sides;
        assert_eq!(sides[&SideId(1)], [0; 4], "{stays:?} held the place");
        assert_eq!(sides[&SideId(2)], [0, u32::from(hurt), 1, 0]);
    }
}

/// w3 3.17, 8.10: the last fighter of a side flees by the fight move through the open door, in sight of
/// his enemy: he fled, though he is seen all the way. His enemy, who is played, is asked once whether he goes after him;
/// then the fight ends in flight, the record counts him as fled, and the pursuit opens.
#[test]
pub(super) fn the_last_of_a_side_who_flees_through_the_door_in_sight_fled_the_fight() {
    let (mut e, id, a, b) = pair(SceneKind::Fight);
    e.cfg.auto_scenes = true;
    let (stays, flees) = (ActorId::Person(a), ActorId::Person(b));
    all_wait(&mut e, &[a]);
    let ctrl = e.attach(b, ControlMode::External).unwrap();
    e.sessions.get_mut(&ctrl).unwrap().pending = Some(Pending {
        kind: MenuKind::Fight {
            key: "flee".into(),
            target: None,
        },
        say: None,
        to: None,
    });
    let links = e.links;
    // Behind the door: from a home the street.
    let (site, place) = (e.scenes[&id].site, e.scenes[&id].spec.place);
    let behind = e.graphs[&site].way_off(place).expect("a way out");
    let sc = &mut e.scenes.get_mut(&id).unwrap().scene;
    let door = sc.door_xy.expect("a door");
    assert!(sc.door_open, "the set-up");
    // Out of reach of a free strike, face to face.
    let (at, from) = (
        Xy {
            x: door.x - 0.5,
            y: door.y,
        },
        Xy {
            x: door.x - 3.0,
            y: door.y,
        },
    );
    sc.set_pos(flees, at);
    sc.set_pos(stays, from);
    sc.actors.get_mut(&stays).unwrap().facing = from.bearing_to(at).unwrap();
    we_links::Link::before_inputs(&we_links::fight::FightLink, sc).unwrap();
    links.perceive(sc, &mut BTreeMap::new()).unwrap();
    // The fight alone lets him go too: his legs brought him to the exit.
    let mut copy = sc.clone();
    let rec = MoveRec {
        fight: Some("flee".into()),
        ..MoveRec::default()
    };
    we_links::fight::run_moment(&mut copy, &Moves::from([(flees, rec)]));
    assert!(copy
        .fight
        .as_ref()
        .unwrap()
        .has_status(flees, FightStatus::Fled));
    e.resolve_moment(id).unwrap();
    assert_eq!(e.st.whereabouts.bound_for(flees), Some(behind));
    let run = &e.scenes[&id];
    assert_eq!(run.after, Some(behind), "he who stays is asked");
    assert!(
        !run.scene.fight_live(),
        "the fight is over in the moment he goes"
    );
    let mut asked = e.sessions.iter().filter(|(_, s)| s.person == a);
    let c = *asked.next().expect("a controller").0;
    let menu = e.observe(c).unwrap().menu;
    let chase = menu
        .iter()
        .filter(|m| m.verb.as_str() == crate::dispatch::PURSUE);
    assert_eq!(chase.count(), 1, "he can go after him: {menu:?}");
    let after = e
        .sessions
        .values_mut()
        .find(|s| s.person == a)
        .expect("a controller");
    after.pending = Some(Pending {
        kind: MenuKind::Leave { to: behind },
        say: None,
        to: None,
    });
    e.resolve_moment(id).unwrap();
    assert!(!e.scenes.contains_key(&id), "asked once");
    e.commit(false, false).unwrap();
    let ends: Vec<(String, Option<FightEndReason>)> = e
        .god()
        .events_of::<WorldEvent>()
        .unwrap()
        .into_iter()
        .filter_map(|w| match w {
            WorldEvent::SceneClosed {
                scene,
                end,
                fight_reason,
                ..
            } if scene == id => Some((end, fight_reason)),
            _ => None,
        })
        .collect();
    assert_eq!(ends, vec![("fled".to_string(), Some(FightEndReason::Fled))]);
    let sides = &e.link.engagements.last().unwrap().sides;
    assert_eq!(
        (sides[&SideId(1)], sides[&SideId(2)]),
        ([0; 4], [0, 0, 1, 0])
    );
    let open = e.open_scenes();
    assert_eq!(open.len(), 1, "the pursuit");
    let run = &e.scenes[&open[0]];
    assert_eq!(
        (run.spec.kind, run.auto.as_deref()),
        (SceneKind::Fight, Some("fight.fled"))
    );
    let apart = run.scene.dist(stays, flees).expect("both are in it");
    assert!(apart > 1.0, "he has the lead his legs gave him: {apart} m");
    // He got out of the room, so the pursuit is where he ran to.
    assert_eq!(run.spec.place, behind);
    assert_eq!(e.st.whereabouts.bound_for(flees), Some(behind));
}

/// What was used up in the scene is still his in the world until the close; the gear of a person who
/// comes back into the scene, or enters another one meanwhile, is loaded without it.
#[test]
pub(super) fn an_item_used_up_in_the_scene_does_not_come_back_with_its_owner() {
    use we_contracts::items::ItemAt;
    use we_contracts::scales::{ItemKind, ItemSize, PersonSlot};
    let (mut e, spec, a, _) = two(SceneKind::Daily);
    let me = ActorId::Person(a);
    let mut held = |spec: &str| {
        e.st.items.create(
            &mut e.st.ids,
            ItemKind::Misc,
            we_contracts::keys::SpecKey::new(spec).unwrap(),
            0.1,
            ItemSize::Small,
            ItemAt::Person {
                slot: PersonSlot::Bag,
                holder: me,
            },
            Some(me),
        )
    };
    let (used, kept) = (held("bandage"), held("bread"));
    let id = e.open_scene(spec).unwrap();
    let mut run = e.scenes.remove(&id).unwrap();
    assert!(run.scene.items.contains_key(&used) && run.scene.items.contains_key(&kept));
    run.scene.consume(used);
    run.scene.items.remove(&kept);
    e.load_gear(&mut run.scene, me);
    assert!(
        run.scene.items.contains_key(&kept),
        "his other things come with him"
    );
    assert!(
        !run.scene.items.contains_key(&used),
        "the bandage is used up"
    );
    let mut elsewhere = run.scene.clone();
    elsewhere.items.clear();
    elsewhere.consumed.clear();
    e.scenes.insert(id, run);
    e.load_gear(&mut elsewhere, me);
    assert!(elsewhere.items.contains_key(&kept) && !elsewhere.items.contains_key(&used));
}

#[test]
pub(super) fn a_tended_wound_does_not_bleed_a_fighter_to_death() {
    use we_contracts::scales::AidKind;
    let lost = |e: &Engine<MemStore>, c: PersonId| {
        e.st.people
            .get(c)
            .unwrap()
            .body
            .as_ref()
            .unwrap()
            .blood
            .lost_l
    };
    for kind in [AidKind::Tourniquet, AidKind::Press] {
        let (mut e, id, h, c) = pair(SceneKind::Fight);
        bleeding_out(&mut e, id, c, |b| {
            assert!(b.aid(kind, Some(WoundId(1)), we_core::scale::Degree::Success));
        });
        let before = lost(&e, c);
        let codes = idle_moment(&mut e, id, h, c);
        assert!(
            !codes.iter().any(|k| k == we_fight::Code::Died.key()),
            "{kind:?}: {codes:?}"
        );
        // A pressed wound bleeds a fifth of the 60 ml, one under a tourniquet nothing.
        assert!(lost(&e, c) - before < 0.013, "{kind:?}");
        assert!(alive(&e, c), "{kind:?}");
        let v = &e.st.people.get(c).unwrap().body.as_ref().unwrap().vit;
        assert!(v.alive && v.death_cause.is_none(), "{kind:?}");
        // His foe goes for nobody any more, so the fight is over; its record has him among the wounded, not the killed.
        assert!(!e.scenes.contains_key(&id), "{kind:?}");
        let sides = &e.link.engagements.last().unwrap().sides;
        assert_eq!(sides[&SideId(2)][..2], [0, 1], "{kind:?}");
        assert_eq!(causes(&mut e, c), Vec::<String>::new(), "{kind:?}");
    }
}

/// The body owns the blood (w3 3.15): it alone bleeds to death, in its own step, and the death is
/// recorded with its cause.
#[test]
pub(super) fn a_death_of_blood_loss_in_the_fight_is_the_world_bodys_own() {
    let (mut e, id, h, c) = pair(SceneKind::Fight);
    bleeding_out(&mut e, id, c, |_| {});
    let codes = idle_moment(&mut e, id, h, c);
    assert!(
        !codes.iter().any(|k| k == we_fight::Code::Died.key()),
        "the body tells this death, not the fight: {codes:?}"
    );
    assert!(!alive(&e, c), "he bled to death");
    assert!(is_remains(&e, c));
    assert_eq!(causes(&mut e, c), vec!["blood_loss".to_string()]);
    assert_eq!(
        gap_subjects(&e, "world.scene.body_death"),
        Vec::<String>::new()
    );
    assert_eq!(cause_gaps(&e), 0);
}

/// The fight has no `died` row for such a death: the law hears of the killing at the scene's end.
#[test]
pub(super) fn who_wounded_a_person_that_bleeds_to_death_in_the_fight_has_killed_him() {
    use we_contracts::actions::{CodeKey, TargetRef};
    use we_contracts::effect::OffenceKind;
    let (mut e, id, h, c) = pair(SceneKind::Fight);
    bleeding_out(&mut e, id, c, |_| {});
    let wound = we_contracts::fight::FightEvent {
        code: CodeKey::new("wound").unwrap(),
        actor: Some(ActorId::Person(c)),
        target: Some(TargetRef::Actor(ActorId::Person(h))),
        forced: false,
        part: None,
        sound: None,
        moment: 0,
        data: we_contracts::simple::SimpleValue::new(serde_json::json!({"severity": 5})).unwrap(),
    };
    let sc = &mut e.scenes.get_mut(&id).unwrap().scene;
    we_links::society::note_fight_deeds(sc, &[wound]);
    idle_moment(&mut e, id, h, c);
    assert_eq!(causes(&mut e, c), vec!["blood_loss".to_string()]);
    // The moment may have ended the scene already.
    if e.scenes.contains_key(&id) {
        e.close_scene(id, "skip", None).unwrap();
    }
    let killings: Vec<(PersonId, Option<PersonId>, bool)> =
        e.st.society
            .raw
            .iter()
            .filter(|r| r.kind == OffenceKind::Killed)
            .map(|r| (r.actor, r.victim, r.victim_alive))
            .collect();
    assert_eq!(killings, vec![(h, Some(c), false)]);
}

/// The wounds somebody brings into an open scene are old: only one taken there is new.
#[test]
pub(super) fn the_wounds_of_an_admitted_person_are_no_new_wounds() {
    let (mut e, id, a, b) = pair(SceneKind::Daily);
    let now = e.st.now;
    let who =
        e.st.people
            .iter()
            .find(|(p, x)| ![a, b].contains(p) && x.core.alive && x.body.is_some())
            .map(|(p, _)| p)
            .unwrap();
    let hurt = e.st.people.get_mut(who).unwrap().body.as_mut().unwrap();
    hurt.wounds.push(leg_cut(600.0, now));
    e.admit(id, who).unwrap();
    let wa = ActorId::Person(who);
    let mut sc = e.scenes[&id].scene.clone();
    let n = sc.actors[&wa].sheet.wounds.len();
    assert!(n > 0);
    assert_eq!(sc.body.seen.get(&wa), Some(&n));
    let ev = we_links::body::fear_step(&mut sc);
    assert!(!ev.iter().any(|x| x.actor == Some(wa)), "{ev:?}");
    let new = |sc: &Scene| {
        let (sheet, seen) = (&sc.actors[&wa].sheet, sc.body.seen[&wa]);
        we_links::body::worst_new_lethality(sheet, seen, &sc.config.self_wound_lethality)
    };
    assert_eq!(new(&sc), None);
    let again = sc.actors[&wa].sheet.wounds[0].clone();
    sc.actors.get_mut(&wa).unwrap().sheet.wounds.push(again);
    assert!(
        new(&sc).is_some_and(|l| l > 0.0),
        "a wound taken in the scene is new"
    );
}

/// The world steps a body at the day boundary only: a scene that opens hours later brings it up to
/// its start first, so the wound and the faint of a moment run for that moment, not for the hours.
#[test]
pub(super) fn what_a_moment_does_to_a_body_hours_behind_runs_for_that_moment_only() {
    let (mut e, spec, h, c) = two(SceneKind::Fight);
    let now = e.st.now;
    for p in [h, c] {
        e.st.people.get_mut(p).unwrap().cursor = now.saturating_add(Span::minutes(-240));
    }
    let clock = body(&e, c).now_min();
    let id = e.open_scene(spec).unwrap();
    let lived = body(&e, c).now_min() - clock;
    assert!(
        (lived - 240.0).abs() < 1e-6,
        "the four hours were lived: {lived}"
    );
    for p in [h, c] {
        assert_eq!(
            e.st.people.get(p).unwrap().cursor,
            now,
            "up to the start of the scene"
        );
    }
    // Moment 0: a cut of 100 ml/min, and a shock faint, which the body ends by itself after 20 s.
    let b = e.st.people.get_mut(c).unwrap().body.as_mut().unwrap();
    b.wounds.push(leg_cut(100.0, now));
    b.faint_from_fight(LocCause::Shock, &mut Vec::new());
    let before = b.blood.lost_l;
    let mut run = e.scenes.remove(&id).unwrap();
    run.scene
        .actors
        .get_mut(&ActorId::Person(c))
        .unwrap()
        .unconscious = true;
    e.sync_fight_sheets(&mut run, now);
    e.scenes.insert(id, run);
    idle_moment(&mut e, id, h, c);
    let lost = body(&e, c).blood.lost_l - before;
    assert!(
        lost > 0.0 && lost < 0.0101,
        "six seconds of bleeding: {lost} l"
    );
    assert_eq!(
        body(&e, c).vit.loc_cause,
        Some(LocCause::Shock),
        "still out"
    );
    assert!(alive(&e, c));
    let end = now.saturating_add(Span::seconds(6));
    assert_eq!(e.st.people.get(c).unwrap().cursor, end);
}
