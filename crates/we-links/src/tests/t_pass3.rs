//! Pass-3 tests: the way out by an exit, human population and parents (w2 3.11), fauna species ids, the
//! polity refresh at install and the law step at scene end with and without oracles (w2 3.13).

use crate::fixtures::*;
use crate::registry::LinkWorld;
use std::sync::Arc;
use we_contracts::arena::Exit;
use we_contracts::keys::{ExitId, PlaceId, PolityId};
use we_contracts::scales::{LinkKind, Sex};
use we_core::geo::Xy;
use we_core::id::{PersonId, SiteId};
use we_sim::{PersonInit, Relation, SiteState, WorldOracles, WorldState};

fn site(st: &mut WorldState, n: u32, polity: Option<u32>) -> SiteId {
    let id = SiteId {
        cell: we_core::id::CellId(n),
        nth: 0,
    };
    let mut s = SiteState::new(id, 50.0, 10.0, st.now, 1440);
    s.polity = polity.map(PolityId);
    st.add_site(s);
    id
}

fn person(
    st: &mut WorldState,
    key: &str,
    site: SiteId,
    rel: Option<(Relation, PersonId)>,
    sex: Option<Sex>,
    age: f64,
) -> PersonId {
    let mut init = PersonInit::new(key, site);
    if let Some((r, h)) = rel {
        init.relation = Some(r);
        init.head = Some(h);
    }
    init.sex = sex;
    init.age = Some(age);
    st.add_person(&WorldOracles::bare(), init).unwrap().0
}

/// Who leaves a room walks to its door, at his own pace, and gets it open first: a door that is shut to him lets
/// nobody out, and one that takes him two seconds takes them from his moment.
#[test]
fn who_leaves_a_room_walks_to_the_door_and_opens_it() {
    let shut = [(None, false), (Some(None), false), (Some(Some(2.0)), true)];
    for (cost, opens) in shut {
        let mut s = scene("the-way-out");
        s.indoors = true;
        s.step_s = 3.0;
        s.door_xy = Some(Xy::new(20.0, 10.0));
        s.door_open = false;
        s.space.door_to = Some(PlaceId(9));
        let q = add_side(&mut s, 2, 14.0, 10.0, 2);
        s.actors.get_mut(&q).unwrap().walk_ms = Some(1.5);
        if let Some(c) = cost {
            s.space.exit_s.insert((q, crate::formations::DOOR_EXIT), c);
        }
        let mut way = Vec::new();
        for _ in 0..4 {
            way.push((
                crate::space::walk_out(&mut s, q, Some(PlaceId(9))),
                s.pos(q).unwrap().x,
            ));
        }
        if !opens {
            assert!(way.iter().all(|w| *w == (None, 14.0)), "{way:?}");
            assert!(!s.door_open);
            continue;
        }
        assert_eq!(way[0], (None, 18.5), "he is still on his way: {way:?}");
        assert_eq!(
            way[1].0,
            Some((crate::formations::DOOR_EXIT, Some(PlaceId(9))))
        );
        assert!(s.door_open);
    }
}

#[test]
fn host_exits_join_the_door_and_duplicates_are_dropped() {
    let mut s = scene("gate");
    s.door_xy = None;
    s.space.exits.push(Exit {
        id: ExitId(5),
        x: 0.0,
        y: 10.0,
        to_place: Some(PlaceId(3)),
        open: true,
        kind: LinkKind::Opening,
    });
    s.space.exits.push(Exit {
        id: ExitId(5),
        x: 0.0,
        y: 12.0,
        to_place: None,
        open: true,
        kind: LinkKind::Opening,
    });
    assert_eq!(crate::formations::exits_of(&s).len(), 1);
    s.indoors = true;
    let q = add_side(&mut s, 2, 2.0, 10.0, 2);
    assert_eq!(
        crate::space::walk_out(&mut s, q, Some(PlaceId(3))),
        Some((ExitId(5), Some(PlaceId(3))))
    );
}

#[test]
fn the_space_state_with_exits_round_trips_through_json() {
    let mut s = scene("exit-serde");
    s.space.exits.push(Exit {
        id: ExitId(5),
        x: 0.0,
        y: 10.0,
        to_place: Some(PlaceId(3)),
        open: true,
        kind: LinkKind::Opening,
    });
    s.space.exited_to.insert(pid(4), (ExitId(5), None));
    let j = serde_json::to_string(&s.space).unwrap();
    let back: crate::space::SpaceState = serde_json::from_str(&j).unwrap();
    assert_eq!(back.exits, s.space.exits);
    assert_eq!(back.exited_to, s.space.exited_to);
}

