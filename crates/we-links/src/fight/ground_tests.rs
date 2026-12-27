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
