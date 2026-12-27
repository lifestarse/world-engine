use super::*;
use we_contracts::actions::TargetRef;
use we_core::id::{ItemId, PersonId};

fn me() -> ActorId {
    ActorId::Person(PersonId(1))
}
fn id(n: u64) -> EntityId {
    TargetRef::Item(ItemId(n))
}
fn facts(things: Vec<CraftThing>) -> CraftFacts {
    let mut f = CraftFacts::new(CraftActor::human(me()));
    f.things = things;
    f
}

#[test]
fn tables_validate_and_materials_exist_in_shared_table() {
    let d = data();
    assert_eq!(d.actions.classes.len(), 24);
    assert!(d.validate().is_empty(), "{:?}", d.validate());
    let shared = we_environ::materials::table();
    for m in d.materials.keys() {
        assert!(
            shared.0.keys().any(|k| k.as_str() == m),
            "material {m} missing in the shared table"
        );
    }
}

#[test]
fn cut_log_with_knife_splits_it() {
    let f = facts(vec![
        CraftThing::of(id(1), "knife", 0.15).held(),
        CraftThing::of(id(2), "stick", 1.0),
    ]);
    let r = judge(&CraftFrame::class("cut").on(id(2)), &f).unwrap();
    assert_eq!(r.tool, Some(id(1)));
    let (g, e) = outcome(&r, Degree::Success, &f);
    assert_eq!(g, CraftGrade::Done);
    assert!(e
        .iter()
        .any(|x| matches!(x, MatEffect::Num { value, .. } if (*value - 0.49).abs() < 1e-9)));
    assert!(e
        .iter()
        .any(|x| matches!(x, MatEffect::Made(m) if m.spec == "stick")));
}

#[test]
fn soft_tool_on_hard_patient_refused_and_teeth_cut_soft_things() {
    let f = facts(vec![
        CraftThing::of(id(1), "flake", 0.05).held(),
        CraftThing::of(id(2), "anvil", 50.0),
    ]);
    let e = judge(&CraftFrame::class("cut").on(id(2)), &f).unwrap_err();
    assert!(e.code.starts_with("things."), "{}", e.code);
    let f = facts(vec![CraftThing::of(id(3), "rope", 1.0)]);
    let r = judge(&CraftFrame::class("cut").on(id(3)), &f).unwrap();
    assert!(r.tool.is_none() && r.substitute);
}

#[test]
fn forge_needs_anvil_and_heat() {
    let mut f = facts(vec![
        CraftThing::of(id(1), "hammer", 1.0).held(),
        CraftThing::of(id(2), "ingot", 1.0),
    ]);
    f.things[1].mat = "iron".into();
    assert_eq!(
        judge(&CraftFrame::make("nail"), &f).unwrap_err().code,
        "things.no_anvil"
    );
    f.things.push(CraftThing::of(id(3), "anvil", 50.0));
    assert_eq!(
        judge(&CraftFrame::make("nail"), &f).unwrap_err().code,
        "place.no_heat"
    );
    f.place.heat_c = CraftPlace::heat_of("campfire");
    assert_eq!(
        judge(&CraftFrame::make("nail"), &f).unwrap_err().code,
        "place.heat_low"
    );
    f.place.heat_c = CraftPlace::heat_of("smithy");
    let r = judge(&CraftFrame::make("nail"), &f).unwrap();
    assert_eq!(r.class, "forge");
    // no tongs: optional, one step harder
    assert!(r.check.difficulty > we_core::scale::Difficulty::Hard);
}

#[test]
fn make_spoil_and_wound() {
    let f = facts(vec![CraftThing::of(id(1), "clay", 5.0)]);
    let mut f = f;
    f.place.water = true;
    let r = judge(&CraftFrame::make("raw_bowl"), &f).unwrap();
    let (_, ok) = outcome(&r, Degree::Great, &f);
    assert!(ok.iter().any(|x| matches!(x, MatEffect::Made(m) if m.spec == "raw_bowl" && m.tags.contains(&"mark:raw".to_string()))));
    let (g, sp) = outcome(&r, Degree::from_value(-2).unwrap(), &f);
    assert_eq!(g, CraftGrade::Spoiled);
    assert!(sp
        .iter()
        .any(|x| matches!(x, MatEffect::Consumed { kg: Some(k), .. } if (*k - 0.35).abs() < 1e-9)));
    assert_eq!(outcome(&r, Degree::Impossible, &f).1.len(), 0);
}

