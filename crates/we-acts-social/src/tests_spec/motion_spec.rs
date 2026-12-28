//! Spec cases of motion acts: fords, boats, mounts, rolling, jumps, climbing falls, traces, sneaking, offers and carts.

use super::*;
use crate::motion::*;
use we_core::scale::Difficulty;

fn z(n: u64) -> Ent {
    Ent::Item(ItemId(n))
}
fn me() -> MFacts {
    MFacts { g: Some(G0), ..MFacts::new(MActor::human(p(1))) }
}

/// No gravity is made up: an actor alone does not know his planet.
#[test]
fn a_jump_needs_the_gravity_of_the_planet() {
    let f = MFrame::new(MCls::Jump, p(1));
    let x = MFacts::new(MActor::human(p(1)));
    assert_eq!((x.g, cost(&f, &x).gap), (None, Some(Gap::new("planet", &["g"]))));
}
fn zone(id: u64, depth: f64, flow: f64) -> PEnt {
    let mut e = PEnt::new(EntKind::Zone, z(id)).at(10.0);
    e.depth_m = Some(depth);
    e.flow_ms = Some(flow);
    e.crossing_m = Some(20.0);
    e
}

#[test]
fn ford_too_deep_and_no_ford() {
    let x = me().with(zone(1, 2.0, 0.2));
    let r = judge(&MFrame::new(MCls::Ford, p(1)).dest(z(1)), &x).unwrap_err();
    assert_eq!(r.reason, MReason::TooDeep);
    let y = me().with(PEnt::new(EntKind::Place, z(2)).at(10.0));
    let r = judge(&MFrame::new(MCls::Ford, p(1)).dest(z(2)), &y).unwrap_err();
    assert_eq!(r.reason, MReason::NoFord);
}

fn boat(sail: bool) -> PEnt {
    let mut b = PEnt::new(EntKind::Thing, z(5)).tag("boat").at(1.0);
    if sail {
        b = b.tag("sail");
    }
    b.in_water = true;
    b.boat_ms = Some(1.5);
    b
}

#[test]
fn sail_needs_sail_and_wind() {
    let mut x = me().with(boat(false));
    x.actor.aboard = Some(z(5));
    x.place.wind_ms = 5.0;
    let r = judge(&MFrame::new(MCls::Sail, p(1)).inst(z(5)), &x).unwrap_err();
    assert_eq!(r.reason, MReason::NoSail);
    let mut y = me().with(boat(true));
    y.actor.aboard = Some(z(5));
    y.place.wind_ms = 0.2;
    let r = judge(&MFrame::new(MCls::Sail, p(1)).inst(z(5)), &y).unwrap_err();
    assert_eq!(r.reason, MReason::NoWind);
}

#[test]
fn wild_horse_is_extreme_not_refused() {
    let mut h = PEnt::new(EntKind::Beast, z(7)).at(1.0).mass(500.0);
    h.temper = Some(Temper::Wild);
    let x = me().with(h);
    let f = MFrame::new(MCls::Mount, p(1)).inst(z(7));
    judge(&f, &x).unwrap();
    assert_eq!(check_spec(&f, &x, None).unwrap().difficulty, Difficulty::Extreme);
}

#[test]
fn roll_someones_barrel_flags_use_of_others() {
    let mut b = PEnt::new(EntKind::Thing, z(8)).tag("barrel").at(1.0).mass(60.0);
    b.owner = Some(p(9));
    let x = me().with(b);
    let f = MFrame::new(MCls::Roll, p(1)).patient(z(8));
    judge(&f, &x).unwrap();
    let fl = society_flags(&f, &x);
    assert!(fl.iter().any(|g| matches!(g, SocietyFlag::UseOfOthers { owner, .. } if *owner == p(9))), "{fl:?}");
}

#[test]
fn forced_degrees_jump_and_ford() {
    let f = MFrame::new(MCls::Jump, p(1));
    let x = me();
    let mut k = MCost::default();
    k.jump = Some(JumpCalc { margin: 2.0, drop_m: 0.0, into_water: false, reach_m: 2.0 });
    assert_eq!(forced_degree(&f, &x, &k), Some(Degree::Fumble));
    k.jump = Some(JumpCalc { margin: 0.5, drop_m: 0.0, into_water: false, reach_m: 2.0 });
    assert_eq!(forced_degree(&f, &x, &k), None);
    let y = me().with(zone(1, 1.0, 2.0));
    let g = MFrame::new(MCls::Ford, p(1)).dest(z(1));
    assert_eq!(forced_degree(&g, &y, &MCost::default()).map(Degree::value), Some(-3));
}