/// The bodies of a country follow its food stock, and the scene takes the figures of the body.
#[test]
fn population_follows_country_and_food() {
    use we_sim::life::{population_of, PersonKind};
    let (mut st, _) = world();
    let sa = site(&mut st, 1, Some(7));
    let sb = site(&mut st, 2, None);
    let a = person(&mut st, "pop.a", sa, None, Some(Sex::Female), 30.0);
    let kind = PersonKind::human();
    let of = |s: SiteId, food: Option<f64>| {
        population_of(st.seed, st.sites.get(s).unwrap(), &kind, food)
    };
    let (hungry, fed) = (of(sa, Some(0.0)), of(sa, Some(4.0)));
    assert!(hungry.height_k < fed.height_k && hungry.bmi_k < fed.bmi_k);
    assert_ne!(of(sa, None), of(sb, None), "a country has its own stature");
    // the bodies follow: the same person is shorter when the country starves
    let params = we_body::params::BodyParams::default();
    let body = |pop: &we_body::profile::PopulationParams| {
        we_body::profile::make_profile(
            st.seed,
            a,
            30.0,
            Some(Sex::Female),
            None,
            false,
            pop,
            &[],
            &params,
        )
        .unwrap()
    };
    let (short, tall) = (body(&hungry), body(&fed));
    assert!(short.cm < tall.cm, "{} < {}", short.cm, tall.cm);
    assert_eq!(body(&fed), tall, "deterministic");
    // and the scene actor takes them
    let mut actor =
        crate::scene::SceneActor::person(we_core::id::ActorId::Person(a), Xy::new(1.0, 1.0));
    crate::population::apply_profile(&mut actor, &tall);
    assert!((actor.sheet.height_m - tall.cm / 100.0).abs() < 1e-12);
    assert_eq!(actor.sheet.mass_kg, tall.kg);
}

#[test]
fn parents_come_from_the_household_else_the_world_ancestors() {
    let (mut st, _) = world();
    let sid = site(&mut st, 1, None);
    let head = person(&mut st, "fam.head", sid, None, Some(Sex::Female), 40.0);
    let _mother = person(
        &mut st,
        "fam.mother",
        sid,
        Some((Relation::Mother, head)),
        Some(Sex::Female),
        65.0,
    );
    let _husband = person(
        &mut st,
        "fam.husband",
        sid,
        Some((Relation::Husband, head)),
        Some(Sex::Male),
        42.0,
    );
    let son = person(
        &mut st,
        "fam.son",
        sid,
        Some((Relation::Son, head)),
        Some(Sex::Male),
        12.0,
    );
    let sister = person(
        &mut st,
        "fam.sister",
        sid,
        Some((Relation::Sister, head)),
        Some(Sex::Female),
        38.0,
    );
    let loner = person(&mut st, "fam.loner", sid, None, None, 30.0);
    let pa = |st: &WorldState, p| crate::population::parents_of(st, p).unwrap();
    let h = pa(&st, head);
    assert_eq!(
        h[0],
        st.people
            .get(head)
            .and_then(|p| p.core.origin.as_ref())
            .map_or("fam.mother".to_string(), |o| o.parents[0].clone())
    );
    assert_eq!(
        pa(&st, son),
        ["fam.head".to_string(), "fam.husband".to_string()]
    );
    let sis = pa(&st, sister);
    if st.people.get(sister).unwrap().core.origin.is_none() {
        assert_eq!(sis[0], "fam.mother", "a sister shares the head's mother");
        assert_eq!(
            sis[1],
            "anc:fam.head:f".replace("fam.head", "fam.sister"),
            "no father in the household: a world ancestor"
        );
    }
    let l = pa(&st, loner);
    if st.people.get(loner).unwrap().core.origin.is_none() {
        assert_eq!(
            l,
            ["anc:fam.loner:m".to_string(), "anc:fam.loner:f".to_string()]
        );
    }
    assert_eq!(crate::population::parents_of(&st, PersonId(424_242)), None);
}

#[test]
fn a_male_head_is_the_father_of_his_children() {
    let (mut st, _) = world();
    let sid = site(&mut st, 1, None);
    let head = person(&mut st, "dad.head", sid, None, Some(Sex::Male), 40.0);
    let _wife = person(
        &mut st,
        "dad.partner",
        sid,
        Some((Relation::Partner, head)),
        Some(Sex::Female),
        39.0,
    );
    let girl = person(
        &mut st,
        "dad.girl",
        sid,
        Some((Relation::Daughter, head)),
        Some(Sex::Female),
        10.0,
    );
    assert_eq!(
        crate::population::parents_of(&st, girl).unwrap(),
        ["dad.partner".to_string(), "dad.head".to_string()]
    );
}

#[test]
fn fauna_species_get_stable_ids_that_are_never_human() {
    let s = scene("species");
    let a = crate::creatures::fauna_species_id(SEED, "wolf");
    assert_eq!(a, crate::creatures::fauna_species_id(SEED, "wolf"));
    assert_ne!(a, crate::creatures::fauna_species_id(SEED, "deer"));
    assert!(a.0 > 1);
    let cid = we_core::id::ActorId::Creature(we_core::id::CreatureId(3));
    let wolf = crate::creatures::individual(
        &s,
        &super::t_pass2::fauna_rows(),
        &super::t_pass2::fauna_country(),
        "wolf",
        cid,
        3,
        4.0,
        40.0,
        true,
        Xy::new(5.0, 5.0),
    )
    .unwrap();
    assert_eq!(wolf.beast.unwrap().species, Some(a));
}