#[test]
fn skill_and_quality_scale_time() {
    let s1 = work_seconds("mass", 1800.0, 1.0, 2.0, 1.0, 50.0, 1.0, false, None, 1);
    assert!((s1 - 3600.0).abs() < 1e-6);
    let s2 = work_seconds("mass", 1800.0, 1.0, 2.0, 0.5, 50.0, 1.0, false, None, 1);
    assert!(s2 > s1);
    let s3 = work_seconds("mass", 1800.0, 1.0, 2.0, 1.0, 100.0, 1.0, false, None, 1);
    assert!(s3 < s1);
    let a = work_seconds("area", 40.0, 1.0, 8.0, 1.0, 50.0, 1.0, false, None, 1);
    assert!((a - 160.0).abs() < 1e-6);
}

#[test]
fn dark_harder_not_forbidden() {
    let mut f = facts(vec![
        CraftThing::of(id(1), "needle", 0.01).held(),
        CraftThing::of(id(2), "thread", 0.1),
        CraftThing::of(id(3), "shirt", 0.3),
    ]);
    f.things[2].mat = "cloth".into();
    f.things[2].props = data().materials["cloth"].props.iter().cloned().collect();
    let light = judge(&CraftFrame::class("sew").on(id(3)), &f)
        .unwrap()
        .check
        .difficulty;
    f.place.lux = Some(1.0);
    let dark = judge(&CraftFrame::class("sew").on(id(3)), &f)
        .unwrap()
        .check
        .difficulty;
    assert_eq!(dark, light.harder(2));
}

#[test]
fn foreign_owner_qualifies() {
    let mut f = facts(vec![
        CraftThing::of(id(1), "knife", 0.15).held(),
        CraftThing::of(id(2), "stick", 1.0),
    ]);
    f.things[1].owner = Some(ActorId::Person(PersonId(7)));
    let r = judge(&CraftFrame::class("cut").on(id(2)), &f).unwrap();
    assert_eq!(r.quals.len(), 1);
    assert_eq!(r.quals[0].key, "damaged");
}

#[test]
fn dismantle_gives_parts_and_process_machine() {
    let f = facts(vec![
        CraftThing::of(id(1), "axe", 1.3).held(),
        CraftThing::of(id(2), "hammer", 1.0),
    ]);
    let r = judge(&CraftFrame::class("dismantle").on(id(1)).with(id(2)), &f).unwrap();
    let (_, e) = outcome(&r, Degree::Success, &f);
    let made: Vec<&MadeThing> = e
        .iter()
        .filter_map(|x| {
            if let MatEffect::Made(m) = x {
                Some(m)
            } else {
                None
            }
        })
        .collect();
    assert_eq!(made.len(), 2);
    let mut p = CraftProcess::start(CraftRuling {
        passive_s: 10.0,
        ..r
    });
    let need = p.need_s;
    p.work(need / 2.0);
    p.pause();
    assert_eq!(p.phase, ProcPhase::Paused);
    p.work(need);
    assert_eq!(p.phase, ProcPhase::Roll);
    p.finish(CraftGrade::Partial);
    assert_eq!(p.phase, ProcPhase::Active);
    assert!((p.need_s - need * 1.25).abs() < 1e-9);
    p.work(1e9);
    p.finish(CraftGrade::Done);
    assert_eq!(p.phase, ProcPhase::Waiting);
    p.wait(20.0);
    assert_eq!(p.phase, ProcPhase::Done);
    assert_eq!(p.left_s(), 0.0);
}

#[test]
fn offer_is_deterministic() {
    let mut f = facts(vec![
        CraftThing::of(id(1), "knife", 0.15).held(),
        CraftThing::of(id(2), "stick", 1.0),
        CraftThing::of(id(3), "whetstone", 0.5),
    ]);
    f.place.water = true;
    let a = offer(&f, &[], 6);
    assert!(!a.is_empty());
    assert_eq!(a, offer(&f, &[], 6));
}

// ---- pass 2: s12 6 craft list ----

#[test]
fn make_product_switches_class_and_unknowns() {
    assert_eq!(
        resolve_class(Some("build"), "nail").as_deref(),
        Some("forge")
    );
    assert_eq!(resolve_class(Some("cut"), "nail"), None);
    assert_eq!(resolve_class(None, "nest").as_deref(), Some("plait"));
    assert_eq!(
        judge(&CraftFrame::class("fly"), &facts(vec![]))
            .unwrap_err()
            .code,
        "frame.unclear"
    );
    assert_eq!(
        judge(&CraftFrame::make("starship"), &facts(vec![]))
            .unwrap_err()
            .code,
        "frame.unknown_product"
    );
}

