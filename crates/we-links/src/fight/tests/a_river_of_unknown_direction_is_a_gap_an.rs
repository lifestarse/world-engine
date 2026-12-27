use super::*;

#[test]
pub(in super::super) fn a_scene_fighter_notices_by_sight_or_touch_only() {
    let nothing = |_: &mut Scene, _: ActorId, _: ActorId| {};
    assert!(aware_of_spear(1.5, 180.0, nothing), "face to face");
    assert!(
        !aware_of_spear(1.5, 0.0, nothing),
        "out of the visual field, out of touch"
    );
    assert!(aware_of_spear(0.5, 0.0, nothing), "within touch");
    assert!(
        !aware_of_spear(1.5, 180.0, |s, _, b| s.actors.get_mut(&b).unwrap().asleep =
            true),
        "asleep"
    );
    // a shout behind the back is heard, and hearing alone is not enough
    assert!(!aware_of_spear(1.5, 0.0, |s, a, _| {
        s.perception.spoke.insert(a, Volume::Shout);
    }));
}

/// Persons 1 and 2, 1.5 m apart, after a perceive point; 2 turns his back on 1 or faces him.
pub(in super::super) fn seen_at_spear_length(
    away: bool,
    prepare: impl FnOnce(&mut Scene, ActorId),
) -> (Scene, ActorId, ActorId) {
    let mut s = scene("field");
    let a = add(&mut s, 1, 5.0, 3.5);
    let b = add(&mut s, 2, 5.0, 5.0);
    s.actors.get_mut(&b).unwrap().facing =
        we_core::units::Compass::new(if away { 0.0 } else { 180.0 });
    prepare(&mut s, b);
    crate::registry::standard()
        .perceive(&mut s, &mut Percepts::new())
        .unwrap();
    (s, a, b)
}

#[test]
pub(in super::super) fn a_beast_sees_all_round_and_a_person_does_not() {
    let (s, a, b) = seen_at_spear_length(true, |_, _| {});
    assert!(!notices(&s, b, a));
    let (s, a, b) = seen_at_spear_length(true, |s, b| {
        s.actors.get_mut(&b).unwrap().beast = Some(BeastInfo::default())
    });
    assert!(notices(&s, b, a));
}

#[test]
pub(in super::super) fn a_stale_percept_is_no_notice() {
    let (mut s, a, b) = seen_at_spear_length(false, |_, _| {});
    assert!(notices(&s, b, a));
    for x in s.perception.last.get_mut(&b).unwrap() {
        x.flags.push(PerceptFlag::Stale);
    }
    assert!(!notices(&s, b, a), "seen a moment ago, not now");
}

#[test]
pub(in super::super) fn a_wall_stops_touch() {
    let mut s = scene("wall-touch");
    let a = add(&mut s, 1, 4.75, 5.0);
    let b = add(&mut s, 2, 5.25, 5.0);
    assert!(notices(&s, a, b) && notices(&s, b, a), "within touch");
    // the wall of a room runs between them, its door far away
    s.perception.room = Some(we_perception::senses::rooms::Room {
        x0: 0.0,
        y0: 0.0,
        x1: 5.0,
        y1: 20.0,
    });
    assert!(
        crate::perception::barrier(&s, Xy::new(4.75, 5.0), Xy::new(5.25, 5.0))
            .is_some_and(|x| x.sight_blocked)
    );
    assert!(!notices(&s, a, b) && !notices(&s, b, a));
}

