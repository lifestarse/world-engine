use super::*;
use crate::error::{LoadError, RollbackError};
use we_contracts::keys::SceneKey;
use we_contracts::scales::{CastTier, SceneKind};
use we_contracts::scene::{CastRole, SceneSpec};
use we_core::record::MemStore;
use we_hazards::local as hz;

/// The id of the one event of `with_hazard`.
const EVENT: &str = "only.x";

/// A bare world at a standard midnight on calm flat ground, where `data` strikes at 10:00 of the
/// home site's local day `after` days from today.
fn with_hazard(seed: u64, after: i64, data: hz::HazardKind) -> Engine<MemStore> {
    let mut e = bare(seed, 4);
    let into_day = e.st.now.minute().0.rem_euclid(STD_DAY_MINUTES);
    e.advance(Span::minutes(STD_DAY_MINUTES - into_day))
        .expect("advance");
    e.or.weather = Some(Arc::new(CalmDays));
    let (now, epoch) = (e.st.now, e.st.epoch);
    let s = e.st.sites.get_mut(e.info.home_site).expect("home site");
    let today = s.clock(epoch).local(now).day.0;
    let day = today + after;
    s.hazard_site = Some(hz::Site::flat(we_planet::Biome::Grassland));
    s.hazards.state.day = Some(today - 1);
    s.hazards.events.push(hz::HazardEvent {
        id: EVENT.into(),
        day,
        minute: 600,
        dur_min: 60,
        near: true,
        start: day * i64::from(s.day_min) + 600,
        data,
    });
    e
}

/// DECISIONS 63: the hazard day reads the place graph of the last hand-over, so the graph is part
/// of a save. Somebody who lives alone dies before a save point: the world that runs on and the one
/// that returns to the save point must flood the same places. So for the next day, when his house still
/// stands in the graph and is flooded too, and for the last day of a long skip, which starts with new
/// graphs without it.
#[test]
fn a_restored_world_meets_a_hazard_in_the_same_places() {
    same_places_after_a_rollback(1);
    same_places_after_a_rollback(EngineConfig::bare().skip_threshold_days + 1);
}

/// The flood comes on the last of `days` days after the save point.
fn same_places_after_a_rollback(days: i64) {
    let flood = hz::HazardKind::Flood {
        depth_m: 0.3,
        rise_m_h: 0.1,
        fast: false,
        onset: true,
        flow_ms: 0.0,
    };
    let mut e = with_hazard(52, days - 1, flood);
    let (home_site, head) = (e.info.home_site, e.info.head.expect("head"));
    let loner =
        e.st.people
            .iter()
            .map(|(id, _)| id)
            .find(|p| *p != head)
            .expect("somebody else");
    // Without an address he has a dwelling of his own.
    e.st.people.get_mut(loner).expect("loner").ext.address = None;
    e.refresh_places();
    let house = e.graphs[&home_site].home_of[&loner];
    assert_eq!(
        e.graphs[&home_site]
            .home_of
            .values()
            .filter(|h| **h == house)
            .count(),
        1
    );
    let now = e.st.now;
    we_sim::life::apply_deaths(&mut e.st, &[(loner, "fall".into())], now);
    let sp = e.save_point().expect("save point");
    let graphs = e.graphs.clone();
    // The days after the save point: the damaged places and the fingerprint at their end.
    let run = |e: &mut Engine<MemStore>| {
        e.advance(Span::minutes(days * STD_DAY_MINUTES))
            .expect("advance");
        let hit: Vec<PlaceId> =
            e.st.sites
                .get(home_site)
                .expect("home site")
                .hazards
                .damage
                .keys()
                .copied()
                .collect();
        (hit, e.fingerprint().expect("fingerprint"))
    };
    let ran_on = run(&mut e);
    assert!(!ran_on.0.is_empty(), "{days} days: the flood came");
    assert_eq!(
        ran_on.0.contains(&house),
        days == 1,
        "{days} days: the empty house is flooded: {:?}",
        ran_on.0
    );
    e.rollback(sp).expect("rollback");
    assert_eq!(e.graphs, graphs, "the graphs of the save point are back");
    assert_eq!(e.or.place_graph(home_site), Some(&graphs[&home_site].graph));
    assert_eq!(run(&mut e), ran_on, "{days} days");
}

