//! Pass-2 tests: world hooks, fight law, war score, chase in water, barriers and smoke, formation
//! rules, creatures, kin address, items and process ports, the grass fire, determinism.

use crate::fixtures::*;
use crate::ids::{ActionId, FireId, PortFail, PortId, Target};
use crate::registry::{LinkWorld, PortCall, Primitive};
use crate::scene::{MoveRec, Moves, Scene, SceneEventKind};
use crate::world_hooks::{HookRefusal, MoveTarget, TargetQuery, WorldActionContext};
use std::collections::BTreeMap;
use we_contracts::arena::{Rect, Zone};
use we_contracts::effect::Effect;
use we_contracts::keys::{ItemId, PlaceId, PolityId, SideId, ZoneId};
use we_contracts::scales::{ItemKind, Light, LinkKind, PlaceKind, PlaceMedium, Posture, ZoneKind};
use we_contracts::space::{Link as PLink, Place, PlaceGraph};
use we_core::geo::Xy;
use we_core::id::{ActorId, PersonId, SiteId};
use we_core::time::Instant;
use we_sim::{PersonInit, SiteState, WorldOracles, WorldState};

fn site(st: &mut WorldState, n: u64, polity: Option<u64>) -> SiteId {
    let id = SiteId {
        cell: we_core::id::CellId(n as u32),
        nth: 0,
    };
    let mut s = SiteState::new(id, 50.0, 10.0, st.now, 1440);
    s.polity = polity.map(|p| PolityId(p as u32));
    st.add_site(s);
    id
}

fn person(st: &mut WorldState, key: &str, site: SiteId) -> PersonId {
    st.add_person(&WorldOracles::bare(), PersonInit::new(key, site))
        .unwrap()
        .0
}

fn place(id: u64, kind: PlaceKind, key: &str, tags: &[&str]) -> Place {
    Place {
        id: PlaceId(id),
        key: key.to_string(),
        kind,
        name: None,
        capacity: None,
        light: Light::Indoor,
        medium: PlaceMedium::Land,
        cell: None,
        hide_spots: None,
        cover: None,
        area_m2: Some(20.0),
        parent: None,
        address: None,
        tags: tags
            .iter()
            .map(|t| we_contracts::keys::PropKey::new(*t).unwrap())
            .collect(),
        sky_light: None,
        biome: None,
        sight_path_m: None,
    }
}

fn town(site: SiteId) -> PlaceGraph {
    let places = vec![
        place(1, PlaceKind::Room, "home", &["home"]),
        place(2, PlaceKind::Street, "main street", &[]),
        place(3, PlaceKind::Shop, "shop", &[]),
        place(4, PlaceKind::Field, "far field", &[]),
    ];
    let links = vec![
        PLink {
            a: PlaceId(1),
            b: PlaceId(2),
            kind: LinkKind::Door,
            length_m: Some(5.0),
            door_id: None,
        },
        PLink {
            a: PlaceId(2),
            b: PlaceId(3),
            kind: LinkKind::Street,
            length_m: Some(400.0),
            door_id: None,
        },
    ];
    PlaceGraph {
        seed: SEED,
        settlement: site,
        places,
        links,
        doors: vec![],
        home: Some(PlaceId(1)),
        work: None,
    }
}

#[test]
fn world_hooks_answer_from_the_world_state_and_the_place_graph() {
    let (mut st, _) = world();
    let sid = site(&mut st, 1, None);
    let a = person(&mut st, "hook.a", sid);
    let g = town(sid);
    let or = WorldOracles::bare();
    // unknown whereabouts: every place is fine (w2 10)
    {
        let cx = WorldActionContext::new(&st, &or, Some(&g));
        assert_eq!(cx.place_ok(a, "shop", st.now), Ok(()));
    }
    st.whereabouts
        .place(ActorId::Person(a), PlaceId(1), None, None)
        .unwrap();
    let now = st.now;
    let cx = WorldActionContext::new(&st, &or, Some(&g));
    assert_eq!(
        cx.place_ok(a, "room", now),
        Ok(()),
        "a room tagged home is a room"
    );
    assert_eq!(cx.place_ok(a, "shop", now), Err(HookRefusal::WrongPlace));
    assert_eq!(cx.species_hands(a), Some(2));
    assert_eq!(cx.needs_check(a, None, 2), Ok(()));
    assert_eq!(cx.needs_check(a, None, 3), Err(HookRefusal::NoHands));
    assert_eq!(
        cx.needs_check(a, Some("rope_coil"), 1),
        Err(HookRefusal::NoItem)
    );
    assert!(cx.target_known(a, &TargetQuery::Place("shop".into())));
    assert!(!cx.target_known(a, &TargetQuery::Place("castle".into())));
    assert!(!cx.target_known(a, &TargetQuery::Item(ItemId(99))));
    let m = cx.travel_minutes(a, PlaceId(1), PlaceId(3), now).unwrap();
    assert!(m > 3.0 && m < 15.0, "405 m on foot: {m} min");
    assert_eq!(cx.travel_minutes(a, PlaceId(1), PlaceId(1), now), Some(0.0));
    assert_eq!(
        cx.travel_minutes(a, PlaceId(1), PlaceId(4), now),
        None,
        "no road to the far field"
    );
    match cx
        .start_move(a, &MoveTarget::Label("shop".into()), None, now)
        .unwrap()
    {
        Effect::Transit { who, transit } => {
            assert_eq!(who, ActorId::Person(a));
            assert_eq!((transit.frm, transit.to), (PlaceId(1), PlaceId(3)));
            assert_eq!(
                transit.arrive.since(transit.depart).as_minutes_floor(),
                m.ceil() as i64
            );
        }
        e => panic!("not a transit: {e:?}"),
    }
    let fixed = cx
        .start_move(a, &MoveTarget::Place(PlaceId(3)), Some(7.0), now)
        .unwrap();
    assert!(
        matches!(fixed, Effect::Transit { transit, .. } if transit.arrive.since(transit.depart).as_minutes_floor() == 7)
    );
    assert_eq!(
        cx.start_move(a, &MoveTarget::Place(PlaceId(1)), None, now),
        Err(HookRefusal::AlreadyThere)
    );
    assert_eq!(
        cx.start_move(a, &MoveTarget::Place(PlaceId(4)), None, now),
        Err(HookRefusal::NoPath)
    );
    assert_eq!(
        cx.start_move(a, &MoveTarget::Label("castle".into()), None, now),
        Err(HookRefusal::UnknownTarget)
    );
    assert_eq!(HookRefusal::NoPath.code(), "no path");
    // the shop is open by day and closed late at night
    drop(cx);
    st.whereabouts.remove(ActorId::Person(a));
    st.whereabouts
        .place(ActorId::Person(a), PlaceId(3), None, None)
        .unwrap();
    let cx = WorldActionContext::new(&st, &or, Some(&g));
    let local = i64::from(cx.day_at(a, now).minute);
    let at_local = |m: i64| Instant::at_minute(now.minute().0 + (m - local).rem_euclid(1440));
    assert_eq!(cx.day_at(a, at_local(720)).minute, 720);
    assert_eq!(cx.place_ok(a, "shop", at_local(12 * 60)), Ok(()));
    assert_eq!(
        cx.place_ok(a, "shop", at_local(23 * 60 + 30)),
        Err(HookRefusal::Closed)
    );
    assert!(cx.item_kg("sword").is_some_and(|k| k > 0.0));
}

fn ev(
    code: &str,
    actor: ActorId,
    target: Option<ActorId>,
    data: serde_json::Value,
) -> we_contracts::fight::FightEvent {
    we_contracts::fight::FightEvent {
        code: we_contracts::actions::CodeKey::new(code).unwrap(),
        actor: Some(actor),
        target: target.map(we_contracts::actions::TargetRef::Actor),
        forced: false,
        part: None,
        sound: None,
        moment: 0,
        data: we_contracts::simple::SimpleValue::new(data).unwrap(),
    }
}

