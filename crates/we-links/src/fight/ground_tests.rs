//! Tests of how ground, water, currents, light, armour and wounds change a fighter's movement, and of gaps for unknown ground.

use super::*;
use crate::fixtures::{add_side, give, room, scene};
use we_core::scale::BodyPart;

const MODES: [MoveMode; 3] = [MoveMode::Walk, MoveMode::Run, MoveMode::Sprint];

/// Two enemies 15 m apart on level dry ground in daylight.
fn field() -> (Scene, ActorId) {
    let mut s = scene("fight-speed");
    let a = add_side(&mut s, 1, 2.0, 10.0, 1);
    add_side(&mut s, 2, 17.0, 10.0, 2);
    (s, a)
}
fn speeds(s: &Scene, a: ActorId) -> [f64; 3] {
    let p = ScenePorts::of(s);
    MODES.map(|m| {
        p.move_speed_m_s(&s.actors[&a].sheet, m)
            .value()
            .expect("a known speed")
    })
}
fn budgets(s: &Scene, a: ActorId) -> [f64; 3] {
    with_cx(s, |cx, st| {
        MODES.map(|m| {
            we_fight::turns::move_budget(cx, st, &mut we_fight::turns::Budgets::new(), a, m)
                .value()
                .expect("a known budget")
        })
    })
    .expect("a fight")
}

#[test]
fn ground_light_and_armour_slow_a_fighter() {
    let (mut flat, a) = field();
    assert!(open_fight(&mut flat));
    let (v0, m0) = (speeds(&flat, a), budgets(&flat, a));
    assert!(0.0 < v0[0] && v0[0] < v0[1] && v0[1] < v0[2], "{v0:?}");

    let slower = |what: &str, change: &dyn Fn(&mut Scene)| {
        let (mut s, a) = field();
        change(&mut s);
        assert!(open_fight(&mut s));
        let (v, m) = (speeds(&s, a), budgets(&s, a));
        for (i, mode) in MODES.iter().enumerate() {
            assert!(
                v[i] > 0.0 && v[i] < v0[i],
                "{what}, {mode}: {} m/s, level dry ground {}",
                v[i],
                v0[i]
            );
            assert!(
                m[i] > 0.0 && m[i] < m0[i],
                "{what}, {mode}: {} m, level dry ground {}",
                m[i],
                m0[i]
            );
        }
    };
    slower("a 20 degree slope", &|s| {
        s.env.as_mut().unwrap().ground.slope_deg = 20.0
    });
    for surface in [
        Surface::Mud,
        Surface::Snow,
        Surface::Ice,
        Surface::ShallowWater,
    ] {
        slower(surface.key(), &move |s| {
            s.env.as_mut().unwrap().ground.surface = surface
        });
    }
    slower("darkness", &|s| s.env.as_mut().unwrap().lux = 0.1);
    slower("25 kg of worn mail", &|s| {
        let a = crate::fixtures::pid(1);
        let i = give(s, 50, "mail", ItemKind::Armor, 25.0, a);
        s.items.get_mut(&i).unwrap().worn = true;
    });
}

/// Water of this depth over the whole arena, on a riverbed (depth 0 = the bed alone).
fn flood(s: &mut Scene, depth_m: f64) {
    let e = s.env.as_mut().unwrap();
    e.ground.surface = Surface::ShallowWater;
    e.water = Some(we_contracts::env::WaterAt {
        depth_m,
        flow_ms: 0.0,
        flow_to: Some(we_core::units::Compass::new(0.0)),
        temp_c: Some(15.0),
        temp_gap: None,
        temp_hours_needed: None,
        bottom: PropKey::new("sand").unwrap(),
        kind: PropKey::new("lake").unwrap(),
        wade: we_contracts::env::wade_level(depth_m, 1.71, we_contracts::env::SWIM_DEPTH_FRAC)
            .unwrap(),
        lake_depth_m: None,
        temp_window_full: true,
    });
}