#[test]
pub(in super::super) fn a_hold_and_the_last_blow_are_felt_from_behind() {
    let hold = |s: &mut Scene, by: ActorId, of: ActorId| {
        s.fight.as_mut().unwrap().grabbed.insert(
            by,
            Grab {
                target: of,
                what: GrabWhat::Body,
                item: None,
            },
        );
    };
    assert!(aware_of_spear(1.5, 0.0, hold), "held by the attacker");
    // a blow is felt in the next moment, not for ever
    let struck_before = |moments: u32| {
        move |s: &mut Scene, a: ActorId, b: ActorId| {
            let kind = SceneEventKind::Fight {
                code: "hit".into(),
                forced: false,
                weapon: None,
                part: None,
                cause: None,
            };
            s.events
                .push(SceneEvent::new(kind, Some(a), s.moment).on(Target::Actor(b)));
            for _ in 0..moments {
                s.advance_clock();
            }
        }
    };
    assert!(aware_of_spear(1.5, 0.0, struck_before(1)));
    assert!(!aware_of_spear(1.5, 0.0, struck_before(2)));
}

#[test]
pub(in super::super) fn a_hold_is_felt_from_behind_before_the_scene_has_percepts() {
    // no perceive point has run, so the fight uses its own attention; the hold is touch all the same
    for held in [false, true] {
        let mut s = scene("held-no-percepts");
        let a = add_side(&mut s, 1, 5.0, 5.0, 1);
        let b = add_side(&mut s, 2, 5.5, 5.0, 2);
        s.actors.get_mut(&b).unwrap().facing =
            Xy::new(5.0, 5.0).bearing_to(Xy::new(5.5, 5.0)).unwrap();
        assert!(open_fight(&mut s));
        if held {
            s.fight.as_mut().unwrap().grabbed.insert(
                a,
                Grab {
                    target: b,
                    what: GrabWhat::Body,
                    item: None,
                },
            );
        }
        assert!(s.perception.last.is_empty());
        run_moment(&mut s, &strike_at(a, b));
        let facts = strike_facts(&s, b);
        assert_eq!(facts.len(), 1, "{:?}", s.fight_facts);
        assert_eq!(facts[0].aware, held);
    }
}

#[test]
pub(in super::super) fn the_fight_neither_sinks_nor_drowns_a_fighter_with_a_world_body() {
    let mut s = scene("world-breath");
    let a = add_side(&mut s, 1, 5.0, 5.0, 1);
    let b = add_side(&mut s, 2, 15.0, 15.0, 2);
    s.actors.get_mut(&a).unwrap().world_body = true;
    s.env.as_mut().unwrap().water = Some(water(2.5, 0.0, 0.0));
    assert!(open_fight(&mut s));
    for x in [a, b] {
        let k = ConditionKey::new(we_fight::ops::cond::FAINTED).unwrap();
        s.actors.get_mut(&x).unwrap().sheet.conditions.insert(
            k,
            SheetCondition {
                level: 1,
                until_s: None,
            },
        );
        s.fight
            .as_mut()
            .unwrap()
            .status
            .entry(x)
            .or_default()
            .insert(FightStatus::Fainted);
    }
    let mut rows: BTreeSet<(ActorId, String)> = BTreeSet::new();
    for _ in 0..100 {
        for ev in run_moment(&mut s, &Moves::new()) {
            if let (Some(who), SceneEventKind::Fight { code, .. }) = (ev.actor, &ev.kind) {
                rows.insert((who, code.clone()));
            }
        }
        s.advance_clock();
    }
    for code in ["under", "aspirated", "drowned"] {
        assert!(!rows.contains(&(a, code.to_string())), "{code}: {rows:?}");
        assert!(rows.contains(&(b, code.to_string())), "{code}: {rows:?}");
    }
    assert!(s.actors[&a].alive && !s.actors[&b].alive);
}

