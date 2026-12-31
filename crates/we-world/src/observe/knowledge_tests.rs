//! Tests of the knowledge view: its ranking, remembered names, hearsay, value forms and handles instead of world ids.

use super::*;
use crate::config::EngineConfig;
use crate::control::ControlMode;
use std::collections::BTreeSet;
use we_contracts::keys::FactId;
use we_contracts::scales::{MemorySource, MemoryTopic};
use we_core::id::WorldSeed;
use we_core::record::MemStore;
use we_core::time::LocalDay;
use we_perception::knowledge::{Learn, PersonRef, Provenance, TellerRef, Value};

/// A bare world with an attached person: the engine, the person, another resident, a session.
fn world(seed: u64) -> (Engine<MemStore>, PersonId, PersonId, Session) {
    let mut spec: we_contracts::genesis::GenesisSpec = serde_json::from_str("{}").unwrap();
    spec.persons = 3;
    let mut e = Engine::genesis(
        WorldSeed(seed),
        &spec,
        EngineConfig::bare(),
        MemStore::new(),
    )
    .unwrap();
    let who = e.info().head.unwrap();
    let other =
        e.st.people
            .iter()
            .map(|(p, _)| p)
            .find(|p| *p != who)
            .unwrap();
    let c = e.attach(who, ControlMode::External).unwrap();
    let s = e.sessions.get(&c).cloned().unwrap();
    (e, who, other, s)
}

fn learn(e: &mut Engine<MemStore>, who: PersonId, l: Learn) {
    e.st.knowledge.learn(ActorId::Person(who), l).unwrap();
}

fn seen(e: &Engine<MemStore>, key: &str, value: Value) -> Learn {
    Learn::new(FactId::new(key).unwrap(), value, e.st.now)
}

/// More remembered hazards than the view holds do not hide what genesis told the person about
/// the home and the work: the view is cut by rank (importance and recall), not by the alphabet.
#[test]
fn the_view_is_ranked_not_alphabetical() {
    let (mut e, who, _, mut s) = world(81);
    // The facts genesis stored, with the importance genesis gave them.
    let own: BTreeSet<String> =
        e.st.knowledge
            .beliefs(ActorId::Person(who), e.st.now)
            .into_keys()
            .map(|k| k.as_str().to_string())
            .filter(|k| k.starts_with("home.") || k.starts_with("work."))
            .collect();
    assert!(own.contains("home.address"), "{own:?}");
    let site = e.st.people.get(who).unwrap().core.site;
    let now = e.st.now;
    let limit = e.cfg.knowledge_limit;
    for d in 0..limit as i64 + 2 {
        let news = we_sim::wide::News {
            kind: "flood",
            day: LocalDay(d),
            happened: now,
            strength: None,
            address: None,
            reach: we_sim::wide::Reach::Slow,
        };
        let rows = we_sim::wide::tell(&mut e.st, &e.or, site, &news, now, false);
        assert!(
            matches!(&rows[..], [we_sim::SimEvent::HazardTold { .. }]),
            "{rows:?}"
        );
    }
    let facts = e.build_observation(&mut s).unwrap().knowledge.facts;
    assert_eq!(facts.len(), limit);
    let (first, rest) = facts.split_at(own.len());
    let shown: BTreeSet<String> = first.iter().map(|f| f.key.as_str().to_string()).collect();
    assert_eq!(shown, own);
    for f in first {
        let home = f.key.as_str().starts_with("home.");
        assert_eq!(
            f.topic,
            if home {
                MemoryTopic::Home
            } else {
                MemoryTopic::Work
            }
        );
    }
    assert!(
        rest.iter()
            .all(|f| f.key.as_str().starts_with("hazard.flood.")),
        "{rest:?}"
    );
}