#[test]
fn ford_process_progress_by_degree() {
    let x = me().with(zone(1, 0.5, 0.2));
    let f = MFrame::new(MCls::Ford, p(1)).dest(z(1));
    let k = MCost { seconds: Some(40.0), speed_ms: 0.5, metres: Some(20.0), met: Some(Met::Ford), process: true, ..MCost::default() };
    let o = outcome(&f, &x, Some(1), &k);
    let pr = o.process.clone().unwrap();
    assert!((pr.done_m - 3.0).abs() < 1e-9 && !pr.finished, "{pr:?}");
    let o = outcome(&f, &x, Some(-1), &k);
    let pr = o.process.unwrap();
    assert!((pr.done_m - 1.5).abs() < 1e-9 && !pr.finished, "{pr:?}");
}

#[test]
fn climb_fall_wounds_on_soil() {
    let tree = { let mut t = PEnt::new(EntKind::Thing, z(3)).tag("tree").at(1.0); t.height_m = Some(4.0); t };
    let x = me().with(tree);
    let f = MFrame::new(MCls::Climb, p(1)).dest(z(3));
    let k = cost(&f, &x);
    assert!(k.up_m > 0.0, "{k:?}");
    let o = outcome(&f, &x, Some(-3), &k);
    let w = o.effects.iter().find_map(|e| match e { SocEffect::Wound { who, wound } if *who == Ent::Actor(p(1)) => Some(wound.clone()), _ => None }).expect("fall wound");
    assert_eq!(w.cause, "fall:soil");
    assert!(w.severity >= 1);
    assert_eq!(o.result, "fumble");
}

/// The same fall from the saddle is harder on a heavy planet; without a gravity it is a gap, not the Earth's wound.
#[test]
fn a_fall_hurts_by_the_gravity_of_the_planet() {
    let f = MFrame::new(MCls::Ride, p(1));
    let fall = |g: Option<f64>| {
        let x = MFacts { g, ..me() };
        let o = outcome(&f, &x, Some(-3), &MCost::default());
        let sev = o.effects.iter().find_map(|e| match e { SocEffect::Wound { wound, .. } => Some(wound.severity), _ => None });
        (sev, o.gaps)
    };
    let (moon, home, heavy) = (fall(Some(1.62)), fall(Some(G0)), fall(Some(4.0 * G0)));
    assert!(moon.0 <= home.0 && home.0 < heavy.0, "{moon:?} {home:?} {heavy:?}");
    assert!(home.1.is_empty());
    assert_eq!(fall(None), (None, vec![Gap::new("planet", &["g"])]));
}

#[test]
fn drag_and_row_traces() {
    let f = MFrame::new(MCls::Drag, p(1));
    let mut mud = me();
    mud.place.surface = MSurface::Mud;
    let mut dry = me();
    dry.place.surface = MSurface::Soil;
    let mut rain = mud.clone();
    rain.place.rain_mm_h = 4.0;
    let tm = trace_of(&f, &mud, Some(1), 5.0).unwrap();
    let td = trace_of(&f, &dry, Some(1), 5.0).unwrap();
    let tr = trace_of(&f, &rain, Some(1), 5.0).unwrap();
    assert!(tm.fade_min > td.fade_min && td.fade_min > 0.0);
    assert!(tr.fade_min < tm.fade_min);
    assert!(trace_of(&f, &mud, Some(1), 0.0).is_none());
    let r = trace_of(&MFrame::new(MCls::Row, p(1)), &dry, Some(1), 5.0).unwrap();
    assert_eq!(r.meaning.as_deref(), Some("water"));
}

#[test]
fn sneak_signature_by_degree() {
    let f = MFrame::new(MCls::Sneak, p(1));
    let s = signature(&f, Some(2));
    assert_eq!(s.loud, 0);
    assert!(s.stealth);
    let s = signature(&f, Some(-1));
    assert!(s.loud >= 1 && !s.stealth);
}

