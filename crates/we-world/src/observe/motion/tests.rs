//! Tests of the movement answer: it agrees with the later observation, shows nobody unseen and changes nothing.

use super::*;
use crate::control::ControlMode;
use crate::scene::fixture::{bare, open_with_step, people};
use we_contracts::control::Intent;
use we_core::record::MemStore;

/// The movement now, and that asking for it leaves the world as it was.
fn look(e: &Engine<MemStore>, c: ControllerId) -> MotionView {
    let before = e.fingerprint().unwrap();
    let m = e.motion(c).unwrap();
    assert_eq!(e.motion(c).unwrap(), m);
    assert_eq!(e.fingerprint().unwrap(), before);
    m
}

/// Who comes at him in a fight goes from where he stood to where he was said to arrive, and the observation of that instant
/// has him so far away.
#[test]
fn who_is_seen_going_in_a_scene_is_then_where_it_was_said() {
    let mut e = bare(43, 4, |_| {});
    let p = people(&e);
    let c = e.attach(p[0], ControlMode::External).unwrap();
    let foe = e.attach(p[1], ControlMode::External).unwrap();
    let sides = [(p[0], Some(1)), (p[1], Some(2))];
    open_with_step(&mut e, SceneKind::Fight, &sides, 3);
    let (mut went, mut seen) = (0, 0);
    let mut last: Option<MotionView> = None;
    for _ in 0..8 {
        e.step(Span::seconds(3)).unwrap();
        if e.waiting().len() < 2 {
            break;
        }
        let obs = e.observe(c).unwrap();
        let now = look(&e, c);
        if let Some(m) = last {
            assert_eq!(now.now, m.arena.unwrap().until);
            assert_eq!(now.me.to, m.me.to);
            for x in &m.seen {
                let y = now
                    .seen
                    .iter()
                    .find(|y| y.who == x.who)
                    .expect("he sees him still");
                assert_eq!((y.from, y.to), (None, x.to));
                let (a, b) = (m.me.to.unwrap(), x.to.unwrap());
                let d = (a[0] - b[0]).hypot(a[1] - b[1]);
                let row = obs.seen.iter().find(|s| Some(s.who) == x.who).unwrap();
                assert_eq!(row.distance, Some(stage::dist_band(d)), "{d} m");
                seen += 1;
            }
        }
        // The foe comes near and strikes.
        let menu = e.observe(foe).unwrap().menu;
        let pick = |v: &str| menu.iter().find(|m| m.verb.as_str() == v).map(|m| m.id);
        let go = pick("strike").or(pick("approach"));
        e.submit(foe, go.map_or(Intent::wait(), Intent::pick))
            .unwrap();
        e.submit(c, Intent::wait()).unwrap();
        let m = look(&e, c);
        let Some(arena) = m.arena.clone().filter(|a| a.until > m.now) else {
            break;
        };
        assert_eq!(arena.since, now.now);
        for x in &m.seen {
            let stood = now.seen.iter().find(|y| y.who == x.who).and_then(|y| y.to);
            assert!(x.from.is_none() || x.from == stood);
            went += usize::from(x.from.is_some());
        }
        // In the middle of the moment they are still said to go the same way.
        e.step(Span::seconds(1)).unwrap();
        let mid = look(&e, c);
        assert_eq!((mid.arena, &mid.seen), (m.arena.clone(), &m.seen));
        last = Some(m);
    }
    assert!(went > 0 && seen > 1, "went {went}, seen after {seen}");
}

/// Of his own walk he knows the way and the end, and is there when it was said; of another who walks through the street he
/// sees that he walks, and how fast.
#[test]
fn a_walk_ends_where_and_when_it_was_said() {
    let mut e = bare(43, 4, |_| {});
    let p = people(&e);
    let who = e.info().head.unwrap();
    let other = *p.iter().find(|x| **x != who).unwrap();
    let c = e.attach(who, ControlMode::External).unwrap();
    for g in e.graphs.values_mut() {
        for l in &mut g.graph.links {
            l.length_m = Some(600.0);
        }
    }
    e.graphs_changed();
    e.observe(c).unwrap();
    let go = e.sessions[&c].menu.iter().find_map(|m| match m.kind {
        MenuKind::Go { to } => Some((m.id, to)),
        _ => None,
    });
    let (go, to) = go.unwrap();
    e.submit(c, Intent::pick(go)).unwrap();
    let now = e.now();
    // The other sets out from the stretch of street he walks on.
    let street = e.place_of(who).unwrap().1;
    crate::engine::put(&mut e.st, ActorId::Person(other), street);
    let away = e.place_of(who).unwrap().0.neighbours(street)[0].0;
    let ten = now.saturating_add(Span::minutes(10));
    e.st.whereabouts
        .walk(ActorId::Person(other), away, None, now, ten);
    let m = look(&e, c);
    assert!(
        m.arena.is_none() && m.me.to.is_none(),
        "no point inside a place"
    );
    let mine = m.me.walk.unwrap();
    assert!(
        matches!(mine.leg, LegView::Between { done, .. } if done == 0.0),
        "{mine:?}"
    );
    let way = mine.way.unwrap();
    assert_eq!((way.left, way.metres), (now, Some(600.0)));
    let walker = m
        .seen
        .iter()
        .find_map(|x| x.walk.clone())
        .expect("the walker is seen");
    assert!(
        walker.pace_m_s.is_some() && walker.way.is_none(),
        "{walker:?}"
    );
    assert!(way.by > now);
    e.advance(way.by.since(now)).unwrap();
    let obs = e.observe(c).unwrap();
    assert_eq!(Some(obs.place.here), way.to);
    assert_eq!(e.place_of(who).unwrap().1, to);
    assert!(look(&e, c).me.walk.is_none());
}

