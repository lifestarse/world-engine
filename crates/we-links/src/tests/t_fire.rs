use crate::fire::acts::new_source;
use crate::fire::{self, FireBody, FireLabel, PlaceFire};
use crate::fixtures::*;
use crate::ids::{ActionId, FireId, PortFail, PortId, Target};
use crate::registry::{LinkWorld, PortCall, Primitive};
use crate::scene::{Intent, Moves, Scene, SceneEventKind};
use we_contracts::scales::ItemKind;
use we_core::geo::Xy;
use we_core::id::ActorId;
use we_environ::fire::sources::SourceKind;

fn campfire(s: &mut Scene, n: u32, x: f64, y: f64, kg: f64) -> FireId {
    let id = FireId::Kindled(n);
    s.fire.fires.insert(
        id,
        PlaceFire {
            body: FireBody::Source(new_source(SourceKind::Campfire, kg, 0.0, true)),
            at: Xy::new(x, y),
            label: FireLabel::Campfire,
            radius_m: 0.0,
        },
    );
    id
}

fn step(s: &mut Scene) -> Vec<crate::scene::SceneEvent> {
    let reg = crate::registry::standard();
    reg.before_inputs(s).unwrap();
    let ev = reg.resolve(s, &Moves::new()).unwrap();
    s.advance_clock();
    ev
}

#[test]
fn torch_power_is_mass_over_burn_time_times_heat() {
    let mut s = scene("torch");
    let a = add(&mut s, 1, 5.0, 5.0);
    let t = torch(&mut s, 1, a);
    let p = fire::held_power_w(&s.items[&t]).expect("torch power");
    let expect = 0.5 / 0.75 / 3600.0 * we_environ::fire::fuel::wood_ncv_dry_j_kg(0.0);
    assert!(
        (p - expect).abs() / expect < 0.02,
        "torch {p} W vs {expect} W"
    );
    fire::collect_held(&mut s);
    assert_eq!(s.fire.held.len(), 1);
    assert!((fire::power_of(&s, FireId::Hand(t)) - p).abs() < 1e-9);
    assert!(
        s.diag.is_empty(),
        "no gap for a complete torch: {:?}",
        s.diag
    );
    // a torch without a burn time has no power (no guessing)
    s.items.get_mut(&t).unwrap().burn_min = None;
    assert!(fire::held_power_w(&s.items[&t]).is_none());
}

#[test]
fn flux_is_capped_at_flame_contact() {
    assert!(fire::point_flux_kw_m2(1e9, 0.0) <= fire::FLAME_CONTACT_KW_M2);
    assert_eq!(fire::point_flux_kw_m2(1e9, 0.0), 50.0);
    // inverse square
    let (a, b) = (
        fire::point_flux_kw_m2(10_000.0, 1.0),
        fire::point_flux_kw_m2(10_000.0, 2.0),
    );
    assert!((a / b - 4.0).abs() < 1e-9);
    assert!((a - 0.3 * 10_000.0 / (4.0 * std::f64::consts::PI) / 1000.0).abs() < 1e-9);
}

#[test]
fn lantern_gives_light_without_heat() {
    let mut s = scene("lantern");
    let a = add(&mut s, 1, 5.0, 5.0);
    let l = give(&mut s, 1, "lantern", ItemKind::Light, 1.0, a);
    {
        let it = s.items.get_mut(&l).unwrap();
        it.closed_light = true;
        it.lumen = Some(60.0);
        it.state = we_contracts::scales::ItemState::Lit;
    }
    assert_eq!(fire::held_power_w(&s.items[&l]), Some(0.0));
    fire::collect_held(&mut s);
    assert_eq!(fire::flux_at(&s, a).0, 0.0);
}

