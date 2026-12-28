//! Tests of fear, falls, deaths, leavers, captives, water and gaps in a scene's fight, with shared set-up functions.

use super::*;
use crate::fixtures::*;
use crate::scene::{BeastInfo, MoveRec, Percepts, SceneActor};
use we_core::id::{CreatureId, WorldSeed};
use we_core::scale::BodyPart;

/// Water over the whole place, flowing towards the bearing `to_deg`.
fn water(depth_m: f64, flow_ms: f64, to_deg: f64) -> we_contracts::env::WaterAt {
    we_contracts::env::WaterAt {
        depth_m,
        flow_ms,
        flow_to: Some(we_core::units::Compass::new(to_deg)),
        temp_c: Some(20.0),
        temp_gap: None,
        temp_hours_needed: None,
        bottom: PropKey::new("sand").unwrap(),
        kind: PropKey::new("lake").unwrap(),
        wade: WadeLevel::Waist,
        lake_depth_m: None,
        temp_window_full: true,
    }
}

fn strike_at(by: ActorId, at: ActorId) -> Moves {
    [(
        by,
        MoveRec {
            fight: Some("strike".into()),
            target: Target::Actor(at),
            ..MoveRec::default()
        },
    )]
    .into()
}

/// Person 1 strikes person 2 at arm's length, from behind or face to face: the scene after the moment.
fn struck(key: &str, from_behind: bool) -> (Scene, ActorId) {
    let mut s = scene(key);
    let a = add_side(&mut s, 1, 5.0, 5.0, 1);
    let b = add_side(&mut s, 2, 5.5, 5.0, 2);
    let (pa, pb) = (Xy::new(5.0, 5.0), Xy::new(5.5, 5.0));
    let facing = if from_behind {
        pa.bearing_to(pb)
    } else {
        pb.bearing_to(pa)
    };
    s.actors.get_mut(&b).unwrap().facing = facing.unwrap();
    assert!(open_fight(&mut s));
    run_moment(&mut s, &strike_at(a, b));
    (s, b)
}

fn strike_facts(s: &Scene, target: ActorId) -> Vec<&RawFightFact> {
    s.fight_facts
        .iter()
        .filter(|f| {
            f.target == Some(target) && crate::body::STRIKE_CODES.contains(&f.code.as_str())
        })
        .collect()
}

#[test]
fn the_scene_learns_whether_the_target_noticed_the_strike() {
    for (from_behind, aware) in [(true, false), (false, true)] {
        let (s, b) = struck("aware", from_behind);
        let facts = strike_facts(&s, b);
        assert_eq!(facts.len(), 1, "{:?}", s.fight_facts);
        assert_eq!(facts[0].aware, aware, "from behind: {from_behind}");
    }
}

#[test]
fn an_unnoticed_miss_from_behind_frightens_nobody() {
    let mut misses = 0;
    for n in 0..200 {
        let (mut s, b) = struck(&format!("rear-{n}"), true);
        if strike_facts(&s, b).iter().any(|f| f.code == "miss") {
            misses += 1;
            let ev = crate::body::fear_step(&mut s);
            assert!(!ev.iter().any(|e| e.actor == Some(b)), "{ev:?}");
        }
    }
    assert!(misses > 0, "some of the blows miss");
}