#[test]
fn standing_water_is_waded_and_deep_water_is_swum() {
    let at = |depth_m: f64| {
        let (mut s, a) = field();
        flood(&mut s, depth_m);
        assert!(open_fight(&mut s));
        (s, a)
    };
    let (bed, a) = at(0.0);
    let (v0, m0) = (speeds(&bed, a), budgets(&bed, a));
    let (wade, _) = at(0.8);
    let (v, m) = (speeds(&wade, a), budgets(&wade, a));
    for (i, mode) in MODES.iter().enumerate() {
        assert!(
            v[i] > 0.0 && v[i] < v0[i],
            "{mode}: {} m/s in 0.8 m of water, {} on the bed",
            v[i],
            v0[i]
        );
        assert!(
            m[i] > 0.0 && m[i] < m0[i],
            "{mode}: {} m in 0.8 m of water, {} on the bed",
            m[i],
            m0[i]
        );
    }
    // the depth is no part of the fight's body env: it would start the kernel's thermal model
    assert_eq!(wade.fight.as_ref().unwrap().env.body.depth_m, None);

    // no footing at 2 m: every gait is the swim of the body, whatever the athletics or the wounds of the
    // sheet say (the wounds are in `swim_ms` already)
    let (mut deep, _) = at(2.0);
    for athletics in [0u8, 60] {
        let x = deep.actors.get_mut(&a).unwrap();
        x.sheet.skills.insert(SkillId::ATHLETICS, athletics);
        x.sheet.wounds = vec![Wound::new(
            WoundId(7),
            Some(BodyPart::LeftLeg),
            WoundKind::Cut,
            3,
            we_core::time::Instant::at_minute(0),
        )];
        for swim in [0.0, 0.2, 1.6] {
            deep.actors.get_mut(&a).unwrap().swim_ms = Some(swim);
            assert_eq!(speeds(&deep, a), [swim; 3], "athletics {athletics}");
        }
    }
    // an unknown swim is told, not made up
    deep.actors.get_mut(&a).unwrap().swim_ms = None;
    let p = ScenePorts::of(&deep);
    for mode in MODES {
        assert_eq!(
            p.move_speed_m_s(&deep.actors[&a].sheet, mode).gap(),
            Some(&we_core::gap::Gap::new("fight.swim_speed"))
        );
    }
}

#[test]
fn a_current_sweeps_who_swims_slower_than_it() {
    let (mut s, a) = field();
    // good athletics do not hold a poor or lame swimmer
    s.actors
        .get_mut(&a)
        .unwrap()
        .sheet
        .skills
        .insert(SkillId::ATHLETICS, 60);
    let swept = Some(ForcedCause::Swept);
    for (depth_m, flow_ms, swim, cause) in [
        // no footing: the swim against the current
        (2.0, 0.5, Some(0.0), swept),
        (2.0, 0.5, Some(0.2), swept),
        (2.0, 0.5, Some(1.0), None),
        // on his feet: who cannot swim stands, and nobody asks how he swims
        (0.15, 0.1, Some(0.0), None),
        (0.2, 0.1, Some(0.0), None),
        (0.2, 0.1, None, None),
        (1.0, 0.5, Some(0.0), None),
        // waist-deep and fast: the feet do not hold, so again the swim decides
        (1.0, 1.5, Some(0.0), swept),
        (1.0, 1.5, Some(1.6), None),
    ] {
        flood(&mut s, depth_m);
        s.env.as_mut().unwrap().water.as_mut().unwrap().flow_ms = flow_ms;
        s.actors.get_mut(&a).unwrap().swim_ms = swim;
        assert!(open_fight(&mut s));
        let forced = with_cx(&s, |cx, st| we_fight::forced::forced_for(cx, st, a, None))
            .expect("a fight")
            .value()
            .expect("a known answer");
        assert_eq!(
            forced.map(|f| f.cause),
            cause,
            "a swim of {swim:?} m/s in {depth_m} m of water at {flow_ms} m/s"
        );
    }
}

#[test]
fn a_current_carries_the_way_it_flows() {
    // compass: 0 = north (+y), 90 = east (+x)
    for (flow_to, way) in [(0.0, (0.0, 1.0)), (90.0, (1.0, 0.0)), (180.0, (0.0, -1.0))] {
        let (mut s, a) = field();
        flood(&mut s, 2.0);
        let w = s.env.as_mut().unwrap().water.as_mut().unwrap();
        w.flow_ms = 0.5;
        w.flow_to = Some(we_core::units::Compass::new(flow_to));
        s.actors.get_mut(&a).unwrap().swim_ms = Some(0.0);
        assert!(open_fight(&mut s));
        let from = s.pos(a).unwrap();
        run_moment(&mut s, &Moves::new());
        let to = s.pos(a).unwrap();
        let m = 0.5 * s.step_s;
        assert!(
            (to.x - from.x - way.0 * m).abs() < 1e-9 && (to.y - from.y - way.1 * m).abs() < 1e-9,
            "a current to {flow_to}: {from:?} to {to:?}"
        );
    }
}

#[test]
fn the_ground_of_the_moment_moves_the_open_fight() {
    let (mut s, a) = field();
    assert!(open_fight(&mut s));
    let dry = speeds(&s, a);
    let e = s.env.as_mut().unwrap();
    e.ground.slope_deg = 20.0;
    e.ground.surface = Surface::Mud;
    FightLink.before_inputs(&mut s).unwrap();
    let hill = speeds(&s, a);
    for (i, mode) in MODES.iter().enumerate() {
        assert!(
            hill[i] > 0.0 && hill[i] < dry[i],
            "{mode}: {} m/s up the mud, {} before",
            hill[i],
            dry[i]
        );
    }
    // the env of the fight itself is what they move on
    s.fight.as_mut().unwrap().env.body.surface = Some(Surface::Ice);
    assert_ne!(speeds(&s, a), hill);
    // the ground is no longer known: level dry earth, as the gap says
    s.env = None;
    FightLink.before_inputs(&mut s).unwrap();
    assert!(s.has_gap("fight.no_ground"));
    assert_eq!(speeds(&s, a), dry);
}