#[test]
fn fight_deeds_go_to_the_world_law_with_witnesses_and_self_defence() {
    let (mut st, mut data) = world();
    let sid = site(&mut st, 1, None);
    let (pa, pb, pc) = (
        person(&mut st, "law.a", sid),
        person(&mut st, "law.b", sid),
        person(&mut st, "law.c", sid),
    );
    let (a, b, c) = (
        ActorId::Person(pa),
        ActorId::Person(pb),
        ActorId::Person(pc),
    );
    let mut s = scene("law");
    s.site = Some(sid);
    for (id, x) in [(a, 5.0), (b, 6.0), (c, 12.0)] {
        s.actors
            .insert(id, crate::scene::SceneActor::person(id, Xy::new(x, 5.0)));
    }
    s.actors.get_mut(&a).unwrap().side = Some(SideId(1));
    s.actors.get_mut(&b).unwrap().side = Some(SideId(2));
    let reg = begin(&mut s, &mut st, &mut data);
    s.society.seen.entry(c).or_default().insert(a);
    crate::society::note_fight_deeds(&mut s, &[ev("hit", a, Some(b), serde_json::json!({}))]);
    crate::society::note_fight_deeds(
        &mut s,
        &[
            ev("hit", b, Some(a), serde_json::json!({})),
            ev("wound", b, Some(a), serde_json::json!({"severity": 2})),
        ],
    );
    // a striker's own wound is no deed; a death goes to the last who struck the dead
    crate::society::note_fight_deeds(
        &mut s,
        &[
            ev("wound", a, Some(b), serde_json::json!({"striker": true})),
            ev("died", b, None, serde_json::json!({})),
        ],
    );
    let d = &s.society.deeds;
    assert_eq!(
        d.iter()
            .map(|x| (x.offence.as_str(), x.actor, x.victim))
            .collect::<Vec<_>>(),
        vec![
            ("struck", a, b),
            ("struck", b, a),
            ("wounded", a, b),
            ("killed", a, b)
        ]
    );
    assert!(!d[0].self_defence && d[1].self_defence, "b struck back");
    assert!(
        !d[2].self_defence && !d[3].self_defence,
        "the aggressor gains no self-defence by being struck back"
    );
    assert_eq!(d[0].witnesses, vec![c]);
    s.actors.get_mut(&b).unwrap().alive = false;
    let cases = crate::society::deed_cases(&s);
    let row = |c: &crate::registry::LawCase| (c.offence.clone(), c.actor, c.victim, c.self_defence);
    assert_eq!(
        cases.iter().map(row).collect::<Vec<_>>(),
        vec![
            ("killed".to_string(), a, Some(b), false),
            ("struck".to_string(), b, Some(a), true)
        ],
        "one attack is one case, of its gravest deed"
    );
    let mut w = LinkWorld::new(&mut st, &mut data);
    reg.scene_end(&mut s, &mut w, None).unwrap();
    // self-defence is no offence: one raw case with the witness, taken as a case
    assert_eq!(st.society.raw.len(), 1, "{:?}", st.society.raw);
    assert!(st
        .society
        .raw
        .iter()
        .all(|r| r.actor == pa && r.victim == Some(pb) && r.witnesses == vec![pc]));
    assert!(st
        .society
        .raw
        .iter()
        .any(|r| r.kind == we_contracts::effect::OffenceKind::Killed && !r.victim_alive));
    assert_eq!(st.society.cases.len(), 1);
    assert!(
        !s.effects
            .iter()
            .any(|e| matches!(e, Effect::Offence { .. })),
        "no second record through effects"
    );
}

/// The blow and the wound it made are judged once, down to the purse: one tenth of a thousand coins is
/// paid once.
#[test]
fn one_attack_is_one_fine() {
    use we_core::time::LocalDay;
    let (mut st, mut data) = world();
    let sid = site(&mut st, 1, None);
    let (pa, pb) = (
        person(&mut st, "fine.a", sid),
        person(&mut st, "fine.b", sid),
    );
    st.sites.get_mut(sid).unwrap().law_code = Some(we_society::culture::LawCode::Written);
    st.people.get_mut(pa).unwrap().econ.wallet.cash.0 = 1000;
    let (a, b) = (ActorId::Person(pa), ActorId::Person(pb));
    let mut s = scene("fine");
    s.site = Some(sid);
    for (id, x) in [(a, 5.0), (b, 6.0)] {
        s.actors
            .insert(id, crate::scene::SceneActor::person(id, Xy::new(x, 5.0)));
    }
    let reg = begin(&mut s, &mut st, &mut data);
    s.society.seen.entry(b).or_default().insert(a);
    crate::society::note_fight_deeds(
        &mut s,
        &[
            ev("hit", a, Some(b), serde_json::json!({})),
            ev("wound", b, Some(a), serde_json::json!({"severity": 2})),
        ],
    );
    let mut w = LinkWorld::new(&mut st, &mut data);
    reg.scene_end(&mut s, &mut w, None).unwrap();
    assert_eq!(st.society.cases.len(), 1);
    assert_eq!(
        st.society.cases[0].raw.kind,
        we_contracts::effect::OffenceKind::Wounded
    );
    // held since yesterday: the court sits today
    let now = st.now;
    let today = st.sites.get(sid).unwrap().clock(st.epoch).local(now).day;
    st.society
        .captives
        .insert(pa, we_sim::law::law_custody(pa, now));
    st.society.cases[0].held = true;
    st.society.cases[0].held_day = Some(LocalDay(today.0 - 1));
    let mut or = WorldOracles::bare();
    or.cfg.fine_permille = Some(100);
    for n in 0..2 {
        let at = now + we_core::time::Span::seconds(86_400 * n);
        we_sim::law::step(&mut st, &or, sid, LocalDay(today.0 + n), at);
        assert_eq!(
            st.people.get(pa).unwrap().econ.wallet.cash.0,
            900,
            "day {n}"
        );
    }
    assert!(!we_sim::law::in_custody(&st, pa));
    // the link data keep neither captives nor a queue of cases of their own
    let kept = serde_json::to_value(&data).unwrap();
    assert!(kept.get("captives").is_none() && kept.get("law_queue").is_none());
}

#[test]
fn an_engagement_between_two_countries_moves_the_war_tally() {
    let (mut st, mut data) = world();
    let (s1, s2) = (site(&mut st, 1, Some(1)), site(&mut st, 2, Some(2)));
    let ids: Vec<(PersonId, SiteId, u64)> = vec![
        (person(&mut st, "war.a1", s1), s1, 1),
        (person(&mut st, "war.a2", s1), s1, 1),
        (person(&mut st, "war.b1", s2), s2, 2),
    ];
    for (sid, own, army, enemy) in [(s1, 1, 10, 2), (s2, 2, 20, 1)] {
        let now = polity_now(&st, own, army, &[enemy]);
        st.sites.get_mut(sid).unwrap().polity_now = Some(now);
    }
    let mut s = scene("war");
    for (i, (p, _, side)) in ids.iter().enumerate() {
        let id = ActorId::Person(*p);
        let mut x = crate::scene::SceneActor::person(id, Xy::new(4.0 + i as f64, 5.0));
        x.side = Some(SideId(*side));
        s.actors.insert(id, x);
    }
    let reg = begin(&mut s, &mut st, &mut data);
    assert!(crate::fight::open_fight(&mut s));
    let b1 = ActorId::Person(ids[2].0);
    s.actors.get_mut(&b1).unwrap().alive = false;
    assert_eq!(
        crate::knowledge::side_country(&s, &st, SideId(1)),
        Some(PolityId(1))
    );
    let mut w = LinkWorld::new(&mut st, &mut data);
    reg.scene_end(&mut s, &mut w, None).unwrap();
    let t = st.society.outside[&st.now.year()]
        .wars
        .get("1-2")
        .expect("a tally for the pair");
    assert!(t.score_ppm > 0, "side 1 won: {}", t.score_ppm);
    assert_eq!(t.losses.get(&PolityId(2)), Some(&1));
}

fn ford(depth: f64) -> Zone {
    Zone {
        id: ZoneId(1),
        kind: ZoneKind::Ford,
        rect: Some(Rect {
            x0: 8.0,
            y0: 0.0,
            x1: 12.0,
            y1: 20.0,
        }),
        polygon: vec![],
        crossing_m: 4.0,
        depth_m: depth,
        beyond: None,
    }
}

#[test]
fn chase_speed_follows_the_water() {
    let mut s = scene("ford");
    let a = add(&mut s, 1, 10.0, 5.0);
    let dry = add(&mut s, 2, 2.0, 5.0);
    assert_eq!(crate::space::chase_speed(&s, a), Some(4.0));
    s.space.water.push(ford(0.5));
    let wade = crate::space::chase_speed(&s, a).unwrap();
    assert!(
        wade < 4.0 && wade > 1.0,
        "wading at knee-to-hip depth: {wade}"
    );
    assert_eq!(crate::space::chase_speed(&s, dry), Some(4.0));
    s.space.water[0].depth_m = 1.6;
    assert!(
        (crate::space::chase_speed(&s, a).unwrap() - 0.8).abs() < 1e-9,
        "deeper than the shoulders: swim"
    );
    s.actors.get_mut(&a).unwrap().swim_ms = None;
    assert_eq!(
        crate::space::chase_speed(&s, a),
        Some(0.0),
        "no swim speed: stuck"
    );
    // the fight's water follows the zones too
    let ports = crate::fight::ScenePorts::of(&s);
    assert_eq!(
        ports.water.at(Xy::new(10.0, 5.0)).map(|w| w.depth_m),
        Some(1.6)
    );
    assert_eq!(ports.water.at(Xy::new(2.0, 5.0)), None, "the bank is dry");
}

