//! Tests of the movement answer: it agrees with the later observation, shows nobody unseen and changes nothing.

use super::*;
use crate::control::ControlMode;
use crate::scene::fixture::{bare, open_with_step, people};
use std::sync::Arc;
use we_contracts::control::Intent;
use we_core::record::MemStore;
use we_sim::oracles::GraphRoads;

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
    let graphs = e
        .graphs
        .iter()
        .map(|(k, g)| (*k, g.graph.clone()))
        .collect();
    e.or.roads = Some(Arc::new(GraphRoads {
        graphs,
        opts: Default::default(),
    }));
    e.observe(c).unwrap();
    let go = e.sessions[&c].menu.iter().find_map(|m| match m.kind {
        MenuKind::Go { to } => Some((m.id, to)),
        _ => None,
    });
    let (go, to) = go.unwrap();
    e.submit(c, Intent::pick(go)).unwrap();
    let now = e.now();
    let from = e.st.whereabouts.bound_for(ActorId::Person(other)).unwrap();
    let street = e.place_of(who).unwrap().1;
    let away = e.place_of(who).unwrap().0.neighbours(street);
    let away = away.into_iter().map(|x| x.0).find(|x| *x != from).unwrap();
    let ten = now.saturating_add(Span::minutes(10));
    e.st.whereabouts
        .walk(ActorId::Person(other), away, None, now, ten);
    let m = look(&e, c);
    assert!(
        m.arena.is_none() && m.me.to.is_none(),
        "no point inside a place"
    );
    let way = m.me.walk.unwrap().way.unwrap();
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