/// DECISIONS 63: nobody is stepped during a long skip, so who was on the street when it began meets
/// the hazards of its days at home: a storm that fells a tree on everybody outdoors spares him.
#[test]
fn a_storm_of_a_long_skip_spares_who_was_on_the_street_when_it_began() {
    let skip = EngineConfig::bare().skip_threshold_days + 1;
    let trees = hz::HazardKind::Storm {
        gust_ms: 20.0,
        level: 0,
        trees: 1.0,
        cover: 1.0,
    };
    let mut e = with_hazard(53, skip - 1, trees);
    let (site, who) = (e.info.home_site, e.info.head.expect("head"));
    let street = e.graphs[&site].street;
    assert!(put(&mut e.st, ActorId::Person(who), street));
    e.advance(Span::minutes(skip * STD_DAY_MINUTES))
        .expect("advance");
    let skipped = e.god().events_of::<WorldEvent>().expect("events");
    assert!(skipped
        .iter()
        .any(|w| matches!(w, WorldEvent::LongSkip { .. })));
    let met = &e.st.sites.get(site).expect("home site").hazards.applied;
    assert!(
        met.get(EVENT).is_some_and(|p| p.contains(&who)),
        "the storm came: {met:?}"
    );
    let p = e.st.people.get(who).expect("head");
    assert!(p.core.alive);
    assert!(
        p.body.as_ref().expect("body").wounds.is_empty(),
        "a tree fell on him"
    );
}

/// DECISIONS 63: a far skip makes the home site Statistical, and its last days are settled only when it is
/// Active again. Nobody lived them, so a storm of those days spares who was on the street when the skip
/// began, though the whereabouts registry still has him there.
#[test]
fn a_storm_of_a_far_skip_spares_who_is_on_the_street_when_it_is_caught_up() {
    let days = EngineConfig::bare().far_threshold_years * MINUTES_PER_YEAR / STD_DAY_MINUTES + 2;
    let trees = hz::HazardKind::Storm {
        gust_ms: 20.0,
        level: 0,
        trees: 1.0,
        cover: 1.0,
    };
    let mut e = with_hazard(54, days - 3, trees);
    // The storm is inside the days that are run one by one.
    e.or.cfg.max_catchup_days = 5;
    let site = e.info.home_site;
    let street = e.graphs[&site].street;
    for pid in e.st.residents(site) {
        put(&mut e.st, ActorId::Person(pid), street);
    }
    let target =
        e.st.now
            .saturating_add(Span::minutes(days * STD_DAY_MINUTES));
    e.long_skip(target).expect("skip");
    // `events_of` reads committed rows only.
    e.commit(false, false).expect("commit");
    let skipped = e.god().events_of::<WorldEvent>().expect("events");
    assert!(skipped
        .iter()
        .any(|w| matches!(w, WorldEvent::LongSkip { far: true, .. })));
    assert_eq!(e.st.sites.get(site).expect("home site").lod, Lod::Active);
    let met =
        e.st.sites
            .get(site)
            .expect("home site")
            .hazards
            .applied
            .get(EVENT)
            .cloned()
            .unwrap_or_default();
    assert!(!met.is_empty(), "the storm came");
    for who in met {
        assert_eq!(
            e.st.whereabouts.place_of(ActorId::Person(who)),
            Some(street)
        );
        let p = e.st.people.get(who).expect("met the storm");
        assert!(p.core.alive);
        assert!(
            p.body.as_ref().expect("body").wounds.is_empty(),
            "a tree fell on him"
        );
    }
}

fn bare(seed: u64, persons: u32) -> Engine<MemStore> {
    let mut s: GenesisSpec = serde_json::from_str("{}").expect("default genesis spec");
    s.persons = persons;
    Engine::genesis(WorldSeed(seed), &s, EngineConfig::bare(), MemStore::new())
        .expect("bare genesis")
}