#[test]
fn a_lying_quarry_in_reach_of_the_budget_is_caught_at_once_and_a_runner_shows_his_back() {
    let mut s = scene("stay");
    let p = add_side(&mut s, 1, 2.0, 10.0, 1);
    let q = add_side(&mut s, 2, 10.0, 10.0, 2);
    s.actors.get_mut(&q).unwrap().posture = Posture::LieDown;
    s.space.chases.insert(p, q);
    let ev = crate::space::chase_step(&mut s, &Moves::new());
    assert!(
        ev.iter()
            .any(|e| e.kind == SceneEventKind::Caught && e.actor == Some(p)),
        "{ev:?}"
    );
    assert!(s.dist(p, q).unwrap() < 1.0);
    // a runner with an enemy right behind him
    let mut s = scene("back");
    let p = add_side(&mut s, 1, 9.4, 10.0, 1);
    let q = add_side(&mut s, 2, 10.0, 10.0, 2);
    s.actors.get_mut(&q).unwrap().facing = we_core::units::Compass::new(90.0);
    s.actors.get_mut(&p).unwrap().facing = we_core::units::Compass::new(90.0);
    s.space.chases.insert(p, q);
    let mut moves = Moves::new();
    moves.insert(
        q,
        MoveRec {
            verb: Some("flee".into()),
            ..Default::default()
        },
    );
    assert_eq!(crate::space::disengage_exposed(&s, q), vec![p]);
    let ev = crate::space::chase_step(&mut s, &moves);
    assert!(
        ev.iter().any(|e| e.kind == SceneEventKind::BackExposed
            && e.actor == Some(q)
            && e.target == Target::Actor(p)),
        "{ev:?}"
    );
    assert!(
        s.space.chase_moved.contains(&q),
        "the runner was moved by the chase, not again by the flight step"
    );
}

#[test]
fn a_deaf_pursuer_hears_nothing_and_walls_cut_sound_and_sight() {
    let mut s = scene("deaf");
    let p = add(&mut s, 1, 5.0, 5.0);
    let q = add(&mut s, 2, 9.0, 5.0);
    assert!(crate::space::chase_hears(&s, p, q));
    s.actors.get_mut(&p).unwrap().hearing_loss_db = f64::INFINITY;
    assert!(!crate::space::chase_hears(&s, p, q));
    // a room of 6 m inside a 20 m arena: someone outside is behind its wall
    let (mut st, mut data) = world();
    let mut s = room("walls");
    s.side_m = 20.0;
    s.perception.room = Some(we_perception::senses::rooms::Room {
        x0: 0.0,
        y0: 0.0,
        x1: 6.0,
        y1: 6.0,
    });
    s.door_xy = Some(Xy::new(6.0, 3.0));
    s.door_open = false;
    let a = add(&mut s, 1, 2.0, 2.0);
    let b = add(&mut s, 2, 10.0, 2.0);
    let reg = begin(&mut s, &mut st, &mut data);
    assert!(
        s.has_gap("perception.no_wall_loss"),
        "no wall loss configured: fallback with a gap"
    );
    let bar = crate::perception::barrier(&s, Xy::new(2.0, 2.0), Xy::new(10.0, 2.0)).unwrap();
    assert!(bar.sight_blocked && bar.sound_loss_db == crate::perception::WALL_LOSS_DB);
    let mut pc = crate::scene::Percepts::new();
    reg.perceive(&mut s, &mut pc).unwrap();
    let sees = |pc: &crate::scene::Percepts| {
        pc.get(&a).is_some_and(|l| {
            l.iter().any(|x| {
                x.src == we_contracts::perception::PerceptSource::Actor(b)
                    && matches!(x.level, we_contracts::scales::PerceptLevel::Sight(_))
            })
        })
    };
    assert!(!sees(&pc), "the wall hides him");
    let walled = crate::attend::hears(&s, b, we_contracts::scales::Volume::Normal, &[])[&a];
    s.perception.room = None;
    let open = crate::attend::hears(&s, b, we_contracts::scales::Volume::Normal, &[])[&a];
    assert!(
        walled < open,
        "the wall takes {} dB: {walled:?} vs {open:?}",
        crate::perception::WALL_LOSS_DB
    );
    let mut pc = crate::scene::Percepts::new();
    reg.perceive(&mut s, &mut pc).unwrap();
    assert!(sees(&pc), "without the room he is in plain sight");
}

#[test]
fn thick_smoke_hides_people_beyond_its_visibility() {
    let mut s = room("smoke");
    let a = add(&mut s, 1, 0.5, 3.0);
    let b = add(&mut s, 2, 5.5, 3.0);
    let lux = s.lux().unwrap();
    let clear = crate::perception::sight_of(
        &s,
        s.actors[&a].eye(),
        Xy::new(0.5, 3.0),
        Xy::new(5.5, 3.0),
        1.71,
        lux,
        false,
        true,
    );
    assert!(clear > we_contracts::scales::SightLevel::None);
    s.fire.smoke_g_m3 = 2.0;
    let vis = we_environ::fire::smoke::visibility_m(2.0).unwrap();
    assert!(vis < 5.0, "dense smoke: {vis} m");
    assert_eq!(crate::perception::smoke_contrast(&s, 5.0), None);
    assert!(crate::perception::smoke_contrast(&s, vis * 0.5)
        .is_some_and(|c| c < crate::perception::CONTRAST));
    let pc = crate::perception::pass(&mut s);
    assert!(!pc.get(&a).is_some_and(|l| l.iter().any(|x| x.src
        == we_contracts::perception::PerceptSource::Actor(b)
        && matches!(x.level, we_contracts::scales::PerceptLevel::Sight(_)))));
}

#[test]
fn solo_sides_form_nothing_and_fillers_walk_around_obstacles() {
    let mut s = scene("solo");
    for (n, x, y, side) in [
        (1, 4.0, 10.0, 1),
        (2, 5.0, 10.0, 1),
        (3, 14.0, 10.0, 2),
        (4, 15.0, 10.0, 2),
        (5, 10.0, 2.0, 3),
        (6, 10.0, 3.0, 3),
    ] {
        add_side(&mut s, n, x, y, side);
    }
    s.space.solo_sides.insert(SideId(3));
    crate::fight::open_fight(&mut s);
    crate::formations::build(&mut s);
    assert!(
        s.space.form.forms.contains_key(&SideId(1)) && s.space.form.forms.contains_key(&SideId(2)),
        "{:?}",
        s.space.form.forms.keys().collect::<Vec<_>>()
    );
    assert!(
        !s.space.form.forms.contains_key(&SideId(3)),
        "a solo side forms no ranks"
    );
    // a wall between a walker and his slot: the next waypoint is a corner of the wall
    let mut s = scene("detour");
    add(&mut s, 1, 2.0, 10.0);
    s.space.obstacles.push(Rect {
        x0: 5.0,
        y0: 6.0,
        x1: 6.0,
        y1: 14.0,
    });
    let r = 0.2;
    let wp = crate::formations::waypoint(&s, Xy::new(2.0, 10.0), Xy::new(9.0, 10.0), r);
    assert!(wp != Xy::new(9.0, 10.0));
    assert!(
        (wp.x - (5.0 - r - crate::formations::DETOUR_MARGIN_M)).abs() < 1e-9
            || (wp.x - (6.0 + r + crate::formations::DETOUR_MARGIN_M)).abs() < 1e-9
    );
    assert!(wp.y < 6.0 || wp.y > 14.0);
    assert_eq!(
        crate::formations::waypoint(&s, Xy::new(2.0, 2.0), Xy::new(9.0, 2.0), r),
        Xy::new(9.0, 2.0),
        "a clear line goes straight"
    );
}

pub(super) fn fauna_rows() -> Vec<we_body::animals::EcologyRow> {
    use we_body::animals::{EcologyRow, Medium};
    vec![
        EcologyRow {
            name: "deer".into(),
            density_km2: 5.0,
            lifespan_y: 15.0,
            speed_m_s: 15.0,
            medium: Medium::Land,
            diet: vec!["grass".into()],
        },
        EcologyRow {
            name: "wolf".into(),
            density_km2: 0.02,
            lifespan_y: 10.0,
            speed_m_s: 16.0,
            medium: Medium::Land,
            diet: vec!["deer".into()],
        },
    ]
}

#[test]
fn creatures_are_built_from_the_fauna_and_fight_with_their_own_weapons() {
    let mut s = scene("wolf");
    let cid = ActorId::Creature(we_core::id::CreatureId(7));
    let wolf = crate::creatures::individual(
        &s,
        &fauna_rows(),
        10.0,
        "wolf",
        cid,
        7,
        4.0,
        Xy::new(10.0, 10.0),
    )
    .expect("a wolf");
    let b = wolf.beast.clone().unwrap();
    assert!(b.carnivore && wolf.hands.is_empty());
    assert!(b.weapons.iter().any(|w| w.as_str() == "teeth"));
    assert!((5.0..=80.0).contains(&b.flee_m));
    assert!(wolf.sheet.mass_kg > 5.0);
    assert_eq!(
        crate::creatures::individual(
            &s,
            &fauna_rows(),
            10.0,
            "unicorn",
            cid,
            7,
            4.0,
            Xy::new(1.0, 1.0)
        ),
        None
    );
    // same seed, same wolf
    assert_eq!(
        crate::creatures::individual(
            &s,
            &fauna_rows(),
            10.0,
            "wolf",
            cid,
            7,
            4.0,
            Xy::new(10.0, 10.0)
        )
        .unwrap(),
        wolf
    );
    let mut wolf = wolf;
    wolf.side = Some(SideId(9));
    s.actors.insert(cid, wolf);
    add_side(&mut s, 1, 9.0, 10.0, 1);
    assert!(crate::fight::open_fight(&mut s));
    let keys = &s.fight.as_ref().unwrap().info[&cid].natural_weapons;
    assert!(
        keys.iter().any(|k| k.as_str().starts_with("teeth.")),
        "{keys:?}"
    );
    let ports = crate::fight::ScenePorts::of(&s);
    for k in keys {
        assert!(
            ports.kernel.catalog.weapon(k.as_str()).is_ok(),
            "{k:?} registered"
        );
    }
    let worn = &s.fight.as_ref().unwrap().gear[&cid].worn;
    for h in worn {
        assert!(ports.kernel.catalog.armor_layer(h.as_str()).is_ok());
    }
}

