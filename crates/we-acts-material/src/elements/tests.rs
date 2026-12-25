use super::*;
use we_contracts::actions::TargetRef;
use we_core::id::{ActorId, ItemId, PersonId};

fn me() -> ActorId {
    ActorId::Person(PersonId(1))
}
fn item(n: u64, spec: &str) -> ElItem {
    ElItem::of(TargetRef::Item(ItemId(n)), spec, None, 1.0)
}
fn fire(lit: bool, d: f64) -> ElFire {
    ElFire { id: TargetRef::Item(ItemId(99)), lit, smoulder: false, dist_m: Some(d) }
}

#[test]
fn tables_validate() {
    assert_eq!(data().classes.len(), 24);
    assert!(data().validate().is_empty(), "{:?}", data().validate());
}

#[test]
fn a_bad_trace_of_any_grade_is_refused_at_load() {
    use super::data::{ElData, CLASSES_JSON, WORLD_JSON};
    assert!(ElData::parse(CLASSES_JSON, WORLD_JSON).is_ok());
    // burnt_smell is left by lesser grades only.
    let bad = CLASSES_JSON.replace("\"burnt_smell\"", "\"burnt_smel\"");
    let e = ElData::parse(&bad, WORLD_JSON).unwrap_err();
    assert!(e.contains("unknown trace burnt_smel"), "{e}");
    let mut world: serde_json::Value = serde_json::from_str(WORLD_JSON).unwrap();
    world["traces"]["burnt_smell"]["sense"] = "smel".into();
    let e = ElData::parse(CLASSES_JSON, &world.to_string()).unwrap_err();
    assert_eq!(e, "trace burnt_smell: unknown sense \"smel\"");
}

#[test]
fn kindle_needs_flame_and_wet_fuel_is_harder() {
    let mut f = ElFacts::human(me());
    f.materials = ElFacts::place_materials("yard", Some("dry"), false);
    let e = judge(&ElFrame::new("kindle"), &f).unwrap_err();
    assert_eq!(e.code, "no_fuel");
    f.held.push(item(1, "firewood"));
    assert_eq!(judge(&ElFrame::new("kindle"), &f).unwrap_err().code, "no_flame");
    f.held.push(item(2, "flint_steel"));
    let a = judge(&ElFrame::new("kindle"), &f).unwrap();
    let c1 = cost(&ElFrame::new("kindle"), &f);
    assert_eq!(c1.method.as_deref(), Some("igniter"));
    assert_eq!(c1.seconds, Some(120.0));
    f.fuel_wet = true;
    let b = judge(&ElFrame::new("kindle"), &f).unwrap();
    assert!(b.check.unwrap().difficulty > a.check.unwrap().difficulty);
    assert_eq!(cost(&ElFrame::new("kindle"), &f).seconds, Some(360.0));
}

#[test]
fn friction_fire_from_branches_but_not_in_rain() {
    let mut f = ElFacts::human(me());
    f.materials = ElFacts::place_materials("forest", None, false);
    assert_eq!(flame_method(&f), Some("friction"));
    f.env.rain_mm = 1.0;
    assert_eq!(flame_method(&f), None);
}

#[test]
fn dig_rates_and_frozen_ground() {
    let mut f = ElFacts::human(me());
    f.materials = ElFacts::place_materials("field", None, false);
    let hands = cost(&ElFrame::new("dig_ditch"), &f).seconds.unwrap();
    f.held.push(item(1, "spade"));
    let shovel = cost(&ElFrame::new("dig_ditch"), &f).seconds.unwrap();
    assert!(shovel < hands);
    assert!((shovel - 0.18 / 0.7 * 3600.0).abs() < 0.1);
    f.held.clear();
    f.frozen_ground = Some(true);
    let e = judge(&ElFrame::new("dig_ditch"), &f).unwrap_err();
    assert_eq!(e.code, "not_diggable");
    assert!(e.attempted);
}