/// A cut on the left leg of the sheet.
fn leg_cut(severity: u8) -> Wound {
    Wound::new(
        WoundId(7),
        Some(BodyPart::LeftLeg),
        WoundKind::Cut,
        severity,
        we_core::time::Instant::at_minute(0),
    )
}

#[test]
fn a_fighter_moves_on_the_legs_and_the_breath_of_his_body() {
    let (mut s, a) = field();
    let mut with = |speed_cap: f64, effort_speed: f64, wounds: Vec<Wound>| {
        let x = s.actors.get_mut(&a).unwrap();
        x.mover = Some(MoverView {
            speed_cap,
            effort_speed,
            ..MoverView::light(30.0, 1.71, 70.0)
        });
        x.sheet.wounds = wounds;
        speeds(&s, a)
    };
    let well = with(1.0, 1.0, vec![]);
    assert!(well.iter().all(|v| *v > 0.0), "{well:?}");
    let factor = we_checks::actor::WOUND_FACTOR[3];
    for (what, got, share) in [
        ("spent effort", with(1.0, 0.5, vec![]), 0.5),
        (
            "hunger or an old wound, unknown to the sheet",
            with(0.5, 1.0, vec![]),
            0.5,
        ),
        (
            "a wound of this moment, unknown to the body",
            with(1.0, 1.0, vec![leg_cut(3)]),
            factor,
        ),
        (
            "a wound both know counts once",
            with(factor, 1.0, vec![leg_cut(3)]),
            factor,
        ),
        ("legs that carry nobody", with(0.0, 1.0, vec![]), 0.0),
    ] {
        for (i, mode) in MODES.iter().enumerate() {
            assert!(
                (got[i] - share * well[i]).abs() < 1e-9,
                "{what}, {mode}: {} of {}",
                got[i],
                well[i]
            );
        }
    }
}

#[test]
fn a_wound_of_the_moment_slows_a_spent_and_lame_body_further() {
    use we_checks::actor::WOUND_FACTOR;
    let (mut s, a) = field();
    let x = s.actors.get_mut(&a).unwrap();
    x.mover = Some(MoverView {
        speed_cap: 0.5 * WOUND_FACTOR[2],
        effort_speed: 0.6,
        ..MoverView::light(30.0, 1.71, 70.0)
    });
    x.sheet.wounds = vec![leg_cut(2)];
    let ports = ScenePorts::of(&s);
    let speed =
        |x: &ActorSheet| MODES.map(|m| ports.move_speed_m_s(x, m).value().expect("a known speed"));
    let mut sheet = s.actors[&a].sheet.clone();
    let before = speed(&sheet);
    assert!(before.iter().all(|v| *v > 0.0), "{before:?}");
    // the resolver asks again with the sheet it has just wounded
    sheet.wounds.push(Wound {
        id: WoundId(8),
        ..leg_cut(3)
    });
    for (i, v) in speed(&sheet).into_iter().enumerate() {
        assert!(
            (v - WOUND_FACTOR[3] * before[i]).abs() < 1e-9,
            "{}: {v} of {}",
            MODES[i],
            before[i]
        );
    }
    sheet.conditions.insert(
        ConditionKey::new("grabbed").unwrap(),
        SheetCondition {
            level: 1,
            until_s: None,
        },
    );
    assert_eq!(speed(&sheet), [0.0; 3], "held: no step");
}

#[test]
fn a_leg_under_a_tourniquet_carries_nobody_and_a_healed_one_runs() {
    for mover in [None, Some(MoverView::light(30.0, 1.71, 70.0))] {
        let (mut s, a) = field();
        s.actors.get_mut(&a).unwrap().mover = mover;
        let well = speeds(&s, a);
        let mut with = |w: Wound| {
            s.actors.get_mut(&a).unwrap().sheet.wounds = vec![w];
            speeds(&s, a)
        };
        let cut = with(leg_cut(2));
        assert!(
            (0..3).all(|i| cut[i] > 0.0 && cut[i] < well[i]),
            "{cut:?} vs {well:?}"
        );
        assert_eq!(
            with(Wound {
                tourniquet_s: Some(0.0),
                ..leg_cut(2)
            }),
            [0.0; 3],
            "as put on by the aid of the fight"
        );
        let healed = with(Wound {
            healed: 1.0,
            ..leg_cut(2)
        });
        assert!(
            (0..3).all(|i| (healed[i] - well[i]).abs() < 1e-9),
            "{healed:?} vs {well:?}"
        );
    }
}