/// One country in every year, and twenty guards in every settlement.
struct AtWar(we_sim::PolityFacts);
impl we_sim::PolityOracle for AtWar {
    fn facts(
        &self,
        polity: PolityId,
        _year: i64,
    ) -> Result<we_sim::PolityFacts, we_sim::PolityUnavailable> {
        if polity == self.0.polity {
            Ok(self.0.clone())
        } else {
            Err(we_sim::PolityUnavailable::NotRecorded)
        }
    }
    fn site_guard(&self, _site: SiteId, _year: i64) -> Result<u64, we_sim::PolityUnavailable> {
        Ok(20)
    }
}

fn oracles_at_war() -> WorldOracles {
    let f = we_sim::PolityFacts {
        polity: PolityId(7),
        population: 10_000,
        army: 400,
        wars: [PolityId(8)].into(),
        allies: Default::default(),
        conscription: we_contracts::world_acts::LevyWay::Levy,
        law: None,
        land: Some(we_society::culture::LandLaw::Feudal),
        food_months: Some(2.5),
        state: None,
    };
    let mut or = WorldOracles::bare();
    or.polity = Some(Arc::new(AtWar(f)));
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
    assert!(
        st.sites.get(sid).unwrap().polity_now.is_none(),
        "no oracles: no polity refresh"
    );
    assert_eq!(st.sites.get(sid).unwrap().land_law, None);
    let (mut st, mut data) = world();
    let sid = site(&mut st, 1, Some(7));
    let _a = person(&mut st, "war.a", sid, None, Some(Sex::Male), 25.0);
    let or = oracles_at_war();
    {
        let reg = crate::registry::standard();
        let mut w = LinkWorld::new(&mut st, &mut data).with_oracles(&or);
        reg.install(&mut w).unwrap();
    }
    let now = st
        .sites
        .get(sid)
        .unwrap()
        .polity_now
        .clone()
        .expect("refreshed");
    assert!(now.wars.contains(&PolityId(8)));
    assert_eq!(now.guard, 20);
    assert_eq!(
        st.sites.get(sid).unwrap().land_law,
        Some(we_society::culture::LandLaw::Feudal),
        "the scenes judge the statuses by it"
    );
    assert_eq!(
        now.food_months,
        Some(2.5),
        "the country's food stock comes from the polity oracle"
    );
    let musters = st.society.musters.len();
    assert!(musters >= 1, "a new war posts a muster");
    // the refresh is idempotent: a second run notices nothing new
    let at = st.now;
    let ev = {
        let mut w = LinkWorld::new(&mut st, &mut data).with_oracles(&or);
        crate::knowledge::refresh_polity(&mut w, &[sid], at)
    };
    assert!(
        !ev.iter()
            .any(|e| matches!(e, we_sim::SimEvent::WarDeclared { .. })),
        "{ev:?}"
    );
    assert_eq!(st.society.musters.len(), musters);
}

#[test]
fn the_law_step_at_scene_end_needs_oracles_and_is_idempotent() {
    let (mut st, mut data) = world();
    let sid = site(&mut st, 1, Some(7));
    let a = person(&mut st, "law.a", sid, None, Some(Sex::Male), 25.0);
    let b = person(&mut st, "law.b", sid, None, Some(Sex::Male), 25.0);
    let raw = we_sim::law::RawCase {
        witnesses: vec![b],
        ..we_sim::law::RawCase::new(
            st.now,
            we_contracts::effect::OffenceKind::Stole,
            a,
            Some(b),
            sid,
        )
    };
    we_sim::law::record_offence(&mut st, raw).unwrap();
    let at = st.now + we_core::time::Span::seconds(3 * 86_400);
    let ev = {
        let mut w = LinkWorld::new(&mut st, &mut data);
        crate::knowledge::law_step(&mut w, sid, at)
    };
    assert_eq!(st.society.cases.len(), 1, "intake runs without oracles");
    assert!(ev.iter().any(|e| matches!(e, we_sim::SimEvent::Gap { code } if code.starts_with("links.law_no_oracles"))), "{ev:?}");
    let or = oracles_at_war();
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
    assert!(
        again
            .iter()
            .filter(|e| matches!(e, we_sim::SimEvent::Law { .. }))
            .count()
            <= first
                .iter()
                .filter(|e| matches!(e, we_sim::SimEvent::Law { .. }))
                .count()
    );
    // a scene in that settlement runs the same step at its end
    let mut s = scene("law-scene");
    s.site = Some(sid);
    let reg = crate::registry::standard();
    let mut w = LinkWorld::new(&mut st, &mut data).with_oracles(&or);
    reg.scene_start(&mut s, &mut w).unwrap();
    reg.scene_end(&mut s, &mut w, None).unwrap();
}