#[test]
fn saw_ok_and_cost_and_no_tool_is_honest() {
    let f = facts(vec![
        CraftThing::of(id(1), "log", 15.0),
        CraftThing::of(id(2), "saw", 0.9).held(),
    ]);
    let r = judge(&CraftFrame::class("saw").on(id(1)), &f).unwrap();
    assert_eq!(r.check.skill, we_core::scale::SkillId::CRAFT);
    assert!(r.seconds > 0.0);
    assert_eq!(r.tool, Some(id(2)));
    assert_eq!(
        judge(&CraftFrame::class("saw").on(id(1)), &f),
        judge(&CraftFrame::class("saw").on(id(1)), &f)
    );
    let f = facts(vec![CraftThing::of(id(1), "log", 15.0)]);
    assert_eq!(
        judge(&CraftFrame::class("saw").on(id(1)), &f)
            .unwrap_err()
            .code,
        "things.no_tool"
    );
}

#[test]
fn knife_saws_soft_wood_slower_and_harder_but_not_iron() {
    let a = judge(
        &CraftFrame::class("saw").on(id(1)),
        &facts(vec![
            CraftThing::of(id(1), "block", 3.0),
            CraftThing::of(id(2), "saw", 0.9),
        ]),
    )
    .unwrap();
    let b = judge(
        &CraftFrame::class("saw").on(id(1)),
        &facts(vec![
            CraftThing::of(id(1), "block", 3.0),
            CraftThing::of(id(2), "knife", 0.15),
        ]),
    )
    .unwrap();
    assert!(b.seconds > a.seconds, "{} {}", b.seconds, a.seconds);
    assert!(b.check.difficulty > a.check.difficulty);
    assert!(judge(
        &CraftFrame::class("saw").on(id(1)),
        &facts(vec![
            CraftThing::of(id(1), "iron_rod", 1.0),
            CraftThing::of(id(2), "knife", 0.15)
        ])
    )
    .is_err());
}

#[test]
fn copper_cold_forges_without_fire_and_owner_is_stole() {
    let f = facts(vec![
        CraftThing::of(id(1), "copper", 0.5),
        CraftThing::of(id(2), "hammer", 1.5).held(),
        CraftThing::of(id(3), "anvil", 50.0),
    ]);
    let r = judge(&CraftFrame::make("hook"), &f).unwrap();
    assert_eq!(r.class, "forge");
    let mut f = facts(vec![
        CraftThing::of(id(1), "ingot", 0.5),
        CraftThing::of(id(2), "hammer", 1.5).held(),
        CraftThing::of(id(3), "anvil", 50.0),
    ]);
    f.things[0].mat = "iron".into();
    f.things[0].owner = Some(ActorId::Person(PersonId(9)));
    f.place.heat_c = Some(1300.0);
    let r = judge(&CraftFrame::make("nail"), &f).unwrap();
    assert_eq!(
        r.quals.iter().map(|q| q.key.as_str()).collect::<Vec<_>>(),
        vec!["stole"]
    );
    // bellows lift a weak fire to forging heat
    f.place.heat_c = Some(500.0);
    assert_eq!(
        judge(&CraftFrame::make("nail"), &f).unwrap_err().code,
        "place.heat_low"
    );
    f.place.bellows = true;
    assert!(judge(&CraftFrame::make("nail"), &f).is_ok());
}

#[test]
fn body_refusals_and_bird_plaits_nest_with_beak() {
    let mut f = facts(vec![
        CraftThing::of(id(1), "tow", 0.2),
        CraftThing::of(id(2), "spindle", 0.1),
    ]);
    f.actor.awake = false;
    assert_eq!(
        judge(&CraftFrame::class("spin"), &f).unwrap_err().code,
        "body.asleep"
    );
    let mut f = facts(vec![CraftThing::of(id(1), "tow", 0.2)]);
    f.actor.manip.clear();
    assert_eq!(
        judge(&CraftFrame::class("spin"), &f).unwrap_err().code,
        "body.no_manip"
    );
    let mut f = facts(vec![CraftThing::of(id(1), "grass", 0.5)]);
    f.actor.manip = vec!["beak".into()];
    let r = judge(&CraftFrame::make("nest"), &f).unwrap();
    assert_eq!(r.organ, "beak");
}