#[test]
fn a_fight_without_an_env_names_the_unknown_ground() {
    let (mut s, _) = field();
    assert!(open_fight(&mut s));
    assert!(!s.has_gap("fight.no_ground") && !s.has_gap("fight.no_lux"));
    s.env = None;
    FightLink.before_inputs(&mut s).unwrap();
    assert!(
        s.has_gap("fight.no_ground") && s.has_gap("fight.no_lux"),
        "{:?}",
        s.diag
    );
    // the floor of a room is level: only its light is unknown
    let mut r = room("fight-no-env");
    add_side(&mut r, 1, 2.0, 2.0, 1);
    add_side(&mut r, 2, 4.0, 2.0, 2);
    r.env = None;
    assert!(open_fight(&mut r));
    assert!(
        r.has_gap("fight.no_lux") && !r.has_gap("fight.no_ground"),
        "{:?}",
        r.diag
    );
}

#[test]
fn a_ford_slows_only_who_stands_in_it() {
    use we_contracts::arena::{Rect, Zone};
    let (mut s, a) = field();
    let b = crate::fixtures::pid(2);
    let (a0, b0) = (speeds(&s, a), speeds(&s, b));
    // b stands 5 m off the ford, inside the disc around it
    s.space.water.push(Zone {
        id: ZoneId(1),
        kind: ZoneKind::Ford,
        rect: Some(Rect::new(0.0, 0.0, 12.0, 20.0)),
        polygon: vec![],
        crossing_m: 0.0,
        depth_m: 0.8,
        beyond: None,
    });
    let (a1, b1) = (speeds(&s, a), speeds(&s, b));
    assert_eq!(b1, b0, "on the bank");
    // the options, the body step and the forced moves see the same water as the speed
    assert!(open_fight(&mut s));
    let wet = |who: ActorId| {
        with_cx(&s, |cx, st| {
            we_fight::options::in_water(cx, st, who).map(|w| w.depth_m)
        })
        .expect("a fight")
    };
    assert_eq!((wet(a), wet(b)), (Some(0.8), None));
    for (i, mode) in MODES.iter().enumerate() {
        assert!(
            a1[i] > 0.0 && a1[i] < a0[i],
            "{mode}: {} m/s in the ford, {} on dry ground",
            a1[i],
            a0[i]
        );
    }
    // and so does morale: by daylight, with nothing else going on, only the water frightens
    let mut ports = ScenePorts::of(&s);
    let st = s.fight.clone().expect("a fight");
    assert_eq!(
        ports.morale_events(&st, a, &st.bodies[&a], &[]),
        vec![MoraleEventKind::Water]
    );
    assert_eq!(
        ports.morale_events(&st, b, &st.bodies[&b], &[]),
        Vec::<MoraleEventKind>::new()
    );
    ports.shift = BTreeMap::from([(a, 100.0), (b, 100.0)]);
    let afraid = |who: ActorId| {
        (0..20u64).any(|i| {
            let rng = Stream::root(we_core::id::WorldSeed(i));
            ports
                .morale(&st, who, &[], rng)
                .value()
                .expect("a known effect")
                .effect
                != FearState::Steady
        })
    };
    assert_eq!(
        (afraid(a), afraid(b)),
        (true, false),
        "no event, no fear check"
    );
}

#[test]
fn a_floor_is_easier_than_dry_earth() {
    let (out, a) = field();
    let mut inside = room("fight-floor");
    let b = add_side(&mut inside, 1, 2.0, 2.0, 1);
    let (vo, vi) = (speeds(&out, a), speeds(&inside, b));
    for (i, mode) in MODES.iter().enumerate() {
        assert!(vi[i] > vo[i], "{mode}: floor {}, earth {}", vi[i], vo[i]);
    }
}

#[test]
fn wounds_and_conditions_count_once_in_the_speed() {
    let (mut s, a) = field();
    s.env.as_mut().unwrap().ground.slope_deg = 10.0;
    let well = speeds(&s, a);
    let healthy = s.actors[&a].sheet.clone();
    let sheet = |s: &mut Scene, change: &dyn Fn(&mut ActorSheet)| {
        let mut x = healthy.clone();
        change(&mut x);
        s.actors.get_mut(&a).unwrap().sheet = x;
    };

    sheet(&mut s, &|x| {
        x.wounds.push(Wound::new(
            WoundId(7),
            Some(BodyPart::LeftLeg),
            WoundKind::Cut,
            3,
            we_core::time::Instant::at_minute(0),
        ))
    });
    let lame = speeds(&s, a);
    let factor = we_checks::actor::WOUND_FACTOR[3];
    for (i, mode) in MODES.iter().enumerate() {
        assert!(
            (lame[i] - factor * well[i]).abs() < 1e-9,
            "{mode}: {} of {}",
            lame[i],
            well[i]
        );
    }

    let with = |key: &'static str| {
        move |x: &mut ActorSheet| {
            x.conditions.insert(
                ConditionKey::new(key).unwrap(),
                SheetCondition {
                    level: 1,
                    until_s: None,
                },
            );
        }
    };
    sheet(&mut s, &with("grabbed"));
    assert_eq!(speeds(&s, a), [0.0; 3], "held: no step");
    sheet(&mut s, &with("prone"));
    let crawl = we_checks::combat::effective_speed(
        &we_fight::kernel::actor_of(&s.actors[&a].sheet).unwrap(),
    );
    for v in speeds(&s, a) {
        assert!(
            v > 0.0 && (v - crawl).abs() < 1e-12,
            "prone: a crawl, {v} vs {crawl}"
        );
    }
}

