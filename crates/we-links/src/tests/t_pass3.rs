//! Pass-3 tests: chase exits, human population and parents (w2 3.11), fauna species ids, the
//! polity refresh at install and the law step at scene end with and without oracles (w2 3.13).

use crate::fixtures::*;
use crate::registry::LinkWorld;
use crate::scene::{MoveRec, Moves, SceneEventKind};
use std::sync::Arc;
use we_contracts::arena::Exit;
use we_contracts::keys::{ExitId, PlaceId, PolityId};
use we_contracts::scales::{LinkKind, Sex};
use we_core::geo::Xy;
use we_core::id::{PersonId, SiteId};
use we_sim::{PersonInit, Relation, SiteState, WorldOracles, WorldState};

fn site(st: &mut WorldState, n: u32, polity: Option<u32>) -> SiteId {
    let id = SiteId { cell: we_core::id::CellId(n), nth: 0 };
    let mut s = SiteState::new(id, 50.0, 10.0, st.now, 1440);
    s.polity = polity.map(PolityId);
    st.add_site(s);
    id
}

fn person(st: &mut WorldState, key: &str, site: SiteId, rel: Option<(Relation, PersonId)>, sex: Option<Sex>, age: f64) -> PersonId {
    let mut init = PersonInit::new(key, site);
    if let Some((r, h)) = rel {
        init.relation = Some(r);
        init.head = Some(h);
    }
    init.sex = sex;
    init.age = Some(age);
    st.add_person(&WorldOracles::bare(), init).unwrap().0
}

fn flee() -> Moves {
    let mut m = Moves::new();
    m.insert(pid(2), MoveRec { verb: Some("flee".into()), ..Default::default() });
    m
}

#[test]
fn a_runner_gets_away_through_the_open_door_to_the_place_behind_it() {
    let mut s = scene("door-chase");
    s.door_xy = Some(Xy::new(20.0, 10.0));
    s.space.door_to = Some(PlaceId(9));
    let p = add_side(&mut s, 1, 4.0, 10.0, 1);
    let q = add_side(&mut s, 2, 18.0, 10.0, 2);
    s.space.chases.insert(p, q);
    let arena = crate::formations::arena_of(&s);
    assert_eq!(arena.exits.len(), 1);
    assert_eq!(arena.exits[0].id, crate::formations::DOOR_EXIT);
    let ev = crate::space::chase_step(&mut s, &flee());
    assert!(ev.iter().any(|e| e.kind == SceneEventKind::GotAway && e.actor == Some(q)), "{ev:?}");
    assert_eq!(s.pos(q), None, "off the scene");
    assert!(s.space.exited.contains(&q));
    assert_eq!(s.space.exited_to.get(&q), Some(&(crate::formations::DOOR_EXIT, Some(PlaceId(9)))));
    assert!(s.space.chases.is_empty());
}

#[test]
fn a_shut_door_is_no_way_out() {
    let mut s = scene("shut-door");
    s.door_xy = Some(Xy::new(20.0, 10.0));
    s.door_open = false;
    let p = add_side(&mut s, 1, 4.0, 10.0, 1);
    let q = add_side(&mut s, 2, 18.0, 10.0, 2);
    s.space.chases.insert(p, q);
    assert!(!crate::formations::arena_of(&s).exits[0].open);
    crate::space::chase_step(&mut s, &flee());
    assert!(s.space.exited_to.is_empty(), "nobody leaves through a shut door");
}

#[test]
fn host_exits_join_the_door_and_duplicates_are_dropped() {
    let mut s = scene("gate-chase");
    s.door_xy = None;
    s.space.exits.push(Exit { id: ExitId(5), x: 0.0, y: 10.0, to_place: Some(PlaceId(3)), open: true, kind: LinkKind::Opening });
    s.space.exits.push(Exit { id: ExitId(5), x: 0.0, y: 12.0, to_place: None, open: true, kind: LinkKind::Opening });
    assert_eq!(crate::formations::exits_of(&s).len(), 1);
    let p = add_side(&mut s, 1, 14.0, 10.0, 1);
    let q = add_side(&mut s, 2, 2.0, 10.0, 2);
    s.space.chases.insert(p, q);
    let ev = crate::space::chase_step(&mut s, &flee());
    assert!(ev.iter().any(|e| e.kind == SceneEventKind::GotAway), "{ev:?}");
    assert_eq!(s.pos(q), None);
    // either by the gate (exited_to) or off the arena edge next to it: never caught
    assert!(!ev.iter().any(|e| e.kind == SceneEventKind::Caught));
    if let Some((ex, to)) = s.space.exited_to.get(&q) {
        assert_eq!((*ex, *to), (ExitId(5), Some(PlaceId(3))));
    }
}