#[test]
fn own_wounds_frighten_by_the_body_physics_and_the_table_is_the_fallback() {
    let mut s = scene("self-wounded");
    let a = add_side(&mut s, 1, 2.0, 2.0, 1);
    add_side(&mut s, 2, 18.0, 18.0, 2);
    assert!(open_fight(&mut s));
    let st = s.fight.clone().unwrap();
    let wound = |n: u64, part: Option<BodyPart>, kind: WoundKind, sev: u8| {
        Wound::new(WoundId(n), part, kind, sev, start())
    };
    let with = |ws: &[Wound]| {
        let mut st = st.clone();
        st.bodies
            .get_mut(&a)
            .unwrap()
            .wounds
            .extend(ws.iter().cloned());
        st
    };
    let bruise = wound(1, Some(BodyPart::Chest), WoundKind::Blunt, 3);
    // grave, but he lives: the dead make no save
    let mut grave = wound(2, Some(BodyPart::Chest), WoundKind::Cut, 4);
    grave.bleed_ml_min = 60.0;
    let somewhere = wound(3, None, WoundKind::Blunt, 3);
    let afraid = |table: f64, before: usize, ws: &[Wound]| {
        let mut ports = ScenePorts::of(&s);
        ports.lethality = [table; 6];
        ports.wounds_before.insert(a, before);
        let st = with(ws);
        (0..200u64)
            .filter(|i| {
                ports
                    .morale(&st, a, &[], Stream::root(WorldSeed(*i)))
                    .value()
                    .unwrap()
                    .effect
                    != FearState::Steady
            })
            .count()
    };
    // the physics judges a wound it can judge, whatever the table says
    assert_eq!(
        afraid(1.0, 0, std::slice::from_ref(&bruise)),
        0,
        "a closed bruise loses no blood"
    );
    assert!(afraid(0.0, 0, std::slice::from_ref(&grave)) > 0);
    assert!(
        afraid(0.0, 0, &[grave.clone(), bruise]) > 0,
        "the worst wound counts, not the last"
    );
    assert_eq!(afraid(1.0, 1, &[grave]), 0, "an old wound");
    // no body part: the table
    assert!(afraid(1.0, 0, std::slice::from_ref(&somewhere)) > 0);
    assert_eq!(afraid(0.0, 0, &[somewhere]), 0);
    // a burn does not bleed: the table is the floor
    let burn = wound(4, Some(BodyPart::Chest), WoundKind::Burn, 3);
    assert!(afraid(1.0, 0, std::slice::from_ref(&burn)) > 0);
    assert_eq!(afraid(0.0, 0, &[burn]), 0);
}

#[test]
fn an_ally_who_falls_outside_the_fight_frightens_his_side_once() {
    type Fall = fn(&mut Scene, ActorId);
    // as the world body leaves it: no row of the fight
    let faints: Fall = |s, a| s.actors.get_mut(&a).unwrap().unconscious = true;
    let drowns: Fall = |s, a| {
        s.actors.get_mut(&a).unwrap().alive = false;
        s.fight
            .as_mut()
            .unwrap()
            .status
            .entry(a)
            .or_default()
            .insert(FightStatus::Drowned);
    };
    let frightened = |foe: bool, fall: Fall| {
        let once = |n: u32| {
            let mut s = scene(&format!("fell-outside-{n}"));
            let a = add_side(&mut s, 1, 2.0, 2.0, 1);
            let ally = add_side(&mut s, 2, 3.5, 2.0, 1);
            let enemy = add_side(&mut s, 3, 18.0, 18.0, 2);
            let who = if foe { enemy } else { ally };
            assert!(open_fight(&mut s));
            run_moment(&mut s, &Moves::new());
            s.advance_clock();
            assert!(ScenePorts::of(&s).fell.is_empty());
            fall(&mut s, who);
            FightLink.before_inputs(&mut s).unwrap();
            assert_eq!(ScenePorts::of(&s).fell, BTreeSet::from([who]));
            let ev = run_moment(&mut s, &Moves::new());
            let row = |x: ActorId, codes: &[&str]| {
                ev.iter().any(|e| e.actor == Some(x) && matches!(&e.kind, SceneEventKind::Fight { code, .. } if codes.contains(&code.as_str())))
            };
            assert!(!row(who, &we_fight::kernel::FELL_CODES), "{ev:?}");
            assert!(
                ScenePorts::of(&s).fell.is_empty(),
                "a fall counts in one moment"
            );
            row(a, &["panic", "shaken"])
        };
        (0..40).filter(|n| once(*n)).count()
    };
    for fall in [faints, drowns] {
        assert!(frightened(false, fall) > 0);
        assert_eq!(frightened(true, fall), 0, "a fallen foe frightens nobody");
    }
}