/// Darkness of the environment in a scene without light.
fn dark(s: &mut Scene) {
    s.env.as_mut().unwrap().lux = 0.0;
}

/// A burrower feels the ground: the dark takes nothing from him, and he notices who stands behind him. The
/// man beside him sees nothing and strikes blind.
#[test]
fn the_dark_is_no_hindrance_to_a_people_without_eyes() {
    for behind in [false, true] {
        let mut s = scene("burrower-dark");
        dark(&mut s);
        let burrower = add_side(&mut s, 1, 5.0, 5.0, 1);
        let man = add_side(&mut s, 2, 5.0, 7.0, 2);
        crate::fixtures::make_native(&mut s, burrower, 7, "burrower");
        let x = s.actors.get_mut(&burrower).unwrap();
        x.sight = 0.0;
        x.facing = we_core::units::Compass::new(if behind { 180.0 } else { 0.0 });
        crate::registry::standard()
            .perceive(&mut s, &mut crate::scene::Percepts::new())
            .unwrap();
        assert!(notices(&s, burrower, man), "behind him: {behind}");
        assert!(!notices(&s, man, burrower));

        assert!(open_fight(&mut s));
        let f = s.fight.as_ref().unwrap();
        assert_eq!(
            (f.info[&burrower].species, f.info[&man].species),
            (Some(SpeciesId(7)), None)
        );
        let ports = ScenePorts::of(&s);
        let target = |a: ActorId| {
            let mut sheet = ActorSheet {
                actor: a,
                ..s.actors[&man].sheet.clone()
            };
            sheet.skills.insert(SkillId::MELEE, 90);
            ports
                .check(
                    &sheet,
                    SkillId::MELEE,
                    Stream::root(we_core::id::WorldSeed(1)),
                    Difficulty::Average,
                    &SimpleValue::default(),
                    &f.env,
                    0,
                    0,
                    0,
                )
                .value()
                .expect("a known check")
                .target
        };
        assert_eq!(
            target(burrower) - target(man),
            60,
            "the dark costs the man 60"
        );
    }
}

/// A torch of 0.8 kg gives 66.82 cd: 267.3 lx to its holder (no nearer than 0.5 m), 66.82 lx to a man 1 m
/// away. Both are out of the dark; a man 30 m away is not.
#[test]
fn a_torch_drives_the_fear_of_the_dark_away() {
    let mut s = scene("torch-dark");
    s.side_m = 60.0;
    dark(&mut s);
    let a = add_side(&mut s, 1, 10.0, 10.0, 1);
    let b = add_side(&mut s, 2, 11.0, 10.0, 2);
    let far = add_side(&mut s, 3, 40.0, 10.0, 2);
    assert!(open_fight(&mut s));
    let afraid = |s: &Scene| {
        let (p, st) = (ScenePorts::of(s), s.fight.as_ref().unwrap());
        [a, b, far].map(|x| {
            p.morale_events(st, x, &st.bodies[&x], &[])
                .contains(&MoraleEventKind::Dark)
        })
    };
    assert_eq!(afraid(&s), [true; 3]);
    let i = crate::fixtures::torch(&mut s, 1, a);
    let x = s.items.get_mut(&i).unwrap();
    x.mass_kg = 0.8;
    x.lumen = Some(66.82 * 4.0 * we_core::math::PI);
    assert_eq!(afraid(&s), [false, false, true]);
    let p = ScenePorts::of(&s);
    let lux = [a, b, far].map(|x| p.light_at(x, Some(0.0)).unwrap());
    for (got, want) in lux.into_iter().zip([267.28, 66.82, 66.82 / 900.0]) {
        assert!((got - want).abs() < 0.01, "{lux:?}");
    }
    assert_eq!(p.light_at(a, None), None, "an unknown light stays unknown");
}