#[test]
fn spin_by_hand_without_spindle_is_slow() {
    let a = judge(
        &CraftFrame::class("spin"),
        &facts(vec![
            CraftThing::of(id(1), "wool", 0.2),
            CraftThing::of(id(2), "spindle", 0.1),
        ]),
    )
    .unwrap();
    let b = judge(
        &CraftFrame::class("spin"),
        &facts(vec![CraftThing::of(id(1), "wool", 0.2)]),
    )
    .unwrap();
    assert!(b.seconds > a.seconds, "{} {}", b.seconds, a.seconds);
}

#[test]
fn sew_needs_thread_and_repair_by_material_group() {
    let f = facts(vec![
        CraftThing::of(id(1), "patch", 0.05),
        CraftThing::of(id(3), "patch", 0.05),
        CraftThing::of(id(2), "needle", 0.005),
    ]);
    assert_eq!(
        judge(&CraftFrame::class("sew").on(id(1)), &f)
            .unwrap_err()
            .code,
        "things.no_thread"
    );
    let mut shirt = CraftThing::of(id(1), "shirt", 0.3);
    shirt.broken = true;
    let f = facts(vec![
        shirt.clone(),
        CraftThing::of(id(2), "needle", 0.005),
        CraftThing::of(id(3), "thread", 0.05),
    ]);
    let r = judge(&CraftFrame::class("repair").on(id(1)), &f).unwrap();
    assert_eq!(r.thread, Some(id(3)));
    let (_, e) = outcome(&r, Degree::Success, &f);
    assert!(e.iter().any(
        |x| matches!(x, MatEffect::State { key, value, .. } if key == "state" && value == "whole")
    ));
    shirt.broken = false;
    let f = facts(vec![
        shirt,
        CraftThing::of(id(2), "needle", 0.005),
        CraftThing::of(id(3), "thread", 0.05),
    ]);
    assert_eq!(
        judge(&CraftFrame::class("repair").on(id(1)), &f)
            .unwrap_err()
            .code,
        "things.not_broken"
    );
}

#[test]
fn a_broken_tool_gives_no_cap() {
    /// The tool of the act, or the code of its refusal, when thing 'broken' (if any) is broken.
    fn tool(
        frame: &CraftFrame,
        mut f: CraftFacts,
        broken: Option<u64>,
    ) -> Result<Option<EntityId>, String> {
        for t in &mut f.things {
            t.broken = broken.is_some_and(|n| t.id == id(n));
        }
        judge(frame, &f).map(|r| r.tool).map_err(|e| e.code)
    }
    let no = |code: &str| -> Result<Option<EntityId>, String> { Err(code.to_string()) };

    let sewing = facts(vec![
        CraftThing::of(id(1), "patch", 0.05),
        CraftThing::of(id(2), "needle", 0.005),
        CraftThing::of(id(3), "thread", 0.05),
    ]);
    let sew = CraftFrame::class("sew").on(id(1));
    assert_eq!(tool(&sew, sewing.clone(), None), Ok(Some(id(2))));
    assert_eq!(tool(&sew, sewing, Some(2)), no("things.no_tool"));

    let polishing = facts(vec![
        CraftThing::of(id(1), "stick", 1.0),
        CraftThing::of(id(2), "whetstone", 0.3),
    ]);
    let polish = CraftFrame::class("polish").on(id(1));
    assert_eq!(tool(&polish, polishing.clone(), None), Ok(Some(id(2))));
    assert_eq!(tool(&polish, polishing, Some(2)), no("things.no_tool"));

    // The tools besides the main one.
    let mut smithy = facts(vec![
        CraftThing::of(id(1), "hammer", 1.0).held(),
        CraftThing::of(id(2), "ingot", 1.0),
        CraftThing::of(id(3), "anvil", 50.0),
    ]);
    smithy.things[1].mat = "iron".into();
    smithy.place.heat_c = CraftPlace::heat_of("smithy");
    let nail = CraftFrame::make("nail");
    assert_eq!(tool(&nail, smithy.clone(), None), Ok(Some(id(1))));
    assert_eq!(tool(&nail, smithy.clone(), Some(3)), no("things.no_anvil"));
    assert_eq!(tool(&nail, smithy, Some(1)), no("things.no_tool"));

    // The vessel. The water stands by, the place itself has none.
    let mut tanning = tan_kit(false);
    tanning.things.push(CraftThing::of(id(5), "water", 3.0));
    let tan = CraftFrame::class("tan");
    assert_eq!(tool(&tan, tanning.clone(), None), Ok(Some(id(2))));
    assert_eq!(tool(&tan, tanning, Some(4)), no("place.no_vessel"));
}

