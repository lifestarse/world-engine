use super::*;
use crate::elements::{data, outcome, judge, ElFacts, ElFrame, ElItem};
use we_contracts::actions::TargetRef;
use we_core::id::{ActorId, ItemId, PersonId};
use we_core::scale::Degree;

fn item(n: u64) -> TargetRef {
    TargetRef::Item(ItemId(n))
}

fn call(port: &str, cls: &str, prim: &str, roles: &[(&str, TargetRef)]) -> PortCall {
    PortCall {
        family: crate::common::ELEMENTS.into(),
        port: port.into(),
        cls: cls.into(),
        n: 0,
        primitive: prim.into(),
        roles: roles.iter().map(|(k, v)| (k.to_string(), v.clone())).collect(),
        manner: None,
        amount: None,
        topic: None,
        check: None,
        degree: None,
        grade: Some(ElGrade::Full),
        seconds: None,
        open: false,
        method: None,
        tool: None,
        met: "light".into(),
        met_detail: None,
        physics: data().world.physics.clone(),
    }
}

#[test]
fn only_the_key_step_changes_state() {
    let mut p = LocalPorts::default();
    let r = p.call(&call("fire.kindle", "el.kindle", "grasp", &[("patient", item(1))]));
    assert!(r.ok && r.effects.is_empty());
    assert!(p.fires.is_empty());
    let r = p.call(&call("fire.kindle", "el.kindle", "ignite", &[("patient", item(5))]));
    assert!(r.ok);
    assert!(p.fires["t5"].lit);
    assert!(!p.call(&call("fire.nothing", "el.x", "ignite", &[])).ok);
}

#[test]
fn fire_burns_down_feeds_fans_and_quenches() {
    let mut p = LocalPorts::default();
    p.call(&call("fire.kindle", "el.kindle", "ignite", &[("patient", item(5))]));
    // 1 kg at 5 kW and 16 MJ/kg lasts 3200 s.
    p.tick(3000.0);
    assert!(p.fires["t5"].lit);
    p.tick(300.0);
    assert!(!p.fires["t5"].burning());
    // feed a dead fire: laid, not lit; kindle again; partial fan keeps smoulder
    let r = p.call(&call("fire.feed", "el.feed", "place", &[("destination", item(5))]));
    assert_eq!(r.state.as_deref(), Some("laid"));
    let mut k = call("fire.kindle", "el.kindle", "ignite", &[("patient", item(5))]);
    k.grade = Some(ElGrade::Partial);
    p.call(&k);
    assert!(p.fires["t5"].smoulder && !p.fires["t5"].lit);
    p.call(&call("fire.fan", "el.fan", "exert_force", &[("patient", item(5))]));
    assert!(p.fires["t5"].lit);
    let r = p.call(&call("fire.quench", "el.extinguish", "extinguish", &[("patient", item(5))]));
    assert!(r.ok);
    assert!(!p.fires["t5"].burning());
    assert!(p.wet.contains("t5"));
}

#[test]
fn boiling_a_litre_takes_the_physics_time() {
    let mut p = LocalPorts::new(20.0);
    p.call(&call("fire.kindle", "el.kindle", "ignite", &[("patient", item(5))]));
    p.call(&call("water.draw", "el.draw_water", "place", &[("destination", item(2))]));
    assert!((p.water_l["t2"] - 1.0).abs() < 1e-9);
    let mut h = call("fire.heat", "el.boil", "heat", &[("patient", item(2)), ("instrument", item(5))]);
    h.manner = Some("to_boil".into());
    h.open = true;
    let r = p.call(&h);
    assert!(r.ok, "{r:?}");
    let ph = &data().world.physics;
    let want = ph.water_c_j_kg_k * (ph.boil_c_sea_level - 20.0) / (FIRE_POWER_W * HEAT_EFFICIENCY);
    assert!((r.seconds.unwrap() - want).abs() < 1e-6);
    assert_eq!(r.state.as_deref(), Some("boiling"));
    assert!(p.boiled.contains("t2"));
    // cooling relaxes toward the air
    p.tick(3600.0);
    assert!(p.temp("t2") < ph.boil_c_sea_level && p.temp("t2") > 20.0);
    // no fire, no heat
    let mut q = LocalPorts::default();
    assert_eq!(q.call(&h).reason.as_deref(), Some("no_fire"));
}