/// A remembered name is shown for a known person only while no better one is at hand: the name
/// the person is known by now wins. A remembered name never carries a world id.
#[test]
fn a_remembered_name_is_redacted_and_yields_to_the_known_one() {
    let (mut e, who, other, mut s) = world(85);
    e.st.acquainted.acquaint(who, other, e.st.now.minute().0);
    let l = seen(
        &e,
        &format!("about.{other}.self.name"),
        Value::text(format!("Ox of {other}")),
    )
    .with_imp(1.0);
    learn(&mut e, who, l);
    let real =
        e.st.people
            .get(other)
            .unwrap()
            .core
            .name
            .clone()
            .expect("genesis names people");
    let obs = e.build_observation(&mut s).unwrap();
    let h = Handle(s.handle(HKey::Actor(ActorId::Person(other))));
    assert_eq!(obs.knowledge.names.get(&h), Some(&real));
    assert!(obs.id_leaks().is_empty(), "{:?}", obs.id_leaks());
    // Nothing but the memory names him.
    e.st.people.get_mut(other).unwrap().core.name = None;
    let obs = e.build_observation(&mut s).unwrap();
    assert_eq!(
        obs.knowledge.names.get(&h).map(String::as_str),
        Some("Ox of ?")
    );
    assert!(obs.id_leaks().is_empty(), "{:?}", obs.id_leaks());
}

/// What an act taught about an entity is keyed by the id text the observation recognises: the
/// controller sees the handle, never the raw number.
#[test]
fn a_fact_learned_by_an_act_names_its_entity_by_handle() {
    use we_acts::outcome::KnowRef;
    use we_acts::ActEffect;
    use we_contracts::actions::TargetRef;
    let (mut e, who, other, mut s) = world(86);
    let item = ItemId(1_234_567_890);
    let person = ActorId::Person(other);
    let effects: Vec<ActEffect> = [
        KnowRef::Entity(TargetRef::Actor(person)),
        KnowRef::Entity(TargetRef::Item(item)),
        KnowRef::Topic(format!("saw.steal.{person}")),
    ]
    .into_iter()
    .map(|about| ActEffect::Learn {
        who: ActorId::Person(who),
        about,
    })
    .collect();
    let at = e.st.now;
    e.route_typed("look", &effects, false, &we_acts::human_facts(), at);
    let obs = e.build_observation(&mut s).unwrap();
    let (p, i) = (s.handle(HKey::Actor(person)), s.handle(HKey::Item(item)));
    let keys: Vec<&str> = obs.knowledge.facts.iter().map(|f| f.key.as_str()).collect();
    for want in [
        format!("acts.known.n{p}"),
        format!("acts.known.n{i}"),
        format!("saw.steal.n{p}"),
    ] {
        assert!(keys.contains(&want.as_str()), "no {want}: {keys:?}");
    }
    assert!(obs.id_leaks().is_empty(), "{:?}", obs.id_leaks());
}

/// A lie about another resident reaches the controller as hearsay, tied to that person's
/// handle, with no world id in the key or in the value.
#[test]
fn a_lie_shows_as_heard_and_people_are_handles() {
    let (mut e, who, other, mut s) = world(82);
    let teller = TellerRef::new(
        Some(ActorId::Person(other)),
        PersonRef::actor(ActorId::Person(other)),
    );
    let lie = seen(
        &e,
        &format!("about.{other}.work.debt"),
        Value::text(format!("owes {who}")),
    )
    .with_source(MemorySource::Lie)
    .with_from(Provenance::One(teller))
    .with_imp(1.0);
    learn(&mut e, who, lie);
    let mine = seen(&e, &format!("about.{who}.work.skill"), Value::Bool(true)).with_imp(1.0);
    learn(&mut e, who, mine);
    let obs = e.build_observation(&mut s).unwrap();
    assert!(obs.id_leaks().is_empty(), "{:?}", obs.id_leaks());
    let find = |end: &str| {
        let f = obs
            .knowledge
            .facts
            .iter()
            .find(|f| f.key.as_str().ends_with(end));
        f.unwrap_or_else(|| panic!("no fact {end}: {:?}", obs.knowledge.facts))
    };
    let f = find("work.debt");
    assert_eq!(f.source, MemorySource::Heard);
    assert_eq!(f.topic, MemoryTopic::People);
    assert_eq!(f.value, FactValue::Text("owes ?".into()));
    let h = f
        .about
        .and_then(EntityRef::handle)
        .expect("the fact is about a tracked person");
    assert_eq!(s.resolve(h.0), Some(HKey::Actor(ActorId::Person(other))));
    assert_eq!(f.key.as_str(), format!("about.n{}.work.debt", h.0));
    let f = find("work.skill");
    assert_eq!(f.about, Some(EntityRef::Me));
    assert_eq!(f.key.as_str(), "about.me.work.skill");
}