/// The armour a man wears in the scene is what the blows meet; a broken layer and one nobody knows protect
/// nobody, but weigh all the same.
#[test]
fn worn_armour_is_in_the_fight() {
    let (mut s, a) = field();
    let wear = |s: &mut Scene, n: u64, spec: &str, kg: f64| {
        let i = ItemId(n);
        let mut it = crate::scene::SceneItem::new(i, spec, ItemKind::Armor, kg);
        (it.holder, it.slot, it.worn) = (Some(a), Some(PersonSlot::Worn), true);
        s.items.insert(i, it);
        i
    };
    let mail = wear(&mut s, 50, "mail", 9.0);
    wear(&mut s, 51, "helmet", 2.0);
    assert!(open_fight(&mut s));
    let worn = |s: &Scene| {
        s.fight.as_ref().unwrap().gear[&a]
            .worn
            .iter()
            .map(|k| k.as_str().to_string())
            .collect::<Vec<_>>()
    };
    assert_eq!(worn(&s), ["mail", "helmet"]);
    s.items.get_mut(&mail).unwrap().state = ItemState::Broken;
    sync_gear(&mut s);
    assert_eq!(worn(&s), ["helmet"], "broken");
    let x = s.items.get_mut(&mail).unwrap();
    (x.state, x.worn, x.slot) = (ItemState::Whole, false, Some(PersonSlot::Bag));
    sync_gear(&mut s);
    assert_eq!(worn(&s), ["helmet"], "taken off");
    let wicker = wear(&mut s, 52, "wicker", 3.0);
    sync_gear(&mut s);
    assert_eq!(worn(&s), ["helmet"]);
    assert!(s.has_gap_for("fight.unknown_armor", wicker));
    assert!((ScenePorts::of(&s).load_kg[&a] - 14.0).abs() < 1e-9);
}

/// A sheaf of arrows on his back.
fn carry_sheaf(s: &mut Scene, a: ActorId) {
    let mut it = crate::scene::SceneItem::new(ItemId(59), SHEAF, ItemKind::Misc, 1.44);
    (it.holder, it.slot) = (Some(a), Some(PersonSlot::Back));
    s.items.insert(it.id, it);
}

/// Without arrows a bow is a stick.
#[test]
fn a_bow_needs_arrows() {
    let (mut s, a) = field();
    assert!(open_fight(&mut s));
    give(&mut s, 50, "bow", ItemKind::Weapon, 0.9, a);
    assert_eq!(wields(&mut s, a).0, "fist");
    carry_sheaf(&mut s, a);
    assert_eq!(wields(&mut s, a).0, "longbow_arrow");
}

/// What the fight takes the thing in this hand for.
fn wields(s: &mut Scene, a: ActorId) -> (String, Option<ItemId>) {
    sync_gear(s);
    let (w, i) = with_cx(s, |cx, st| we_fight::predicates::wielded(cx, st, a))
        .unwrap()
        .value()
        .expect("a known weapon");
    (w.key.as_str().to_string(), i)
}

#[test]
fn a_thing_in_the_hand_fights_as_its_row() {
    let armed = |spec: &str, key: Option<&str>, state: ItemState| {
        let (mut s, a) = field();
        assert!(open_fight(&mut s));
        let i = give(&mut s, 50, spec, ItemKind::Weapon, 1.0, a);
        carry_sheaf(&mut s, a);
        let x = s.items.get_mut(&i).unwrap();
        (x.state, x.weapon) = (state, key.map(|k| WeaponKey::new(k).unwrap()));
        let w = wields(&mut s, a).0;
        (
            w,
            s.has_gap_for("fight.unknown_weapon", i),
            s.fight.as_ref().unwrap().items[&i].kind,
        )
    };
    let row = |w: &str, gap: bool, kind: FightItemKind| (w.to_string(), gap, kind);
    assert_eq!(
        armed("sword", None, ItemState::Whole),
        row("sword", false, FightItemKind::Weapon)
    );
    assert_eq!(
        armed("bow", None, ItemState::Whole),
        row("longbow_arrow", false, FightItemKind::Weapon)
    );
    assert_eq!(
        armed("crossbow", None, ItemState::Whole),
        row("crossbow_bolt", false, FightItemKind::Weapon)
    );
    // what is broken is a thing in the fist, and no gap
    assert_eq!(
        armed("sword", Some("sword"), ItemState::Broken),
        row("fist", false, FightItemKind::Thing)
    );
    // a weapon nobody knows is a gap, also when the scene has it by name
    assert_eq!(
        armed("sword", Some("raygun"), ItemState::Whole),
        row("fist", true, FightItemKind::Thing)
    );
    assert_eq!(
        armed("raygun", None, ItemState::Whole),
        row("fist", true, FightItemKind::Thing)
    );

    let (mut s, a) = field();
    assert!(open_fight(&mut s));
    let i = give(&mut s, 51, "shield_round", ItemKind::Shield, 4.5, a);
    let kind = |s: &mut Scene| {
        sync_gear(s);
        s.fight.as_ref().unwrap().items[&i].kind
    };
    assert_eq!(kind(&mut s), FightItemKind::Shield);
    s.items.get_mut(&i).unwrap().state = ItemState::Broken;
    assert_eq!(kind(&mut s), FightItemKind::Thing);
}