#[test]
pub(in super::super) fn a_fighter_with_a_world_body_does_not_bleed_to_death_in_the_fight() {
    let mut s = scene("world-blood");
    let a = add_side(&mut s, 1, 5.0, 5.0, 1);
    let b = add_side(&mut s, 2, 15.0, 15.0, 2);
    s.actors.get_mut(&a).unwrap().world_body = true;
    // 10 ml short of the loss nobody lives with; the open artery loses 60 ml in the moment
    for x in [a, b] {
        bleed(&mut s, x, 0.5, 0.01);
        s.actors
            .get_mut(&x)
            .unwrap()
            .sheet
            .wounds
            .push(open_artery());
    }
    open_fight(&mut s);
    let ev = run_moment(&mut s, &Moves::new());
    let died = |x: ActorId| {
        ev.iter().any(|e| {
            e.actor == Some(x)
                && matches!(&e.kind, SceneEventKind::Fight { code, .. } if code == "died")
        })
    };
    assert!(!died(a) && s.actors[&a].alive, "{ev:?}");
    assert!(died(b) && !s.actors[&b].alive, "{ev:?}");
}

#[test]
pub(in super::super) fn a_fighter_killed_outside_the_fight_is_dead_in_it() {
    let mut s = scene("hazard-death");
    let a = add_side(&mut s, 1, 2.0, 2.0, 1);
    add_side(&mut s, 2, 18.0, 18.0, 2);
    assert!(open_fight(&mut s));
    // heat that would kill a living body with this core in the next step
    let f = s.fight.as_mut().unwrap();
    f.env.body.air_c = Some(60.0);
    f.env.body.rh = Some(0.9);
    let x = s.actors.get_mut(&a).unwrap();
    x.sheet.body.core_c = Some(42.999);
    x.alive = false;
    FightLink.before_inputs(&mut s).unwrap();
    let ev = run_moment(&mut s, &Moves::new());
    let dying = |e: &SceneEvent| matches!(&e.kind, SceneEventKind::Fight { code, .. } if ["died", "fainted", "drowned"].contains(&code.as_str()));
    assert!(
        !ev.iter().any(|e| e.actor == Some(a) && dying(e)),
        "a corpse does not die again: {ev:?}"
    );
    assert_eq!(
        s.actors[&a].sheet.body.core_c,
        Some(42.999),
        "its body is not stepped"
    );
    let killed = with_cx(&s, |cx, st| we_fight::outcome::losses(cx, st).killed).unwrap();
    assert_eq!(killed, vec![a]);
}

#[test]
pub(in super::super) fn a_current_carries_a_fighter_where_the_water_flows_to() {
    // north, east, south, west: 1 m/s for a moment of 6 s, faster than he swims
    for (to_deg, dx, dy) in [
        (0.0, 0.0, 6.0),
        (90.0, 6.0, 0.0),
        (180.0, 0.0, -6.0),
        (270.0, -6.0, 0.0),
    ] {
        let mut s = scene("river");
        let a = add_side(&mut s, 1, 10.0, 10.0, 1);
        add_side(&mut s, 2, 16.0, 16.0, 2);
        s.env.as_mut().unwrap().water = Some(water(1.4, 1.0, to_deg));
        assert!(open_fight(&mut s));
        run_moment(&mut s, &Moves::new());
        let p = s.pos(a).unwrap();
        assert!(
            p.dist(Xy::new(10.0 + dx, 10.0 + dy)) < 1e-6,
            "flowing to {to_deg}: {p:?}"
        );
    }
}