#[test]
fn kin_terms_come_from_the_households_and_silence_titles() {
    let (mut st, mut data) = world();
    let sid = site(&mut st, 1, None);
    let head = person(&mut st, "kin.head", sid);
    let mut init = PersonInit::new("kin.son", sid);
    init.relation = Some(we_sim::state::Relation::Son);
    init.head = Some(head);
    let son = st.add_person(&WorldOracles::bare(), init).unwrap().0;
    let k = crate::society::kin_term(&st, son, head);
    assert!(
        matches!(
            k,
            Some(we_society::kin::KinTerm::Father) | Some(we_society::kin::KinTerm::Mother)
        ),
        "{k:?}"
    );
    assert_eq!(
        crate::society::kin_term(&st, head, son),
        Some(we_society::kin::KinTerm::Son)
    );
    let mut s = scene("kin");
    s.site = Some(sid);
    for (p, x) in [(head, 4.0), (son, 5.0)] {
        s.actors.insert(
            ActorId::Person(p),
            crate::scene::SceneActor::person(ActorId::Person(p), Xy::new(x, 5.0)),
        );
    }
    s.actors.get_mut(&ActorId::Person(head)).unwrap().rank = 4;
    begin(&mut s, &mut st, &mut data);
    assert!(s.actors[&ActorId::Person(son)]
        .kin
        .contains_key(&ActorId::Person(head)));
    assert_eq!(s.society.median_income, Some(3000.0));
    let f = crate::social::address_form(&mut s, ActorId::Person(son), ActorId::Person(head));
    assert!(!f.polite && f.title.is_none(), "kin speak plainly: {f:?}");
}

#[test]
fn the_world_hooks_count_the_hands_of_the_species() {
    use we_contracts::keys::SpeciesId;
    let (mut st, _) = world();
    let sid = site(&mut st, 1, None);
    let a = person(&mut st, "hook.native", sid);
    let mut or = WorldOracles::bare();
    or.model = Some(native_model(&[(78, 0.4), (79, 0.12)]));
    let no_hands = (Some(0), Err(HookRefusal::NoHands));
    let hands = (Some(2), Ok(()));
    // A species the biosphere does not list (99) has human hands.
    for (species, want) in [
        (Some(78), hands),
        (Some(79), no_hands),
        (Some(99), hands),
        (None, hands),
    ] {
        st.people.get_mut(a).unwrap().core.species = species.map(SpeciesId);
        let cx = WorldActionContext::new(&st, &or, None);
        assert_eq!(
            (cx.species_hands(a), cx.needs_check(a, None, 1)),
            want,
            "{species:?}"
        );
    }
}

#[test]
fn a_scene_has_the_land_law_of_the_state_of_its_settlement() {
    use we_society::culture::LandLaw;
    let (mut st, mut data) = world();
    let sites = [
        site(&mut st, 1, Some(7)),
        site(&mut st, 2, Some(8)),
        site(&mut st, 3, None),
    ];
    st.sites.get_mut(sites[0]).unwrap().land_law = Some(LandLaw::Feudal);
    st.sites.get_mut(sites[0]).unwrap().urban_share = 0.6;
    // The law of the state; not known yet; no state at all is the communal law.
    for (i, (sid, law)) in sites
        .into_iter()
        .zip([Some(LandLaw::Feudal), None, Some(LandLaw::Communal)])
        .enumerate()
    {
        let mut s = scene(&format!("land.{i}"));
        s.site = Some(sid);
        begin(&mut s, &mut st, &mut data);
        assert_eq!(s.society.land_law, law, "{sid:?}");
        assert_eq!(s.society.urban, sid == sites[0], "{sid:?}");
    }
    let mut nowhere = scene("land.nowhere");
    begin(&mut nowhere, &mut st, &mut data);
    assert_eq!(nowhere.society.land_law, None);
    assert!(!nowhere.society.urban);
}

/// A bow in the hands of an actor: it takes two.
fn give_two_grips(s: &mut Scene, n: u64, to: ActorId) -> ItemId {
    let mut it = crate::scene::SceneItem::new(ItemId(n), "bow", ItemKind::Weapon, 0.9);
    it.grips = 2;
    it.holder = Some(to);
    it.slot = Some(we_contracts::scales::PersonSlot::Hand);
    s.items.insert(ItemId(n), it);
    s.actors.get_mut(&to).unwrap().hands = vec![Some(ItemId(n)); 2];
    ItemId(n)
}

#[test]
fn item_ports_move_things_and_report_law_cases() {
    let mut s = scene("items");
    let a = add(&mut s, 1, 5.0, 5.0);
    let b = add(&mut s, 2, 5.5, 5.0);
    let w = add(&mut s, 3, 9.0, 5.0);
    let reg = crate::registry::standard();
    let mut it = crate::scene::SceneItem::new(ItemId(1), "cup", ItemKind::Misc, 0.3);
    it.at = Some(Xy::new(5.2, 5.0));
    s.items.insert(ItemId(1), it);
    let call = |p: &str| PortCall {
        primitive: Primitive::Prim(p.into()),
        patient: Target::Item(ItemId(1)),
        ..Default::default()
    };
    assert!(
        reg.call_port(&mut s, a, PortId::ItemsAct, &call("grasp"))
            .ok
    );
    assert!(s.actors[&a].holds(ItemId(1)));
    let props = reg.call_port(
        &mut s,
        a,
        PortId::ItemsProps,
        &PortCall {
            patient: Target::Item(ItemId(1)),
            ..Default::default()
        },
    );
    assert_eq!(props.data["held"], 1.0);
    assert!((props.data["mass_kg"] - 0.3).abs() < 1e-12);
    // give: into the other's free hand; the thing itself changes hands, no counter of things moves
    let give = PortCall {
        recipient: Target::Actor(b),
        ..call("transfer_possession")
    };
    assert!(reg.call_port(&mut s, a, PortId::ItemsAct, &give).ok);
    assert!(s.actors[&b].holds(ItemId(1)) && !s.actors[&a].holds(ItemId(1)));
    let to_b = Effect::ItemMoved {
        item: ItemId(1),
        to: we_contracts::items::ItemAt::Person {
            slot: we_contracts::scales::PersonSlot::Hand,
            holder: b,
        },
    };
    assert!(s.effects.contains(&to_b), "{:?}", s.effects);
    assert!(!s.effects.iter().any(|e| matches!(e, Effect::Thing { .. })));
    // a bow for two hands does not go into the one that is free
    let bow = give_two_grips(&mut s, 2, a);
    let n = s.effects.len();
    let give_bow = PortCall {
        patient: Target::Item(bow),
        ..give.clone()
    };
    assert_eq!(
        reg.call_port(&mut s, a, PortId::ItemsAct, &give_bow).reason,
        Some(PortFail::NoBody)
    );
    assert!(s.items[&bow].holder == Some(a) && s.effects.len() == n);
    // only the holder can put it down
    assert_eq!(
        reg.call_port(&mut s, a, PortId::ItemsAct, &call("place"))
            .reason,
        Some(PortFail::NoItem)
    );
    assert!(
        reg.call_port(&mut s, b, PortId::ItemsAct, &call("place"))
            .ok
    );
    assert_eq!(s.items[&ItemId(1)].at, s.pos(b));
    assert_eq!(
        reg.call_port(&mut s, a, PortId::ItemsAct, &call("juggle"))
            .reason,
        Some(PortFail::NoVerb)
    );
    // money changes hands
    let pay = PortCall {
        topic: Some("money".into()),
        recipient: Target::Actor(b),
        amount: Some(12.0),
        ..Default::default()
    };
    assert!(reg.call_port(&mut s, a, PortId::ExchangeTransfer, &pay).ok);
    assert!(s
        .effects
        .iter()
        .any(|e| matches!(e, Effect::Money { amount, .. } if amount.0 == 12)));
    // a theft becomes a law case witnessed by the bystanders
    let law = PortCall {
        patient: Target::Actor(b),
        society: vec!["theft".into()],
        ..Default::default()
    };
    assert!(reg.call_port(&mut s, a, PortId::LawQualify, &law).ok);
    let c = s.society.cases.last().unwrap();
    assert_eq!(
        (c.offence.as_str(), c.actor, c.victim),
        ("stole", a, Some(b))
    );
    assert_eq!(c.witnesses, vec![w]);
}