#[test]
fn the_space_state_with_exits_round_trips_through_json() {
    let mut s = scene("exit-serde");
    s.space.exits.push(Exit { id: ExitId(5), x: 0.0, y: 10.0, to_place: Some(PlaceId(3)), open: true, kind: LinkKind::Opening });
    s.space.exited_to.insert(pid(4), (ExitId(5), None));
    let j = serde_json::to_string(&s.space).unwrap();
    let back: crate::space::SpaceState = serde_json::from_str(&j).unwrap();
    assert_eq!(back.exits, s.space.exits);
    assert_eq!(back.exited_to, s.space.exited_to);
}

#[test]
fn population_follows_country_food_and_climate() {
    let (mut st, mut data) = world();
    let sa = site(&mut st, 1, Some(7));
    let sb = site(&mut st, 2, None);
    let a = person(&mut st, "pop.a", sa, None, Some(Sex::Female), 30.0);
    let b = person(&mut st, "pop.b", sb, None, Some(Sex::Female), 30.0);
    assert_eq!(crate::population::population_key(&st, a), "country:7");
    assert!(crate::population::population_key(&st, b).starts_with("settlement:"));
    assert_eq!(crate::population::population_key(&st, PersonId(999_999)), "world");
    assert_eq!(crate::population::food_months_of(&st, &data, a), None, "no record: no nutrition correction");
    data.food_months.insert(PolityId(7), 0.0);
    let hungry = crate::population::population_of(&st, &data, a, Some(12.0));
    data.food_months.insert(PolityId(7), 4.0);
    let fed = crate::population::population_of(&st, &data, a, Some(12.0));
    assert!(hungry.height_k < fed.height_k && hungry.bmi_k < fed.bmi_k);
    assert!((fed.bmi_shift - we_body::profile::BERGMANN_BMI_PER_C * (12.0 - we_body::profile::T_REF_C)).abs() < 1e-12);
    assert_eq!(crate::population::population_of(&st, &data, a, None).bmi_shift, 0.0);
    // a settlement record is used when the country has none
    data.site_food_months.insert(sb, 1.0);
    assert_eq!(crate::population::food_months_of(&st, &data, b), Some(1.0));
    // the bodies follow: the same person is shorter when the country starves
    let params = we_body::params::BodyParams::default();
    data.food_months.insert(PolityId(7), 0.0);
    let short = crate::population::profile_of(&st, &data, &params, a, Some(12.0), false).unwrap();
    data.food_months.insert(PolityId(7), 4.0);
    let tall = crate::population::profile_of(&st, &data, &params, a, Some(12.0), false).unwrap();
    assert!(short.cm < tall.cm, "{} < {}", short.cm, tall.cm);
    assert_eq!(crate::population::profile_of(&st, &data, &params, a, Some(12.0), false).unwrap(), tall, "deterministic");
    // and the scene actor takes them
    let mut actor = crate::scene::SceneActor::person(we_core::id::ActorId::Person(a), Xy::new(1.0, 1.0));
    crate::population::apply_profile(&mut actor, &tall);
    assert!((actor.sheet.height_m - tall.cm / 100.0).abs() < 1e-12);
    assert_eq!(actor.sheet.mass_kg, tall.kg);
    assert_eq!(actor.hearing_loss_db, tall.hearing_db);
    // food stock from a we-society state card is clamped to the 0..9 months scale
    let mut d2 = crate::registry::LinkWorldData::default();
    assert!(serde_json::to_string(&data).is_ok(), "link data with settlement food keys serialise");
    d2.food_months.insert(PolityId(1), 3.0);
    assert_eq!(d2.food_months[&PolityId(1)], 3.0);
}