#[test]
pub(in super::super) fn a_river_of_unknown_direction_is_a_gap_and_carries_nobody() {
    use we_environ::water::{water_at, Hydro, WaterCell};
    // midstream of a river 100 m wide, as the planet samples it
    let sample = we_planet::Sample {
        lat: 0.0,
        lon: 0.0,
        owner: 0,
        elev_m: 100.0,
        land: true,
        water: None,
        depth_m: None,
        lake_depth_m: None,
        river: true,
        river_id: 0,
        river_dist_km: Some(0.0),
        river_width_m: 100.0,
        t_mean_c: 15.0,
        precip_mm: 800.0,
        biome: we_planet::Biome::Taiga,
        ice: false,
        soil: we_planet::Soil {
            texture: we_planet::SoilTexture::Loam,
            depth_m: 1.0,
        },
        npp_g_m2_y: 500.0,
    };
    let river = |to_deg: Option<f64>| {
        let h = Hydro {
            flow_to_deg: to_deg,
            ..Hydro::from_sample(&sample)
        };
        water_at(
            &WaterCell::default(),
            &h,
            None,
            1.7,
            we_contracts::env::SWIM_DEPTH_FRAC,
            &we_planet::ChannelLaw::earth(),
        )
        .unwrap()
    };
    assert_eq!(
        Hydro::from_sample(&sample).flow_to_deg,
        None,
        "the sample has no direction"
    );
    for to_deg in [None, Some(90.0)] {
        let mut s = scene("planet-river");
        let a = add_side(&mut s, 1, 5.0, 10.0, 1);
        add_side(&mut s, 2, 16.0, 16.0, 2);
        let w = river(to_deg);
        assert!(w.flow_ms > 0.4, "faster than an unskilled swimmer: {w:?}");
        s.env.as_mut().unwrap().water = Some(w);
        assert!(open_fight(&mut s));
        let forced = with_cx(&s, |cx, st| we_fight::forced::forced_for(cx, st, a, None)).unwrap();
        assert_eq!(
            forced.gap().map(|g| g.code.as_str()),
            to_deg.is_none().then_some("fight.water.flow_to")
        );
        run_moment(&mut s, &Moves::new());
        assert_eq!(
            s.has_gap_for("fight.water.flow_to", a),
            to_deg.is_none(),
            "{:?}",
            s.diag
        );
        let p = s.pos(a).unwrap();
        assert_eq!(
            p.dist(Xy::new(5.0, 10.0)) > 1e-6,
            to_deg.is_some(),
            "flowing to {to_deg:?}: {p:?}"
        );
        assert!(
            (p.y - 10.0).abs() < 1e-6,
            "nothing carries him north: {p:?}"
        );
    }
}

#[test]
pub(in super::super) fn being_swept_away_frightens_the_one_in_the_water() {
    // (the facts of a sweep, the fear events) of the person in the water
    let swept = |key: &str, flow_ms: f64| {
        let mut s = scene(key);
        let a = add_side(&mut s, 1, 5.0, 10.0, 1);
        add_side(&mut s, 2, 15.0, 15.0, 2);
        s.env.as_mut().unwrap().water = Some(water(1.4, flow_ms, 180.0));
        assert!(open_fight(&mut s));
        run_moment(&mut s, &Moves::new());
        let facts: Vec<RawFightFact> = s
            .fight_facts
            .iter()
            .filter(|f| f.code == "swept" && f.actor == Some(a))
            .cloned()
            .collect();
        let fear = crate::body::fear_step(&mut s)
            .iter()
            .filter(|e| e.actor == Some(a))
            .count();
        (a, facts, fear)
    };
    let mut afraid = 0;
    for n in 0..30 {
        let (a, facts, fear) = swept(&format!("swept-{n}"), 1.5);
        assert_eq!(facts.len(), 1);
        assert_eq!((facts[0].target, facts[0].depth_m), (Some(a), Some(1.4)));
        assert!(
            facts[0].flow_ms.is_some_and(|v| (v - 1.5).abs() < 1e-9),
            "{:?}",
            facts[0]
        );
        afraid += fear;
        let (_, facts, fear) = swept(&format!("still-{n}"), 0.0);
        assert!(
            facts.is_empty() && fear == 0,
            "still water sweeps nobody away"
        );
    }
    assert!(afraid > 0);
}