#[test]
fn the_process_runner_keeps_stops_and_pauses() {
    let mut s = scene("proc");
    let a = add(&mut s, 1, 5.0, 5.0);
    let call = PortCall {
        class: Some("el.dig_ditch".into()),
        seconds: Some(30.0),
        ..Default::default()
    };
    let (id, r) = crate::process::ProcessRunner::start(
        &mut s,
        a,
        "dig",
        PortId::WaterDig,
        call.clone(),
        false,
    );
    assert!(r.ok && !r.finished);
    let dig = |s: &mut Scene| {
        let mut m = Moves::new();
        m.insert(
            a,
            MoveRec {
                verb: Some("dig".into()),
                ..Default::default()
            },
        );
        crate::process::step(s, &m)
    };
    assert!(dig(&mut s).is_empty());
    assert_eq!(
        s.processes.procs[&id].state,
        crate::process::ProcState::Running
    );
    // idle for two moments: paused
    crate::process::step(&mut s, &Moves::new());
    crate::process::step(&mut s, &Moves::new());
    assert_eq!(
        s.processes.procs[&id].state,
        crate::process::ProcState::Paused
    );
    // resumed by the same verb, finished on time
    let mut done = false;
    for _ in 0..6 {
        done |= dig(&mut s)
            .iter()
            .any(|e| matches!(&e.kind, SceneEventKind::ProcessDone { kind } if kind == "dig"));
    }
    assert!(done);
    assert_eq!(
        s.processes.procs[&id].state,
        crate::process::ProcState::Finished
    );
    // another verb stops a running process
    let (id2, _) =
        crate::process::ProcessRunner::start(&mut s, a, "dig", PortId::WaterDig, call, false);
    let mut m = Moves::new();
    m.insert(
        a,
        MoveRec {
            verb: Some("eat".into()),
            ..Default::default()
        },
    );
    crate::process::step(&mut s, &m);
    assert_eq!(
        s.processes.procs[&id2].state,
        crate::process::ProcState::Stopped
    );
    assert!(s.processes.running_of(a).is_empty());
    assert!(
        !s.diag.iter().any(|d| d.code == "process.stop_refused"),
        "an accepted stop leaves no gap"
    );
}

#[test]
fn a_refused_stop_still_stops_the_process_and_is_recorded() {
    // stubs:S18: the Stop reply is read; a refusal is a gap, not swallowed
    let mut s = scene("proc_refused");
    let a = add(&mut s, 1, 5.0, 5.0);
    let p = crate::process::Proc {
        actor: a,
        verb: "dig".into(),
        port: PortId::FightMove,
        call: PortCall::default(),
        passive: false,
        idle_s: 0.0,
        state: crate::process::ProcState::Running,
        moments: 1,
    };
    s.processes.procs.insert(7, p);
    let mut m = Moves::new();
    m.insert(
        a,
        MoveRec {
            verb: Some("eat".into()),
            ..Default::default()
        },
    );
    crate::process::step(&mut s, &m);
    assert_eq!(
        s.processes.procs[&7].state,
        crate::process::ProcState::Stopped
    );
    let g = s
        .diag
        .iter()
        .find(|d| d.code == "process.stop_refused")
        .expect("the refusal is recorded");
    assert!(format!("{g:?}").contains("dig"));
}

#[test]
fn a_grass_fire_spreads_from_the_lit_cell() {
    let (mut st, mut data) = world();
    let mut s = scene("grass");
    s.place_kind = Some(PlaceKind::Field);
    s.env.as_mut().unwrap().humidity = Some(0.2);
    s.env.as_mut().unwrap().air_c = 30.0;
    let a = add(&mut s, 1, 10.0, 10.0);
    let reg = begin(&mut s, &mut st, &mut data);
    torch(&mut s, 1, a);
    crate::fire::collect_held(&mut s);
    assert!(reg.offers(&s, a).contains(&crate::scene::OfferRow {
        action: ActionId::FireSet,
        target: Target::Grass
    }));
    let r = reg
        .apply(
            &mut s,
            a,
            &crate::scene::Intent::new(ActionId::FireSet, Target::Grass),
        )
        .unwrap();
    assert!(r.done, "dry grass catches: {r:?}");
    let burning = |s: &Scene| {
        s.fire
            .fires
            .iter()
            .filter(|(k, f)| matches!(k, FireId::Grass(..)) && f.lit())
            .count()
    };
    let first = burning(&s);
    assert!(first >= 1);
    assert!(
        !reg.offers(&s, a).iter().any(|o| o.target == Target::Grass),
        "the grass is set once"
    );
    let mut most = first;
    for _ in 0..40 {
        reg.before_inputs(&mut s).unwrap();
        reg.resolve(&mut s, &Moves::new()).unwrap();
        s.advance_clock();
        most = most.max(burning(&s));
    }
    assert!(
        most > first,
        "the front moves to the neighbour cells ({first} -> {most})"
    );
}

#[test]
fn fire_lines_are_said_once_in_a_house_fire() {
    let (mut st, mut data) = world();
    let mut s = room("lines");
    add(&mut s, 1, 1.0, 1.0);
    let reg = begin(&mut s, &mut st, &mut data);
    assert!(crate::fire::acts::ignite_room(
        &mut s,
        Some(Xy::new(5.0, 5.0))
    ));
    let mut lines: BTreeMap<String, u32> = BTreeMap::new();
    for _ in 0..400 {
        reg.before_inputs(&mut s).unwrap();
        for e in reg.resolve(&mut s, &Moves::new()).unwrap() {
            if let SceneEventKind::FireLine(l) = e.kind {
                *lines.entry(format!("{l:?}")).or_insert(0) += 1;
            }
        }
        s.advance_clock();
    }
    assert!(lines.values().all(|n| *n == 1), "{lines:?}");
}

#[test]
fn install_rebuilds_world_data_and_daily_takes_new_cases() {
    let (mut st, mut data) = world();
    let sid = site(&mut st, 1, None);
    let a = person(&mut st, "wd.a", sid);
    let b = person(&mut st, "wd.b", sid);
    let reg = crate::registry::standard();
    let mut w = LinkWorld::new(&mut st, &mut data);
    reg.install(&mut w).unwrap();
    assert!(w.data.installed);
    assert!(
        w.state.people.get(a).unwrap().ext.address.is_some(),
        "dwellings assigned"
    );
    let raw = we_sim::law::RawCase::new(
        w.state.now,
        we_contracts::effect::OffenceKind::Stole,
        a,
        Some(b),
        sid,
    );
    we_sim::law::record_offence(w.state, raw).unwrap();
    assert!(w.state.society.cases.is_empty());
    reg.daily(&mut w, 1).unwrap();
    assert_eq!(w.state.society.cases.len(), 1);
    reg.daily(&mut w, 2).unwrap();
    assert_eq!(
        w.state.society.cases.len(),
        1,
        "taking new cases is idempotent"
    );
}

#[test]
fn daily_trims_by_the_world_clock_not_by_the_day_index() {
    // spec-world:WSPEC-12: the day handed to the links daily is a settlement's local day, counted
    // from the epoch on its solar clock; ages of features are world minutes.
    // The year is that of the world: a ditch of 400 standard days is old where the year has 365 of them
    // and young where it has 500.
    let (mut st, mut data) = world();
    site(&mut st, 1, None);
    st.now = Instant::at_minute(1_000_000);
    let now = st.now.minute().0;
    let mut or = WorldOracles::bare();
    let keep = (or.bare.year_s / 60.0) as i64;
    let old = now - 400 * 1440;
    let feature = |minute: i64| crate::registry::Feature {
        kind: "ditch".into(),
        by: ActorId::Person(PersonId(1)),
        frac: 0.5,
        minute,
    };
    data.features.insert(
        PlaceId(1),
        vec![feature(old), feature(now - keep - 1), feature(now - 10)],
    );
    let reg = crate::registry::standard();
    let mut unknown = LinkWorld::new(&mut st, &mut data);
    reg.daily(&mut unknown, 3).unwrap();
    assert_eq!(
        unknown.data.features[&PlaceId(1)].len(),
        3,
        "no year known: nothing lapses"
    );
    let standard = std::mem::replace(&mut or.bare.year_s, 500.0 * 86_400.0);
    let mut w = LinkWorld::new(&mut st, &mut data).with_oracles(&or);
    reg.daily(&mut w, 4).unwrap();
    assert_eq!(
        w.data.features[&PlaceId(1)].len(),
        3,
        "all younger than a long year"
    );
    or.bare.year_s = standard;
    let mut w = LinkWorld::new(&mut st, &mut data).with_oracles(&or);
    // local day 5 of the settlement: far from `now / 1440` (a day already run is not run again)
    reg.daily(&mut w, 5).unwrap();
    let kept: Vec<i64> = w.data.features[&PlaceId(1)]
        .iter()
        .map(|f| f.minute)
        .collect();
    assert_eq!(
        kept,
        vec![now - 10],
        "the silted-up ditch is dropped, the fresh one stays"
    );
}