#[test]
fn near_a_fire_burns_far_does_not() {
    let (mut st, mut data) = world();
    let mut s = scene("burn");
    let near = add(&mut s, 1, 10.0, 10.3);
    let far = add(&mut s, 2, 1.0, 1.0);
    begin(&mut s, &mut st, &mut data);
    let f = campfire(&mut s, 900, 10.0, 10.0, 20.0);
    assert!(
        fire::power_of(&s, f) > 1000.0,
        "a 20 kg stack burns with kW: {}",
        fire::power_of(&s, f)
    );
    let (q_near, nearest) = fire::flux_at(&s, near);
    assert!(q_near > fire::CONTINUOUS_SAFE_KW_M2 && q_near <= 50.0);
    assert_eq!(nearest, Some(f));
    assert!(fire::flux_at(&s, far).0 < fire::CONTINUOUS_SAFE_KW_M2);
    let mut burned = vec![];
    for _ in 0..20 {
        for e in step(&mut s) {
            if let SceneEventKind::Burned { degree } = e.kind {
                burned.push((e.actor, degree));
            }
        }
    }
    assert!(
        burned.iter().any(|(a, _)| *a == Some(near)),
        "the near one is burned"
    );
    assert!(
        burned.iter().all(|(a, _)| *a != Some(far)),
        "the far one is not"
    );
    assert!(s.actors[&near].extra_heat_w > 0.0);
    assert!(s.actors[&near].heat_pain > 0.0 && s.actors[&near].heat_pain <= 1.0);
    assert_eq!(s.actors[&far].heat_pain, 0.0);
    assert!(s.actors[&near]
        .sheet
        .wounds
        .iter()
        .any(|w| w.kind == we_contracts::scales::WoundKind::Burn));
    // degrees only deepen, one Burned event per new degree
    let degs: Vec<u8> = burned.iter().map(|b| b.1).collect();
    let mut sorted = degs.clone();
    sorted.sort();
    sorted.dedup();
    assert_eq!(degs, sorted);
}

#[test]
fn step_away_is_offered_in_dangerous_heat_and_moves_away() {
    let (mut st, mut data) = world();
    let mut s = scene("away");
    let a = add(&mut s, 1, 10.0, 10.4);
    let reg = begin(&mut s, &mut st, &mut data);
    assert!(!reg
        .offers(&s, a)
        .iter()
        .any(|r| r.action == ActionId::FireStepAway));
    campfire(&mut s, 900, 10.0, 10.0, 20.0);
    assert!(reg
        .offers(&s, a)
        .iter()
        .any(|r| r.action == ActionId::FireStepAway));
    let d0 = s.pos(a).unwrap().dist(Xy::new(10.0, 10.0));
    let r = reg
        .apply(
            &mut s,
            a,
            &Intent::new(ActionId::FireStepAway, Target::None),
        )
        .unwrap();
    assert!(r.done);
    let d1 = s.pos(a).unwrap().dist(Xy::new(10.0, 10.0));
    assert!(
        (d1 - d0 - 1.4 * 6.0).abs() < 1e-6,
        "one walk step away: {d0} -> {d1}"
    );
}

/// A leg that carries nobody takes no step away from the heat: in panic he presses his wound instead of
/// choosing a step that moves him nowhere.
#[test]
fn who_cannot_walk_is_offered_no_step_away_and_presses_his_wound() {
    use crate::attend::utility_policy;
    use we_contracts::effect::WoundSpec;
    use we_contracts::scales::{FearState, WoundKind};
    let mut s = scene("away-lame");
    let a = add(&mut s, 1, 10.0, 10.4);
    campfire(&mut s, 900, 10.0, 10.0, 20.0);
    let leg = WoundSpec {
        id: None,
        part: Some(we_core::scale::BodyPart::LeftLeg),
        kind: WoundKind::Blunt,
        severity: 5,
        bleed_ml_min: 40.0,
        dirty_water: false,
    };
    assert!(crate::hazards::put_wound(&mut s, a, "test.leg", 0, &leg));
    s.actors.get_mut(&a).unwrap().fear = FearState::Panic;
    let reg = crate::registry::standard();
    assert_eq!(
        utility_policy(reg, &mut s, a).map(|i| i.action),
        Some(ActionId::FireStepAway)
    );
    let x = s.actors.get_mut(&a).unwrap();
    (x.walk_ms, x.run_ms) = (Some(0.0), Some(0.0));
    assert!(!reg
        .offers(&s, a)
        .iter()
        .any(|r| r.action == ActionId::FireStepAway));
    assert_eq!(
        utility_policy(reg, &mut s, a).map(|i| (i.action, i.target)),
        Some((ActionId::PressWound, Target::Myself))
    );
}