/// A sown field after one long skip is the field after the same days in short steps, already when the
/// skip ends (in the middle of a day), and the next midnight ticks one day in both worlds.
#[test]
fn a_long_skip_ticks_the_land_store_like_the_same_days_in_steps() {
    use we_acts_material::land::{LandStore, Plot};
    use we_contracts::actions::TargetRef;
    use we_contracts::simple::SimpleValue;
    let family = we_acts::FamilyId::new(we_acts_material::common::LAND).unwrap();
    let day = |e: &Engine<MemStore>| e.st.now.minute().0.div_euclid(STD_DAY_MINUTES);
    let land = |e: &Engine<MemStore>| -> LandStore {
        serde_json::from_value(e.st.acts.family_state[&family].get().clone()).unwrap()
    };
    // At noon the field is sown; the act that did it dated the store.
    let sown = Plot {
        tilled: 1.0,
        crop: Some("wheat".into()),
        sown: 1.0,
        ..Plot::default()
    };
    let world = || {
        let mut e = bare(88, 4);
        let to_noon = (STD_DAY_MINUTES / 2 - e.st.now.minute().0).rem_euclid(STD_DAY_MINUTES);
        e.advance(Span::minutes(to_noon)).unwrap();
        let field = TargetRef::Place(e.graphs[&e.info.home_site].keys["field"]);
        let mut store = LandStore {
            last_day: Some(day(&e)),
            ..LandStore::default()
        };
        store.plots.insert(field.clone(), sown.clone());
        e.st.acts
            .family_state
            .insert(family.clone(), SimpleValue::of(&store).unwrap());
        (e, field)
    };
    let ((mut skipped, field), (mut stepped, _)) = (world(), world());
    let start = day(&skipped);
    assert!((20..40).contains(&skipped.cfg.skip_threshold_days));
    skipped.advance(Span::std_days(40)).unwrap();
    for _ in 0..2 {
        stepped.advance(Span::std_days(20)).unwrap();
    }
    for days in [40, 41] {
        let (a, b) = (land(&skipped), land(&stepped));
        assert_eq!(b.last_day, Some(start + days));
        assert_ne!(b.plots[&field], sown, "the field changed over the days");
        assert_eq!(a, b, "{days} days after the sowing");
        for e in [&mut skipped, &mut stepped] {
            e.advance(Span::std_days(1)).unwrap();
        }
    }
}

/// A save of another format is refused by its format, also when an open scene of it lacks a field
/// this format requires (an older scene has no `ledger_off_min`).
#[test]
fn a_snapshot_of_another_format_is_refused_by_its_format() {
    let e = bare(7, 4);
    let bytes = e.snapshot_bytes().expect("snapshot");
    assert!(Snapshot::decode(&bytes).is_ok());
    let mut old: serde_json::Value = serde_json::from_slice(&bytes).expect("json");
    old["scenes"] = serde_json::json!([{ "id": 1 }]);
    let unreadable = serde_json::to_vec(&old).expect("bytes");
    let err = Snapshot::decode(&unreadable)
        .err()
        .expect("a scene without its fields");
    assert!(matches!(err, SnapshotError::Decode(_)), "{err:?}");
    old["format"] = serde_json::json!(3);
    let old = serde_json::to_vec(&old).expect("bytes");
    assert_eq!(Snapshot::decode(&old).err(), Some(SnapshotError::Format(3)));
}

/// The manifest versions of a save do not name the snapshot format, so an older snapshot is found
/// only when it is read: still a version mismatch, not a corrupt save.
#[test]
fn a_save_of_another_snapshot_format_is_a_version_mismatch() {
    let mut e = bare(7, 4);
    let bytes = e.snapshot_bytes().expect("snapshot");
    let mut old: serde_json::Value = serde_json::from_slice(&bytes).expect("json");
    old["format"] = serde_json::json!(3);
    let bytes = serde_json::to_vec(&old).expect("bytes");
    // A healthy store: the snapshot matches its mark.
    e.record
        .commit(Some(SnapshotWrite { bytes, keep: false }))
        .expect("commit");
    match Engine::open(e.into_store(), None).map(|_| ()) {
        Err(crate::error::LoadError::VersionMismatch { save, engine }) => {
            assert_eq!(save, "snapshot format 3");
            assert_eq!(engine, format!("snapshot format {SNAPSHOT_FORMAT}"));
        }
        other => panic!("expected a version mismatch, got {other:?}"),
    }
}

