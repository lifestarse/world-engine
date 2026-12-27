use super::*;

#[test]
pub(in super::super) fn kernel_breath_hold_aspirate_faint_drown() {
    use crate::kernel::breath_hold_s;
    let k = KernelPorts::new();
    let warm = BodyEnv {
        water_c: Some(20.0),
        depth_m: Some(2.5),
        ..BodyEnv::default()
    };
    let rng = Stream::root(WorldSeed(1));
    assert_eq!(breath_hold_s(false, 1.0, false), 60.0);
    assert_eq!(breath_hold_s(true, 1.0, false), 15.0);
    assert_eq!(breath_hold_s(false, 8.0, false), 30.0);
    assert_eq!(breath_hold_s(false, 1.0, true), 0.0);
    let mut s = sheet(p(1));
    let mut seen: Vec<(u32, BodyEnvEventKind)> = Vec::new();
    let under = PlaceEnv {
        airway: Airway::Water,
        statuses: [FightStatus::Under].into_iter().collect(),
        ..pe(&warm)
    };
    for i in 0..100u32 {
        let r = k.env_advance(&s, &under, 3.0, rng, 1.0).value().unwrap();
        assert!(
            r.sheet.conditions.is_empty(),
            "no memo conditions: {:?}",
            r.sheet.conditions
        );
        seen.extend(r.events.iter().map(|e| (i, e.kind)));
        s = r.sheet;
        if r.events.iter().any(|e| e.kind == BodyEnvEventKind::Drowned) {
            break;
        }
    }
    let first = |k: BodyEnvEventKind| seen.iter().find(|x| x.1 == k).map(|x| x.0);
    assert_eq!(
        first(BodyEnvEventKind::Aspirate),
        Some(19),
        "60 s hold in 3 s steps"
    );
    assert_eq!(first(BodyEnvEventKind::Faint), Some(29));
    assert_eq!(first(BodyEnvEventKind::Drowned), Some(79));
    // surfacing resets the held breath
    let r = k
        .env_advance(&sheet(p(1)), &pe(&warm), 3.0, rng, 1.0)
        .value()
        .unwrap();
    assert!(r.sheet.body.breath_held_s.is_none());
    let r = k
        .env_advance(&sheet(p(1)), &under, 3.0, rng, 1.0)
        .value()
        .unwrap();
    assert!(r.sheet.body.breath_held_s.is_some());
    let r = k
        .env_advance(&r.sheet, &pe(&warm), 3.0, rng, 1.0)
        .value()
        .unwrap();
    assert!(
        r.sheet.body.breath_held_s.is_none(),
        "head above: breath back"
    );
    // an unconscious (Fainted) body lying in water sinks face down and breathes it in at once
    let fainted = PlaceEnv {
        statuses: [FightStatus::Fainted].into_iter().collect(),
        posture: Posture::LieDown,
        ..pe(&warm)
    };
    let r = k
        .env_advance(&sheet(p(1)), &fainted, 3.0, rng, 1.0)
        .value()
        .unwrap();
    assert!(r
        .events
        .iter()
        .any(|e| e.kind == BodyEnvEventKind::Aspirate));
    assert!(
        r.events.iter().any(|e| e.kind == BodyEnvEventKind::Under),
        "the port reports the sinking: {:?}",
        r.events
    );
    // the port reads the posture of the place: 0.8 m covers the face of a lying body, not of one kept upright
    for (posture, depth, sinks) in [
        (Posture::LieDown, 0.8, true),
        (Posture::Stand, 0.8, false),
        (Posture::LieDown, 0.2, false),
        (Posture::Stand, 1.7, true),
    ] {
        let place = PlaceEnv {
            posture,
            body_env: BodyEnv {
                depth_m: Some(depth),
                ..warm.clone()
            },
            ..fainted.clone()
        };
        let r = k
            .env_advance(&sheet(p(1)), &place, 3.0, rng, 1.0)
            .value()
            .unwrap();
        assert_eq!(
            r.events.iter().any(|e| e.kind == BodyEnvEventKind::Under),
            sinks,
            "{posture:?} in {depth} m: {:?}",
            r.events
        );
    }
    // out of the water a body that was Under surfaces
    let land = BodyEnv {
        depth_m: Some(0.0),
        ..BodyEnv::default()
    };
    let was_under = PlaceEnv {
        statuses: [FightStatus::Under].into_iter().collect(),
        ..pe(&land)
    };
    let r = k
        .env_advance(&sheet(p(1)), &was_under, 3.0, rng, 1.0)
        .value()
        .unwrap();
    assert!(
        r.events
            .iter()
            .any(|e| e.kind == BodyEnvEventKind::Surfaced),
        "{:?}",
        r.events
    );
}