#[test]
fn smoke_goes_downwind_only() {
    let mut s = scene("smoke");
    s.config.crackle_db_1m = Some(50.0);
    campfire(&mut s, 900, 10.0, 10.0, 20.0);
    let em = fire::sources(&mut s);
    let e = em
        .iter()
        .find(|e| e.smell.is_some())
        .expect("a wood fire smells");
    // wind FROM the north (0 deg) carries the smoke south
    let north = fire::smell_strength(&s, e, Xy::new(10.0, 18.0));
    let south = fire::smell_strength(&s, e, Xy::new(10.0, 2.0));
    assert!(south > 0.0, "downwind smells: {south}");
    assert_eq!(north, 0.0, "upwind does not");
    // doubling the wind halves the strength (concentration ~ 1/u)
    s.env.as_mut().unwrap().wind_ms = 6.0;
    let south2 = fire::smell_strength(&s, e, Xy::new(10.0, 2.0));
    assert!(
        (south2 / south - 0.5).abs() < 0.05,
        "ratio {}",
        south2 / south
    );
    // calm: no plume, and the gap is recorded
    s.env.as_mut().unwrap().wind_ms = 0.5;
    let em = fire::sources(&mut s);
    assert!(em
        .iter()
        .all(|e| !matches!(e.smell, Some(fire::SmellOf::Plume { .. }))));
    assert!(!s.diag.is_empty());
}

#[test]
fn indoor_smell_fills_the_room() {
    let mut s = room("smell");
    campfire(&mut s, 900, 3.0, 3.0, 5.0);
    let em = fire::sources(&mut s);
    let e = em.iter().find(|e| e.smell.is_some()).unwrap();
    match e.smell {
        Some(fire::SmellOf::Indoor { range_m }) => {
            assert!((range_m - 6.0 * std::f64::consts::SQRT_2).abs() < 1e-9)
        }
        ref o => panic!("indoor smell expected, got {o:?}"),
    }
}

fn kindle_until_lit(s: &mut Scene, a: ActorId) -> Option<FireId> {
    let reg = crate::registry::standard();
    for _ in 0..200 {
        let r = reg
            .apply(s, a, &Intent::new(ActionId::FireKindle, Target::None))
            .unwrap();
        if r.done {
            return r.target.fire();
        }
        if r.reason.is_some() {
            return None;
        }
        s.advance_clock();
    }
    None
}