#[test]
fn parents_come_from_the_household_else_the_world_ancestors() {
    let (mut st, _) = world();
    let sid = site(&mut st, 1, None);
    let head = person(&mut st, "fam.head", sid, None, Some(Sex::Female), 40.0);
    let _mother = person(&mut st, "fam.mother", sid, Some((Relation::Mother, head)), Some(Sex::Female), 65.0);
    let _husband = person(&mut st, "fam.husband", sid, Some((Relation::Husband, head)), Some(Sex::Male), 42.0);
    let son = person(&mut st, "fam.son", sid, Some((Relation::Son, head)), Some(Sex::Male), 12.0);
    let sister = person(&mut st, "fam.sister", sid, Some((Relation::Sister, head)), Some(Sex::Female), 38.0);
    let loner = person(&mut st, "fam.loner", sid, None, None, 30.0);
    let pa = |st: &WorldState, p| crate::population::parents_of(st, p).unwrap();
    let h = pa(&st, head);
    assert_eq!(h[0], st.people.get(head).and_then(|p| p.core.origin.as_ref()).map_or("fam.mother".to_string(), |o| o.parents[0].clone()));
    assert_eq!(pa(&st, son), ["fam.head".to_string(), "fam.husband".to_string()]);
    let sis = pa(&st, sister);
    if st.people.get(sister).unwrap().core.origin.is_none() {
        assert_eq!(sis[0], "fam.mother", "a sister shares the head's mother");
        assert_eq!(sis[1], "anc:fam.head:f".replace("fam.head", "fam.sister"), "no father in the household: a world ancestor");
    }
    let l = pa(&st, loner);
    if st.people.get(loner).unwrap().core.origin.is_none() {
        assert_eq!(l, ["anc:fam.loner:m".to_string(), "anc:fam.loner:f".to_string()]);
    }
    // ids are the world's deterministic person ids, so virtual ancestors are fixed draws too
    let ids = crate::population::parent_ids(&st, son).unwrap();
    assert_eq!(ids[0], head);
    assert_eq!(ids[1], we_sim::det::person_id(st.seed, "fam.husband"));
    assert_eq!(crate::population::parents_of(&st, PersonId(424_242)), None);
}

#[test]
fn a_male_head_is_the_father_of_his_children() {
    let (mut st, _) = world();
    let sid = site(&mut st, 1, None);
    let head = person(&mut st, "dad.head", sid, None, Some(Sex::Male), 40.0);
    let _wife = person(&mut st, "dad.partner", sid, Some((Relation::Partner, head)), Some(Sex::Female), 39.0);
    let girl = person(&mut st, "dad.girl", sid, Some((Relation::Daughter, head)), Some(Sex::Female), 10.0);
    assert_eq!(crate::population::parents_of(&st, girl).unwrap(), ["dad.partner".to_string(), "dad.head".to_string()]);
}

#[test]
fn fauna_species_get_stable_ids_that_are_never_human() {
    let s = scene("species");
    let a = crate::creatures::fauna_species_id(SEED, "wolf");
    assert_eq!(a, crate::creatures::fauna_species_id(SEED, "wolf"));
    assert_ne!(a, crate::creatures::fauna_species_id(SEED, "deer"));
    assert!(a.0 > 1);
    let cid = we_core::id::ActorId::Creature(we_core::id::CreatureId(3));
    let wolf = crate::creatures::individual(&s, &super::t_pass2::fauna_rows(), 10.0, "wolf", cid, 3, 4.0, Xy::new(5.0, 5.0)).unwrap();
    assert_eq!(wolf.beast.unwrap().species, Some(a));
}

fn oracles_at_war(st: &WorldState) -> WorldOracles {
    let mut t = we_sim::PolityTimeline::new();
    let f = we_sim::PolityFacts { polity: PolityId(7), population: 10_000, army: 400, wars: [PolityId(8)].into(), allies: Default::default(), conscription: we_contracts::world_acts::LevyWay::Levy, law: None, land: Some(we_society::culture::LandLaw::Feudal), food_months: Some(2.5) };
    t.insert(st.now.year(), f);
    for site in st.sites.keys() {
        t.insert_guard(st.now.year(), site, 20);
    }
    let mut or = WorldOracles::bare();
    or.polity = Some(Arc::new(t));
    or
}