#[test]
fn a_comrade_who_falls_after_the_fear_phase_counts_in_the_next_moment_only() {
    let row = |ev: &[SceneEvent], x: ActorId, codes: &[&str]| {
        ev.iter().any(|e| e.actor == Some(x) && matches!(&e.kind, SceneEventKind::Fight { code, .. } if codes.contains(&code.as_str())))
    };
    let fear = ["panic", "shaken"];
    let (mut fell, mut afraid) = (0, 0);
    for n in 0..200 {
        let mut s = scene(&format!("fell-late-{n}"));
        let a = add_side(&mut s, 1, 2.0, 2.0, 1);
        let ally = add_side(&mut s, 2, 10.0, 10.0, 1);
        let foe = add_side(&mut s, 3, 10.5, 10.0, 2);
        assert!(open_fight(&mut s));
        // a shove moves its target after the fear phase, and he may lose his feet where he lands
        let shove: Moves = [(
            foe,
            MoveRec {
                fight: Some("shove".into()),
                target: Target::Actor(ally),
                ..MoveRec::default()
            },
        )]
        .into();
        let ev = run_moment(&mut s, &shove);
        assert!(!row(&ev, a, &fear), "nobody had fallen yet: {ev:?}");
        if !row(&ev, ally, &["fell"]) {
            assert!(!s.morale.fell_late.contains(&ally));
            continue;
        }
        fell += 1;
        assert!(ScenePorts::of(&s).fell_late.contains(&ally));
        s.advance_clock();
        let ev = run_moment(&mut s, &Moves::new());
        afraid += usize::from(row(&ev, a, &fear));
        assert!(
            ScenePorts::of(&s).fell_late.is_empty(),
            "a fall counts in one moment"
        );
    }
    assert!(fell > 0 && afraid > 0, "fell {fell}, afraid {afraid}");
}

#[test]
fn a_fighter_who_stays_fainted_falls_once() {
    let row = |ev: &[SceneEvent], x: ActorId, codes: &[&str]| {
        ev.iter().any(|e| e.actor == Some(x) && matches!(&e.kind, SceneEventKind::Fight { code, .. } if codes.contains(&code.as_str())))
    };
    let (mut collapsed, mut stayed) = (0, 0);
    for n in 0..60 {
        let mut s = scene(&format!("stays-down-{n}"));
        add_side(&mut s, 1, 2.0, 2.0, 1);
        let ally = add_side(&mut s, 2, 3.5, 2.0, 1);
        add_side(&mut s, 3, 18.0, 18.0, 2);
        // class 3 blood loss: awake, and the shock save mostly fails
        bleed(&mut s, ally, 0.35, 0.0);
        assert!(open_fight(&mut s));
        if !row(&run_moment(&mut s, &Moves::new()), ally, &["collapsed"]) {
            continue;
        }
        collapsed += 1;
        for _ in 0..4 {
            s.advance_clock();
            FightLink.before_inputs(&mut s).unwrap();
            let ports = ScenePorts::of(&s);
            assert!(
                !ports.fell.contains(&ally) && !ports.fell_late.contains(&ally),
                "his side feared his fall already"
            );
            let ev = run_moment(&mut s, &Moves::new());
            assert!(!row(&ev, ally, &we_fight::kernel::FELL_CODES), "{ev:?}");
            if !s
                .fight
                .as_ref()
                .unwrap()
                .has_status(ally, FightStatus::Fainted)
            {
                break;
            }
            stayed += 1;
        }
    }
    assert!(
        collapsed > 0 && stayed > 0,
        "collapsed {collapsed}, stayed down {stayed}"
    );
}