#[test]
fn kindle_needs_wood_and_dry_wood() {
    let (mut st, mut data) = world();
    let mut s = scene("kindle");
    let a = add(&mut s, 1, 5.0, 5.0);
    let reg = begin(&mut s, &mut st, &mut data);
    torch(&mut s, 1, a);
    fire::collect_held(&mut s);
    // no wood: no offer
    assert!(!reg
        .offers(&s, a)
        .iter()
        .any(|r| r.action == ActionId::FireKindle));
    let p = plank(&mut s, 2, 2.0, a);
    assert!(reg
        .offers(&s, a)
        .iter()
        .any(|r| r.action == ActionId::FireKindle));
    // wet without a known soak: refused before any roll, the plank stays
    s.items.get_mut(&p).unwrap().wet = true;
    let r = reg
        .apply(&mut s, a, &Intent::new(ActionId::FireKindle, Target::None))
        .unwrap();
    assert_eq!((r.done, r.reason.clone()), (false, Some(PortFail::Wet)));
    assert!(s.items.contains_key(&p));
    // soaked through: fails before the roll and the plank stays
    s.items.get_mut(&p).unwrap().soak_kg = Some(20.0);
    let r = reg
        .apply(&mut s, a, &Intent::new(ActionId::FireKindle, Target::None))
        .unwrap();
    assert!(!r.done);
    assert!(s.items.contains_key(&p));
    // dry: lit sooner or later; M0 = the wood mass; the wood is used up
    let it = s.items.get_mut(&p).unwrap();
    it.wet = false;
    it.soak_kg = None;
    let fid = kindle_until_lit(&mut s, a).expect("kindled with a flame at hand");
    assert!(matches!(fid, FireId::Kindled(_)));
    assert!(!s.items.contains_key(&p));
    assert!(s.consumed.contains(&p));
    match &s.fire.fires[&fid].body {
        FireBody::Source(src) => {
            assert!((src.fuel_kg - 2.0).abs() < 1e-9);
            assert!(src.lit);
            assert_eq!(src.moisture_pct, 0.0);
        }
        o => panic!("{o:?}"),
    }
}

#[test]
fn feed_grows_the_stack_and_mixes_moisture() {
    let (mut st, mut data) = world();
    let mut s = scene("feed");
    let a = add(&mut s, 1, 10.0, 10.5);
    let reg = begin(&mut s, &mut st, &mut data);
    let f = campfire(&mut s, 900, 10.0, 10.0, 4.0);
    let fuel = |s: &Scene| match &s.fire.fires[&f].body {
        FireBody::Source(src) => (src.fuel_kg, src.moisture_pct),
        _ => unreachable!(),
    };
    let p = plank(&mut s, 2, 1.0, a);
    assert!(reg.offers(&s, a).contains(&crate::scene::OfferRow {
        action: ActionId::FireFeed,
        target: Target::Fire(f)
    }));
    let r = reg
        .apply(&mut s, a, &Intent::new(ActionId::FireFeed, Target::Fire(f)))
        .unwrap();
    assert!(r.done);
    assert!(!s.items.contains_key(&p));
    assert_eq!(fuel(&s), (5.0, 0.0), "dry into dry stays 0 %");
    // a wet log mixes moisture by mass
    let p2 = plank(&mut s, 3, 1.0, a);
    {
        let it = s.items.get_mut(&p2).unwrap();
        it.wet = true;
        it.soak_kg = Some(0.3);
    }
    assert!(
        reg.apply(&mut s, a, &Intent::new(ActionId::FireFeed, Target::Fire(f)))
            .unwrap()
            .done
    );
    let (kg, m) = fuel(&s);
    assert!((kg - 6.0).abs() < 1e-9);
    assert!(m > 0.0 && m < 30.0, "mixture moisture {m} %");
    assert!((m - fire::acts::wood_moisture_pct(&[(0.0, 5.0), (0.3, 1.0)])).abs() < 1e-9);
}

#[test]
fn a_room_fire_step_error_is_a_gap() {
    // stubs:S18: the building step's error is no longer dropped
    use crate::registry::Link;
    let (mut st, mut data) = world();
    let mut s = room("house_err");
    let a = add(&mut s, 1, 3.0, 3.0);
    let reg = begin(&mut s, &mut st, &mut data);
    torch(&mut s, 1, a);
    fire::collect_held(&mut s);
    assert!(
        reg.apply(&mut s, a, &Intent::new(ActionId::FireSet, Target::House))
            .unwrap()
            .done
    );
    assert!(s.fire.room.as_ref().unwrap().any_burning());
    step(&mut s);
    assert!(!s.diag.iter().any(|d| d.code == "fire.room_step"));
    s.step_s = 0.0;
    crate::fire::acts::FireActsLink
        .resolve(&mut s, &crate::scene::Moves::new())
        .unwrap();
    assert!(s.diag.iter().any(|d| d.code == "fire.room_step"));
}