/// What the default rules choose for a helper with a bandage and a tourniquet beside a fainted ally with
/// this one wound, no enemy near.
pub(in super::super) fn helper_choice(part: BodyPart, tourniquet_s: Option<f64>) -> MoveKey {
    let mut s = scene("helper-choice");
    let helper = add_side(&mut s, 1, 10.0, 10.0, 1);
    let ally = add_side(&mut s, 2, 10.5, 10.0, 1);
    add_side(&mut s, 3, 2.0, 2.0, 2);
    let sheet = &mut s.actors.get_mut(&ally).unwrap().sheet;
    sheet.conditions.insert(
        ConditionKey::new(cond::FAINTED).unwrap(),
        SheetCondition {
            level: 1,
            until_s: None,
        },
    );
    let mut w = Wound::new(WoundId(1), Some(part), WoundKind::Cut, 2, start());
    // the world's body keeps the rate of a wound under a tourniquet
    w.bleed_ml_min = 30.0;
    w.tourniquet_s = tourniquet_s;
    sheet.wounds.push(w);
    for (n, spec) in [(50, "bandage"), (51, "tourniquet")] {
        let mut it = crate::scene::SceneItem::new(ItemId(n), spec, ItemKind::Misc, 0.1);
        it.holder = Some(helper);
        s.items.insert(ItemId(n), it);
    }
    assert!(open_fight(&mut s));
    let offered = options_of(&s, helper);
    for key in ["bandage", "tourniquet"] {
        assert!(
            offered
                .iter()
                .any(|o| o.key.key() == key && o.target == Some(TargetRef::Actor(ally))),
            "{key} is an option"
        );
    }
    default_moves(&mut s).remove(&helper).expect("a move").key
}

#[test]
pub(in super::super) fn a_default_helper_chooses_only_an_aid_that_has_a_wound_to_treat() {
    assert_eq!(
        helper_choice(BodyPart::LeftArm, None).as_str(),
        "tourniquet"
    );
    assert_eq!(
        helper_choice(BodyPart::Chest, None).as_str(),
        "bandage",
        "no tourniquet for a chest"
    );
    let tied = helper_choice(BodyPart::LeftArm, Some(120.0));
    assert!(
        !["bandage", "tourniquet"].contains(&tied.as_str()),
        "nothing is left to treat: {tied:?}"
    );
}

#[test]
pub(in super::super) fn a_fainted_beast_notices_nobody() {
    // a beast has no world body: only the fight and the sheet tell that it is out
    let beast = |s: &mut Scene, b: ActorId| {
        s.actors.get_mut(&b).unwrap().beast = Some(BeastInfo::default())
    };
    let by_status = |s: &mut Scene, b: ActorId| {
        s.fight
            .as_mut()
            .unwrap()
            .status
            .entry(b)
            .or_default()
            .insert(FightStatus::Fainted);
    };
    assert!(
        aware_of_spear(1.5, 180.0, |s, _, b| beast(s, b)),
        "awake, face to face"
    );
    assert!(!aware_of_spear(1.5, 180.0, |s, _, b| {
        beast(s, b);
        by_status(s, b);
    }));
    assert!(!aware_of_spear(1.5, 180.0, |s, _, b| {
        beast(s, b);
        s.actors.get_mut(&b).unwrap().sheet.conditions.insert(
            ConditionKey::new(cond::FAINTED).unwrap(),
            SheetCondition {
                level: 1,
                until_s: None,
            },
        );
    }));
    assert!(
        !aware_of_spear(0.5, 180.0, |s, a, b| {
            beast(s, b);
            by_status(s, b);
            s.fight.as_mut().unwrap().grabbed.insert(
                a,
                Grab {
                    target: b,
                    what: GrabWhat::Body,
                    item: None,
                },
            );
        }),
        "nor does it feel a grip"
    );
}