#[test]
fn same_seed_same_chase_through_water() {
    let run = || {
        let mut s = scene("det-ford");
        s.space.water.push(ford(0.9));
        let p = add_side(&mut s, 1, 2.0, 10.0, 1);
        let q = add_side(&mut s, 2, 14.0, 10.0, 2);
        s.space.chases.insert(p, q);
        let mut m = Moves::new();
        m.insert(
            q,
            MoveRec {
                verb: Some("flee".into()),
                ..Default::default()
            },
        );
        let mut ev = vec![];
        for _ in 0..5 {
            ev.extend(crate::space::chase_step(&mut s, &m));
            s.advance_clock();
        }
        serde_json::to_string(&(ev, s.actors.values().collect::<Vec<_>>())).unwrap()
    };
    assert_eq!(run(), run());
}

/// REQ-FIGHT-2: the fight's fighter info carries the beast's hunger and diet (s10 2.8 FighterInfo), and
/// follows the scene beast when it is fed.
#[test]
fn fight_info_carries_the_beast_drive() {
    let mut s = scene("wolf_drive");
    let cid = ActorId::Creature(we_core::id::CreatureId(7));
    let mut wolf = crate::creatures::individual(
        &s,
        &fauna_rows(),
        10.0,
        "wolf",
        cid,
        7,
        4.0,
        Xy::new(10.0, 10.0),
    )
    .expect("a wolf");
    wolf.side = Some(SideId(9));
    {
        let b = wolf.beast.as_mut().unwrap();
        b.eats_humans = true;
        b.full_min = s.minute;
    }
    s.actors.insert(cid, wolf);
    let man = add_side(&mut s, 1, 9.0, 10.0, 1);
    assert!(crate::fight::open_fight(&mut s));
    let info = &s.fight.as_ref().unwrap().info;
    assert!(info[&cid].hungry);
    assert!(info[&cid]
        .eats
        .contains(&we_contracts::fight::DietItem::Sapient));
    assert!(!info[&man].hungry && info[&man].eats.is_empty());
    assert_eq!(
        crate::fight::with_cx(&s, |cx, st| we_fight::strike::choose_prey(cx, st, cid)).flatten(),
        Some(man)
    );
    // fed since: the next refresh makes the fight's wolf sated
    s.actors
        .get_mut(&cid)
        .unwrap()
        .beast
        .as_mut()
        .unwrap()
        .full_min = s.minute + 600;
    crate::fight::refresh_bodies(&mut s);
    assert!(!s.fight.as_ref().unwrap().info[&cid].hungry);
    assert_eq!(
        crate::fight::with_cx(&s, |cx, st| we_fight::strike::choose_prey(cx, st, cid)).flatten(),
        None
    );
}

/// REQ-FIGHT-2: a beast of the fauna brings the prey of its ecology row and its species card (s10 2.8) into
/// the fight: it hunts the species it eats, and its moves are gated by what its body can do.
#[test]
fn a_beast_brings_its_prey_and_species_card_into_the_fight() {
    use we_body::animals::{EcologyRow, Medium};
    use we_contracts::fight::{DietItem, SpeciesCard};
    use we_fight::options::{gate, GateReason};
    use we_fight::MoveKind;
    let mut rows = fauna_rows();
    rows.push(EcologyRow {
        name: "trout".into(),
        density_km2: 200.0,
        lifespan_y: 7.0,
        speed_m_s: 2.0,
        medium: Medium::Water,
        diet: vec!["algae".into()],
    });
    rows.push(EcologyRow {
        name: "crow".into(),
        density_km2: 20.0,
        lifespan_y: 10.0,
        speed_m_s: 12.0,
        medium: Medium::Air,
        diet: vec!["seeds".into()],
    });
    let mut s = scene("wolf_prey");
    let mut put = |n: u64, species: &str, age: f64, x: f64, side: u64| {
        let id = ActorId::Creature(we_core::id::CreatureId(n));
        let mut a =
            crate::creatures::individual(&s, &rows, 10.0, species, id, n, age, Xy::new(x, 10.0))
                .expect("in the fauna");
        a.side = Some(SideId(side));
        a.beast.as_mut().unwrap().eats_humans = false;
        s.actors.insert(id, a);
        id
    };
    let wolf = put(1, "wolf", 4.0, 10.0, 1);
    let deer = put(2, "deer", 6.0, 9.0, 2);
    let trout = put(3, "trout", 3.0, 15.0, 3);
    let crow = put(4, "crow", 5.0, 17.0, 3);
    let pup = put(5, "wolf", 0.0, 19.0, 1);
    let man = add_side(&mut s, 6, 10.5, 10.0, 4);
    assert!(crate::fight::open_fight(&mut s));
    let info = &s.fight.as_ref().unwrap().info;
    let deer_id = crate::creatures::fauna_species_id(SEED, "deer");
    assert_eq!(
        info[&wolf].eats.iter().cloned().collect::<Vec<_>>(),
        vec![DietItem::Species(deer_id)]
    );
    assert!(
        info[&deer].eats.is_empty(),
        "grass is no species of the fauna"
    );
    let card = |run: bool, swim: bool| Some(SpeciesCard { run, swim });
    assert_eq!(info[&wolf].species_card, card(true, true));
    assert_eq!(info[&deer].species_card, card(true, true));
    assert_eq!(info[&trout].species_card, card(false, true));
    assert_eq!(info[&crow].species_card, card(true, false));
    assert_eq!(
        info[&pup].species_card,
        card(false, false),
        "a newborn neither runs nor swims"
    );
    assert_eq!(info[&man].species_card, None);
    let (prey, trout_flees, wolf_flees) = crate::fight::with_cx(&s, |cx, st| {
        (
            we_fight::strike::choose_prey(cx, st, wolf),
            gate(cx, st, trout, MoveKind::Flee),
            gate(cx, st, wolf, MoveKind::Flee),
        )
    })
    .unwrap();
    assert_eq!(prey, Some(deer), "not the nearer man");
    assert_eq!(
        (trout_flees, wolf_flees),
        (Err(GateReason::Species), Ok(()))
    );
}

/// REQ-FIGHT-2: outside a fight the beast link goes by the same hunger and diet as the fight
/// (`beast_drive`): only a hungry beast that eats persons closes on one, any other keeps its flight distance.
#[test]
fn a_beast_outside_a_fight_closes_only_on_what_it_eats() {
    use crate::scene::{BeastInfo, SceneActor};
    use we_contracts::fight::DietItem;
    let deer = crate::creatures::fauna_species_id(SEED, "deer");
    // (carnivore, eats persons, fed until later) -> closes on the person
    for (carnivore, eats_humans, fed, closes) in [
        (true, true, false, true),
        (true, true, true, false),
        (true, false, false, false),
        (false, true, false, false),
    ] {
        let mut s = scene("beast_link");
        let man = add(&mut s, 1, 10.0, 10.0);
        let id = ActorId::Creature(we_core::id::CreatureId(7));
        let mut x = SceneActor::person(id, Xy::new(13.0, 10.0));
        x.hands = vec![];
        x.lost_hands = vec![];
        let full_min = if fed { s.minute + 600 } else { s.minute };
        x.beast = Some(BeastInfo {
            carnivore,
            eats_humans,
            full_min,
            prey: [deer].into_iter().collect(),
            flee_m: 5.0,
            speed_m_min: 30.0,
            ..BeastInfo::default()
        });
        let (hungry, eats) = crate::fight::beast_drive(&x, s.minute);
        assert_eq!(hungry && eats.contains(&DietItem::Sapient), closes);
        s.actors.insert(id, x);
        crate::fight::BeastLink::step(&mut s);
        let d = s.dist(id, man).unwrap();
        assert_eq!(
            d < 3.0,
            closes,
            "carnivore {carnivore}, man-eater {eats_humans}, fed {fed}: {d} m"
        );
        assert_eq!(d > 3.0, !closes, "{d} m");
    }
}

/// REQ-CHECKS-4-LEDGER: every blow of a scene fight moment leaves its attack record in the scene's
/// ledger (p6 8.1), one per strike.
#[test]
fn fight_moments_log_their_attacks() {
    let mut s = scene("ledger");
    let a = add_side(&mut s, 1, 10.0, 10.0, 1);
    let b = add_side(&mut s, 2, 10.5, 10.0, 2);
    assert!(crate::fight::open_fight(&mut s));
    let mut blows = 0;
    for _ in 0..4 {
        let moves: Moves = [(a, b), (b, a)]
            .into_iter()
            .map(|(x, y)| {
                (
                    x,
                    MoveRec {
                        fight: Some("strike".into()),
                        target: Target::Actor(y),
                        ..MoveRec::default()
                    },
                )
            })
            .collect();
        let ev = crate::fight::run_moment(&mut s, &moves);
        blows += ev.iter().filter(|e| matches!(&e.kind, SceneEventKind::Fight { code, .. } if matches!(code.as_str(), "hit" | "free_strike" | "miss" | "dodged" | "parried"))).count();
        s.moment += 1;
    }
    assert!(blows > 0);
    assert_eq!(s.attacks.len(), blows, "one ledger record per blow");
    for rec in s.attacks.iter() {
        assert!(rec.verify());
        assert!([a, b].contains(&rec.attacker()) && [a, b].contains(&rec.defender()));
    }
    // the ledger survives the scene's wire form
    let back: Scene = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
    assert_eq!(back.attacks, s.attacks);
}