#[test]
pub(in super::super) fn kernel_fight_under_water_drowns_over_moments() {
    let ports = KernelPorts::new().with_water(crate::kernel::WaterZone {
        center: Xy::new(10.0, 0.0),
        r_m: 5.0,
        depth_m: 2.5,
        flow_m_s: Xy::new(0.0, 0.0),
        undirected_ms: None,
    });
    let mut st = state(&[(1, 10.0, 0.0, 1), (2, -20.0, 0.0, 2)]);
    st.env.body.water_c = Some(20.0);
    st.env.body.air_c = Some(20.0);
    st.status
        .entry(p(1))
        .or_default()
        .insert(FightStatus::Under);
    let c = ctx();
    let mut codes: Vec<(u32, String)> = Vec::new();
    for i in 0..100u32 {
        let r = resolve_moment(&st, &BTreeMap::new(), &c, &ports).expect("resolves");
        codes.extend(
            r.events
                .iter()
                .filter(|e| e.actor == Some(p(1)))
                .map(|e| (i, e.code.as_str().to_string())),
        );
        assert!(!r.state.bodies[&p(1)]
            .conditions
            .keys()
            .any(|k| k.as_str() == "head_under"));
        st = r.state;
        st.moment += 1;
        if st.has_status(p(1), FightStatus::Drowned) {
            break;
        }
    }
    let first = |c: &str| codes.iter().find(|x| x.1 == c).map(|x| x.0);
    assert!(first("aspirated").is_some(), "{codes:?}");
    assert!(first("fainted").is_some());
    assert!(first("aspirated") < first("fainted") && first("fainted") < first("drowned"));
    assert!(st.has_status(p(1), FightStatus::Drowned));
    // the dry foe is untouched by the water
    assert!(st.bodies[&p(2)].body.immersed_s.is_none());
    assert!(
        st.bodies[&p(1)].body.immersed_s.is_some() && st.bodies[&p(1)].body.breath_held_s.is_some(),
        "the water body state rides on the sheet"
    );
}

/// DECISIONS.md 58: below the swim depth the feet hold up to depth x flow = 1.2 m2/s at 70 kg.
#[test]
pub(in super::super) fn the_current_takes_who_loses_his_footing() {
    use crate::forced::forced_for;
    let ports = StubPorts {
        swim_speed: 0.0,
        ..StubPorts::default()
    };
    // (depth m, flow m/s, mass kg, swept without a swim stroke)
    for (depth_m, flow, mass_kg, swept) in [
        (0.2, 0.1, 70.0, false),
        (1.0, 1.1, 70.0, false),
        (1.0, 1.3, 70.0, true),
        (1.0, 1.1, 50.0, true),
        (1.4, 0.1, 70.0, true),
    ] {
        let mut st = state(&[(1, 5.0, 0.0, 1), (2, -20.0, 0.0, 2)]);
        st.env.body = BodyEnv {
            depth_m: Some(depth_m),
            flow_ms: Some(flow),
            flow_to: Some(we_core::units::Compass::new(90.0)),
            ..BodyEnv::default()
        };
        st.bodies.get_mut(&p(1)).unwrap().mass_kg = mass_kg;
        let c = ctx();
        let cx = Cx {
            p: &ports,
            ctx: &c,
            m: 0,
        };
        let forced = forced_for(&cx, &st, p(1), None)
            .value()
            .expect("a known answer");
        assert_eq!(
            forced.map(|f| f.cause),
            swept.then_some(ForcedCause::Swept),
            "{depth_m} m at {flow} m/s, {mass_kg} kg"
        );
    }
}