#[test]
fn a_fighter_out_from_blood_loss_at_the_opening_never_falls() {
    for n in 0..20 {
        let mut s = scene(&format!("bled-before-{n}"));
        add_side(&mut s, 1, 2.0, 2.0, 1);
        let ally = add_side(&mut s, 2, 3.5, 2.0, 1);
        add_side(&mut s, 3, 18.0, 18.0, 2);
        // unconscious by the blood alone: no status and no condition tells it
        bleed(&mut s, ally, 0.45, 0.0);
        assert!(open_fight(&mut s));
        for i in 0..10 {
            FightLink.before_inputs(&mut s).unwrap();
            let ports = ScenePorts::of(&s);
            assert!(
                !ports.fell.contains(&ally) && !ports.fell_late.contains(&ally),
                "scene {n}, moment {i}: he was down at the opening"
            );
            let ev = run_moment(&mut s, &Moves::new());
            let told = |code: &str| code == "shock" || we_fight::kernel::FELL_CODES.contains(&code);
            assert!(!ev.iter().any(|e| e.actor == Some(ally) && matches!(&e.kind, SceneEventKind::Fight { code, .. } if told(code.as_str()))), "scene {n}, moment {i}: {ev:?}");
            s.advance_clock();
        }
        assert!(senseless(&s, ally), "scene {n}");
    }
}

#[test]
fn a_shove_in_the_water_of_the_scene_takes_the_head_under() {
    let mut won = 0;
    for n in 0..60 {
        let mut s = scene(&format!("shoved-under-{n}"));
        let a = add_side(&mut s, 1, 10.0, 10.0, 1);
        let foe = add_side(&mut s, 2, 10.5, 10.0, 2);
        s.env.as_mut().unwrap().water = Some(water(2.5, 0.0, 90.0));
        assert!(open_fight(&mut s));
        let shove: Moves = [(
            foe,
            MoveRec {
                fight: Some("shove".into()),
                target: Target::Actor(a),
                ..MoveRec::default()
            },
        )]
        .into();
        let ev = run_moment(&mut s, &shove);
        let row = |what: &str| {
            ev.iter().any(|e| {
                e.actor == Some(a)
                    && matches!(&e.kind, SceneEventKind::Fight { code, .. } if code == what)
            })
        };
        if !row("pushed") {
            continue;
        }
        won += 1;
        assert!(row("into_water") && row("under") && !row("fell"), "{ev:?}");
        assert!(s.fight.as_ref().unwrap().has_status(a, FightStatus::Under));
        let facts: Vec<&RawFightFact> = s
            .fight_facts
            .iter()
            .filter(|f| f.code == "into_water")
            .collect();
        assert_eq!(facts.len(), 1, "{facts:?}");
        assert_eq!(
            (facts[0].target, facts[0].depth_m, facts[0].flow_ms),
            (Some(a), Some(2.5), Some(0.0))
        );
    }
    assert!(won > 0);
}

#[test]
fn the_scene_current_is_the_step_of_its_bearing() {
    let zone = |flow_to: Option<we_core::units::Compass>| {
        let mut s = scene("current");
        s.env.as_mut().unwrap().water = Some(we_contracts::env::WaterAt {
            flow_to,
            ..water(1.0, 2.0, 0.0)
        });
        let w = ScenePorts::of(&s)
            .water
            .at(Xy::new(1.0, 1.0))
            .expect("water everywhere");
        (w.flow_m_s, w.undirected_ms)
    };
    let east = we_core::units::Compass::new(90.0);
    assert_eq!(zone(Some(east)), (Xy::new(0.0, 0.0).step(east, 2.0), None));
    assert_eq!(zone(None), (Xy::new(0.0, 0.0), Some(2.0)));
}