/// A value the controller vocabulary has no variant for is given as text, not dropped.
#[test]
fn a_fractional_value_is_kept() {
    let (mut e, who, _, mut s) = world(83);
    let l = seen(&e, "work.share", Value::float(0.25).unwrap()).with_imp(1.0);
    learn(&mut e, who, l);
    let facts = e.build_observation(&mut s).unwrap().knowledge.facts;
    let f = facts
        .iter()
        .find(|f| f.key.as_str() == "work.share")
        .expect("the fact is shown");
    assert_eq!(f.value, FactValue::Text("0.25".into()));
}

#[test]
fn a_key_loses_every_world_id() {
    let (_, who, _, mut s) = world(84);
    let me = ActorId::Person(who);
    let item = ItemId(9);
    let key = handle_key(&mut s, me, &format!("seen_by.{item}:s_4_1-act.steal"));
    let h = s.handle(HKey::Item(item));
    assert_eq!(key, format!("seen_by.n{h}:_-act.steal"));
    assert_eq!(handle_key(&mut s, me, "home.address"), "home.address");
}

/// Who was introduced once is known by name in every later session, near or far, and never by his world id;
/// a stranger stays a stranger.
#[test]
fn an_introduction_outlives_the_session_and_the_sight() {
    let mut e = crate::scene::fixture::bare(87, 40, |c| c.bare_lux = Some(10_000.0));
    let who = e.info().head.unwrap();
    let family = we_sim::acquaintance::known_to(&e.st, who);
    let others: Vec<PersonId> = crate::scene::fixture::people(&e)
        .into_iter()
        .filter(|p| *p != who && !family.contains(p))
        .take(2)
        .collect();
    let [friend, stranger] = others[..] else {
        panic!("two strangers in {others:?}")
    };
    let names = [friend, stranger].map(|p| {
        e.st.people
            .get(p)
            .unwrap()
            .core
            .name
            .clone()
            .expect("genesis names people")
    });
    let g = &e.graphs[&e.st.people.get(who).unwrap().core.site];
    let (street, market) = (g.street, g.keys["market"]);
    let c = e.attach(who, ControlMode::External).unwrap();
    assert!(e.st.acquainted.acquaint(who, friend, e.st.now.minute().0));
    e.detach(c).unwrap();
    let c = e.attach(who, ControlMode::External).unwrap();
    let mut s = e.sessions.get(&c).cloned().unwrap();
    for p in [who, friend, stranger] {
        assert!(crate::engine::put(&mut e.st, ActorId::Person(p), street));
    }
    let b =
        e.st.people
            .get_mut(who)
            .and_then(|p| p.body.as_mut())
            .unwrap();
    let now = b.now_min();
    b.needs.sleep = we_body::needs::SleepAnchor::awake(now, 0.1);
    for near in [true, false] {
        if !near {
            for p in [friend, stranger] {
                assert!(crate::engine::put(&mut e.st, ActorId::Person(p), market));
            }
        }
        let obs = e.build_observation(&mut s).unwrap();
        let known: Vec<&String> = obs.knowledge.names.values().collect();
        assert!(known.contains(&&names[0]), "near {near}: {known:?}");
        if names[0] != names[1] {
            assert!(!known.contains(&&names[1]), "near {near}: {known:?}");
        }
        assert!(obs.id_leaks().is_empty(), "{:?}", obs.id_leaks());
        if near {
            let [f, x] =
                [friend, stranger].map(|p| Handle(s.handle(HKey::Actor(ActorId::Person(p)))));
            let refs: Vec<EntityRef> = obs.seen.iter().map(|x| x.who).collect();
            assert!(refs.contains(&EntityRef::Known(f)), "{refs:?}");
            assert!(refs.contains(&EntityRef::Stranger(x)), "{refs:?}");
        }
    }
}