/// A home lost at the site's local midnight stays in the place graphs until the next standard
/// midnight, and who flees reads them. A save in between keeps them: the reopened and the rolled
/// back world hold the same state, and the reopened one runs on as the one that never stopped.
#[test]
fn a_reopened_world_keeps_the_places_of_a_home_just_lost() {
    use we_core::time::LocalDay;
    let mut e = bare(74, 5);
    assert!(e.graphs == e.graphs_of_state(), "fresh after genesis");
    let site = e.info.home_site;
    let clock = e.st.sites.get(site).expect("home site").clock(e.st.epoch);
    let ended = clock.local(e.st.now).day;
    let midnight = clock.day_start(LocalDay(ended.0 + 1));
    e.advance(midnight.since(e.st.now)).expect("advance");
    assert_eq!(e.st.now, midnight);
    let into_day = midnight.minute().0.rem_euclid(STD_DAY_MINUTES);
    let left = STD_DAY_MINUTES - into_day;
    assert!(
        into_day != 0 && left < 60,
        "the site lies east of longitude 0: {into_day}"
    );

    // Every house burns in the daily pass of the day that ended, and the survivors panic.
    let ev = we_sim::wide::house_fires(&mut e.st, &e.or, site, ended, midnight, 1.0);
    e.log_sim(ev);
    let now = midnight.minute().0;
    let alive: Vec<PersonId> =
        e.st.people
            .iter()
            .filter(|(_, p)| p.core.alive)
            .map(|(id, _)| id)
            .collect();
    for pid in &alive {
        let p = e.st.people.get_mut(*pid).expect("alive");
        p.mind.fear = we_mind::mind::morale::FearAnchor { m: now, v: 90.0 };
        let old = std::mem::replace(&mut p.plan.busy_until, now);
        e.st.schedule_wake(*pid, Some(old));
    }
    assert!(
        e.graphs != e.graphs_of_state(),
        "the burnt homes are still in the graphs"
    );
    let targets = |e: &Engine<MemStore>| -> Vec<Option<PlaceId>> {
        alive
            .iter()
            .map(|p| we_sim::action::flee_target(&e.st, &e.or, *p, e.st.now))
            .collect()
    };
    let sims = |e: &Engine<MemStore>| e.god().events_of::<SimEvent>().expect("events");
    let (saved, run_to) = (e.fingerprint().expect("fingerprint"), targets(&e));
    assert!(
        run_to.iter().any(Option::is_some),
        "somebody has to get out"
    );

    let sp = e.save_point().expect("save point");
    let mut again = Engine::open(e.record.store().clone(), None).expect("open");
    assert_eq!(again.fingerprint().expect("fingerprint"), saved);
    assert_eq!(again.graphs, e.graphs);
    assert_eq!(targets(&again), run_to);

    // The next hour, over the standard midnight that brings the graphs up to date.
    let before = sims(&e).len();
    e.advance(Span::minutes(60)).expect("advance");
    again.advance(Span::minutes(60)).expect("advance");
    assert_eq!(sims(&again), sims(&e));
    assert_eq!(
        again.fingerprint().expect("fingerprint"),
        e.fingerprint().expect("fingerprint")
    );
    let fled = sims(&e)[before..]
        .iter()
        .any(|ev| matches!(ev, SimEvent::Action { verb, done: true, .. } if verb.as_str() == we_sim::action::FLEE));
    assert!(fled, "nobody ran out of the burnt houses");

    e.rollback(sp).expect("rollback");
    assert_eq!(e.fingerprint().expect("fingerprint"), saved);
    assert_eq!(targets(&e), run_to);
}

/// Mild days without any storm: the hazard stepper brings no event of its own.
struct CalmDays;

impl we_sim::oracles::WeatherOracle for CalmDays {
    fn at(&self, _: f64, _: f64, _: Instant) -> Option<we_sim::WeatherSample> {
        EngineConfig::bare().bare_weather
    }
    fn hazard_hours(
        &self,
        _: f64,
        _: f64,
        _: Instant,
        hours: u32,
    ) -> Option<Vec<we_hazards::local::HazardHour>> {
        let hour = we_hazards::local::HazardHour::calm(15.0, 60.0);
        Some(vec![hour; hours as usize])
    }
    fn month_climate(&self, _: f64, _: f64, _: Instant) -> Option<we_hazards::local::MonthClimate> {
        Some(we_hazards::local::MonthClimate::default())
    }
}

/// Calm weather at the home site, and on each of the local days `after` days from today a quake
/// that brings down every house. Returns today.
fn quakes(e: &mut Engine<MemStore>, after: &[i64]) -> i64 {
    use we_contracts::genesis::TechTier;
    use we_hazards::local::{HazardEvent, HazardKind, Site};
    e.or.weather = Some(Arc::new(CalmDays));
    let (now, epoch) = (e.st.now, e.st.epoch);
    let s = e.st.sites.get_mut(e.info.home_site).expect("home site");
    s.hazard_site = Some(Site::flat(we_planet::Biome::Grassland));
    // Timber houses: the collapse share of the event is that of each of them.
    s.tech = TechTier::Medieval;
    let today = s.clock(epoch).local(now).day.0;
    for day in after.iter().map(|d| today + d) {
        s.hazards.events.push(HazardEvent {
            id: format!("quake.d{day}.test"),
            day,
            minute: 600,
            dur_min: 1,
            near: true,
            start: day * i64::from(s.day_min) + 600,
            data: HazardKind::Quake {
                mw: 6.5,
                dist_km: 10.0,
                mmi: 7.0,
                collapse: 1.0,
                main: true,
                level: 2,
            },
        });
    }
    today
}