#[test]
fn a_death_after_a_faint_is_another_fall_and_one_down_at_the_opening_is_none() {
    let mut s = scene("fell-twice");
    let a = add_side(&mut s, 1, 2.0, 2.0, 1);
    add_side(&mut s, 2, 18.0, 18.0, 2);
    s.actors.get_mut(&a).unwrap().unconscious = true;
    open_fight(&mut s);
    assert!(ScenePorts::of(&s).fell.is_empty());
    s.actors.get_mut(&a).unwrap().alive = false;
    assert_eq!(ScenePorts::of(&s).fell, BTreeSet::from([a]));
}

/// Sets the blood loss of a fighter to a share of his blood, less `short_l` litres.
fn bleed(s: &mut Scene, a: ActorId, share: f64, short_l: f64) {
    let sheet = &mut s.actors.get_mut(&a).unwrap().sheet;
    let volume_l =
        we_checks::body_ref::blood_volume_l(&we_fight::kernel::actor_of(sheet).unwrap().body);
    sheet.blood_lost_l = share * volume_l - short_l;
}

/// An open artery of the leg: 60 ml in a moment of 6 s.
fn open_artery() -> Wound {
    let mut leg = Wound::new(
        WoundId(9),
        Some(BodyPart::LeftLeg),
        WoundKind::Cut,
        5,
        start(),
    );
    leg.bleed_ml_min = 600.0;
    leg
}

#[test]
fn an_ally_who_bled_out_of_his_senses_since_the_last_moment_is_a_fall() {
    let mut s = scene("bled-between");
    add_side(&mut s, 1, 2.0, 2.0, 1);
    let ally = add_side(&mut s, 2, 3.5, 2.0, 1);
    add_side(&mut s, 3, 18.0, 18.0, 2);
    assert!(open_fight(&mut s));
    run_moment(&mut s, &Moves::new());
    s.advance_clock();
    // no world body, no status, no condition: only the blood tells
    bleed(&mut s, ally, 0.45, 0.0);
    FightLink.before_inputs(&mut s).unwrap();
    assert!(!s.actors[&ally].unconscious);
    assert_eq!(ScenePorts::of(&s).fell, BTreeSet::from([ally]));
    run_moment(&mut s, &Moves::new());
    let ports = ScenePorts::of(&s);
    assert!(
        ports.fell.is_empty() && !ports.fell_late.contains(&ally),
        "a fall counts in one moment"
    );
}

#[test]
fn an_ally_who_bleeds_out_of_his_senses_in_the_moment_counts_in_the_next() {
    let mut untold = 0;
    for n in 0..200 {
        let mut s = scene(&format!("bled-within-{n}"));
        add_side(&mut s, 1, 2.0, 2.0, 1);
        let ally = add_side(&mut s, 2, 10.0, 10.0, 1);
        add_side(&mut s, 3, 18.0, 18.0, 2);
        // 10 ml short of the loss nobody is awake with
        bleed(&mut s, ally, 0.4, 0.01);
        s.actors
            .get_mut(&ally)
            .unwrap()
            .sheet
            .wounds
            .push(open_artery());
        assert!(open_fight(&mut s));
        assert!(s.morale.down.is_empty());
        let ev = run_moment(&mut s, &Moves::new());
        assert!(senseless(&s, ally));
        // most collapse of shock before that, and the fight tells it
        let told = ev.iter().any(|e| e.actor == Some(ally) && matches!(&e.kind, SceneEventKind::Fight { code, .. } if we_fight::kernel::FELL_CODES.contains(&code.as_str())));
        let ports = ScenePorts::of(&s);
        assert_eq!(ports.fell_late.contains(&ally), !told, "{ev:?}");
        assert!(ports.fell.is_empty());
        untold += usize::from(!told);
    }
    assert!(untold > 0);
}