/// The care of a wound counts in the kernel: a tied leg carries nobody, a healed one runs.
#[test]
pub(in super::super) fn a_tied_leg_carries_nobody_and_a_healed_one_runs() {
    use we_contracts::body::Wound;
    let k = KernelPorts::new();
    let cut = Wound::new(
        we_contracts::keys::WoundId(1),
        Some(BodyPart::LeftLeg),
        WoundKind::Cut,
        2,
        we_core::time::Instant::at_minute(0),
    );
    let moves = |wounds: Vec<Wound>| {
        let s = ActorSheet {
            wounds,
            ..sheet(p(1))
        };
        let mut v: Vec<f64> = [MoveMode::Walk, MoveMode::Run, MoveMode::Sprint]
            .iter()
            .map(|m| k.move_speed_m_s(&s, *m).value().expect("a known speed"))
            .collect();
        v.push(k.start_turn(&s, 6.0).value().expect("a turn").move_m);
        v
    };
    let well = moves(vec![]);
    let hurt = moves(vec![cut.clone()]);
    assert!(hurt[2] > 0.0 && hurt[2] < well[2], "{hurt:?} vs {well:?}");
    assert_eq!(
        moves(vec![Wound {
            tourniquet_s: Some(0.0),
            ..cut.clone()
        }]),
        [0.0; 4]
    );
    assert_eq!(moves(vec![Wound { healed: 1.0, ..cut }]), well);
}

#[test]
pub(in super::super) fn resolver_gives_morale_the_moments_events_and_a_stream_per_actor_and_moment()
{
    let st = state(&[(1, 0.0, 0.0, 1), (2, 0.5, 0.0, 2)]);
    let mut inner = StubPorts::default();
    inner.sectors.insert((p(2), p(1)), RelRaw::Rear);
    let ports = MoraleProbe {
        inner,
        calls: std::cell::RefCell::default(),
    };
    let c = ctx();
    // moment 0: an unnoticed blow lands; moment 1: nobody does anything
    let strike = [mv(p(1), MoveKind::Strike, at(p(2)), TargetKind::Enemy)]
        .into_iter()
        .collect();
    let r = resolve_moment(&st, &strike, &c, &ports).expect("resolves");
    let first = ports.calls.take();
    resolve_moment(&r.state, &BTreeMap::new(), &c, &ports).expect("resolves");
    let second = ports.calls.take();
    for calls in [&first, &second] {
        let mut who: Vec<ActorId> = calls.iter().map(|x| x.actor).collect();
        who.sort();
        assert_eq!(who, vec![p(1), p(2)], "one fear check each");
    }
    let hit = |x: &MoraleCall| x.codes.iter().any(|k| k == Code::Hit.key());
    assert!(
        first.iter().all(hit),
        "the blow of this moment is in the events"
    );
    assert!(
        !second.iter().any(hit),
        "the blow of the last moment is not"
    );
    let keys: std::collections::BTreeSet<_> = first.iter().chain(&second).map(|x| x.key).collect();
    assert_eq!(
        keys.len(),
        4,
        "every fighter rolls its own fear, anew every moment"
    );
}

#[test]
pub(in super::super) fn body_env_events_reach_the_fight() {
    let mut st = state(&[(1, 0.0, 0.0, 1), (2, 0.5, 0.0, 2)]);
    let both = |k: BodyEnvEventKind| StubPorts {
        env_events: [p(1), p(2)].into_iter().map(|a| (a, vec![k])).collect(),
        ..StubPorts::default()
    };
    let ports = both(BodyEnvEventKind::HandsNumb);
    let c = ctx();
    let r = resolve_moment(
        &st,
        &[mv(p(1), MoveKind::Grab, at(p(2)), TargetKind::Enemy)]
            .into_iter()
            .collect(),
        &c,
        &ports,
    )
    .unwrap();
    assert!(r
        .events
        .iter()
        .any(|e| e.code.as_str() == "hands_numb" && e.actor == Some(p(1))));
    assert!(!r.state.grabbed.contains_key(&p(1)), "numb hands let go");
    st.moment = 1;
    let ports = both(BodyEnvEventKind::ColdShock);
    let r = resolve_moment(&st, &BTreeMap::new(), &c, &ports).unwrap();
    assert_eq!(
        r.events
            .iter()
            .filter(|e| e.code.as_str() == "cold_shock")
            .count(),
        2
    );
    let ports = both(BodyEnvEventKind::Hypothermia);
    let r = resolve_moment(&st, &BTreeMap::new(), &c, &ports).unwrap();
    assert_eq!(
        r.events
            .iter()
            .filter(|e| e.code.as_str() == "body_strain")
            .count(),
        2
    );
}