/// REQ-CHECKS-4-LEDGER: a record that differs from the one the scene's ledger holds under its id is refused,
/// and every refused record leaves a gap that names its blow.
#[test]
fn every_attack_record_the_scene_refuses_is_a_gap_that_names_its_blow() {
    use we_checks::combat::AttackLedger;
    // One moment of two fighters who strike each other, over a ledger. The dice key is the same for every
    // distance, so the ids are too, and only the content of the records differs.
    let fight = |key: &str, x: f64, held: &AttackLedger| {
        let mut s = scene(key);
        let a = add_side(&mut s, 1, 10.0, 10.0, 1);
        let b = add_side(&mut s, 2, x, 10.0, 2);
        assert!(crate::fight::open_fight(&mut s));
        s.attacks = held.clone();
        let moves: Moves = [(a, b), (b, a)]
            .into_iter()
            .map(|(x, y)| {
                (
                    x,
                    MoveRec {
                        fight: Some("strike".into()),
                        target: Target::Actor(y),
                        ..MoveRec::default()
                    },
                )
            })
            .collect();
        crate::fight::run_moment(&mut s, &moves);
        s
    };
    let mut most = 0;
    for i in 0..8 {
        let key = format!("ledger_clash{i}");
        let kept = fight(&key, 10.5, &AttackLedger::new()).attacks;
        let struck = fight(&key, 10.4, &AttackLedger::new()).attacks;
        let refused: Vec<_> = struck
            .iter()
            .filter(|r| kept.get(r.id()).is_some_and(|k| k != *r))
            .collect();
        let s = fight(&key, 10.4, &kept);
        for rec in kept.iter() {
            assert_eq!(s.attacks.get(rec.id()), Some(rec), "the kept records stay");
        }
        let rows: Vec<&str> = s
            .diag
            .iter()
            .filter(|d| d.code == "fight.attack_ledger")
            .map(|d| d.subject.as_str())
            .collect();
        assert_eq!(rows.len(), refused.len(), "{key}: {rows:?}");
        for rec in &refused {
            let blow = format!(
                "{key}: {} {} -> {} {}",
                rec.id(),
                rec.attacker(),
                rec.defender(),
                rec.digest()
            );
            assert_eq!(
                rows.iter().filter(|r| r.starts_with(&blow)).count(),
                1,
                "{blow}: {rows:?}"
            );
        }
        most = most.max(refused.len());
    }
    assert!(most >= 2, "no moment had two refused records");
}

/// REQ-BODY-10: the scene's aid port follows the body's aid rule (`Body::aid_by`): one wound, the
/// worst bleeder, the helper's surgery check and the body's bandage factor; a helper who cannot act
/// does nothing; a tourniquet goes on the limb of the worst limb bleeder.
#[test]
fn scene_aid_follows_the_body_rule() {
    use we_contracts::body::Wound;
    use we_contracts::fight::{ActorSheet, FightPorts};
    use we_contracts::scales::{AidKind, Treatment, WoundKind};
    use we_core::scale::BodyPart;
    let sheet = |n: u64| ActorSheet {
        actor: pid(n),
        age_years: 30.0,
        mass_kg: 70.0,
        height_m: 1.75,
        sex: None,
        conditions: BTreeMap::new(),
        wounds: vec![],
        blood_lost_l: 0.0,
        skills: BTreeMap::new(),
        body: we_contracts::fight::BodyState::default(),
        state: None,
    };
    let wound = |id: u64, part: BodyPart, bleed: f64| {
        let mut w = Wound::new(
            we_contracts::keys::WoundId(id),
            Some(part),
            WoundKind::Cut,
            2,
            start(),
        );
        w.bleed_ml_min = bleed;
        w
    };
    let s = scene("aid_body_rule");
    let ports = crate::fight::ScenePorts::of(&s);
    let helper = sheet(1);
    let mut patient = sheet(2);
    patient.wounds = vec![
        wound(1, BodyPart::Chest, 80.0),
        wound(2, BodyPart::LeftArm, 40.0),
        wound(3, BodyPart::LeftArm, 10.0),
    ];
    let mut bandaged = 0;
    // about one improvised bandage in ten holds in unskilled hands
    for i in 0..200u64 {
        let rng = we_core::rng::Stream::root(SEED).sub(("aid", i));
        let r = ports
            .aid(&helper, &patient, AidKind::Bandage, rng)
            .value()
            .unwrap();
        // only the worst bleeder is touched, by a factor of the body's table
        assert_eq!(r.sheet.wounds[1], patient.wounds[1]);
        assert_eq!(r.sheet.wounds[2], patient.wounds[2]);
        let degree = r.degree.expect("a bandage is a check");
        let f = r.sheet.wounds[0].bleed_ml_min / 80.0;
        assert!(
            (f - we_body::bleeding::bandage_bleed_factor(2, degree)).abs() < 1e-9,
            "{degree:?}: {f}"
        );
        assert_eq!(r.sheet.wounds[0].treated, Treatment::Dressing);
        assert_eq!(r.done, degree.is_success());
        assert_eq!(r.done, f < 0.5, "a success is a factor below a half");
        bandaged += usize::from(r.done);
    }
    assert!(bandaged > 0 && bandaged < 200, "{bandaged} of 200 succeed");
    // a tourniquet: the worst limb wound's limb, both its wounds, the chest untouched
    let r = ports
        .aid(
            &helper,
            &patient,
            AidKind::Tourniquet,
            we_core::rng::Stream::root(SEED),
        )
        .value()
        .unwrap();
    assert!(r.done);
    assert_eq!(r.degree, None, "a tourniquet needs no check");
    assert_eq!(r.sheet.wounds[0], patient.wounds[0]);
    assert!(r.sheet.wounds[1..]
        .iter()
        .all(|w| w.tourniquet_s == Some(0.0) && w.bleed_ml_min == 0.0));
    // an unconscious helper cannot aid
    let mut out = helper.clone();
    out.conditions.insert(
        we_contracts::keys::ConditionKey::new("unconscious").unwrap(),
        we_contracts::fight::SheetCondition {
            level: 1,
            until_s: None,
        },
    );
    let r = ports
        .aid(
            &out,
            &patient,
            AidKind::Bandage,
            we_core::rng::Stream::root(SEED),
        )
        .value()
        .unwrap();
    assert!(!r.done);
    assert_eq!(r.sheet, patient);
}

/// The surgery check of a fight aid follows the check rules of the scene's world (`LinkConfig.rules`), as
/// the blows do: the pain of the helper's own wounds counts only where the rules have it.
#[test]
fn the_aid_of_a_scene_uses_the_check_rules_of_its_world() {
    use we_checks::Rules;
    use we_contracts::body::Wound;
    use we_contracts::fight::{ActorSheet, BodyState, FightPorts};
    use we_contracts::scales::{AidKind, WoundKind};
    use we_core::scale::{BodyPart, SkillId};
    let sheet = |n: u64| ActorSheet {
        actor: pid(n),
        age_years: 30.0,
        mass_kg: 70.0,
        height_m: 1.75,
        sex: None,
        conditions: BTreeMap::new(),
        wounds: vec![],
        blood_lost_l: 0.0,
        skills: BTreeMap::new(),
        body: BodyState::default(),
        state: None,
    };
    let wound = |id: u64, part: BodyPart, severity: u8| {
        Wound::new(
            we_contracts::keys::WoundId(id),
            Some(part),
            WoundKind::Cut,
            severity,
            start(),
        )
    };
    let mut helper = sheet(1);
    helper.skills.insert(SkillId::SURGERY, 80);
    helper.wounds = (1..=3).map(|i| wound(i, BodyPart::LeftLeg, 3)).collect();
    let mut patient = sheet(2);
    patient.wounds = vec![wound(9, BodyPart::Chest, 2)];
    patient.wounds[0].bleed_ml_min = 80.0;
    let mut s = scene("aid_rules");
    let mut held = |rules: Rules| {
        s.config.rules = rules;
        let ports = crate::fight::ScenePorts::of(&s);
        (0..200u64)
            .filter(|i| {
                ports
                    .aid(
                        &helper,
                        &patient,
                        AidKind::Bandage,
                        we_core::rng::Stream::root(SEED).sub(("aid", *i)),
                    )
                    .value()
                    .unwrap()
                    .done
            })
            .count()
    };
    let (with_pain, without) = (
        held(Rules::default()),
        held(Rules {
            pain: false,
            ..Rules::default()
        }),
    );
    assert!(
        with_pain > 0 && with_pain < without,
        "{with_pain} aids hold with the pain, {without} without it"
    );
}