#[test]
fn teeth_do_not_take_the_place_of_a_broken_knife_that_was_named() {
    let cut = |broken: bool, named: bool| {
        let mut knife = CraftThing::of(id(1), "knife", 0.15);
        knife.broken = broken;
        let f = facts(vec![knife, CraftThing::of(id(2), "rope", 1.0)]);
        let frame = CraftFrame::class("cut").on(id(2));
        judge(&if named { frame.with(id(1)) } else { frame }, &f)
            .map(|r| r.tool)
            .map_err(|e| e.code)
    };
    assert_eq!(cut(false, true), Ok(Some(id(1))));
    assert_eq!(cut(true, true), Err("things.no_tool".to_string()));
    // Nobody named the knife: whole it is found, broken it is passed over and the teeth do the work.
    assert_eq!(cut(false, false), Ok(Some(id(1))));
    assert_eq!(cut(true, false), Ok(None));
}

#[test]
fn fire_clay_needs_raw_ware_and_heat() {
    let mut f = facts(vec![CraftThing::of(id(1), "raw_pot", 1.5)
        .mark("raw")
        .mark("dried")]);
    f.place.heat_c = Some(800.0);
    let r = judge(&CraftFrame::class("fire_clay"), &f).unwrap();
    assert_eq!(r.recipe.as_deref(), Some("clay_pot"));
    assert!(r.passive_s > 0.0);
    let mut f = facts(vec![CraftThing::of(id(1), "clay", 1.0)]);
    f.place.heat_c = Some(800.0);
    assert_eq!(
        judge(&CraftFrame::class("fire_clay"), &f).unwrap_err().code,
        "things.not_raw"
    );
}

fn tan_kit(water: bool) -> CraftFacts {
    let mut f = facts(vec![
        CraftThing::of(id(1), "hide", 4.0),
        CraftThing::of(id(2), "scraper", 0.3).held(),
        CraftThing::of(id(3), "bark", 2.0),
        CraftThing::of(id(4), "bucket", 1.0),
    ]);
    f.place.water = water;
    f
}

#[test]
fn tan_needs_water_and_tannin_and_runs_in_steps_then_waits() {
    assert_eq!(
        judge(&CraftFrame::class("tan"), &tan_kit(false))
            .unwrap_err()
            .code,
        "place.no_water"
    );
    let f = tan_kit(true);
    let r = judge(&CraftFrame::class("tan"), &f).unwrap();
    assert_eq!(
        r.passive_s,
        data().actions.classes["tan"].passive_by["tannin"]
    );
    let mut p = CraftProcess::start(r.clone());
    assert_eq!(p.work(60.0), 60.0);
    assert_eq!(p.phase, ProcPhase::Active);
    p.pause();
    assert_eq!(p.phase, ProcPhase::Paused);
    p.work(r.seconds);
    assert_eq!(p.phase, ProcPhase::Roll);
    p.finish(CraftGrade::Done);
    assert_eq!(p.phase, ProcPhase::Waiting);
    p.wait(r.passive_s);
    assert_eq!(p.phase, ProcPhase::Done);
}

#[test]
fn partial_extends_the_work() {
    let f = facts(vec![
        CraftThing::of(id(1), "log", 15.0),
        CraftThing::of(id(2), "saw", 0.9),
    ]);
    let r = judge(&CraftFrame::class("saw").on(id(1)), &f).unwrap();
    let mut p = CraftProcess::start(r);
    let need = p.need_s;
    p.work(need);
    p.extend();
    assert_eq!(p.phase, ProcPhase::Active);
    assert!(p.need_s > p.done_s);
}

fn saw_kit() -> (CraftRuling, CraftFacts) {
    let f = facts(vec![
        CraftThing::of(id(1), "log", 15.0),
        CraftThing::of(id(2), "saw", 0.9),
    ]);
    (judge(&CraftFrame::class("saw").on(id(1)), &f).unwrap(), f)
}