#[test]
fn house_fire_makes_a_room_source_that_only_quenching_ends() {
    let (mut st, mut data) = world();
    let mut s = room("house");
    let a = add(&mut s, 1, 3.0, 3.0);
    let reg = begin(&mut s, &mut st, &mut data);
    assert!(
        s.fire.room.is_some(),
        "a room place builds the spread model"
    );
    torch(&mut s, 1, a);
    fire::collect_held(&mut s);
    assert!(reg.offers(&s, a).contains(&crate::scene::OfferRow {
        action: ActionId::FireSet,
        target: Target::House
    }));
    assert!(
        reg.apply(&mut s, a, &Intent::new(ActionId::FireSet, Target::House))
            .unwrap()
            .done
    );
    assert!(s.fire.room.as_ref().unwrap().any_burning());
    for _ in 0..5 {
        step(&mut s);
    }
    assert!(
        s.fire.fires.get(&FireId::Room).is_some_and(|f| f.lit()),
        "the room source appears and the step never puts it out"
    );
    assert!(fire::power_of(&s, FireId::Room) > 0.0);
    // flee is offered and moves toward the door
    assert!(reg
        .offers(&s, a)
        .iter()
        .any(|r| r.action == ActionId::FireFlee));
    let door = s.door_xy.unwrap();
    let d0 = s.pos(a).unwrap().dist(door);
    assert!(
        reg.apply(&mut s, a, &Intent::new(ActionId::FireFlee, Target::None))
            .unwrap()
            .done
    );
    assert!(s.pos(a).unwrap().dist(door) < d0);
}

/// Who sets fire to the house reports the ignition, and the step does not repeat it; a room that
/// nobody lit by an action is reported by the step.
#[test]
fn the_ignition_of_a_house_is_told_once() {
    let lit = SceneEventKind::FireLit { fire: FireId::Room };
    for by_action in [true, false] {
        let (mut st, mut data) = world();
        let mut s = room("house_once");
        let a = add(&mut s, 1, 3.0, 3.0);
        let reg = begin(&mut s, &mut st, &mut data);
        if by_action {
            torch(&mut s, 1, a);
            fire::collect_held(&mut s);
            let r = reg
                .apply(&mut s, a, &Intent::new(ActionId::FireSet, Target::House))
                .unwrap();
            assert_eq!((r.done, r.public.as_ref()), (true, Some(&lit)));
        } else {
            assert!(fire::acts::ignite_room(&mut s, None));
        }
        let told: usize = (0..5)
            .map(|_| step(&mut s).iter().filter(|e| e.kind == lit).count())
            .sum();
        assert_eq!(told, usize::from(!by_action), "by action: {by_action}");
    }
}

#[test]
fn carbon_monoxide_knocks_out_once() {
    let (mut st, mut data) = world();
    let mut s = room("co");
    let a = add(&mut s, 1, 1.0, 1.0);
    begin(&mut s, &mut st, &mut data);
    assert!(fire::acts::ignite_room(&mut s, Some(Xy::new(5.0, 5.0))));
    let mut downs = 0;
    for _ in 0..3000 {
        for e in step(&mut s) {
            if e.kind == SceneEventKind::CoDown {
                downs += 1;
                assert_eq!(e.actor, Some(a));
            }
        }
        if downs > 0 && s.moment.is_multiple_of(50) {
            break;
        }
    }
    let fed = s.fire.fed.get(&a).copied().unwrap_or(0.0);
    if downs == 0 {
        // the fire died before the dose was reached: the dose only ever grew while smoke was there
        assert!(fed < 1.0, "FED {fed} >= 1 must knock out");
    } else {
        assert_eq!(downs, 1, "CoDown is said once");
        assert!(s.actors[&a].unconscious);
        assert!(s.fire.down.contains(&a));
    }
}