#[test]
fn a_fighter_who_left_the_scene_is_out_of_the_fight_and_his_body_is_left_alone() {
    let mut s = scene("leaver");
    let a = add_side(&mut s, 1, 2.0, 2.0, 1);
    add_side(&mut s, 2, 3.5, 2.0, 1);
    add_side(&mut s, 3, 18.0, 18.0, 2);
    s.actors.get_mut(&a).unwrap().world_body = true;
    // the dark asks for a fear save, the blood loss for a shock save, and the next 10 ml kill
    s.env.as_mut().unwrap().lux = 0.0;
    bleed(&mut s, a, 0.5, 0.01);
    s.actors
        .get_mut(&a)
        .unwrap()
        .sheet
        .wounds
        .push(open_artery());
    assert!(open_fight(&mut s));
    let body = s.fight.as_ref().unwrap().bodies[&a].clone();
    s.actors.remove(&a);
    for _ in 0..5 {
        FightLink.before_inputs(&mut s).unwrap();
        let f = s.fight.as_ref().unwrap();
        assert!(
            f.has_status(a, FightStatus::Fled)
                && !f.active().contains(&a)
                && !f.arena.pos.contains_key(&a)
        );
        let ev = run_moment(&mut s, &Moves::new());
        assert!(!ev.iter().any(|e| e.actor == Some(a)), "{ev:?}");
        assert_eq!(s.fight.as_ref().unwrap().bodies[&a], body);
        s.advance_clock();
    }
    assert!(
        with_cx(&s, |cx, st| we_fight::outcome::losses(cx, st).fled)
            .unwrap()
            .contains(&a),
        "the outcome still counts him"
    );
    // what becomes of him elsewhere is no news here
    s.fight
        .as_mut()
        .unwrap()
        .status
        .entry(a)
        .or_default()
        .insert(FightStatus::Drowned);
    assert!(ScenePorts::of(&s).fell.is_empty());
}

#[test]
fn a_fighter_who_left_the_scene_and_came_back_is_in_the_fight_again() {
    let mut s = scene("comes-back");
    let a = add_side(&mut s, 1, 2.0, 2.0, 1);
    add_side(&mut s, 2, 3.5, 2.0, 1);
    add_side(&mut s, 3, 18.0, 18.0, 2);
    assert!(open_fight(&mut s));
    let me = s.actors.remove(&a).unwrap();
    FightLink.before_inputs(&mut s).unwrap();
    assert!(s.fight.as_ref().unwrap().has_status(a, FightStatus::Fled));
    run_moment(&mut s, &Moves::new());
    s.advance_clock();
    s.actors.insert(a, me);
    FightLink.before_inputs(&mut s).unwrap();
    assert!(s.fight.as_ref().unwrap().active().contains(&a));
    run_moment(&mut s, &Moves::new());
    assert!(
        s.pos(a).is_some(),
        "the fight does not take him off the arena again"
    );
}

#[test]
fn the_nerve_of_a_person_without_traits_is_unknown() {
    let mut s = scene("no-traits");
    let a = add_side(&mut s, 1, 2.0, 2.0, 1);
    add_side(&mut s, 2, 18.0, 18.0, 2);
    s.env.as_mut().unwrap().lux = 0.0;
    assert!(open_fight(&mut s));
    let mut ports = ScenePorts::of(&s);
    ports.traits.remove(&a);
    let r = ports.morale(
        s.fight.as_ref().unwrap(),
        a,
        &[],
        Stream::root(WorldSeed(1)),
    );
    assert_eq!(
        r.gap(),
        Some(&we_core::gap::Gap::new("fight.morale.traits").about(a)),
        "{r:?}"
    );
}