#[test]
fn grades_cap_and_refuse_minus_four() {
    assert_eq!(grade_of(Degree::Success, None).unwrap(), ElGrade::Full);
    assert_eq!(grade_of(Degree::Success, Some(ElGrade::Partial)).unwrap(), ElGrade::Partial);
    assert_eq!(grade_of(Degree::from_value(-3).unwrap(), Some(ElGrade::Partial)).unwrap(), ElGrade::Injury);
    assert!(grade_of(Degree::Impossible, None).is_err());
}

#[test]
fn trace_fade_by_weather() {
    let row = |kind: &str| &data().world.traces[kind];
    let mut env = ElEnv::default();
    assert_eq!(trace_fade_h(row("ash"), &env), 72.0);
    env.rain_mm = 2.0;
    assert_eq!(trace_fade_h(row("ash"), &env), 18.0);
    assert!(trace_fade_h(row("puddle"), &env).is_infinite());
    env.snow_mm = 1.0;
    assert!(trace_fade_h(row("ash"), &env) <= 6.0);
}

#[test]
fn extinguish_plan_by_water_and_port_calls() {
    let mut f = ElFacts::human(me());
    f.fires.push(fire(true, 1.0));
    let fr = ElFrame::new("extinguish");
    let p = plan_of(&fr, &f, Some("fire.quench"));
    assert!(p.iter().any(|s| s.manner.as_deref() == Some("smother")));
    f.held.push(item(1, "water"));
    let p = plan_of(&fr, &f, Some("fire.quench"));
    assert!(p.iter().any(|s| s.manner.as_deref() == Some("water")) && !p.iter().any(|s| s.manner.as_deref() == Some("smother")));
    let r = judge(&fr, &f).unwrap();
    let o = outcome(&fr, &r, Some(Degree::Success), &f).unwrap();
    assert_eq!(o.port_calls.len(), p.len());
    struct Fake;
    impl ElementPort for Fake {
        fn serves(&self, p: &str) -> bool {
            p.starts_with("fire.")
        }
        fn call(&mut self, _c: &PortCall) -> PortReply {
            PortReply { ok: true, ..PortReply::default() }
        }
    }
    let mut fake = Fake;
    let replies = dispatch(&mut [&mut fake], &o.port_calls);
    assert!(replies.iter().all(|r| r.ok));
}

#[test]
fn dry_switches_port_without_fire_and_shelter_cap() {
    let f = ElFacts::human(me());
    let r = judge(&ElFrame::new("dry"), &f).unwrap();
    assert_eq!(r.port.as_deref(), Some("water.dry"));
    let s = judge(&ElFrame::new("shelter"), &f).unwrap();
    assert_eq!(s.cap, Some(ElGrade::Partial));
}

#[test]
fn set_fire_is_arson_and_same_input_same_output() {
    let mut f = ElFacts::human(me());
    f.held.push(item(1, "torch"));
    f.held[0].lit = true;
    f.materials.insert("grass".into());
    let fr = ElFrame::new("set_fire");
    let r = judge(&fr, &f).unwrap();
    assert!(r.society.contains(&"arson".to_string()));
    let a = outcome(&fr, &r, Some(Degree::Success), &f).unwrap();
    let b = outcome(&fr, &r, Some(Degree::Success), &f).unwrap();
    assert_eq!(a, b);
}

#[test]
fn break_ice_thickness_and_offer() {
    let mut f = ElFacts::human(me());
    f.ice = true;
    f.ice_cm = Some(6.0);
    f.held.push(item(1, "axe"));
    let c = cost(&ElFrame::new("break_ice"), &f);
    assert_eq!(c.tool.as_deref(), Some("ice_tool"));
    assert_eq!(c.seconds, Some(180.0));
    assert!(offer(&f).contains(&"el.break_ice".to_string()));
}

// ---- pass 2: s12 6 elements list ----

fn at(kind: &str) -> ElFacts {
    let mut f = ElFacts::human(me());
    f.materials = ElFacts::place_materials(kind, Some("dry"), false);
    f
}
fn indoors() -> ElFacts {
    let mut f = ElFacts::human(me());
    f.env.indoors = true;
    f
}
fn kit(n: u64, spec: &str, kind: &str) -> ElItem {
    ElItem::of(TargetRef::Item(ItemId(n)), spec, Some(kind), 1.0)
}