#[test]
pub(in super::super) fn kernel_heat_balance_and_heatstroke() {
    use crate::kernel::{heat_balance, HEATSTROKE_C};
    // cool still air at rest: the body loses heat; hot humid air at fight effort: it stores heat
    let rest = heat_balance(1.0, 15.0, 0.5, 0.0, 0.0, 1.0, 1.8).unwrap();
    assert!(rest.storage < 0.0, "{rest:?}");
    let hot = heat_balance(8.0, 45.0, 0.6, 0.0, 0.0, 1.0, 1.8).unwrap();
    assert!(hot.storage > 0.0 && hot.dry < 0.0, "{hot:?}");
    let sun = heat_balance(8.0, 45.0, 0.6, 0.0, 200.0, 1.0, 1.8).unwrap();
    assert!(
        (sun.storage - hot.storage - 200.0).abs() < 1e-9 || sun.evap > hot.evap,
        "radiant heat adds load"
    );
    assert!(heat_balance(f64::NAN, 30.0, 0.5, 0.0, 0.0, 1.0, 1.8).is_none());

    let k = KernelPorts::new();
    let rng = Stream::root(WorldSeed(1));
    let furnace = BodyEnv {
        air_c: Some(45.0),
        rh: Some(0.6),
        depth_m: Some(0.0),
        ..BodyEnv::default()
    };
    let mut s = sheet(p(1));
    let mut seen: Vec<(u32, BodyEnvEventKind)> = Vec::new();
    let mut cores = Vec::new();
    for i in 0..400u32 {
        let r = k
            .env_advance(&s, &pe(&furnace), 60.0, rng, 8.0)
            .value()
            .unwrap();
        seen.extend(r.events.iter().map(|e| (i, e.kind)));
        for e in &r.events {
            assert!(e.at_s >= 0.0 && e.at_s <= 60.0);
            assert_eq!(e.cause.as_ref().map(|c| c.as_str()), Some("heatstroke"));
        }
        s = r.sheet;
        cores.push(s.body.core_c.unwrap_or(37.0));
        if r.events.iter().any(|e| e.kind == BodyEnvEventKind::Death) {
            break;
        }
    }
    assert!(
        cores.windows(2).all(|w| w[1] >= w[0]),
        "core only rises in the furnace"
    );
    let first = |k: BodyEnvEventKind| seen.iter().find(|x| x.1 == k).map(|x| x.0);
    let count = |k: BodyEnvEventKind| seen.iter().filter(|x| x.1 == k).count();
    assert!(
        first(BodyEnvEventKind::Heatstroke) < first(BodyEnvEventKind::Faint),
        "{seen:?}"
    );
    assert!(first(BodyEnvEventKind::Faint) < first(BodyEnvEventKind::Death));
    assert_eq!(
        (
            count(BodyEnvEventKind::Heatstroke),
            count(BodyEnvEventKind::Faint),
            count(BodyEnvEventKind::Death)
        ),
        (1, 1, 1)
    );

    // an overheated body cools back in cool air at rest, and the memo goes once it is normal
    let mut s = sheet(p(1));
    for _ in 0..10 {
        s = k
            .env_advance(&s, &pe(&furnace), 60.0, rng, 8.0)
            .value()
            .unwrap()
            .sheet;
    }
    let hot_core = s.body.core_c.unwrap();
    assert!(
        hot_core > 37.5 && hot_core < HEATSTROKE_C + 3.0,
        "{hot_core}"
    );
    let shade = BodyEnv {
        air_c: Some(15.0),
        rh: Some(0.5),
        wind_m_s: Some(2.0),
        depth_m: Some(0.0),
        ..BodyEnv::default()
    };
    let r = k
        .env_advance(&s, &pe(&shade), 60.0, rng, 1.0)
        .value()
        .unwrap();
    assert!(r.sheet.body.core_c.unwrap_or(37.0) < hot_core);
    let r = k
        .env_advance(&s, &pe(&shade), 6.0 * 3600.0, rng, 1.0)
        .value()
        .unwrap();
    assert!(
        r.sheet.body.core_c.is_none(),
        "back to normal: {:?}",
        r.sheet.body
    );
    // no humidity: the warm-core branch is skipped (no sweat model), nothing is invented
    let dry_unknown = BodyEnv {
        air_c: Some(45.0),
        depth_m: Some(0.0),
        ..BodyEnv::default()
    };
    let r = k
        .env_advance(&sheet(p(1)), &pe(&dry_unknown), 3600.0, rng, 8.0)
        .value()
        .unwrap();
    assert!(!r
        .events
        .iter()
        .any(|e| e.kind == BodyEnvEventKind::Heatstroke));
}