/// A whetted edge is lost on armour and on another blade, not in flesh.
#[test]
fn an_edge_dulls_on_armour_and_steel_only() {
    let run = |code: &str, part: BodyPart, mailed: bool| {
        let (mut s, a) = field();
        let b = crate::fixtures::pid(2);
        let (mine, his) = (
            give(&mut s, 50, "sword", ItemKind::Weapon, 1.3, a),
            give(&mut s, 51, "sword", ItemKind::Weapon, 1.3, b),
        );
        for i in [mine, his] {
            s.items.get_mut(&i).unwrap().sharp = true;
        }
        if mailed {
            let mut it = crate::scene::SceneItem::new(ItemId(52), "mail", ItemKind::Armor, 9.0);
            (it.holder, it.slot, it.worn) = (Some(b), Some(PersonSlot::Worn), true);
            s.items.insert(it.id, it);
        }
        assert!(open_fight(&mut s));
        let st = s.fight.clone().unwrap();
        assert!(st.items[&mine].sharp && st.items[&his].sharp);
        let event = FightEvent {
            code: we_contracts::actions::CodeKey::new(code).unwrap(),
            actor: Some(a),
            target: Some(TargetRef::Actor(b)),
            forced: false,
            part: Some(part),
            sound: None,
            moment: 0,
            data: SimpleValue::new(serde_json::json!({ "item": mine.0, "defense_item": if code == "parried" { Some(his.0) } else { None } })).unwrap(),
        };
        dull_edges(
            &mut s,
            &st,
            &[event],
            &we_checks::combat::Catalog::standard(),
        );
        let told: Vec<Effect> = s.effects.clone();
        let dull = |i: ItemId| Effect::EntityState {
            entity: TargetRef::Item(i),
            from: None,
            to: StateKey::new("dull").unwrap(),
        };
        let sharp = [mine, his].map(|i| s.items[&i].sharp);
        assert_eq!(
            told,
            [mine, his]
                .into_iter()
                .zip(sharp)
                .filter(|(_, x)| !x)
                .map(|(i, _)| dull(i))
                .collect::<Vec<_>>()
        );
        sharp
    };
    assert_eq!(run("hit", BodyPart::Chest, true), [false, true]);
    assert_eq!(run("free_strike", BodyPart::Chest, true), [false, true]);
    assert_eq!(
        run("hit", BodyPart::Chest, false),
        [true, true],
        "bare flesh"
    );
    assert_eq!(
        run("hit", BodyPart::Head, true),
        [true, true],
        "the mail does not cover the head"
    );
    assert_eq!(run("parried", BodyPart::Chest, false), [false, false]);
    assert_eq!(run("miss", BodyPart::Chest, true), [true, true]);
}

/// Everything he has on him slows him, with the water in it and what the scene has no thing for.
#[test]
fn the_whole_load_slows_a_fighter() {
    let (mut s, a) = field();
    s.actors.get_mut(&a).unwrap().sheet.mass_kg = 80.0;
    let mut put = |n: u64, spec: &str, kind: ItemKind, kg: f64, worn: bool| {
        let mut it = crate::scene::SceneItem::new(ItemId(n), spec, kind, kg);
        (it.holder, it.slot, it.worn) = (
            Some(a),
            Some(if worn {
                PersonSlot::Worn
            } else {
                PersonSlot::Back
            }),
            worn,
        );
        s.items.insert(it.id, it);
    };
    put(50, "mail", ItemKind::Armor, 9.0, true);
    put(51, "shield_round", ItemKind::Shield, 4.5, false);
    put(52, "spear", ItemKind::Weapon, 2.0, false);
    put(53, "plank", ItemKind::Misc, 6.0, false);
    let load = |s: &Scene| ScenePorts::of(s).load_kg[&a];
    assert!((load(&s) - 21.5).abs() < 1e-9);
    let slow = speeds(&s, a);
    // the same share of the mass on the mover itself: 21.5 / 80
    let sheet = &s.actors[&a].sheet;
    let caps = we_checks::actor::capacities(&we_fight::kernel::actor_of(sheet).unwrap());
    let mover = MoverView {
        speed_cap: caps.speed,
        healthy_speed_cap: we_checks::actor::Capacities::of_body(
            &we_fight::kernel::actor_of(sheet).unwrap().body,
        )
        .speed,
        load_frac: 0.26875,
        agility: caps.agility,
        strength: caps.strength,
        ..MoverView::light(sheet.age_years, sheet.height_m, 80.0)
    };
    let want = speed_ms(&mover, Gait::Walk, &fight_ground(&s), crate::body::params());
    assert!((slow[0] - want).abs() < 1e-9, "{} vs {want}", slow[0]);
    s.items.remove(&ItemId(51));
    assert!((load(&s) - 17.0).abs() < 1e-9);
    assert!(speeds(&s, a)[0] > slow[0]);
    // a wet cloak weighs its water, and the host adds what is no thing of the scene
    let mut cloak = crate::scene::SceneItem::new(ItemId(54), "cloak", ItemKind::Clothing, 1.5);
    (cloak.holder, cloak.wet, cloak.soak_kg) = (Some(a), true, Some(0.3));
    s.items.insert(cloak.id, cloak);
    s.actors.get_mut(&a).unwrap().unlisted_kg = 0.2;
    assert!((load(&s) - 19.0).abs() < 1e-9);
}