#[test]
fn melt_snow_gives_water_and_pour_wets_or_quenches() {
    let mut p = LocalPorts::new(-5.0);
    p.call(&call("fire.kindle", "el.kindle", "ignite", &[("patient", item(5))]));
    let r = p.call(&call("fire.heat", "el.melt_snow", "heat", &[("patient", item(2)), ("instrument", item(5))]));
    assert!(r.ok);
    assert!((p.water_l["t2"] - DEFAULT_SNOW_KG / data().world.physics.water_kg_l).abs() < 1e-9);
    let r = p.call(&call("water.pour", "el.pour", "pour", &[("source", item(2)), ("destination", item(5))]));
    assert!(r.ok);
    assert!(!p.fires["t5"].burning());
    assert!(p.water_l["t2"] < 1e-9);
    assert_eq!(p.call(&call("water.pour", "el.pour", "pour", &[("source", item(2)), ("destination", item(7))])).reason.as_deref(), Some("empty"));
}

#[test]
fn earthworks_shelter_ice_and_mud() {
    let mut p = LocalPorts::default();
    let place = TargetRef::Place(we_core::id::PlaceId(4));
    let mut d = call("water.dig", "el.dig_ditch", "dig", &[("patient", place.clone())]);
    d.seconds = Some(1800.0);
    p.call(&d);
    assert!((p.works["a4"].ditch_m3 - DIG_M3_H / 2.0).abs() < 1e-9);
    p.call(&call("hazard.shelter", "el.build_shelter", "assemble", &[("destination", place.clone())]));
    assert_eq!(p.shelters["a4"], 1.0);
    let r = p.call(&call("hazard.shelter", "el.shelter", "move_self", &[("destination", place)]));
    assert_eq!(r.effects[0].3, "1.00");
    p.call(&call("water.break_ice", "el.break_ice", "break", &[("patient", item(9))]));
    assert!(p.ice_holes.contains("t9"));
    let me = TargetRef::Actor(ActorId::Person(PersonId(1)));
    p.call(&call("water.wallow", "el.wallow", "wet", &[("patient", me)]));
    assert!(p.muddy.contains("p1"));
}

#[test]
fn real_kindle_outcome_runs_through_dispatch_and_is_deterministic() {
    let me = ActorId::Person(PersonId(1));
    let mut f = ElFacts::human(me);
    f.materials = ElFacts::place_materials("yard", Some("dry"), false);
    f.held.push(ElItem::of(item(1), "firewood", None, 1.0));
    f.held.push(ElItem::of(item(2), "flint_steel", None, 1.0));
    let mut fr = ElFrame::new("kindle");
    fr.roles.insert("material".into(), item(1));
    fr.roles.insert("instrument".into(), item(2));
    let r = judge(&fr, &f).unwrap();
    let o = outcome(&fr, &r, Some(Degree::Success), &f).unwrap();
    let run = || {
        let mut p = LocalPorts::default();
        let replies = crate::elements::dispatch(&mut [&mut p], &o.port_calls);
        (p, replies)
    };
    let (p, replies) = run();
    assert!(replies.iter().all(|r| r.ok), "{replies:?}");
    assert!(p.fires.values().any(|f| f.lit), "{p:?}");
    assert_eq!(run(), (p.clone(), replies));
    // the state survives JSON
    let j = serde_json::to_string(&p).unwrap();
    assert_eq!(serde_json::from_str::<LocalPorts>(&j).unwrap(), p);
}