/// The strain, the faint and the death of a body cooling in icy water are all named as in
/// `we_body::DeathCause`.
#[test]
pub(in super::super) fn kernel_cold_events_name_hypothermia() {
    let k = KernelPorts::new();
    let rng = Stream::root(WorldSeed(1));
    let ice = BodyEnv {
        water_c: Some(0.0),
        depth_m: Some(1.0),
        ..BodyEnv::default()
    };
    let of_cold = [
        BodyEnvEventKind::Hypothermia,
        BodyEnvEventKind::Faint,
        BodyEnvEventKind::Death,
    ];
    let mut s = sheet(p(1));
    let mut seen = Vec::new();
    for _ in 0..100u32 {
        let r = k
            .env_advance(&s, &pe(&ice), 600.0, rng, 1.0)
            .value()
            .unwrap();
        for e in r.events.iter().filter(|e| of_cold.contains(&e.kind)) {
            assert_eq!(
                e.cause.as_ref().map(|c| c.as_str()),
                Some("hypothermia"),
                "{e:?}"
            );
            seen.push(e.kind);
        }
        s = r.sheet;
        if seen.contains(&BodyEnvEventKind::Death) {
            break;
        }
    }
    assert_eq!(seen, of_cold, "each once, in the order of a falling core");
}

#[test]
pub(in super::super) fn kernel_choke_faint_wake_and_death() {
    let choke = |e: &BodyEnv| PlaceEnv {
        airway: Airway::Compressed,
        ..pe(e)
    };
    let k = KernelPorts::new();
    let rng = Stream::root(WorldSeed(1));
    let land = BodyEnv {
        air_c: Some(20.0),
        depth_m: Some(0.0),
        ..BodyEnv::default()
    };
    let mut s = sheet(p(1));
    let mut faint_at = None;
    for i in 0..10u32 {
        let r = k
            .env_advance(&s, &choke(&land), 3.0, rng, 8.0)
            .value()
            .unwrap();
        assert!(
            r.sheet.conditions.is_empty(),
            "no memo conditions: {:?}",
            r.sheet.conditions
        );
        if let Some(e) = r.events.iter().find(|e| e.kind == BodyEnvEventKind::Faint) {
            assert_eq!(e.cause.as_ref().map(|c| c.as_str()), Some("asphyxia"));
            faint_at = faint_at.or(Some(i));
        }
        s = r.sheet;
        if faint_at.is_some() {
            break;
        }
    }
    assert_eq!(faint_at, Some(4), "15 s of compression in 3 s steps");
    assert!(s.body.choke_out_s.is_some());
    // the resolver marks the faint; released, the body comes to after 20 s
    s.conditions.insert(
        ck(cond::FAINTED),
        SheetCondition {
            level: 1,
            until_s: None,
        },
    );
    let mut woke_at = None;
    for i in 0..20u32 {
        let r = k
            .env_advance(&s, &pe(&land), 3.0, rng, 1.0)
            .value()
            .unwrap();
        assert!(
            r.sheet.body.breath_held_s.is_none(),
            "breath back once released"
        );
        s = r.sheet;
        if r.events.iter().any(|e| e.kind == BodyEnvEventKind::Woke) {
            woke_at = Some(i);
            break;
        }
    }
    assert_eq!(woke_at, Some(6), "3 s steps reach 20 s on the 7th");
    assert!(s.body.choke_out_s.is_none());
    // a choke held for four minutes kills, once
    let mut s = sheet(p(1));
    let mut deaths = Vec::new();
    for i in 0..100u32 {
        let r = k
            .env_advance(&s, &choke(&land), 3.0, rng, 8.0)
            .value()
            .unwrap();
        deaths.extend(
            r.events
                .iter()
                .filter(|e| e.kind == BodyEnvEventKind::Death)
                .map(|_| i),
        );
        s = r.sheet;
    }
    assert_eq!(deaths, vec![79]);
    // a fainted body with the neck compressed in deep water sinks: the head-under rule applies instead of
    // the choke, so it drowns and does not also die of the choke when the breath clock passes CHOKE_DEATH_S
    let warm = BodyEnv {
        water_c: Some(20.0),
        depth_m: Some(2.0),
        ..BodyEnv::default()
    };
    let sunk = PlaceEnv {
        airway: Airway::Compressed,
        statuses: [FightStatus::Fainted].into_iter().collect(),
        posture: Posture::LieDown,
        ..pe(&warm)
    };
    let mut s = sheet(p(1));
    let mut kinds = Vec::new();
    for i in 0..90u32 {
        let r = k.env_advance(&s, &sunk, 3.0, rng, 1.0).value().unwrap();
        if i == 0 {
            assert_eq!(
                r.sheet.body.breath_held_s,
                Some(3.0),
                "the breath clock runs once"
            );
            for kind in [BodyEnvEventKind::Under, BodyEnvEventKind::Aspirate] {
                assert!(
                    r.events.iter().any(|e| e.kind == kind),
                    "{kind:?}: {:?}",
                    r.events
                );
            }
        }
        assert!(
            r.events.iter().all(|e| e.cause.is_none()),
            "no asphyxia by the choke: {:?}",
            r.events
        );
        assert!(r.sheet.body.choke_out_s.is_none());
        kinds.extend(r.events.iter().map(|e| e.kind));
        s = r.sheet;
    }
    assert!(s.body.breath_held_s.unwrap() > crate::kernel::CHOKE_DEATH_S);
    assert!(
        kinds.contains(&BodyEnvEventKind::Drowned) && !kinds.contains(&BodyEnvEventKind::Death),
        "{kinds:?}"
    );
}