#[test]
fn a_captive_is_free_when_his_holder_leaves() {
    let mut s = scene("holder-leaves");
    let a = add_side(&mut s, 1, 5.0, 5.0, 1);
    let b = add_side(&mut s, 2, 5.5, 5.0, 2);
    assert!(open_fight(&mut s));
    let key = ConditionKey::new(cond::GRABBED).unwrap();
    let ports = ScenePorts::of(&s);
    let f = s.fight.as_mut().unwrap();
    for op in [
        Op::Grab(
            a,
            Grab {
                target: b,
                what: GrabWhat::Body,
                item: None,
            },
        ),
        Op::Cond(b, key.clone(), true, None),
        Op::Status(b, FightStatus::Grabbed, true),
    ] {
        apply_op(f, &op, &ports);
    }
    s.actors.get_mut(&b).unwrap().sheet = f.bodies[&b].clone();
    // the status, the condition in the fight and the one on the scene sheet
    let marks = |s: &Scene| {
        let f = s.fight.as_ref().unwrap();
        [
            f.has_status(b, FightStatus::Grabbed),
            f.bodies[&b].conditions.contains_key(&key),
            s.actors[&b].sheet.conditions.contains_key(&key),
        ]
    };
    FightLink.before_inputs(&mut s).unwrap();
    assert_eq!(marks(&s), [true; 3], "within reach the hold lasts");
    assert!(s.effects.is_empty());
    // he leaves the scene, as we-world does it
    s.fight.as_mut().unwrap().arena.pos.remove(&a);
    s.actors.remove(&a);
    FightLink.before_inputs(&mut s).unwrap();
    assert!(s.fight.as_ref().unwrap().grabbed.is_empty());
    assert_eq!(marks(&s), [false; 3]);
    assert_eq!(
        s.effects,
        vec![Effect::Grab {
            who: a,
            target: b,
            on: false
        }],
        "the world's hold ends too"
    );
    run_moment(&mut s, &Moves::new());
    assert_eq!(marks(&s), [false; 3]);
}

#[test]
fn a_gap_of_the_fight_reaches_the_scene_with_its_code_and_fighter() {
    let mut s = scene("fight-gap");
    let a = add_side(&mut s, 1, 2.0, 2.0, 1);
    let b = add_side(&mut s, 2, 18.0, 18.0, 2);
    // darkness calls for a fear save; a shift that is no number makes the save of one fighter impossible
    s.env.as_mut().unwrap().lux = 0.0;
    s.society.fear.insert(a, f64::NAN);
    assert!(open_fight(&mut s));
    run_moment(&mut s, &Moves::new());
    let told = |who: ActorId| {
        s.diag.iter().any(|d| {
            d.link == LinkId::Fight
                && d.code == "fight.morale.save"
                && d.subject.starts_with(&format!("{who}:"))
        })
    };
    assert!(told(a) && !told(b), "{:?}", s.diag);
}

#[test]
fn every_death_of_the_fight_kills_the_scene_actor() {
    let fight = |key: &str| {
        let mut s = scene(key);
        let a = add_side(&mut s, 1, 2.0, 2.0, 1);
        add_side(&mut s, 2, 18.0, 18.0, 2);
        assert!(open_fight(&mut s));
        (s, a)
    };
    let (mut s, a) = fight("unhurt");
    run_moment(&mut s, &Moves::new());
    assert!(s.actors[&a].alive);
    let (mut s, a) = fight("drowned");
    s.fight
        .as_mut()
        .unwrap()
        .status
        .entry(a)
        .or_default()
        .insert(FightStatus::Drowned);
    run_moment(&mut s, &Moves::new());
    assert!(!s.actors[&a].alive, "drowned");
    let (mut s, a) = fight("mortal");
    s.actors.get_mut(&a).unwrap().sheet.wounds.push(Wound::new(
        WoundId(9),
        Some(BodyPart::Chest),
        WoundKind::Pierce,
        5,
        start(),
    ));
    run_moment(&mut s, &Moves::new());
    assert!(!s.actors[&a].alive, "a mortal wound");
}