/// A fight in the dark (a morale event for everybody) with a fear shift that is no number for
/// fighters 1..=3, so that their saves are refused: 1 holds a panic, 2 holds no fear, 3 is shaken.
pub(in super::super) fn unmade_saves() -> (Scene, [ActorId; 3]) {
    let mut s = scene("morale_unmade");
    if let Some(e) = s.env.as_mut() {
        e.lux = 0.0;
    }
    let ids = [
        add_side(&mut s, 1, 4.0, 5.0, 1),
        add_side(&mut s, 2, 4.0, 9.0, 1),
        add_side(&mut s, 3, 16.0, 5.0, 2),
    ];
    for (a, fear) in ids
        .iter()
        .zip([FearState::Panic, FearState::Steady, FearState::Shaken])
    {
        s.actor_mut(*a).unwrap().fear = fear;
        s.society.fear.insert(*a, f64::NAN);
    }
    assert!(open_fight(&mut s));
    (s, ids)
}

/// Review pass 2 (DECISIONS 29): a fear save of a fight that cannot be made is a row of
/// `Scene.diag` for each actor, and the fear the actor holds stays in force.
#[test]
pub(in super::super) fn an_unmade_fight_fear_save_is_noted_and_keeps_the_held_fear() {
    let (mut s, [panicked, steady, shaken]) = unmade_saves();
    let events = run_moment(&mut s, &Moves::new());
    let rows: Vec<&str> = s
        .diag
        .iter()
        .filter(|d| d.link == LinkId::Fight && d.code == "fight.morale.save")
        .map(|d| d.subject.as_str())
        .collect();
    assert_eq!(rows.len(), 3, "{:?}", s.diag);
    for a in [panicked, steady, shaken] {
        assert_eq!(
            rows.iter()
                .filter(|r| r.starts_with(&format!("{a}:")))
                .count(),
            1,
            "{a}: {rows:?}"
        );
    }
    let fears = |a: ActorId| -> Vec<(&str, bool)> {
        events
            .iter()
            .filter(|e| e.actor == Some(a))
            .filter_map(|e| match &e.kind {
                SceneEventKind::Fight { code, forced, .. }
                    if ["panic", "shaken", "steady"].contains(&code.as_str()) =>
                {
                    Some((code.as_str(), *forced))
                }
                _ => None,
            })
            .collect()
    };
    assert_eq!(fears(panicked), vec![("panic", true)]);
    assert_eq!(fears(steady), vec![]);
    assert_eq!(fears(shaken), vec![("shaken", false)]);
    assert!(s
        .fight
        .as_ref()
        .unwrap()
        .has_status(panicked, FightStatus::Panic));
}

/// The same for a sheet that gives no body (mass 0): the gap is that of the sheet, and a held
/// panic still makes the actor flee.
#[test]
pub(in super::super) fn a_fighter_without_a_body_leaves_the_sheet_gap_and_keeps_its_panic() {
    let mut s = scene("morale_no_body");
    if let Some(e) = s.env.as_mut() {
        e.lux = 0.0;
    }
    let ids = [
        add_side(&mut s, 1, 4.0, 5.0, 1),
        add_side(&mut s, 2, 16.0, 5.0, 2),
    ];
    for (a, fear) in ids.iter().zip([FearState::Panic, FearState::Steady]) {
        let x = s.actor_mut(*a).unwrap();
        x.sheet.mass_kg = 0.0;
        x.fear = fear;
    }
    assert!(open_fight(&mut s));
    run_moment(&mut s, &Moves::new());
    assert!(s.has_gap("fight.morale.sheet"), "{:?}", s.diag);
    for a in ids {
        let who = format!("{a}:");
        assert!(
            s.diag
                .iter()
                .any(|d| d.code == "fight.morale.sheet" && d.subject.starts_with(&who)),
            "{a}: {:?}",
            s.diag
        );
    }
    let f = s.fight.as_ref().unwrap();
    assert!(f.has_status(ids[0], FightStatus::Panic));
    assert!(
        f.forced
            .get(&ids[0])
            .is_some_and(|m| m.cause == ForcedCause::Panic),
        "{:?}",
        f.forced
    );
    assert!(!f.has_status(ids[1], FightStatus::Panic));
}