#[test]
fn held_torch_burns_down_after_its_burn_time() {
    let (mut st, mut data) = world();
    let mut s = scene("burn_down");
    s.step_s = 60.0;
    let a = add(&mut s, 1, 5.0, 5.0);
    begin(&mut s, &mut st, &mut data);
    let t = torch(&mut s, 1, a);
    let mut out = false;
    for _ in 0..50 {
        for e in step(&mut s) {
            if matches!(e.kind, SceneEventKind::FireOut { fire: FireId::Hand(i), .. } if i == t) {
                out = true;
            }
        }
    }
    assert!(out, "a 45 min torch is out within 50 min");
    assert!(!s.items.contains_key(&t) || !s.items[&t].lit());
    let reg = crate::registry::standard();
    let mut w = LinkWorld::new(&mut st, &mut data);
    reg.scene_end(&mut s, &mut w, None).unwrap();
}

// ---------------------------------------------------------------- ports: which fire

/// A lit flame of 500 W (small: it goes out without water) at x metres along the arena.
fn small_flame(s: &mut Scene, id: FireId, x: f64, label: FireLabel) {
    let mut src = new_source(SourceKind::Campfire, 0.1, 0.0, true);
    src.power_w = Some(500.0);
    s.fire.fires.insert(
        id,
        PlaceFire {
            body: FireBody::Source(src),
            at: Xy::new(x, 5.0),
            label,
            radius_m: 0.0,
        },
    );
}

fn quench_port(s: &mut Scene, a: ActorId, call: &PortCall) -> Vec<FireId> {
    let r = crate::registry::standard().call_port(s, a, PortId::FireQuench, call);
    assert!(r.ok, "{r:?}");
    s.fire
        .fires
        .iter()
        .filter(|(_, f)| f.lit())
        .map(|(id, _)| *id)
        .collect()
}

#[test]
fn the_quench_port_without_a_target_takes_the_nearest_fire_it_can_quench() {
    // burning clothes are quenched by person: the burning thing goes out, though the cloth is nearer
    let mut s = scene("quench-cloth");
    let a = add(&mut s, 1, 5.0, 5.0);
    small_flame(&mut s, FireId::Cloth(1), 5.1, FireLabel::BurningCloth);
    small_flame(&mut s, FireId::Thing(1), 5.4, FireLabel::BurningThing);
    assert_eq!(
        quench_port(&mut s, a, &PortCall::default()),
        vec![FireId::Cloth(1)]
    );
    // the nearer of two campfires, not the lower id
    let mut s = scene("quench-nearest");
    let a = add(&mut s, 1, 5.0, 5.0);
    small_flame(&mut s, FireId::Kindled(1), 5.6, FireLabel::Campfire);
    small_flame(&mut s, FireId::Kindled(2), 5.3, FireLabel::Campfire);
    assert_eq!(
        quench_port(&mut s, a, &PortCall::default()),
        vec![FireId::Kindled(1)]
    );
}

#[test]
fn the_quench_port_puts_out_the_fire_named_as_destination() {
    let mut s = scene("quench-named");
    let a = add(&mut s, 1, 5.0, 5.0);
    small_flame(&mut s, FireId::Kindled(1), 5.6, FireLabel::Campfire);
    small_flame(&mut s, FireId::Kindled(2), 5.3, FireLabel::Campfire);
    let call = PortCall {
        destination: Target::Fire(FireId::Kindled(1)),
        ..Default::default()
    };
    assert_eq!(quench_port(&mut s, a, &call), vec![FireId::Kindled(2)]);
}

#[test]
fn the_quench_port_refuses_when_no_fire_is_in_reach() {
    let mut s = scene("quench-far");
    let a = add(&mut s, 1, 5.0, 5.0);
    small_flame(&mut s, FireId::Kindled(1), 15.0, FireLabel::Campfire);
    let r =
        crate::registry::standard().call_port(&mut s, a, PortId::FireQuench, &PortCall::default());
    assert_eq!((r.ok, r.reason), (false, Some(PortFail::NoReach)));
    assert!(s.fire.fires[&FireId::Kindled(1)].lit());
}