/// Two quakes inside one long skip bring down every house. Who was rehomed after the first one
/// is judged at the new home by the second and loses that too, as in a world that runs day by
/// day (DECISIONS 29). `we_sim::hazards::home_on` finds that home also without rebuilt place
/// graphs; that the graphs follow the homes in the skip is what the next test shows.
#[test]
fn who_was_rehomed_in_a_long_skip_can_lose_the_next_home_in_it() {
    let mut e = bare(74, 8);
    let site = e.info.home_site;
    let people: Vec<PersonId> = e.st.residents(site);
    let first: BTreeSet<PlaceId> = people
        .iter()
        .filter_map(|p| e.st.people.get(*p).and_then(|p| p.ext.home))
        .collect();
    assert!(!first.is_empty(), "everybody starts in a home of the graph");
    quakes(&mut e, &[5, 25]);
    e.advance(Span::std_days(45)).expect("advance");

    let skips = e.god().events_of::<WorldEvent>().expect("events");
    assert!(
        skips
            .iter()
            .any(|w| matches!(w, WorldEvent::LongSkip { far: false, .. })),
        "the span runs as one long skip"
    );
    let evs = e.god().events_of::<SimEvent>().expect("events");
    let mut survivors = 0;
    for pid in people {
        let p = e.st.people.get(pid).expect("known");
        if !p.core.alive {
            continue;
        }
        survivors += 1;
        let lost = evs
            .iter()
            .filter(|ev| matches!(ev, SimEvent::Displaced { who, cause } if *who == pid && cause == "quake"))
            .count();
        assert_eq!(lost, 2, "{pid:?} loses the first home and the next one");
        let last = p
            .ext
            .displaced
            .as_ref()
            .and_then(|d| d.home)
            .expect("a lost home");
        assert!(
            !first.contains(&last),
            "{pid:?}: the second quake found the ruin"
        );
    }
    assert!(survivors > 0, "somebody lives through both quakes");
}

/// A panic of the last night of a long skip is no reason to flee in the hours before it: the
/// personal clocks go along with the skip (`we_sim::daily::advance_timed`), so nobody acts them
/// out again. A near skip settles that night on the way, a far one at its end, as a missed day.
#[test]
fn a_panic_inside_a_long_skip_is_not_fled_from_in_the_hours_before_it() {
    for (days, far) in [(45, false), (2200, true)] {
        let mut afraid = 0;
        for seed in 74..80 {
            let case = format!("seed {seed}, {days} days");
            let mut e = bare(seed, 8);
            let site = e.info.home_site;
            let clock = e.st.sites.get(site).expect("home site").clock(e.st.epoch);
            let end = e.st.now.saturating_add(Span::std_days(days));
            // the last local day that ends inside the skip
            let night = clock.local(end).day.0 - clock.local(e.st.now).day.0 - 1;
            quakes(&mut e, &[night]);
            e.advance(Span::std_days(days)).expect("skip");
            let back = e.st.now;
            assert_eq!(back, end, "{case}");
            let skips = e.god().events_of::<WorldEvent>().expect("events");
            assert!(
                skips
                    .iter()
                    .any(|w| matches!(w, WorldEvent::LongSkip { far: f, .. } if *f == far)),
                "{case}"
            );
            assert_eq!(
                e.st.sites.get(site).expect("home site").lod,
                Lod::Active,
                "{case}"
            );
            for pid in e.st.residents(site) {
                let busy = e.st.people.get(pid).expect("resident").plan.busy_until;
                assert!(
                    busy >= back.minute().0,
                    "{case}: {pid:?} would act again from {busy} on"
                );
            }

            e.advance(Span::minutes(600)).expect("advance");
            let mut acted = 0;
            for ev in e.god().events_of::<SimEvent>().expect("events") {
                let SimEvent::Action {
                    actor, verb, start, ..
                } = ev
                else {
                    continue;
                };
                assert!(
                    start >= back,
                    "{case}: {actor:?} starts {verb:?} at {start:?}, before the return at {back:?}"
                );
                acted += 1;
            }
            assert!(acted > 0, "{case}: life goes on");
            // The stored anchor: the fear itself has faded by now.
            afraid +=
                e.st.residents(site)
                    .into_iter()
                    .filter_map(|p| e.st.people.get(p))
                    .filter(|p| p.mind.fear.v >= e.or.mind.morale.flee_threshold)
                    .count();
        }
        assert!(
            afraid > 0,
            "{days} days: nobody panicked, the test shows nothing"
        );
    }
}