#[test]
fn kindle_with_flint_indoors_is_a_craft_check_and_body_comes_first() {
    let mut f = indoors();
    f.held.push(item(1, "firewood"));
    let e = judge(&ElFrame::new("kindle"), &f).unwrap_err();
    assert_eq!(e.code, "no_flame");
    f.held.push(kit(2, "flint_steel", "tool"));
    let r = judge(&ElFrame::new("kindle"), &f).unwrap();
    assert_eq!(r.check.unwrap().skill, we_core::scale::SkillId::CRAFT);
    let mut f = ElFacts::human(me());
    f.able = false;
    assert_eq!(judge(&ElFrame::new("kindle"), &f).unwrap_err().code, "unable");
}

#[test]
fn beast_cannot_kindle_but_can_dig_and_shelter() {
    let mut f = at("field");
    f.abilities = Abilities { hands: 0, fire: false, dig: true, breath: false, paws: true, hooves: false };
    f.hands_free = 0;
    assert_eq!(judge(&ElFrame::new("kindle"), &f).unwrap_err().code, "species_cannot");
    assert!(judge(&ElFrame::new("dig_pit"), &f).is_ok());
    assert!(judge(&ElFrame::new("shelter"), &f).is_ok());
    assert_eq!(cost(&ElFrame::new("dig_pit"), &f).tool.as_deref(), Some("paws"));
}

#[test]
fn dig_indoors_refused_and_frozen_needs_a_tool() {
    assert_eq!(judge(&ElFrame::new("dig_ditch"), &indoors()).unwrap_err().code, "indoors");
    let mut f = at("field");
    f.frozen_ground = Some(true);
    assert_eq!(judge(&ElFrame::new("dig_ditch"), &f).unwrap_err().code, "not_diggable");
    f.held.push(kit(1, "pick", "tool"));
    assert!(judge(&ElFrame::new("dig_ditch"), &f).is_ok());
}

#[test]
fn boil_needs_pot_and_lit_fire_and_scoops_when_empty() {
    let mut f = ElFacts::human(me());
    f.held.push(kit(1, "kettle", "container"));
    f.water_near = Some("open".into());
    assert_eq!(judge(&ElFrame::new("boil"), &f).unwrap_err().code, "no_fire_lit");
    f.fires.push(fire(true, 1.0));
    assert!(judge(&ElFrame::new("boil"), &f).is_ok());
    assert_eq!(plan_of(&ElFrame::new("boil"), &f, Some("fire.heat"))[0].manner.as_deref(), Some("scoop"));
    let mut g = ElFacts::human(me());
    g.held.push(kit(2, "bag", "misc"));
    g.fires.push(fire(true, 1.0));
    assert_eq!(judge(&ElFrame::new("boil"), &g).unwrap_err().code, "no_fireproof");
}

#[test]
fn draw_water_needs_container_and_source() {
    let mut f = ElFacts::human(me());
    f.held.push(kit(1, "flask", "container"));
    assert_eq!(judge(&ElFrame::new("draw_water"), &f).unwrap_err().code, "no_water_source");
    f.water_near = Some("stream".into());
    assert!(judge(&ElFrame::new("draw_water"), &f).is_ok());
    f.water_near = None;
    f.env.rain_mm = 3.0;
    assert!(judge(&ElFrame::new("draw_water"), &f).is_ok());
}

#[test]
fn break_ice_needs_ice_and_a_tool_and_cost_by_tool() {
    let e = judge(&ElFrame::new("break_ice"), &indoors()).unwrap_err();
    assert!(e.code == "nothing_to_break" || e.code == "no_ice", "{}", e.code);
    let mut f = ElFacts::human(me());
    f.ice = true;
    f.held.push(kit(1, "axe", "weapon"));
    assert!(judge(&ElFrame::new("break_ice"), &f).is_ok());
    let axe = cost(&ElFrame::new("break_ice"), &f).seconds.unwrap();
    f.held = vec![kit(2, "ice_chisel", "tool")];
    let pick = cost(&ElFrame::new("break_ice"), &f).seconds.unwrap();
    assert!(pick < axe, "{pick} {axe}");
}