/// The pace of his kind is in every gait, once.
#[test]
fn a_fighter_moves_at_the_pace_of_his_kind() {
    let (mut s, a) = field();
    let mut at = |pace: f64| {
        s.actors.get_mut(&a).unwrap().mover = Some(MoverView {
            pace,
            ..MoverView::light(30.0, 1.71, 70.0)
        });
        speeds(&s, a)[0]
    };
    let (human, slow) = (at(1.0), at(0.5));
    assert!(
        human > 0.0 && (slow - 0.5 * human).abs() < 1e-9,
        "{slow} of {human}"
    );
}

/// Who comes into a fight that is going on gets a seat in it; the others keep what they are.
#[test]
fn a_newcomer_joins_the_fight_that_is_going_on() {
    let (mut s, a) = field();
    assert!(!join_fight(&mut s, a), "no fight");
    assert!(open_fight(&mut s));
    s.fight
        .as_mut()
        .unwrap()
        .status
        .entry(a)
        .or_default()
        .insert(FightStatus::Panic);
    let idle = crate::fixtures::add(&mut s, 3, 10.0, 10.0);
    assert!(!join_fight(&mut s, idle), "no side");
    let c = add_side(&mut s, 4, 12.0, 10.0, 1);
    let sword = give(&mut s, 50, "sword", ItemKind::Weapon, 1.3, c);
    assert!(join_fight(&mut s, c));
    let f = s.fight.as_ref().unwrap();
    assert!(f.active().contains(&c) && !f.sides.contains_key(&idle));
    assert!(f.gear[&c].hands.contains(&Some(sword)) && f.has_status(a, FightStatus::Panic));
}

/// He draws the best he carries: a sword before a knife, a blade before a bow; then the shield, while nobody
/// is in reach. A flight or first aid comes first.
#[test]
fn a_fighter_draws_before_he_strikes() {
    let (mut s, a) = field();
    let mut carry = |n: u64, spec: &str, key: Option<&str>, kind: ItemKind, grips: u8| {
        let mut it = crate::scene::SceneItem::new(ItemId(n), spec, kind, 1.0);
        (it.holder, it.slot, it.grips) = (Some(a), Some(PersonSlot::Belt), grips);
        it.weapon = key.map(|k| WeaponKey::new(k).unwrap());
        s.items.insert(it.id, it);
        ItemId(n)
    };
    let knife = carry(50, "knife", Some("knife"), ItemKind::Weapon, 1);
    let sword = carry(51, "sword", Some("sword"), ItemKind::Weapon, 1);
    let bow = carry(52, "bow", Some("longbow_arrow"), ItemKind::Weapon, 2);
    let shield = carry(53, "shield_round", None, ItemKind::Shield, 1);
    carry(59, SHEAF, None, ItemKind::Misc, 1);
    assert!(open_fight(&mut s));
    assert_eq!(
        ["strike", "approach", "hold", "flee", "bandage"].map(|m| to_draw(&s, a, m)),
        [Some(sword), Some(sword), Some(sword), None, None]
    );
    s.items.get_mut(&sword).unwrap().state = ItemState::Broken;
    assert_eq!(to_draw(&s, a, "strike"), Some(knife));
    s.items.remove(&knife);
    assert_eq!(
        to_draw(&s, a, "strike"),
        Some(bow),
        "nothing better is left"
    );
    // with a weapon in hand: the shield, if nobody is in reach
    s.items.get_mut(&sword).unwrap().state = ItemState::Whole;
    assert!(s.take_in_hands(a, sword));
    s.items.get_mut(&sword).unwrap().slot = Some(PersonSlot::Hand);
    assert_eq!(
        (to_draw(&s, a, "approach"), to_draw(&s, a, "strike")),
        (Some(shield), None)
    );
    assert!(!hands_busy(&s, a));
    s.touch.hand.insert(
        shield,
        crate::registry::HandMove {
            actor: a,
            draw: true,
            ready_s: Some(3.0),
            from: Some(PersonSlot::Belt),
        },
    );
    assert!(
        hands_busy(&s, a) && to_draw(&s, a, "approach").is_none(),
        "already on its way"
    );
}