/// A world of penniless brothers of a rich head, each in a house of his own; the head comes first.
fn penniless_brothers(seed: u64) -> (Engine<MemStore>, Vec<PersonId>) {
    use we_core::units::Money;
    use we_sim::Relation;
    let mut e = bare(seed, 6);
    let people: Vec<PersonId> = e.st.residents(e.info.home_site);
    let head = *people.first().expect("residents");
    for pid in &people {
        let p = e.st.people.get_mut(*pid).expect("resident");
        p.econ = we_mind::Econ::default();
        p.core.relation = Some(Relation::Brother);
        p.core.head = Some(head);
    }
    let h = e.st.people.get_mut(head).expect("head");
    h.econ.wallet.cash = Money(1_000_000_000);
    h.core.relation = Some(Relation::Head);
    h.core.head = None;
    let gaps = we_sim::homes::assign(&mut e.st);
    e.log_sim(gaps);
    e.refresh_places();
    let homes: BTreeSet<PlaceId> = people
        .iter()
        .filter_map(|p| e.st.people.get(*p).and_then(|p| p.ext.home))
        .collect();
    assert_eq!(
        homes.len(),
        people.len(),
        "seed {seed}: a house for each of them"
    );
    (e, people)
}

/// DECISIONS 65: a rebuilt place graph gives a household another home. They were at home all the time, so
/// the new home is where they are and where they were before the rebuild, and nobody has moved. That
/// holds too when `ext.home` names a later home than the one of the old graph (two losses).
#[test]
fn a_rebuild_gives_a_new_home_without_a_movement() {
    for twice in [false, true] {
        let mut e = bare(74, 6);
        let (site, head) = (e.info.home_site, e.info.head.expect("head"));
        let old = e.graphs[&site].home_of[&head];
        let who = ActorId::Person(head);
        assert!(put(&mut e.st, who, old));
        let before = e.st.now;
        let span = (
            before.saturating_add(Span::minutes(-1)),
            before.saturating_add(Span::std_days(2)),
        );
        let moves = e.st.whereabouts.moves_between(who, span.0, span.1);

        let used: BTreeSet<_> =
            e.st.people
                .iter()
                .filter_map(|(_, p)| p.ext.address)
                .collect();
        let address =
            e.st.people
                .get(head)
                .and_then(|p| p.ext.address)
                .expect("address");
        let mut free = address;
        while used.contains(&free) {
            free.house += 1;
        }
        let ruin = PlaceId(1);
        assert!(e.graphs[&site].place(ruin).is_none(), "the set-up");
        for pid in e.st.residents(site) {
            let ext = &mut e.st.people.get_mut(pid).expect("resident").ext;
            if ext.address == Some(address) {
                ext.address = Some(free);
                if twice {
                    ext.home = Some(ruin);
                }
            }
        }
        e.st.now = before.saturating_add(Span::minutes(300));
        e.refresh_places();

        let new = e.graphs[&site].home_of[&head];
        assert!(
            new != old && e.graphs[&site].place(old).is_none(),
            "twice {twice}: the old home is gone"
        );
        let trail = &e.st.whereabouts;
        assert_eq!(trail.place_of(who), Some(new), "twice {twice}");
        let then = before.saturating_add(Span::minutes(100));
        assert_eq!(
            trail.spot_at(who, then),
            Some(we_space::whereabouts::Spot::At(new)),
            "twice {twice}"
        );
        assert_eq!(
            trail.moves_between(who, span.0, span.1),
            moves,
            "twice {twice}: nobody moved"
        );
        assert_eq!(
            e.st.people.get(head).and_then(|p| p.ext.home),
            Some(new),
            "twice {twice}"
        );
    }
}

mod a_link_gap_names_its_link;
use a_link_gap_names_its_link::*;

mod a_snapshot_of_the_old_act_state_is_refus;
use a_snapshot_of_the_old_act_state_is_refus::*;