#[test]
fn melt_snow_needs_snow() {
    let mut f = ElFacts::human(me());
    f.held.push(kit(1, "kettle", "container"));
    f.fires.push(fire(true, 1.0));
    assert_eq!(judge(&ElFrame::new("melt_snow"), &f).unwrap_err().code, "no_snow");
    f.env.surface = Some("snow".into());
    f.env.snow_we_mm = 40.0;
    assert!(judge(&ElFrame::new("melt_snow"), &f).is_ok());
}

#[test]
fn shelter_never_refused_capped_without_cover_and_kinds_from_materials() {
    let mut f = at("field");
    f.env.wind_ms = 12.0;
    let mut fr = ElFrame::new("shelter");
    fr.topic = Some("wind".into());
    let r = judge(&fr, &f).unwrap();
    assert_eq!(r.cap, Some(ElGrade::Partial));
    assert_eq!(grade_of(Degree::Great, r.cap).unwrap(), ElGrade::Partial);
    let mut g = at("forest");
    g.env.wind_ms = 12.0;
    assert_eq!(judge(&fr, &g).unwrap().cap, None);
    assert!(shelter_kinds(&at("forest")).contains(&"lean_to"));
    assert_eq!(judge(&ElFrame::new("build_shelter"), &at("street")).unwrap_err().code, "no_material");
    let mut snow = ElFacts::human(me());
    snow.materials = ElFacts::place_materials("street", Some("snow"), false);
    snow.env.surface = Some("snow".into());
    assert!(shelter_kinds(&snow).contains(&"snow_trench"));
}

#[test]
fn dry_refused_in_open_rain_without_fire() {
    let mut f = ElFacts::human(me());
    f.env.rain_mm = 5.0;
    assert_eq!(judge(&ElFrame::new("dry"), &f).unwrap_err().code, "raining");
    f.fires.push(fire(true, 1.0));
    assert_eq!(judge(&ElFrame::new("dry"), &f).unwrap().port.as_deref(), Some("fire.dry"));
}

#[test]
fn pour_on_a_person_is_an_insult_not_a_refusal() {
    let mut f = ElFacts::human(me());
    f.held.push(item(1, "water"));
    let mut fr = ElFrame::new("pour");
    fr.destination_person = true;
    let r = judge(&fr, &f).unwrap();
    assert!(r.society.contains(&"insult".to_string()), "{:?}", r.society);
}

#[test]
fn conditions_shift_difficulty() {
    let mut calm = ElFacts::human(me());
    calm.held = vec![item(1, "firewood"), kit(2, "flint_steel", "tool")];
    let mut storm = calm.clone();
    storm.env.rain_mm = 9.0;
    storm.env.wind_ms = 15.0;
    let a = judge(&ElFrame::new("kindle"), &calm).unwrap();
    let b = judge(&ElFrame::new("kindle"), &storm).unwrap();
    assert!(b.shift > a.shift);
}

#[test]
fn extinguish_with_a_blanket_smothers() {
    let mut f = ElFacts::human(me());
    f.held.push(kit(1, "blanket", "clothing"));
    f.fires.push(fire(true, 1.0));
    let p = plan_of(&ElFrame::new("extinguish"), &f, Some("fire.quench"));
    assert!(p.iter().any(|s| s.manner.as_deref() == Some("smother")));
    assert!(!p.iter().any(|s| s.manner.as_deref() == Some("water")));
}

#[test]
fn dig_cost_by_tool_frozen_and_amount() {
    let hands = cost(&ElFrame::new("dig_pit"), &at("field"));
    let mut f = at("field");
    f.held.push(kit(1, "spade", "tool"));
    let shovel = cost(&ElFrame::new("dig_pit"), &f);
    assert!(shovel.seconds.unwrap() < hands.seconds.unwrap());
    assert_eq!(shovel.tool.as_deref(), Some("dig_shovel"));
    assert!(shovel.process);
    let mut fz = f.clone();
    fz.frozen_ground = Some(true);
    assert!(cost(&ElFrame::new("dig_pit"), &fz).seconds.unwrap() > shovel.seconds.unwrap());
    let mut one = ElFrame::new("dig_ditch");
    one.amount = Some(1.0);
    let mut four = ElFrame::new("dig_ditch");
    four.amount = Some(4.0);
    let r = cost(&four, &f).seconds.unwrap() / cost(&one, &f).seconds.unwrap();
    // seconds are rounded to 0.1 s, so the ratio is 4 up to that rounding
    assert!((r - 4.0).abs() < 1e-3, "{r}");
}