#[test]
pub(in super::super) fn fight_choke_on_a_pinned_captive() {
    let ports = KernelPorts::new();
    let mut st = state(&[(1, 0.0, 0.0, 1), (2, 0.5, 0.0, 2)]);
    st.env.body.air_c = Some(20.0);
    let c = ctx();
    let pin = |st: &mut FightState| {
        st.grabbed.insert(
            p(1),
            Grab {
                target: p(2),
                what: GrabWhat::Body,
                item: None,
            },
        );
        let b = st.bodies.get_mut(&p(2)).unwrap();
        b.conditions.insert(
            ck(cond::GRABBED),
            SheetCondition {
                level: 1,
                until_s: None,
            },
        );
        b.conditions.insert(
            ck(cond::PRONE),
            SheetCondition {
                level: 1,
                until_s: None,
            },
        );
    };
    // without a keep there is no choke
    pin(&mut st);
    let r = resolve_moment(&st, &BTreeMap::new(), &c, &ports).unwrap();
    assert!(!r.events.iter().any(|e| e.code.as_str() == "choked"));
    let mut codes: Vec<(u32, String, serde_json::Value)> = Vec::new();
    for i in 0..120u32 {
        if !st.grabbed.contains_key(&p(1)) {
            pin(&mut st);
        }
        let moves: BTreeMap<ActorId, Move> =
            [mv(p(1), MoveKind::Keep, at(p(2)), TargetKind::Enemy)]
                .into_iter()
                .collect();
        let r = resolve_moment(&st, &moves, &c, &ports).expect("resolves");
        codes.extend(
            r.events
                .iter()
                .filter(|e| e.actor == Some(p(2)) || e.code.as_str() == "choked")
                .map(|e| (i, e.code.as_str().to_string(), e.data.get().clone())),
        );
        assert!(!r.state.bodies[&p(2)]
            .conditions
            .keys()
            .any(|k| k.as_str() == "airway_shut"));
        st = r.state;
        if st.has_status(p(2), FightStatus::Dead) {
            break;
        }
    }
    let first = |c: &str| codes.iter().find(|x| x.1 == c).map(|x| x.0);
    assert!(first("choked").is_some(), "{codes:?}");
    let faint = codes.iter().find(|x| x.1 == "fainted").expect("choked out");
    assert_eq!(faint.2["cause"], serde_json::json!("asphyxia"));
    assert!(
        st.has_status(p(2), FightStatus::Fainted) && st.has_status(p(2), FightStatus::Dead),
        "native statuses"
    );
    let died = codes
        .iter()
        .find(|x| x.1 == "died")
        .expect("a held choke kills");
    assert!(died.0 > faint.0);
    let cx = Cx {
        p: &ports,
        ctx: &c,
        m: st.moment,
    };
    assert!(
        !crate::predicates::alive(&cx, &st, p(2)),
        "the death sticks"
    );
    assert_eq!(codes.iter().filter(|x| x.1 == "died").count(), 1);
}