#[test]
fn every_degree_has_an_outcome_of_common_shape() {
    let (r, f) = saw_kit();
    for v in [-4i8, -3, -2, -1, 1, 2, 3] {
        let d = Degree::from_value(v).unwrap();
        let (g, e) = outcome(&r, d, &f);
        assert_eq!(g, CraftGrade::of(d));
        match g {
            CraftGrade::Impossible | CraftGrade::Partial => assert!(e.is_empty(), "{v}"),
            _ => assert!(matches!(e[0], MatEffect::Time { .. }), "{v}"),
        }
    }
}

#[test]
fn split_keeps_mass() {
    let (r, f) = saw_kit();
    let (_, e) = outcome(&r, Degree::Success, &f);
    let kept: f64 = e
        .iter()
        .filter_map(|x| {
            if let MatEffect::Num { key, value, .. } = x {
                (key == "mass_kg").then_some(*value)
            } else {
                None
            }
        })
        .sum();
    let made: f64 = e
        .iter()
        .filter_map(|x| {
            if let MatEffect::Made(m) = x {
                Some(m.kg)
            } else {
                None
            }
        })
        .sum();
    let lost = 15.0 * data().actions.classes["saw"].waste.unwrap_or(0.02);
    assert!((kept + made + lost - 15.0).abs() < 1e-9);
    assert!(e.iter().any(|x| matches!(x, MatEffect::Trace { .. })));
}

#[test]
fn make_consumes_inputs_and_great_is_fine() {
    let mut f = facts(vec![CraftThing::of(id(1), "clay", 5.0)]);
    f.place.water = true;
    let r = judge(&CraftFrame::make("raw_bowl"), &f).unwrap();
    let (_, e) = outcome(&r, Degree::Great, &f);
    assert!(e
        .iter()
        .any(|x| matches!(x, MatEffect::Consumed { kg: Some(k), .. } if (*k - 0.7).abs() < 1e-9)));
    assert!(e
        .iter()
        .any(|x| matches!(x, MatEffect::Made(m) if m.tags.contains(&"quality:fine".to_string()))));
}

#[test]
fn spoil_and_hurt() {
    let (r, f) = saw_kit();
    let (g, _) = outcome(&r, Degree::from_value(-2).unwrap(), &f);
    assert_eq!(g, CraftGrade::Spoiled);
    let (_, e) = outcome(&r, Degree::from_value(-3).unwrap(), &f);
    assert!(e
        .iter()
        .any(|x| matches!(x, MatEffect::Wound { kind, .. } if kind == "cut")));
    assert!(outcome(&r, Degree::from_value(-1).unwrap(), &f)
        .1
        .is_empty());
}

fn offer_kit(knife_in_hand: bool) -> CraftFacts {
    let mut shirt = CraftThing::of(id(4), "shirt", 0.3);
    shirt.broken = true;
    let mut knife = CraftThing::of(id(1), "knife", 0.15);
    knife.in_hand = knife_in_hand;
    facts(vec![
        knife,
        CraftThing::of(id(2), "whetstone", 0.2),
        CraftThing::of(id(3), "stick", 0.5),
        shirt,
        CraftThing::of(id(5), "needle", 0.005),
        CraftThing::of(id(6), "thread", 0.05),
    ])
}

#[test]
fn offer_rows_are_feasible_bounded_and_repair_first() {
    let f = offer_kit(false);
    let rows = offer(&f, &[], 4);
    assert!(rows.len() <= 4);
    assert_eq!(rows[0].frame, CraftFrame::class("repair").on(id(4)));
    for row in &rows {
        assert!(judge(&row.frame, &f).is_ok(), "{row:?}");
    }
}

#[test]
fn busy_hand_blocks_repair() {
    let f = offer_kit(true);
    let rows = offer(&f, &[], 4);
    assert!(!rows
        .iter()
        .any(|r| r.frame == CraftFrame::class("repair").on(id(4))));
    assert_eq!(
        judge(&CraftFrame::class("repair").on(id(4)), &f)
            .unwrap_err()
            .code,
        "body.hands_busy"
    );
    for row in &rows {
        assert!(judge(&row.frame, &f).is_ok(), "{row:?}");
    }
}

#[test]
fn offer_puts_open_work_first() {
    let (r, _) = saw_kit();
    let mut p = CraftProcess::start(r);
    p.work(1.0);
    let rows = offer(&facts(vec![]), &[p], 4);
    assert_eq!(rows[0].rank, 0);
    assert_eq!(rows[0].frame.class.as_deref(), Some("saw"));
}