#[test]
fn a_beast_killed_in_the_fight_ends_it_and_stays_where_it_fell() {
    let fight = |key: &str| {
        let mut s = scene(key);
        add_side(&mut s, 1, 8.0, 10.0, 1);
        let wolf = ActorId::Creature(CreatureId(7));
        let mut x = SceneActor::person(wolf, Xy::new(10.0, 10.0));
        x.side = Some(SideId(2));
        x.hands = vec![];
        x.lost_hands = vec![];
        x.beast = Some(BeastInfo {
            flee_m: 5.0,
            speed_m_min: 300.0,
            full_min: i64::MAX,
            ..BeastInfo::default()
        });
        s.actors.insert(wolf, x);
        assert!(open_fight(&mut s));
        (s, wolf)
    };
    let falls = |mut s: Scene, wolf: ActorId| {
        run_moment(&mut s, &Moves::new());
        assert!(!s.actors[&wolf].alive);
        assert!(
            !s.fight_live(),
            "one side is left: {:?}",
            s.fight.as_ref().map(|f| &f.status)
        );
        let at = s.pos(wolf);
        assert!(BeastLink::step(&mut s).is_empty());
        assert_eq!(
            s.pos(wolf),
            at,
            "a carcass does not run from the person beside it"
        );
    };
    let (mut s, wolf) = fight("wolf-mortal");
    s.actors
        .get_mut(&wolf)
        .unwrap()
        .sheet
        .wounds
        .push(Wound::new(
            WoundId(9),
            Some(BodyPart::Chest),
            WoundKind::Pierce,
            5,
            start(),
        ));
    falls(s, wolf);
    let (mut s, wolf) = fight("wolf-drowned");
    s.fight
        .as_mut()
        .unwrap()
        .status
        .entry(wolf)
        .or_default()
        .insert(FightStatus::Drowned);
    falls(s, wolf);
}

#[test]
fn a_panic_already_held_needs_no_save() {
    let mut s = scene("held-panic");
    let a = add_side(&mut s, 1, 2.0, 2.0, 1);
    let b = add_side(&mut s, 2, 18.0, 18.0, 2);
    s.env.as_mut().unwrap().lux = 0.0;
    for x in [a, b] {
        s.society.fear.insert(x, f64::NAN);
    }
    s.actors.get_mut(&a).unwrap().fear = FearState::Panic;
    s.actors.get_mut(&b).unwrap().fear = FearState::Shaken;
    assert!(open_fight(&mut s));
    run_moment(&mut s, &Moves::new());
    let f = s.fight.as_ref().unwrap();
    assert!(f.has_status(a, FightStatus::Panic), "no save calms a panic");
    // shaken may become panic or not: that is unknown, and he stays shaken
    assert!(!f.has_status(b, FightStatus::Panic));
    // neither save was made: both are told (DECISIONS 29)
    for x in [a, b] {
        assert!(
            s.diag
                .iter()
                .any(|d| d.code == "fight.morale.save" && d.subject.starts_with(&format!("{x}:"))),
            "{x}: {:?}",
            s.diag
        );
    }
}

/// Person 1 with a spear strikes person 2 from `gap_m` south of him in a scene that has percepts;
/// person 2 faces `facing_deg`. Was the target aware?
fn aware_of_spear(
    gap_m: f64,
    facing_deg: f64,
    prepare: impl FnOnce(&mut Scene, ActorId, ActorId),
) -> bool {
    let mut s = scene("notice");
    let a = add_side(&mut s, 1, 5.0, 5.0 - gap_m, 1);
    let b = add_side(&mut s, 2, 5.0, 5.0, 2);
    give(&mut s, 50, "spear", ItemKind::Weapon, 2.0, a);
    s.actors.get_mut(&b).unwrap().facing = we_core::units::Compass::new(facing_deg);
    assert!(open_fight(&mut s));
    prepare(&mut s, a, b);
    crate::registry::standard()
        .perceive(&mut s, &mut Percepts::new())
        .unwrap();
    run_moment(&mut s, &strike_at(a, b));
    let facts = strike_facts(&s, b);
    assert_eq!(facts.len(), 1, "{:?}", s.fight_facts);
    facts[0].aware
}

mod notice_fear_and_death;