#[test]
fn offer_ford_first_and_rich() {
    let mut horse = PEnt::new(EntKind::Beast, z(7)).at(1.0).mass(500.0);
    horse.temper = Some(Temper::Tame);
    let tree = { let mut t = PEnt::new(EntKind::Thing, z(3)).tag("tree").at(2.0); t.height_m = Some(4.0); t };
    let x = me().with(zone(1, 0.5, 0.2)).with(horse).with(PEnt::new(EntKind::Thing, z(8)).tag("barrel").at(1.0).mass(60.0)).with(tree).with(boat(false));
    let rows = offer(&x);
    assert_eq!(rows.first().map(|r| r.cls.as_str()), Some("motion.ford"), "{rows:?}");
    for c in ["motion.mount", "motion.roll", "motion.climb", "motion.row"] {
        assert!(rows.iter().any(|r| r.cls == c), "missing {c}: {rows:?}");
    }
    assert!(!rows.iter().any(|r| r.cls == "motion.dismount"));
    assert_eq!(rows, offer(&x));
}

fn cart_facts(cart_kg: Option<f64>, beast_kg: Option<f64>, beast: bool, cargo: f64) -> MFacts {
    let mut cart = PEnt::new(EntKind::Thing, z(20)).tag("cart").at(1.0);
    cart.mass_kg = cart_kg;
    if beast {
        cart.draft = Some(z(21));
    }
    let mut x = me().with(cart);
    if beast {
        let mut b = PEnt::new(EntKind::Beast, z(21)).at(2.0);
        b.mass_kg = beast_kg;
        x = x.with(b);
    }
    if cargo > 0.0 {
        let mut c = PEnt::new(EntKind::Thing, z(22)).mass(cargo);
        c.holder = Some(z(20));
        x = x.with(c);
    }
    x
}

#[test]
fn cart_speed_unloaded_loaded_and_too_heavy() {
    let f = { let mut f = MFrame::new(MCls::Drive, p(1)).inst(z(20)); f.amount = Some(100.0); f.manner = Some(MManner::Away); f };
    let x = cart_facts(Some(400.0), Some(500.0), true, 0.0);
    let k0 = cost(&f, &x);
    assert!(k0.gap.is_none() && k0.refuse.is_none(), "{k0:?}");
    assert_eq!(k0.speed_ms, we_space::transport::STEP_MS);
    let y = cart_facts(Some(400.0), Some(500.0), true, 1500.0);
    let k1 = cost(&f, &y);
    let want = we_space::transport::cart_speed_ms_g(400.0 + 1500.0 + 70.0, 500.0, y.place.surface.crr(), 0.0, we_space::transport::STEP_MS, G0).unwrap();
    assert!((k1.speed_ms - want).abs() < 1e-12, "{} {want}", k1.speed_ms);
    assert!(k1.speed_ms > 0.0 && k1.speed_ms < k0.speed_ms);
    let w = cart_facts(Some(400.0), Some(500.0), true, 10_000.0);
    let k2 = cost(&f, &w);
    assert_eq!(k2.refuse, Some(MReason::CantMove));
    assert_eq!(k2.seconds, Some(w.step_s));
    assert_eq!(k2.speed_ms, 0.0);
}

#[test]
fn cart_gaps_name_each_missing_value() {
    let f = MFrame::new(MCls::Drive, p(1)).inst(z(20));
    let k = cost(&f, &cart_facts(None, Some(500.0), true, 0.0));
    assert_eq!(k.gap.unwrap().missing, vec!["cart.mass_kg".to_string()]);
    let k = cost(&f, &cart_facts(Some(400.0), None, true, 0.0));
    assert_eq!(k.gap.unwrap().missing, vec!["draft.mass_kg".to_string()]);
    let k = cost(&f, &cart_facts(Some(400.0), Some(500.0), false, 0.0));
    assert_eq!(k.gap.unwrap().missing, vec!["draft".to_string()]);
    let mut x = cart_facts(Some(400.0), Some(500.0), true, 0.0);
    x.g = None;
    let k = cost(&f, &x);
    assert_eq!(k.gap.unwrap().missing, vec!["g".to_string()]);
}
