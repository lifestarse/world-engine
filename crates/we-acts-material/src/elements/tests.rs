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
    ElFire {
        id: TargetRef::Item(ItemId(99)),
        lit,
        smoulder: false,
        dist_m: Some(d),
    }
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
    assert_eq!(
        judge(&ElFrame::new("kindle"), &f).unwrap_err().code,
        "no_flame"
    );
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
    assert_eq!(
        grade_of(Degree::Success, Some(ElGrade::Partial)).unwrap(),
        ElGrade::Partial
    );
    assert_eq!(
        grade_of(Degree::from_value(-3).unwrap(), Some(ElGrade::Partial)).unwrap(),
        ElGrade::Injury
    );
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
    assert!(
        p.iter().any(|s| s.manner.as_deref() == Some("water"))
            && !p.iter().any(|s| s.manner.as_deref() == Some("smother"))
    );
    let r = judge(&fr, &f).unwrap();
    let o = outcome(&fr, &r, Some(Degree::Success), &f).unwrap();
    assert_eq!(o.port_calls.len(), p.len());
    struct Fake;
    impl ElementPort for Fake {
        fn serves(&self, p: &str) -> bool {
            p.starts_with("fire.")
        }
        fn call(&mut self, _c: &PortCall) -> PortReply {
            PortReply {
                ok: true,
                ..PortReply::default()
            }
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
    f.held.push(item(2, "firewood"));
    f.materials.insert("grass".into());
    let fr = named("set_fire", &[("patient", 2)]);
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
    assert_eq!(
        judge(&ElFrame::new("kindle"), &f).unwrap_err().code,
        "unable"
    );
}

#[test]
fn beast_cannot_kindle_but_can_dig_and_shelter() {
    let mut f = at("field");
    f.abilities = Abilities {
        hands: 0,
        fire: false,
        dig: true,
        breath: false,
        paws: true,
        hooves: false,
    };
    f.hands_free = 0;
    assert_eq!(
        judge(&ElFrame::new("kindle"), &f).unwrap_err().code,
        "species_cannot"
    );
    assert!(judge(&ElFrame::new("dig_pit"), &f).is_ok());
    assert!(judge(&ElFrame::new("shelter"), &f).is_ok());
    assert_eq!(
        cost(&ElFrame::new("dig_pit"), &f).tool.as_deref(),
        Some("paws")
    );
}

#[test]
fn dig_indoors_refused_and_frozen_needs_a_tool() {
    assert_eq!(
        judge(&ElFrame::new("dig_ditch"), &indoors())
            .unwrap_err()
            .code,
        "indoors"
    );
    let mut f = at("field");
    f.frozen_ground = Some(true);
    assert_eq!(
        judge(&ElFrame::new("dig_ditch"), &f).unwrap_err().code,
        "not_diggable"
    );
    f.held.push(kit(1, "pick", "tool"));
    assert!(judge(&ElFrame::new("dig_ditch"), &f).is_ok());
}

#[test]
fn boil_needs_pot_and_lit_fire_and_scoops_when_empty() {
    let mut f = ElFacts::human(me());
    f.held.push(kit(1, "kettle", "container"));
    f.water_near = Some("open".into());
    assert_eq!(
        judge(&ElFrame::new("boil"), &f).unwrap_err().code,
        "no_fire_lit"
    );
    f.fires.push(fire(true, 1.0));
    assert!(judge(&ElFrame::new("boil"), &f).is_ok());
    assert_eq!(
        plan_of(&ElFrame::new("boil"), &f, Some("fire.heat"))[0]
            .manner
            .as_deref(),
        Some("scoop")
    );
    let mut g = ElFacts::human(me());
    g.held.push(kit(2, "bag", "misc"));
    g.fires.push(fire(true, 1.0));
    assert_eq!(
        judge(&ElFrame::new("boil"), &g).unwrap_err().code,
        "no_fireproof"
    );
}

#[test]
fn draw_water_needs_container_and_source() {
    let mut f = ElFacts::human(me());
    f.held.push(kit(1, "flask", "container"));
    assert_eq!(
        judge(&ElFrame::new("draw_water"), &f).unwrap_err().code,
        "no_water_source"
    );
    f.water_near = Some("stream".into());
    assert!(judge(&ElFrame::new("draw_water"), &f).is_ok());
    f.water_near = None;
    f.env.rain_mm = 3.0;
    assert!(judge(&ElFrame::new("draw_water"), &f).is_ok());
}

#[test]
fn break_ice_needs_ice_and_a_tool_and_cost_by_tool() {
    let e = judge(&ElFrame::new("break_ice"), &indoors()).unwrap_err();
    assert!(
        e.code == "nothing_to_break" || e.code == "no_ice",
        "{}",
        e.code
    );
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
    assert_eq!(
        judge(&ElFrame::new("melt_snow"), &f).unwrap_err().code,
        "no_snow"
    );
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
    assert_eq!(
        judge(&ElFrame::new("build_shelter"), &at("street"))
            .unwrap_err()
            .code,
        "no_material"
    );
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
    assert_eq!(
        judge(&ElFrame::new("dry"), &f).unwrap().port.as_deref(),
        Some("fire.dry")
    );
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
    // The time the port answered is the length of the act, and the calls carry it back.
    f.heat_s = Some(227.5);
    let c = cost(&ElFrame::new("boil"), &f);
    assert_eq!(
        (c.seconds, c.port_decides, c.process),
        (Some(227.5), false, true)
    );
    let o = outcome(&ElFrame::new("boil"), &r, Some(Degree::Success), &f).unwrap();
    assert!(
        o.port_calls.iter().all(|p| p.seconds == Some(227.5)),
        "{:?}",
        o.port_calls
    );
    let mut g = ElFacts::human(me());
    let mut w = item(2, "water");
    w.kg = 10.0;
    g.held.push(w);
    let c = cost(&ElFrame::new("carry_water"), &g);
    assert_eq!(c.met_detail, Some(10.0));
}

#[test]
fn grades_map_degrees_and_dig_pit_traces() {
    let g: Vec<ElGrade> = [3i8, 2, 1, -1, -2, -3]
        .iter()
        .map(|v| grade_of(Degree::from_value(*v).unwrap(), None).unwrap())
        .collect();
    assert_eq!(
        g,
        vec![
            ElGrade::Full,
            ElGrade::Full,
            ElGrade::Full,
            ElGrade::Partial,
            ElGrade::Spoil,
            ElGrade::Injury
        ]
    );
    let mut f = at("field");
    f.held.push(kit(1, "spade", "tool"));
    let fr = ElFrame::new("dig_pit");
    let r = judge(&fr, &f).unwrap();
    let o = outcome(&fr, &r, Some(Degree::Success), &f).unwrap();
    let kinds: Vec<&str> = o
        .effects
        .iter()
        .filter_map(|e| {
            if let MatEffect::Trace { kind, .. } = e {
                Some(kind.as_str())
            } else {
                None
            }
        })
        .collect();
    assert!(
        kinds.contains(&"pit") && kinds.contains(&"spoil_heap"),
        "{kinds:?}"
    );
    let bad = outcome(&fr, &r, Some(Degree::from_value(-3).unwrap()), &f).unwrap();
    assert_eq!(bad.grade, ElGrade::Injury);
    assert_eq!(bad.injury.as_deref(), Some("back_strain"));
    let rain = ElEnv {
        rain_mm: 5.0,
        ..ElEnv::default()
    };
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

// ---- open roles are bound to the things the judge found (REQ-ACTS-MAT-ELEM) ----

fn thing(n: u64) -> TargetRef {
    TargetRef::Item(ItemId(n))
}
fn a_fire(n: u64, lit: bool, dist_m: Option<f64>) -> ElFire {
    ElFire {
        id: thing(n),
        lit,
        smoulder: !lit,
        dist_m,
    }
}
fn named(class: &str, roles: &[(&str, u64)]) -> ElFrame {
    let mut fr = ElFrame::new(class);
    fr.roles
        .extend(roles.iter().map(|(r, n)| (r.to_string(), thing(*n))));
    fr
}
fn role_of(class: &str, f: &ElFacts, role: &str) -> Option<TargetRef> {
    bind(&ElFrame::new(class), f).roles.get(role).cloned()
}
/// The calls of an unnamed or partly named act that succeeds.
fn calls(fr: &ElFrame, f: &ElFacts) -> Vec<PortCall> {
    let r = judge(fr, f).unwrap();
    outcome(fr, &r, Some(Degree::Success), f)
        .unwrap()
        .port_calls
}
fn step(cs: &[PortCall], prim: &str) -> PortCall {
    cs.iter().find(|c| c.primitive == prim).cloned().unwrap()
}

#[test]
fn kindle_calls_name_the_fuel_the_flint_the_actor_and_the_place() {
    let mut f = at("yard");
    f.at = Some(TargetRef::Place(we_core::id::PlaceId(4)));
    f.held = vec![item(1, "firewood"), item(2, "flint_steel")];
    let cs = calls(&ElFrame::new("kindle"), &f);
    assert!(
        cs.iter().all(|c| c.actor == me() && c.place == f.at),
        "{cs:?}"
    );
    let ignite = step(&cs, "ignite");
    assert_eq!(
        ignite.roles,
        BTreeMap::from([
            ("patient".to_string(), thing(1)),
            ("instrument".to_string(), thing(2))
        ])
    );
    assert_eq!(ignite.method.as_deref(), Some("igniter"));
}

#[test]
fn a_named_role_is_kept_and_its_thing_is_not_used_twice() {
    let mut f = at("yard");
    f.held = vec![
        item(1, "firewood"),
        item(2, "flint_steel"),
        item(3, "billet"),
    ];
    let ignite = step(&calls(&named("kindle", &[("material", 3)]), &f), "ignite");
    assert_eq!(
        (&ignite.roles["patient"], &ignite.roles["instrument"]),
        (&thing(3), &thing(2))
    );
    // Pouring into the first pot takes the water from the second.
    let mut g = ElFacts::human(me());
    for n in [1, 2] {
        let mut pot = kit(n, "small_pot", "container");
        pot.fill_water_kg = Some(1.0);
        g.held.push(pot);
    }
    let pour = step(&calls(&named("pour", &[("destination", 1)]), &g), "pour");
    assert_eq!(
        (&pour.roles["source"], &pour.roles["destination"]),
        (&thing(2), &thing(1))
    );
}

#[test]
fn the_fire_is_the_nearest_lit_one_and_smouldering_only_where_the_class_allows() {
    let mut f = ElFacts::human(me());
    f.held.push(item(1, "firewood"));
    f.fires = vec![
        a_fire(10, true, Some(3.0)),
        a_fire(11, true, Some(1.0)),
        a_fire(12, false, Some(0.5)),
        a_fire(13, true, None),
    ];
    assert_eq!(
        step(&calls(&ElFrame::new("extinguish"), &f), "extinguish").roles["patient"],
        thing(11)
    );
    assert_eq!(role_of("feed", &f, "destination"), Some(thing(11)));
    // Without the lit ones the coals can be fanned and put out, but nothing can be fed or boiled.
    f.fires.retain(|x| !x.lit);
    assert_eq!(role_of("extinguish", &f, "patient"), Some(thing(12)));
    assert_eq!(role_of("fan", &f, "patient"), Some(thing(12)));
    assert_eq!(role_of("feed", &f, "destination"), None);
    // Coals at hand come before a fire across the yard.
    f.fires.push(a_fire(10, true, Some(30.0)));
    assert_eq!(role_of("fan", &f, "patient"), Some(thing(12)));
    // A pinned actor has no fire out of his reach, just as the judge says.
    assert_eq!(role_of("feed", &f, "destination"), Some(thing(10)));
    f.pinned = true;
    assert_eq!(role_of("feed", &f, "destination"), None);
    assert_eq!(
        judge(&ElFrame::new("feed"), &f).unwrap_err().code,
        "no_fire_lit"
    );
}

#[test]
fn a_role_with_nothing_to_bind_stays_open() {
    // Friction with the branches of the forest: no entity for the fuel nor for the flame.
    let f = at("forest");
    let ignite = step(&calls(&ElFrame::new("kindle"), &f), "ignite");
    assert!(ignite.roles.is_empty(), "{ignite:?}");
    assert_eq!(
        (ignite.method.as_deref(), ignite.place),
        (Some("friction"), None)
    );
    // Bare hands dig, and what to set on fire is not guessed.
    assert_eq!(bind(&ElFrame::new("dig_pit"), &f).roles, BTreeMap::new());
    let mut g = at("yard");
    g.held = vec![item(1, "firewood"), item(2, "matches")];
    assert_eq!(
        bind(&ElFrame::new("set_fire"), &g),
        named("set_fire", &[("instrument", 2)])
    );
    // A burning log is not the fuel for its own fire.
    let mut h = at("yard");
    h.near.push(item(5, "firewood"));
    h.fires.push(a_fire(5, true, Some(1.0)));
    assert_eq!(
        bind(&ElFrame::new("feed"), &h),
        named("feed", &[("destination", 5)])
    );
}

#[test]
fn a_flame_at_hand_comes_before_the_flint_as_in_the_cost() {
    let mut f = at("yard");
    f.held = vec![
        item(1, "paper"),
        item(2, "flint_steel"),
        item(3, "firewood"),
    ];
    f.fires.push(a_fire(9, true, Some(1.0)));
    assert_eq!(
        cost(&ElFrame::new("kindle"), &f).method.as_deref(),
        Some("flame_at_hand")
    );
    assert_eq!(role_of("kindle", &f, "instrument"), Some(thing(9)));
    let mut torch = item(4, "torch");
    torch.lit = true;
    f.held.push(torch);
    assert_eq!(role_of("kindle", &f, "instrument"), Some(thing(4)));
    // Firewood is burned before paper, paper when there is nothing else.
    assert_eq!(role_of("kindle", &f, "material"), Some(thing(3)));
    f.held.remove(2);
    assert_eq!(role_of("kindle", &f, "material"), Some(thing(1)));
}

#[test]
fn vessels_are_bound_by_what_they_do() {
    // Boil: the kettle with the water, not the empty mug before it.
    let mut f = ElFacts::human(me());
    f.held = vec![kit(1, "mug", "container"), kit(2, "kettle", "container")];
    f.held[1].fill_water_kg = Some(1.0);
    f.fires.push(a_fire(9, true, Some(1.0)));
    let heat = step(&calls(&ElFrame::new("boil"), &f), "heat");
    assert_eq!(
        (&heat.roles["patient"], &heat.roles["instrument"]),
        (&thing(2), &thing(9))
    );
    assert_eq!(role_of("boil", &f, "instrument"), Some(thing(2)));
    // "Boil the mug": the thing named is the vessel.
    assert_eq!(
        bind(&named("boil", &[("patient", 1)]), &f).roles["instrument"],
        thing(1)
    );
    // The empty kettle gets its water by the scoop step.
    f.held = vec![kit(2, "kettle", "container")];
    f.water_near = Some("stream".into());
    let cs = calls(&ElFrame::new("boil"), &f);
    assert_eq!(
        (cs[0].manner.as_deref(), &cs[0].roles["destination"]),
        (Some("scoop"), &thing(2))
    );
    assert_eq!(step(&cs, "heat").roles["patient"], thing(2));
    // Draw water: into the flask.
    f.held = vec![item(3, "blanket"), kit(4, "flask", "container")];
    let scoop = step(&calls(&ElFrame::new("draw_water"), &f), "place");
    assert_eq!(
        scoop.roles,
        BTreeMap::from([("destination".to_string(), thing(4))])
    );
    // Drain: with the largest vessel, the one the time is counted for.
    f.standing_water = true;
    f.held = vec![
        kit(5, "small_pot", "container"),
        kit(6, "bucket", "container"),
    ];
    f.held[0].cap_kg = Some(1.0);
    f.held[1].cap_kg = Some(10.0);
    assert_eq!(cost(&ElFrame::new("drain"), &f).seconds, Some(30.0));
    assert_eq!(
        step(&calls(&ElFrame::new("drain"), &f), "pour").roles["source"],
        thing(6)
    );
}

#[test]
fn the_tool_bound_is_the_tool_the_cost_counts() {
    let mut f = at("field");
    f.at = Some(TargetRef::Place(we_core::id::PlaceId(4)));
    f.ice = true;
    f.held = vec![item(1, "stick"), item(2, "axe"), item(3, "spade")];
    let dig = step(&calls(&ElFrame::new("dig_ditch"), &f), "dig");
    assert_eq!(dig.tool.as_deref(), Some("dig_shovel"));
    assert_eq!(
        (&dig.roles["instrument"], Some(&dig.roles["patient"])),
        (&thing(3), f.at.as_ref())
    );
    let ice = step(&calls(&ElFrame::new("break_ice"), &f), "break");
    assert_eq!(
        (ice.tool.as_deref(), &ice.roles),
        (
            Some("ice_tool"),
            &BTreeMap::from([("instrument".to_string(), thing(2))])
        )
    );
    // A tarp shelter is built of the sheet, cut with the blade.
    let mut g = at("yard");
    g.held = vec![item(1, "blanket"), item(2, "knife")];
    assert_eq!(
        cost(&ElFrame::new("build_shelter"), &g).method.as_deref(),
        Some("sheet_tarp")
    );
    assert_eq!(
        bind(&ElFrame::new("build_shelter"), &g),
        named("build_shelter", &[("material", 1), ("instrument", 2)])
    );
}

#[test]
fn only_the_wet_thing_that_is_worn_is_taken_off_to_dry() {
    let mut f = ElFacts::human(me());
    let mut cloak = item(1, "cloak");
    cloak.worn = true;
    let mut sack = item(2, "sack");
    sack.wet = true;
    f.held = vec![cloak, sack];
    let prims = |f: &ElFacts| {
        plan_of(&ElFrame::new("dry"), f, None)
            .into_iter()
            .map(|s| s.prim)
            .collect::<Vec<_>>()
    };
    assert_eq!(role_of("dry", &f, "patient"), Some(thing(2)));
    assert!(!prims(&f).contains(&"doff".to_string()), "{:?}", prims(&f));
    f.held[0].wet = true;
    assert_eq!(role_of("dry", &f, "patient"), Some(thing(1)));
    assert!(prims(&f).contains(&"doff".to_string()), "{:?}", prims(&f));
    // The cloak on the shoulders is not used to smother a fire; a blanket is.
    f.fires.push(a_fire(9, true, Some(1.0)));
    assert_eq!(role_of("extinguish", &f, "instrument"), None);
    f.near.push(item(3, "blanket"));
    assert_eq!(role_of("extinguish", &f, "instrument"), Some(thing(3)));
}

/// The code an act is refused with; no time is spent on it.
fn refused(fr: &ElFrame, f: &ElFacts) -> String {
    let e = judge(fr, f).unwrap_err();
    assert!(!e.attempted, "{e:?}");
    e.code
}

/// A thing named that the port could not use refuses the act; no other thing is taken in its place
/// (DECISIONS 45).
#[test]
fn a_named_thing_that_will_not_do_refuses_the_act() {
    let filled = |n: u64, spec: &str| ElItem {
        fill_water_kg: Some(1.0),
        ..kit(n, spec, "container")
    };
    let mut f = at("yard");
    f.held = vec![
        item(1, "flint_steel"),
        item(2, "firewood"),
        item(3, "stone"),
        kit(4, "mug", "container"),
        filled(5, "small_pot"),
        kit(6, "flask", "container"),
    ];
    f.fires.push(a_fire(90, true, Some(1.0)));
    f.water_near = Some("stream".into());
    f.env.surface = Some("snow".into());
    for (class, role, n, code) in [
        ("kindle", "patient", 3, "not_fuel"),
        ("kindle", "material", 3, "not_fuel"),
        ("feed", "patient", 3, "not_fuel"),
        ("set_fire", "patient", 3, "not_fuel"),
        ("pour", "instrument", 4, "empty_vessel"),
        ("carry_water", "patient", 4, "empty_vessel"),
        ("extinguish", "instrument", 3, "empty_vessel"),
        ("draw_water", "destination", 3, "no_container"),
        ("boil", "instrument", 6, "no_fireproof"),
        ("boil", "patient", 6, "empty_vessel"),
        ("melt_snow", "instrument", 6, "no_fireproof"),
        ("melt_snow", "patient", 3, "no_snow"),
        ("carry_fire", "instrument", 3, "no_fire_carrier"),
    ] {
        assert_eq!(
            refused(&named(class, &[(role, n)]), &f),
            code,
            "{class} {role}"
        );
    }
    // The same acts with nothing named, and with a thing that will do.
    for class in [
        "kindle",
        "feed",
        "pour",
        "carry_water",
        "extinguish",
        "draw_water",
        "boil",
        "melt_snow",
        "carry_fire",
    ] {
        assert!(
            judge(&ElFrame::new(class), &f).is_ok(),
            "{class}: {:?}",
            judge(&ElFrame::new(class), &f)
        );
    }
    assert!(judge(&named("set_fire", &[("patient", 2)]), &f).is_ok());
    // What to set on fire is not guessed, and neither a person nor bare ground burns.
    assert_eq!(refused(&ElFrame::new("set_fire"), &f), "no_patient");
    let here = TargetRef::Place(we_core::id::PlaceId(4));
    f.at = Some(here.clone());
    for id in [TargetRef::Actor(me()), here.clone()] {
        let mut fr = ElFrame::new("set_fire");
        fr.roles.insert("patient".into(), id);
        assert_eq!(refused(&fr, &f), "not_fuel", "{fr:?}");
    }
    f.laid_fuel = true;
    let mut stack = ElFrame::new("set_fire");
    stack.roles.insert("patient".into(), here);
    assert!(judge(&stack, &f).is_ok(), "the stack laid there");
    // A blanket named is a cover, also with a full pot in the hand; the cloak on the back is none.
    f.held.push(item(7, "blanket"));
    assert!(judge(&named("extinguish", &[("instrument", 7)]), &f).is_ok());
    f.held.push(ElItem {
        worn: true,
        ..item(8, "cloak")
    });
    assert_eq!(
        refused(&named("extinguish", &[("instrument", 8)]), &f),
        "empty_vessel"
    );
}

/// A torch is its own fuel when it is named, and is not guessed as fuel when it is not.
#[test]
fn a_torch_named_is_kindled_without_wood() {
    let mut f = ElFacts::human(me());
    f.held = vec![item(1, "torch"), item(2, "flint_steel")];
    let ignite = step(&calls(&named("kindle", &[("patient", 1)]), &f), "ignite");
    assert_eq!(
        (&ignite.roles["patient"], &ignite.roles["instrument"]),
        (&thing(1), &thing(2))
    );
    assert_eq!(refused(&ElFrame::new("kindle"), &f), "no_fuel");
}

/// The walk to the place an act goes to is part of its time (s12 3.5.2, the work "move"); a walk nobody has
/// measured is left to the port.
#[test]
fn the_walk_is_part_of_the_time() {
    let mut f = at("yard");
    f.held = vec![ElItem {
        fill_water_kg: Some(1.0),
        ..kit(1, "small_pot", "container")
    }];
    f.fires.push(a_fire(90, true, Some(1.0)));
    let time = |class: &str, f: &ElFacts| {
        let c = cost(&ElFrame::new(class), f);
        (c.seconds, c.port_decides)
    };
    for (class, handling) in [
        ("carry_water", None),
        ("carry_fire", Some(20.0)),
        ("shelter", Some(10.0)),
    ] {
        assert_eq!(time(class, &f), (handling, true), "{class}");
    }
    f.move_s = Some(200.0);
    for (class, seconds) in [
        ("carry_water", 200.0),
        ("carry_fire", 220.0),
        ("shelter", 210.0),
    ] {
        assert_eq!(time(class, &f), (Some(seconds), false), "{class}");
    }
    assert!(
        cost(&ElFrame::new("carry_water"), &f).process,
        "longer than a step"
    );
}

/// The step that does the work names the vessel and the cover to the port, beside the fire and the thing.
#[test]
fn the_key_step_names_the_vessel_and_the_cover() {
    let mut f = ElFacts::human(me());
    f.held = vec![
        kit(1, "small_pot", "container"),
        item(2, "snow"),
        item(3, "blanket"),
    ];
    f.held[0].cap_kg = Some(1.5);
    f.fires.push(a_fire(90, true, Some(1.0)));
    let melt = step(&calls(&ElFrame::new("melt_snow"), &f), "heat");
    assert_eq!(
        melt.roles,
        BTreeMap::from([
            ("patient".to_string(), thing(2)),
            ("instrument".to_string(), thing(90)),
            ("vessel".to_string(), thing(1))
        ])
    );
    let quench = step(&calls(&ElFrame::new("extinguish"), &f), "extinguish");
    assert_eq!(
        quench.roles,
        BTreeMap::from([
            ("patient".to_string(), thing(90)),
            ("cover".to_string(), thing(3))
        ])
    );
    f.held[0].fill_water_kg = Some(1.0);
    assert_eq!(
        step(&calls(&ElFrame::new("boil"), &f), "heat").roles["vessel"],
        thing(1)
    );
}

/// For every class: only roles its plan takes are filled, only with things of the facts, and a bound
/// frame binds to itself.
#[test]
fn binding_is_closed_for_every_class() {
    let mut f = at("forest");
    f.at = Some(TargetRef::Place(we_core::id::PlaceId(4)));
    f.ice = true;
    f.standing_water = true;
    f.held = [
        "firewood",
        "flint_steel",
        "water",
        "axe",
        "torch",
        "snow",
        "blanket",
    ]
    .iter()
    .zip(1..)
    .map(|(s, n)| item(n, s))
    .collect();
    f.held[4].lit = true;
    f.held[6].wet = true;
    f.near = ["spade", "clay_pot", "flask", "portion"]
        .iter()
        .zip(20..)
        .map(|(s, n)| item(n, s))
        .collect();
    f.fires = vec![a_fire(40, true, Some(1.0)), a_fire(41, false, Some(2.0))];
    let known: Vec<TargetRef> = f
        .held
        .iter()
        .chain(&f.near)
        .map(|i| i.id.clone())
        .chain(f.fires.iter().map(|x| x.id.clone()))
        .chain(f.at.clone())
        .chain([TargetRef::Actor(me())])
        .collect();
    for (k, c) in &data().classes {
        let b = bind(&ElFrame::new(k), &f);
        for (r, id) in &b.roles {
            assert!(
                c.plan.iter().any(|s| s.roles.values().any(|x| x == r)),
                "{k}: {r} is no role of the plan"
            );
            assert!(known.contains(id), "{k}: {r} = {id:?}");
        }
        assert_eq!(bind(&b, &f), b, "{k}");
    }
    assert_eq!(role_of("wallow", &f, "actor"), Some(TargetRef::Actor(me())));
    assert_eq!(
        bind(&ElFrame::new("no_such_class"), &f),
        ElFrame::new("no_such_class")
    );
}