/// The same for a creature, whose check is the kernel rule: two enemies against one give it a
/// fear to save against, and a sheet without a body refuses the save. The port is asked directly
/// for the subject of the gap, because the forced phase of the moment notes the same code about
/// the same actor (its vital status needs the body too).
#[test]
pub(in super::super) fn a_creature_without_a_body_names_itself_in_the_gap_and_keeps_its_panic() {
    for held in [FearState::Panic, FearState::Steady] {
        let mut s = scene("morale_beast_no_body");
        add_side(&mut s, 1, 4.0, 5.0, 1);
        add_side(&mut s, 2, 4.0, 9.0, 1);
        let beast = ActorId::Creature(we_core::id::CreatureId(3));
        let mut a = crate::scene::SceneActor::person(beast, Xy::new(16.0, 5.0));
        a.beast = Some(crate::scene::BeastInfo::default());
        a.hands = vec![];
        a.side = Some(SideId(2));
        a.sheet.mass_kg = 0.0;
        a.fear = held;
        s.actors.insert(beast, a);
        assert!(open_fight(&mut s));

        let ports = ScenePorts::of(&s);
        let answer = ports.morale(
            s.fight.as_ref().unwrap(),
            beast,
            &[],
            Stream::root(WorldSeed(1)),
        );
        let kept = ports.gaps.take();
        let gap = if held == FearState::Panic {
            assert_eq!(kept.len(), 1, "{kept:?}");
            kept.first()
        } else {
            assert!(kept.is_empty(), "{kept:?}");
            answer.gap()
        };
        let gap = gap.unwrap_or_else(|| panic!("{held:?}: no gap in {answer:?}"));
        assert!(gap.code.as_str().starts_with("checks."), "{gap:?}");
        assert_eq!(gap.subject, Some(beast.to_string()), "{gap:?}");

        run_moment(&mut s, &Moves::new());
        assert!(
            s.diag.iter().any(|d| d.link == LinkId::Fight
                && d.code == gap.code.as_str()
                && d.subject == beast.to_string()),
            "{:?}",
            s.diag
        );
        let f = s.fight.as_ref().unwrap();
        assert_eq!(
            f.has_status(beast, FightStatus::Panic),
            held == FearState::Panic,
            "{held:?}: {:?}",
            f.status
        );
        assert_eq!(
            f.forced
                .get(&beast)
                .is_some_and(|m| m.cause == ForcedCause::Panic),
            held == FearState::Panic,
            "{held:?}: {:?}",
            f.forced
        );
    }
}

/// A check that was not made does not calm a panic of the fight down to the weaker held fear.
#[test]
pub(in super::super) fn an_unmade_fear_save_leaves_a_panic_of_the_fight() {
    let (mut s, [_, _, shaken]) = unmade_saves();
    s.fight
        .as_mut()
        .unwrap()
        .status
        .entry(shaken)
        .or_default()
        .insert(FightStatus::Panic);
    let answer = ScenePorts::of(&s).morale(
        s.fight.as_ref().unwrap(),
        shaken,
        &[],
        Stream::root(WorldSeed(1)),
    );
    assert_eq!(
        answer.gap().map(|g| g.code.as_str()),
        Some("fight.morale.save")
    );
}

/// Who died in the events of a moment, and of what.
pub(in super::super) fn deaths(events: &[SceneEvent]) -> Vec<(Option<ActorId>, DeathCause)> {
    events
        .iter()
        .filter_map(|e| match &e.kind {
            SceneEventKind::Death { cause } => Some((e.actor, cause.clone())),
            _ => None,
        })
        .collect()
}

