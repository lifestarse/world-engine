//! Tests of journeys to another settlement as a controller makes them: the menu, a free act, the way and
//! the arrival.

use super::*;
use crate::scene::fixture::bare;
use std::sync::Arc;
use we_contracts::control::{EntityRef, Frame, Handle};
use we_contracts::scales::TravelMode;
use we_contracts::world::Trip;
use we_core::record::MemStore;
use we_core::sched::Lod;
use we_sim::oracles::{TripOracle, TripUnavailable};
use we_sim::state::Journey;

/// Minutes of the way between the two settlements.
const WAY_MIN: u32 = 300;

/// 20 km in `WAY_MIN` minutes between any two settlements.
struct OneRoad;

impl TripOracle for OneRoad {
    fn trip(&self, _: SiteId, _: SiteId, _: i64) -> Result<Trip, TripUnavailable> {
        Ok(Trip {
            km: 20.0,
            minutes: WAY_MIN,
            mode: TravelMode::Foot,
        })
    }
}

/// A bare world with a second settlement, and its head under a controller who is asked now.
fn two_towns() -> (Engine<MemStore>, PersonId, ControllerId, SiteId) {
    let mut e = bare(43, 6, |_| {});
    let who = e.info().head.expect("a head");
    let home = e.st.people.get(who).expect("the head").core.site;
    let other = SiteId {
        nth: home.nth + 1,
        ..home
    };
    let (lat, lon) =
        e.st.sites
            .get(home)
            .map(|s| (s.lat, s.lon))
            .expect("his settlement");
    let mut town =
        we_sim::state::SiteState::new(other, lat, lon + 0.2, e.st.now, e.or.bare.day_min);
    town.name = Some("Farwell".into());
    e.st.add_site(town);
    e.or.trips = Some(Arc::new(OneRoad));
    let c = e.attach(who, ControlMode::External).expect("attach");
    // Genesis watches the home settlement; here only the traveller keeps a settlement in focus.
    e.watch(home, false).expect("unwatch");
    e.run_until_decision(Span::std_days(1)).expect("run");
    assert_eq!(e.waiting(), vec![c]);
    // The second settlement is in no row of the record: a snapshot holds it.
    e.save_point().expect("a save point");
    (e, who, c, other)
}

/// The travel row of the menu and the handle of its goal.
fn travel_row(e: &mut Engine<MemStore>, c: ControllerId) -> (MoveId, Handle) {
    let obs = e.observe(c).expect("observation");
    let row = obs
        .menu
        .iter()
        .find(|m| m.verb.as_str() == "travel")
        .expect("a journey");
    let h = row.target.and_then(EntityRef::handle).expect("its goal");
    assert_eq!(
        obs.knowledge.names.get(&h).map(String::as_str),
        Some("Farwell")
    );
    assert!(obs.id_leaks().is_empty(), "{:?}", obs.id_leaks());
    (row.id, h)
}

fn journey(e: &Engine<MemStore>, who: PersonId) -> Option<Journey> {
    e.st.people.get(who).and_then(|p| p.ext.journey.clone())
}

fn departures(e: &Engine<MemStore>, who: PersonId) -> usize {
    let all = e.god().events_of::<SimEvent>().expect("log");
    all.iter()
        .filter(|x| matches!(x, SimEvent::JourneyBegan { who: w, .. } if *w == who))
        .count()
}

/// Runs to the arrival: he is asked exactly then, in the other settlement, which is lived now.
fn arrives(e: &mut Engine<MemStore>, who: PersonId, c: ControllerId, home: SiteId, to: SiteId) {
    let j = journey(e, who).expect("he is under way");
    assert_eq!((j.from, j.to), (home, to));
    let left = j.arrive.since(e.now());
    e.run_until_decision(left + Span::std_days(1)).expect("run");
    assert_eq!((e.waiting(), e.now()), (vec![c], j.arrive));
    let p = e.st.people.get(who).expect("the traveller");
    assert!(p.is_at(to) && p.home_site() == home);
    let here =
        e.st.whereabouts
            .bound_for(ActorId::Person(who))
            .expect("a place");
    assert!(
        e.graphs[&to].place(here).is_some(),
        "he stands in no place of the settlement"
    );
    let lod = |s: SiteId| e.st.sites.get(s).expect("a settlement").lod;
    assert_eq!((lod(to), lod(home)), (Lod::Active, Lod::Background));
    e.observe(c).expect("he sees where he is");
}

/// A journey is a row of the menu; on the way nobody is asked and nothing shortens it.
#[test]
fn a_journey_is_chosen_from_the_menu() {
    let (mut e, who, c, to) = two_towns();
    let home = e.st.people.get(who).expect("the head").core.site;
    let (row, _) = travel_row(&mut e, c);
    e.submit(c, Intent::pick(row)).expect("submit");
    assert_eq!(departures(&e, who), 1);
    let j = journey(&e, who).expect("he is under way");
    assert!(j.arrive.since(j.depart).as_minutes_floor() >= i64::from(WAY_MIN));
    assert!(e.waiting().is_empty());
    assert!(
        matches!(e.observe(c), Err(ControlError::Observation(_))),
        "nothing to see is told"
    );
    assert!(matches!(
        e.wait(c, Span::minutes(5)),
        Err(ControlError::NotAsked(_))
    ));
    assert_eq!(journey(&e, who), Some(j), "a wait does not shorten the way");
    arrives(&mut e, who, c, home, to);
}

/// The free act with the same handle is the same journey.
#[test]
fn a_journey_is_begun_by_a_free_act() {
    let (mut e, who, c, to) = two_towns();
    let home = e.st.people.get(who).expect("the head").core.site;
    let (_, goal) = travel_row(&mut e, c);
    let frame = Frame {
        class: we_contracts::keys::ClassId::new("motion.travel").expect("class"),
        roles: [(
            we_contracts::scales::Role::Destination,
            EntityRef::Place(goal),
        )]
        .into_iter()
        .collect(),
        amount: None,
        topic: None,
        due_days: None,
    };
    e.submit(
        c,
        Intent {
            choice: Choice::Free(frame),
            ..Intent::wait()
        },
    )
    .expect("submit");
    assert_eq!(departures(&e, who), 1, "{:?}", e.sessions[&c].inbox.results);
    arrives(&mut e, who, c, home, to);
}

/// Saved half way and opened again, the world is the same at the arrival.
#[test]
fn a_journey_goes_on_after_a_load() {
    let run = |reopen: bool| {
        let (mut e, who, c, to) = two_towns();
        let home = e.st.people.get(who).expect("the head").core.site;
        let (row, _) = travel_row(&mut e, c);
        e.submit(c, Intent::pick(row)).expect("submit");
        e.run_until_decision(Span::minutes(i64::from(WAY_MIN) / 2))
            .expect("run");
        assert!(journey(&e, who).is_some(), "he is half way");
        e.save_point().expect("a save point");
        if reopen {
            e = Engine::open(e.into_store(), None).expect("the save opens");
            // An oracle is no state: the bare world of the test has it from outside.
            e.or.trips = Some(Arc::new(OneRoad));
        }
        arrives(&mut e, who, c, home, to);
        (e.now(), e.fingerprint().expect("fingerprint"))
    };
    assert_eq!(run(true), run(false));
}