/// The people of the answer are the people the observation has by eye; who hides or is next door is not among them, and no
/// id of the world is told.
#[test]
fn nobody_unseen_is_told() {
    let mut e = bare(43, 12, |_| {});
    let who = e.info().head.unwrap();
    let c = e.attach(who, ControlMode::External).unwrap();
    let here = e.place_of(who).unwrap().1;
    let rest: Vec<PersonId> = people(&e)
        .into_iter()
        .filter(|p| *p != who)
        .take(3)
        .collect();
    let next = e.place_of(who).unwrap().0.neighbours(here)[0].0;
    for (p, at) in rest.iter().zip([here, here, next]) {
        crate::engine::put(&mut e.st, ActorId::Person(*p), at);
    }
    let hides = ActorId::Person(rest[1]);
    e.st.marks.hidden.insert((hides, None));
    let since = e.now().saturating_add(Span(1));
    e.st.marks.hidden_since.insert(hides, since);
    let by_eye = |e: &mut Engine<MemStore>| {
        let obs = e.observe(c).unwrap();
        let rows = obs.seen.into_iter();
        let mut v: Vec<EntityRef> = rows
            .filter(|s| s.kind == EntityKind::Person && s.level > SightLevel::None)
            .map(|s| s.who)
            .collect();
        v.sort_by_key(|w| w.handle());
        v
    };
    let has = |e: &Engine<MemStore>, p: PersonId| {
        let h = e.sessions[&c].handle_of(&HKey::Actor(ActorId::Person(p)));
        let seen = look(e, c).seen;
        h.is_some_and(|h| {
            seen.iter()
                .any(|m| m.who.and_then(|w| w.handle()) == Some(Handle(h)))
        })
    };
    let want = by_eye(&mut e);
    let m = look(&e, c);
    let got: Vec<EntityRef> = m.seen.iter().filter_map(|x| x.who).collect();
    assert_eq!(got, want);
    assert!(has(&e, rest[0]));
    assert!(!has(&e, rest[1]) && !has(&e, rest[2]));
    assert!(!has_id_text(&serde_json::to_string(&m).unwrap()));
    // Found, he is told of.
    e.st.marks.hidden.clear();
    by_eye(&mut e);
    assert!(has(&e, rest[1]));
}

/// Who walks in a village is said to be on a line between two cells of its map, and the steps along it never go back; without
/// a plan the answer says that there is none.
#[test]
fn a_walk_is_told_by_the_cells_of_the_map() {
    let mut e = bare(43, 4, |_| {});
    let who = e.info().head.unwrap();
    let c = e.attach(who, ControlMode::External).unwrap();
    e.observe(c).unwrap();
    let (g, home) = e.place_of(who).unwrap();
    let to = g.keys["market"];
    let road = we_space::route::route(&g.graph, home, to, &Default::default());
    let cells: Vec<[i32; 2]> = road
        .places
        .iter()
        .map(|p| g.place(*p).unwrap().cell.expect("on the map").into())
        .collect();
    let (now, legs) = (e.now(), cells.len() - 1);
    assert!(legs > 1, "{cells:?}");
    let a = ActorId::Person(who);
    let end = now.saturating_add(Span::minutes(10));
    e.st.whereabouts.walk(a, to, None, now, end);
    let mut last = (0, -1.0);
    for s in 0..60 {
        e.st.now = now.saturating_add(Span::seconds(10 * s));
        let leg = e.motion(c).unwrap().me.walk.expect("he walks").leg;
        let LegView::Between { from, to, done } = leg else {
            panic!("{leg:?}");
        };
        let n = (0..legs)
            .rfind(|n| [cells[*n], cells[n + 1]] == [from, to])
            .expect("a line of his road");
        assert!(n > last.0 || (n == last.0 && done >= last.1), "{n} {done}");
        last = (n, done);
    }
    assert_eq!(last.0, legs - 1);
    // The field lies beyond the ground of the map.
    let now = end.saturating_add(Span::minutes(1));
    let field = e.place_of(who).unwrap().0.keys["field"];
    let end = now.saturating_add(Span::minutes(10));
    e.st.whereabouts.walk(a, field, None, now, end);
    e.st.now = end.saturating_add(Span(-1));
    assert_eq!(e.motion(c).unwrap().me.walk.unwrap().leg, LegView::OffPlan);
    e.st.villages = Default::default();
    e.st.planet = Some(we_contracts::world::PlanetRef {
        seed: e.st.seed,
        path: [0; 5],
        planet_id: we_core::id::PlanetId(1),
    });
    assert_eq!(e.motion(c).unwrap().me.walk.unwrap().leg, LegView::NoPlan);
}