/// REQ-BODY-10: a fight bandage in the scene reaches the world's body as the aid of the one wound the
/// body rule treats (the worst bleeder), not of every bleeding wound, and with the degree of the check: the
/// world's body then bleeds as the fight's sheet does, after a failed check too.
#[test]
fn a_fight_bandage_sends_the_aid_of_the_treated_wound_only() {
    let done: Vec<bool> = (0..24)
        .map(|i| bandage_moment(&format!("bandage{i}")).is_success())
        .collect();
    assert!(
        done.contains(&true) && done.contains(&false),
        "both a success and a failure are checked: {done:?}"
    );
}

/// A used bandage goes back to the world as a broken item (`ItemsLink::scene_end`) and comes into its
/// owner's next scene so: there it dresses no wound, nor does a used tourniquet.
#[test]
fn a_used_bandage_or_tourniquet_treats_nothing_in_a_later_scene() {
    use we_contracts::scales::{ItemState, WoundKind};
    use we_core::scale::BodyPart;
    for (spec, state, treats) in [
        ("bandage", ItemState::Whole, true),
        ("bandage", ItemState::Broken, false),
        ("tourniquet", ItemState::Whole, true),
        ("tourniquet", ItemState::Broken, false),
    ] {
        let mut s = scene("used_aid");
        let helper = add_side(&mut s, 1, 10.0, 10.0, 1);
        let patient = add_side(&mut s, 2, 10.5, 10.0, 1);
        add_side(&mut s, 3, 2.0, 2.0, 2);
        let mut w = we_contracts::body::Wound::new(
            we_contracts::keys::WoundId(1),
            Some(BodyPart::LeftArm),
            WoundKind::Cut,
            2,
            start(),
        );
        w.bleed_ml_min = 30.0;
        s.actors.get_mut(&patient).unwrap().sheet.wounds.push(w);
        let mut it = crate::scene::SceneItem::new(ItemId(50), spec, ItemKind::Misc, 0.1);
        it.holder = Some(helper);
        it.state = state;
        s.items.insert(ItemId(50), it);
        assert!(crate::fight::open_fight(&mut s));
        let moves: Moves = [(
            helper,
            MoveRec {
                fight: Some(spec.into()),
                target: Target::Actor(patient),
                ..MoveRec::default()
            },
        )]
        .into_iter()
        .collect();
        let empty: Moves = Moves::new();
        for m in 0..40 {
            crate::fight::run_moment(&mut s, if m == 0 { &moves } else { &empty });
            let has_aid = s.effects.iter().any(|e| matches!(e, Effect::Aid { kind, .. } if *kind != we_contracts::scales::AidKind::Press));
            if has_aid || (m > 0 && s.fight.as_ref().is_none_or(|f| f.aid_work.is_empty())) {
                break;
            }
            s.moment += 1;
        }
        assert_eq!(s.effects.iter().any(|e| matches!(e, Effect::Aid { kind, .. } if *kind != we_contracts::scales::AidKind::Press)), treats, "{spec} {state:?}: {:?}", s.effects);
    }
}

/// One bandage in the fight of the scene `key`, checked against its Aid effect. Returns the degree.
fn bandage_moment(key: &str) -> we_core::scale::Degree {
    use we_contracts::scales::WoundKind;
    use we_core::scale::BodyPart;
    let mut s = scene(key);
    let helper = add_side(&mut s, 1, 10.0, 10.0, 1);
    // half trained: with an improvised dressing about two bandages in five hold
    s.actors
        .get_mut(&helper)
        .unwrap()
        .sheet
        .skills
        .insert(we_core::scale::SkillId::SURGERY, 50);
    let patient = add_side(&mut s, 2, 10.5, 10.0, 1);
    add_side(&mut s, 3, 2.0, 2.0, 2);
    for (id, part, bleed) in [(1u64, BodyPart::Chest, 80.0), (2, BodyPart::LeftArm, 30.0)] {
        let mut w = we_contracts::body::Wound::new(
            we_contracts::keys::WoundId(id),
            Some(part),
            WoundKind::Cut,
            2,
            start(),
        );
        w.bleed_ml_min = bleed;
        s.actors.get_mut(&patient).unwrap().sheet.wounds.push(w);
    }
    let mut it = crate::scene::SceneItem::new(ItemId(50), "bandage", ItemKind::Misc, 0.1);
    it.holder = Some(helper);
    s.items.insert(ItemId(50), it);
    assert!(crate::fight::open_fight(&mut s));
    let moves: Moves = [(
        helper,
        MoveRec {
            fight: Some("bandage".into()),
            target: Target::Actor(patient),
            ..MoveRec::default()
        },
    )]
    .into_iter()
    .collect();
    let mut codes: Vec<String> = Vec::new();
    let empty: Moves = Moves::new();
    for m in 0..40 {
        let ev = crate::fight::run_moment(&mut s, if m == 0 { &moves } else { &empty });
        codes.extend(ev.iter().filter_map(|e| match &e.kind {
            SceneEventKind::Fight { code, .. } => Some(code.clone()),
            _ => None,
        }));
        if codes.iter().any(|c| c == "aided" || c == "aid_failed") {
            break;
        }
        s.moment += 1;
    }
    assert!(
        codes.iter().any(|c| c == "aided" || c == "aid_failed"),
        "{codes:?}"
    );
    let aids: Vec<_> = s
        .effects
        .iter()
        .filter_map(|e| match e {
            Effect::Aid {
                who,
                wound,
                kind: we_contracts::scales::AidKind::Bandage,
                degree,
            } => Some((*who, wound.0, *degree)),
            _ => None,
        })
        .collect();
    let [(who, 1, degree)] = aids[..] else {
        panic!("one aid, of the worst bleeder: {aids:?} {codes:?}")
    };
    assert_eq!(who, patient);
    assert_eq!(
        codes.iter().any(|c| c == "aided"),
        degree.is_success(),
        "{codes:?}"
    );
    // the fight sheet has the factor of the same degree, and the other wound is untouched on it
    let bleed = |id: u64| {
        s.fight.as_ref().unwrap().bodies[&patient]
            .wounds
            .iter()
            .find(|w| w.id.0 == id)
            .unwrap()
            .bleed_ml_min
    };
    assert!(
        (bleed(1) - 80.0 * we_body::bleeding::bandage_bleed_factor(2, degree)).abs() < 1e-9,
        "{degree:?}: {}",
        bleed(1)
    );
    assert!((bleed(2) - 30.0).abs() < 1e-9);
    // the bandage is on the wound, well or badly: it left the scene and dresses nothing in the next moment
    assert!(
        !s.items.contains_key(&ItemId(50)),
        "{degree:?}: the bandage is used up"
    );
    assert_eq!(s.consumed, vec![ItemId(50)]);
    s.effects.clear();
    s.moment += 1;
    crate::fight::run_moment(&mut s, &moves);
    assert!(
        !s.effects.iter().any(|e| matches!(e, Effect::Aid { .. })),
        "{:?}",
        s.effects
    );
    degree
}

/// What a body cannot do is no move of his in a fight either: a rooted people neither flees nor swims, and
/// a small child of any people does not run.
#[test]
fn a_rooted_people_neither_flees_nor_swims() {
    use we_contracts::fight::SpeciesCard;
    use we_cosmos::life::service::species_card;
    use we_fight::options::{gate, GateReason};
    use we_fight::MoveKind;
    let rooted = people_of(82, "plantlike");
    assert_eq!(
        species_card(&rooted, 30.0),
        SpeciesCard {
            run: false,
            swim: false
        }
    );
    let walker = people_of(83, "many_legged");
    assert!(!species_card(&walker, 2.0).run && species_card(&walker, 5.0).run);
    let mut s = scene("rooted");
    let plant = add_side(&mut s, 1, 10.0, 10.0, 1);
    let man = add_side(&mut s, 2, 11.0, 10.0, 2);
    make_native(&mut s, plant, 82, "plantlike");
    let gates = |s: &mut Scene, k: MoveKind| {
        assert!(crate::fight::open_fight(s));
        let info = &s.fight.as_ref().unwrap().info;
        assert_eq!(
            info[&plant].species,
            Some(we_contracts::keys::SpeciesId(82))
        );
        assert_eq!(
            info[&plant].species_card,
            Some(SpeciesCard {
                run: false,
                swim: false
            })
        );
        assert_eq!(info[&man].species, None);
        crate::fight::with_cx(s, |cx, st| (gate(cx, st, plant, k), gate(cx, st, man, k))).unwrap()
    };
    assert_eq!(
        gates(&mut s, MoveKind::Flee),
        (Err(GateReason::Species), Ok(()))
    );
    s.space.water.push(ford(1.6));
    let (plant_swims, man_swims) = gates(&mut s, MoveKind::Swim);
    assert_eq!(plant_swims, Err(GateReason::Species));
    assert_ne!(man_swims, Err(GateReason::Species));
}