#[test]
fn cold_hands_slow_manual_work() {
    let mut f = ElFacts::human(me());
    f.held = vec![item(1, "firewood"), kit(2, "flint_steel", "tool")];
    let warm = cost(&ElFrame::new("kindle"), &f).seconds.unwrap();
    f.hand_factor = 0.5;
    let cold = cost(&ElFrame::new("kindle"), &f).seconds.unwrap();
    assert!(cold > warm);
}

#[test]
fn energy_work_left_to_port_with_constants_and_carry_met() {
    let mut f = ElFacts::human(me());
    f.held.push(kit(1, "kettle", "container"));
    f.fires.push(fire(true, 1.0));
    f.water_near = Some("open".into());
    let c = cost(&ElFrame::new("boil"), &f);
    assert!(c.seconds.is_none() && c.port_decides);
    let r = judge(&ElFrame::new("boil"), &f).unwrap();
    let o = outcome(&ElFrame::new("boil"), &r, Some(Degree::Success), &f).unwrap();
    assert!(o.port_calls.iter().all(|p| p.physics.fusion_j_kg > 0.0));
    let mut g = ElFacts::human(me());
    let mut w = item(2, "water");
    w.kg = 10.0;
    g.held.push(w);
    let c = cost(&ElFrame::new("carry_water"), &g);
    assert_eq!(c.met_detail, Some(10.0));
}

#[test]
fn grades_map_degrees_and_dig_pit_traces() {
    let g: Vec<ElGrade> = [3i8, 2, 1, -1, -2, -3].iter().map(|v| grade_of(Degree::from_value(*v).unwrap(), None).unwrap()).collect();
    assert_eq!(g, vec![ElGrade::Full, ElGrade::Full, ElGrade::Full, ElGrade::Partial, ElGrade::Spoil, ElGrade::Injury]);
    let mut f = at("field");
    f.held.push(kit(1, "spade", "tool"));
    let fr = ElFrame::new("dig_pit");
    let r = judge(&fr, &f).unwrap();
    let o = outcome(&fr, &r, Some(Degree::Success), &f).unwrap();
    let kinds: Vec<&str> = o.effects.iter().filter_map(|e| if let MatEffect::Trace { kind, .. } = e { Some(kind.as_str()) } else { None }).collect();
    assert!(kinds.contains(&"pit") && kinds.contains(&"spoil_heap"), "{kinds:?}");
    let bad = outcome(&fr, &r, Some(Degree::from_value(-3).unwrap()), &f).unwrap();
    assert_eq!(bad.grade, ElGrade::Injury);
    assert_eq!(bad.injury.as_deref(), Some("back_strain"));
    let rain = ElEnv { rain_mm: 5.0, ..ElEnv::default() };
    let prints = &data().world.traces["footprints"];
    assert!(trace_fade_h(prints, &rain) < trace_fade_h(prints, &ElEnv::default()));
}

#[test]
fn port_call_shape() {
    let mut f = at("field");
    f.held.push(kit(1, "spade", "tool"));
    let mut fr = ElFrame::new("dig_ditch");
    fr.amount = Some(2.0);
    let r = judge(&fr, &f).unwrap();
    let o = outcome(&fr, &r, Some(Degree::Success), &f).unwrap();
    let c = &o.port_calls[0];
    assert_eq!(c.family, "elements");
    assert_eq!(c.cls, "el.dig_ditch");
    assert_eq!(c.grade, Some(ElGrade::Full));
    assert_eq!(c.tool.as_deref(), Some("dig_shovel"));
    assert!(c.seconds.unwrap() > 0.0);
}