#[test]
fn the_heat_port_uses_the_nearest_fire_not_the_lowest_id() {
    let mut s = scene("heat-nearest");
    let a = add(&mut s, 1, 5.0, 5.0);
    for (n, x, w) in [(1, 5.6, 900.0), (2, 5.3, 400.0)] {
        let mut src = new_source(SourceKind::Campfire, 0.1, 0.0, true);
        src.power_w = Some(w);
        s.fire.fires.insert(
            FireId::Kindled(n),
            PlaceFire {
                body: FireBody::Source(src),
                at: Xy::new(x, 5.0),
                label: FireLabel::Campfire,
                radius_m: 0.0,
            },
        );
    }
    let want = fire::power_of(&s, FireId::Kindled(2));
    let r = crate::registry::standard().call_port(
        &mut s,
        a,
        PortId::FireHeat,
        &PortCall {
            primitive: Primitive::Query,
            ..Default::default()
        },
    );
    assert!(r.ok, "{r:?}");
    assert_eq!(r.data.get("power_w"), Some(&want));
    assert_ne!(want, fire::power_of(&s, FireId::Kindled(1)));
}

/// Who makes no fire kindles and feeds none, and a home of such people has no lit hearth; one man in the
/// room is enough to light it.
#[test]
fn a_scene_fire_needs_a_kind_that_makes_fire() {
    let mut s = scene("kinds-and-fire");
    let a = add(&mut s, 1, 5.0, 5.0);
    torch(&mut s, 1, a);
    let wood = plank(&mut s, 2, 2.0, a);
    fire::collect_held(&mut s);
    make_native(&mut s, a, 81, "flyer");
    let reg = crate::registry::standard();
    assert!(!reg
        .offers(&s, a)
        .iter()
        .any(|r| r.action == ActionId::FireKindle));
    let r = reg
        .apply(&mut s, a, &Intent::new(ActionId::FireKindle, Target::None))
        .unwrap();
    assert_eq!((r.done, r.reason), (false, Some(PortFail::Species)));
    assert!(s.fire.fires.is_empty() && s.items.contains_key(&wood));
    // a lit fire beside him: he does not feed it either
    let f = campfire(&mut s, 900, 5.5, 5.0, 4.0);
    let fuel = |s: &Scene| match &s.fire.fires[&f].body {
        FireBody::Source(src) => src.fuel_kg,
        _ => unreachable!(),
    };
    let r = reg
        .apply(&mut s, a, &Intent::new(ActionId::FireFeed, Target::Fire(f)))
        .unwrap();
    assert_eq!((r.done, r.reason), (false, Some(PortFail::Species)));
    assert_eq!(fuel(&s), 4.0);
    // the same body of the template people lights it
    s.fire.fires.clear();
    s.actors.get_mut(&a).unwrap().species = None;
    assert!(kindle_until_lit(&mut s, a).is_some());

    // the hearth of a cold evening room, through the start of the scene
    let hearths = |men: bool, flyers: bool| {
        let (mut st, mut data) = world();
        let mut s = room("hearth-kinds");
        s.outside.as_mut().unwrap().air_c = -5.0;
        s.tech = we_contracts::genesis::TechTier::Medieval;
        if men {
            add(&mut s, 1, 3.0, 3.0);
        }
        if flyers {
            let b = add(&mut s, 2, 2.0, 2.0);
            make_native(&mut s, b, 81, "flyer");
        }
        begin(&mut s, &mut st, &mut data);
        s.fire
            .fires
            .iter()
            .filter(|(id, f)| matches!(id, FireId::World(..)) && f.lit())
            .count()
    };
    assert_eq!(hearths(false, true), 0);
    assert!(hearths(true, false) > 0 && hearths(true, true) > 0);
}