#[test]
pub(in super::super) fn body_env_death_sticks_over_later_moments() {
    // A body-port death (here: stub Death event once) is reported once; later moments keep it dead and
    // losses count it as killed.
    let st0 = state(&[(1, 0.0, 0.0, 1), (2, 0.5, 0.0, 2)]);
    let mut ports = StubPorts::default();
    ports.env_events.insert(p(2), vec![BodyEnvEventKind::Death]);
    let c = ctx();
    let mut st = st0;
    let mut died = 0;
    for _ in 0..6 {
        let r = run(&st, vec![], &ports, &c);
        died += has(&r, Code::Died, Some(p(2)));
        for e in r
            .events
            .iter()
            .filter(|e| e.code.as_str() == "died" && e.actor == Some(p(2)))
        {
            assert!(
                e.data.get().get("cause").is_none(),
                "the port gave no cause: {e:?}"
            );
        }
        st = r.state;
        ports.env_events.clear();
    }
    assert_eq!(died, 1);
    let cxx = cx(&ports, &c, st.moment);
    assert!(!crate::predicates::alive(&cxx, &st, p(2)));
    let l = crate::outcome::losses(&cxx, &st);
    assert_eq!(l.killed, vec![p(2)]);
    assert!(l.wounded.is_empty());
    // the death is the contract status, not a sheet condition
    assert!(st.has_status(p(2), FightStatus::Dead));
    assert!(
        st.bodies[&p(2)].conditions.is_empty(),
        "{:?}",
        st.bodies[&p(2)].conditions
    );
}

#[test]
pub(in super::super) fn choke_death_is_reported_once_over_more_moments() {
    let ports = KernelPorts::new();
    let mut st = state(&[(1, 0.0, 0.0, 1), (2, 0.5, 0.0, 2)]);
    st.env.body.air_c = Some(20.0);
    let c = ctx();
    let mut died = 0;
    let mut after = 0;
    for _ in 0..140u32 {
        if let std::collections::btree_map::Entry::Vacant(v) = st.grabbed.entry(p(1)) {
            v.insert(Grab {
                target: p(2),
                what: GrabWhat::Body,
                item: None,
            });
            let b = st.bodies.get_mut(&p(2)).unwrap();
            b.conditions.insert(
                ck(cond::GRABBED),
                SheetCondition {
                    level: 1,
                    until_s: None,
                },
            );
            b.conditions.insert(
                ck(cond::PRONE),
                SheetCondition {
                    level: 1,
                    until_s: None,
                },
            );
        }
        let moves: BTreeMap<ActorId, Move> =
            [mv(p(1), MoveKind::Keep, at(p(2)), TargetKind::Enemy)]
                .into_iter()
                .collect();
        let r = resolve_moment(&st, &moves, &c, &ports).expect("resolves");
        died += r
            .events
            .iter()
            .filter(|e| e.code.as_str() == "died" && e.actor == Some(p(2)))
            .count();
        st = r.state;
        if st.has_status(p(2), FightStatus::Dead) {
            after += 1;
            if after > 5 {
                break;
            }
        }
    }
    assert!(after > 5, "the choke killed and five more moments ran");
    assert_eq!(died, 1);
    let cxx = Cx {
        p: &ports,
        ctx: &c,
        m: st.moment,
    };
    assert_eq!(crate::outcome::losses(&cxx, &st).killed, vec![p(2)]);
}

#[test]
pub(in super::super) fn unchased_leaver_keeps_going_until_out() {
    let mut st = state(&[(1, 0.0, 0.0, 1), (2, 0.5, 0.0, 2)]);
    let exit = place(&mut st, 1, -60.0, 0.0, 1.0, FightPlaceKind::Exit);
    let ports = StubPorts::default();
    let blind = |_: ActorId, _: ActorId| false;
    let c = ctx().with_percepts(&blind);
    let flee = mv(
        p(1),
        MoveKind::Flee,
        Some(TargetRef::Zone(exit)),
        TargetKind::Place,
    );
    let mut fled_events = 0;
    let mut out_at = None;
    for i in 0..12 {
        let r = run(&st, vec![flee.clone()], &ports, &c);
        fled_events += has(&r, Code::Fled, Some(p(1)));
        st = r.state;
        if i == 0 {
            assert!(
                st.has_status(p(1), FightStatus::Fled) && !st.has_status(p(1), FightStatus::Out)
            );
        }
        if st.has_status(p(1), FightStatus::Out) {
            out_at = Some(i);
            break;
        }
    }
    assert!(
        out_at.is_some_and(|i| i > 0),
        "reaches the exit later: {out_at:?} at {:?}",
        st.arena.pos[&p(1)]
    );
    assert!(st.arena.pos[&p(1)].dist(Xy::new(-60.0, 0.0)) <= 1.0 + 1e-9);
    assert_eq!(fled_events, 2, "fled once unchased, once at the exit");
}