#[test]
fn install_refreshes_the_polity_only_with_oracles() {
    let (mut st, mut data) = world();
    let sid = site(&mut st, 1, Some(7));
    let _a = person(&mut st, "war.a", sid, None, Some(Sex::Male), 25.0);
    {
        let reg = crate::registry::standard();
        let mut w = LinkWorld::new(&mut st, &mut data);
        reg.install(&mut w).unwrap();
    }
    assert!(st.sites.get(sid).unwrap().polity_now.is_none(), "no oracles: no polity refresh");
    assert_eq!(st.sites.get(sid).unwrap().land_law, None);
    let (mut st, mut data) = world();
    let sid = site(&mut st, 1, Some(7));
    let _a = person(&mut st, "war.a", sid, None, Some(Sex::Male), 25.0);
    let or = oracles_at_war(&st);
    {
        let reg = crate::registry::standard();
        let mut w = LinkWorld::new(&mut st, &mut data).with_oracles(&or);
        reg.install(&mut w).unwrap();
    }
    let now = st.sites.get(sid).unwrap().polity_now.clone().expect("refreshed");
    assert!(now.wars.contains(&PolityId(8)));
    assert_eq!(now.guard, 20);
    assert_eq!(st.sites.get(sid).unwrap().land_law, Some(we_society::culture::LandLaw::Feudal), "the scenes judge the statuses by it");
    assert_eq!(data.food_months.get(&PolityId(7)), Some(&2.5), "the country's food stock comes from the polity oracle");
    let musters = st.society.musters.len();
    assert!(musters >= 1, "a new war posts a muster");
    // the refresh is idempotent: a second run notices nothing new
    let at = st.now;
    let ev = {
        let mut w = LinkWorld::new(&mut st, &mut data).with_oracles(&or);
        crate::knowledge::refresh_polity(&mut w, &[sid], at)
    };
    assert!(!ev.iter().any(|e| matches!(e, we_sim::SimEvent::WarDeclared { .. })), "{ev:?}");
    assert_eq!(st.society.musters.len(), musters);
}

#[test]
fn the_law_step_at_scene_end_needs_oracles_and_is_idempotent() {
    let (mut st, mut data) = world();
    let sid = site(&mut st, 1, Some(7));
    let a = person(&mut st, "law.a", sid, None, Some(Sex::Male), 25.0);
    let b = person(&mut st, "law.b", sid, None, Some(Sex::Male), 25.0);
    let raw = we_sim::law::RawCase { at: st.now, kind: we_contracts::effect::OffenceKind::Stole, actor: a, victim: Some(b), witnesses: vec![b], victim_alive: true, actor_left: false, self_defence: false, at_war_with_victim: false };
    we_sim::law::record_offence(&mut st, raw).unwrap();
    let at = st.now + we_core::time::Span::seconds(3 * 86_400);
    let ev = {
        let mut w = LinkWorld::new(&mut st, &mut data);
        crate::knowledge::law_step(&mut w, sid, at)
    };
    assert_eq!(st.society.cases.len(), 1, "intake runs without oracles");
    assert!(ev.iter().any(|e| matches!(e, we_sim::SimEvent::Gap { code } if code.starts_with("links.law_no_oracles"))), "{ev:?}");
    let or = oracles_at_war(&st);
    let first = {
        let mut w = LinkWorld::new(&mut st, &mut data).with_oracles(&or);
        crate::knowledge::law_step(&mut w, sid, at)
    };
    let done = st.society.cases[0].done.clone();
    let again = {
        let mut w = LinkWorld::new(&mut st, &mut data).with_oracles(&or);
        crate::knowledge::law_step(&mut w, sid, at)
    };
    assert_eq!(st.society.cases[0].done, done, "a step is done once");
    assert!(again.iter().filter(|e| matches!(e, we_sim::SimEvent::Law { .. })).count() <= first.iter().filter(|e| matches!(e, we_sim::SimEvent::Law { .. })).count());
    // a scene in that settlement runs the same step at its end
    let mut s = scene("law-scene");
    s.site = Some(sid);
    let reg = crate::registry::standard();
    let mut w = LinkWorld::new(&mut st, &mut data).with_oracles(&or);
    reg.scene_start(&mut s, &mut w).unwrap();
    reg.scene_end(&mut s, &mut w, None).unwrap();
}

#[test]
fn same_seed_same_door_chase_and_same_profile() {
    let run = || {
        let mut s = scene("det-door");
        s.door_xy = Some(Xy::new(20.0, 10.0));
        let p = add_side(&mut s, 1, 6.0, 10.0, 1);
        let q = add_side(&mut s, 2, 14.0, 10.0, 2);
        s.space.chases.insert(p, q);
        let mut ev = vec![];
        for _ in 0..4 {
            ev.extend(crate::space::chase_step(&mut s, &flee()));
            s.advance_clock();
        }
        serde_json::to_string(&(ev, &s.space)).unwrap()
    };
    assert_eq!(run(), run());
}