/// Review pass 4: a choke held longer than a body bears kills, and the scene is told of what.
#[test]
pub(in super::super) fn a_choke_that_kills_is_a_death_with_its_cause() {
    use we_fight::{kernel::CHOKE_DEATH_S, MoveKind};
    let mut s = scene("choke_death");
    s.step_s = CHOKE_DEATH_S + 60.0;
    let holder = add_side(&mut s, 1, 5.0, 5.0, 1);
    let held = add_side(&mut s, 2, 5.5, 5.0, 2);
    for k in [cond::GRABBED, cond::PRONE, cond::FAINTED] {
        s.actor_mut(held).unwrap().sheet.conditions.insert(
            ConditionKey::new(k).unwrap(),
            SheetCondition {
                level: 1,
                until_s: None,
            },
        );
    }
    assert!(open_fight(&mut s));
    s.fight.as_mut().unwrap().grabbed.insert(
        holder,
        Grab {
            target: held,
            what: GrabWhat::Body,
            item: None,
        },
    );
    let mut m = Moves::new();
    let keep = MoveKind::Keep.move_key().as_str().to_string();
    m.insert(
        holder,
        crate::scene::MoveRec {
            fight: Some(keep),
            target: Target::Actor(held),
            ..Default::default()
        },
    );
    let ev = run_moment(&mut s, &m);
    assert_eq!(
        deaths(&ev),
        vec![(Some(held), DeathCause::Other("asphyxia".to_string()))],
        "{ev:?}"
    );
    assert!(!s.actors[&held].alive);
}

/// A fighter whose core falls below the line of death by cold dies of what the body model calls
/// it (`we_body::DeathCause::Hypothermia`), not of the name of the fight phase that noticed it.
#[test]
pub(in super::super) fn a_death_by_cold_in_a_fight_is_hypothermia() {
    use we_fight::kernel::DEATH_CORE_C;
    let mut s = scene("cold_death");
    s.step_s = 3600.0;
    add_side(&mut s, 1, 5.0, 5.0, 1);
    let cold = add_side(&mut s, 2, 15.0, 5.0, 2);
    s.actor_mut(cold).unwrap().sheet.body.core_c = Some(DEATH_CORE_C + 0.5);
    assert!(open_fight(&mut s));
    // `open_fight` leaves the air of the fight's body env unset, so the test sets it
    s.fight.as_mut().unwrap().env.body.air_c = Some(-30.0);
    let ev = run_moment(&mut s, &Moves::new());
    assert_eq!(
        deaths(&ev),
        vec![(Some(cold), DeathCause::Other("hypothermia".to_string()))],
        "{ev:?}"
    );
    assert!(!s.actors[&cold].alive);
}

/// Every gap event of a fight moment is noted: about what it names, else about its actor, else
/// about the scene; other events are not.
#[test]
pub(in super::super) fn gap_events_of_a_fight_become_diag_rows() {
    let mut s = scene("fight_gaps");
    let event = |code: &str, actor: Option<ActorId>, data: serde_json::Value| FightEvent {
        code: we_contracts::actions::CodeKey::new(code).unwrap(),
        actor,
        target: None,
        forced: false,
        part: None,
        sound: None,
        moment: 0,
        data: SimpleValue::new(data).unwrap(),
    };
    let who = pid(1);
    let events = [
        event(
            "gap",
            Some(who),
            serde_json::json!({"what": "fight.edge.drop_m", "about": "zone 4"}),
        ),
        event(
            "gap",
            Some(who),
            serde_json::json!({"what": "fight.position", "about": null}),
        ),
        event(
            "gap",
            None,
            serde_json::json!({"what": "fight.no_sheet", "about": null}),
        ),
        event("hit", Some(who), serde_json::json!({"what": "not a gap"})),
    ];
    note_fight_gaps(&mut s, &events);
    assert!(s.has_gap_for("fight.edge.drop_m", "zone 4"), "{:?}", s.diag);
    assert!(s.has_gap_for("fight.position", who), "{:?}", s.diag);
    assert!(
        s.has_gap_for("fight.no_sheet", "fight_gaps"),
        "{:?}",
        s.diag
    );
    assert_eq!(s.diag.len(), 3, "{:?}", s.diag);
}