#[test]
pub(in super::super) fn dead_shock_save_kills_a_fainted_body() {
    let mut st = state(&[(1, 0.0, 0.0, 1), (2, 5.0, 0.0, 2)]);
    {
        let b = st.bodies.get_mut(&p(1)).unwrap();
        b.blood_lost_l = 1.5;
        b.conditions.insert(
            ck(cond::FAINTED),
            SheetCondition {
                level: 1,
                until_s: None,
            },
        );
        b.conditions.insert(
            ck(cond::PRONE),
            SheetCondition {
                level: 1,
                until_s: None,
            },
        );
    }
    let mut ports = StubPorts::default();
    ports.shock.insert(p(1), ShockEffect::Dead);
    let c = ctx();
    let r = run(&st, vec![], &ports, &c);
    assert_eq!(has(&r, Code::Died, Some(p(1))), 1);
    assert_eq!(has(&r, Code::Shock, Some(p(1))), 0, "no recovery");
    let b = &r.state.bodies[&p(1)];
    assert!(
        !b.conditions.keys().any(|k| k.as_str() == "dead"),
        "the death is a status, not a condition"
    );
    assert!(
        b.conditions.contains_key(&ck(cond::FAINTED)),
        "the faint is not cleared"
    );
    assert!(r.state.has_status(p(1), FightStatus::Out));
    // The contract statuses carry the faint and the death too (requests/we-fight.md 1, 15).
    assert!(r.state.has_status(p(1), FightStatus::Dead));
    assert!(!r.state.active().contains(&p(1)));
    let r2 = run(&r.state, vec![], &ports, &c);
    assert_eq!(has(&r2, Code::Died, None), 0);
}

#[test]
pub(in super::super) fn cold_shock_costs_the_reaction_for_free_strikes() {
    let st = state(&[(1, 0.0, 0.0, 1), (2, 0.5, 0.0, 2)]);
    let mut ports = StubPorts::default();
    let c = ctx();
    let retreat = mv(p(1), MoveKind::Retreat, at(p(2)), TargetKind::Enemy);
    let r = run(&st, vec![retreat.clone()], &ports, &c);
    assert_eq!(
        has(&r, Code::FreeStrike, Some(p(2))),
        1,
        "control: the free strike happens"
    );
    ports
        .env_events
        .insert(p(2), vec![BodyEnvEventKind::ColdShock]);
    let r = run(&st, vec![retreat], &ports, &c);
    assert_eq!(has(&r, Code::ColdShock, Some(p(2))), 1);
    assert_eq!(
        has(&r, Code::FreeStrike, Some(p(2))),
        0,
        "gasping: no reaction left"
    );
    assert!(r
        .ops
        .iter()
        .any(|o| matches!(o, Op::Turn(a, t) if *a == p(2) && t.reaction == 0)));
}

/// A free strike is its own exchange: the attacker's strike and his free strike at the same leaver in one
/// moment are two records of the attack ledger with their own dice (they once shared the strike key).
#[test]
pub(in super::super) fn free_strike_is_its_own_exchange() {
    let st = state(&[(1, 0.0, 0.0, 1), (2, 0.5, 0.0, 2)]);
    let moves: BTreeMap<ActorId, Move> = [
        mv(p(2), MoveKind::Strike, at(p(1)), TargetKind::Enemy),
        mv(p(1), MoveKind::Retreat, at(p(2)), TargetKind::Enemy),
    ]
    .into_iter()
    .collect();
    let mut left = 0;
    for seed in 0..20u64 {
        let ports = KernelPorts::new();
        let c = FightCtx::new(Stream::root(WorldSeed(seed)), 3.0);
        let r = resolve_moment(&st, &moves, &c, &ports).expect("resolves");
        let codes: Vec<&str> = r.events.iter().map(|e| e.code.as_str()).collect();
        // a free strike that lands has its own code, one that does not is a miss
        let blows = r
            .events
            .iter()
            .filter(|e| {
                e.actor == Some(p(2))
                    && matches!(
                        e.code.as_str(),
                        "hit" | "free_strike" | "miss" | "dodged" | "parried"
                    )
            })
            .count();
        // who got away was struck at twice; only a blow that put him out keeps him from leaving
        if has(&r, Code::Retreat, Some(p(1))) == 1 {
            left += 1;
            assert_eq!(blows, 2, "seed {seed}: {codes:?}");
        }
        let ledger = ports.take_attacks();
        assert_eq!(
            ledger.len(),
            blows,
            "seed {seed}: every blow is an exchange: {codes:?}"
        );
        let keys: BTreeSet<_> = ledger.iter().map(|x| x.key()).collect();
        assert_eq!(keys.len(), blows, "seed {seed}");
    }
    assert!(left > 0, "nobody left: the test shows nothing");
}
