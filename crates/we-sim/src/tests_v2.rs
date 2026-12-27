//! Integration v2 regression tests of we-sim (each fails without its fix; ids name the finding).
use crate::action::{self, NoExecutor};
use crate::events::SimEvent;
use crate::oracles::{GraphRoads, WeatherOracle, WeatherSample, WorldOracles};
use crate::state::WorldState;
use crate::state::{ControlKind, Relation};
use crate::tests::{
    oracles, req, site_a, site_b, spot, stormy_world, with_args, world, Mild, Stormy,
};
use std::collections::BTreeSet;
use std::sync::Arc;
use we_contracts::effect::{Effect, Location, Party};
use we_contracts::scales::{Light, PlaceKind};
use we_contracts::space::{Address, Place, PlaceGraph};
use we_core::id::PlaceId;
use we_core::id::{ActorId, PersonId, SiteId};
use we_core::time::{Instant, LocalDay};
use we_core::units::Money;
use we_hazards::local::{HazardEvent, HazardHour, HazardKind, MonthClimate};

/// The end of local day `d` of `site` (the instant the daily pipeline settles it).
fn day_end(st: &WorldState, site: SiteId, d: i64) -> Instant {
    st.sites
        .get(site)
        .expect("site")
        .clock(st.epoch)
        .day_start(LocalDay(d + 1))
}

fn first_day(st: &WorldState, site: SiteId) -> i64 {
    st.sites
        .get(site)
        .expect("site")
        .clock(st.epoch)
        .local(st.now)
        .day
        .0
}

/// life:WB-04: two sites under the same weather do not draw the same hazard dice.
#[test]
fn wb04_hazard_dice_are_keyed_by_site() {
    let (mut st, or) = stormy_world(5);
    let d0 = first_day(&st, site_a());
    for d in d0..d0 + 40 {
        for s in [site_a(), site_b()] {
            let at = day_end(&st, s, d);
            crate::hazards::local_day(&mut st, &or, s, LocalDay(d), at);
        }
    }
    let bearings = |s: SiteId| -> Vec<f64> {
        st.sites
            .get(s)
            .expect("site")
            .hazards
            .state
            .fires
            .iter()
            .map(|f| f.bearing_deg)
            .collect()
    };
    let (a, b) = (bearings(site_a()), bearings(site_b()));
    assert!(
        !a.is_empty() && !b.is_empty(),
        "lightning lit fires at both sites: {a:?} {b:?}"
    );
    assert_ne!(a, b, "same dice at two sites");
    let mut sorted_a = a.clone();
    sorted_a.sort_by(f64::total_cmp);
    let mut sorted_b = b.clone();
    sorted_b.sort_by(f64::total_cmp);
    assert_ne!(sorted_a, sorted_b);
    // Still deterministic per site.
    assert_eq!(
        crate::hazards::site_dice(st.seed, site_a()),
        crate::hazards::site_dice(st.seed, site_a())
    );
}

/// Thunder on one day in six, otherwise the dry afternoons of `Stormy`.
struct SomeThunder;
impl WeatherOracle for SomeThunder {
    fn at(&self, lat: f64, lon: f64, at: Instant) -> Option<WeatherSample> {
        Mild.at(lat, lon, at)
    }
    fn hazard_hours(
        &self,
        lat: f64,
        lon: f64,
        start: Instant,
        hours: u32,
    ) -> Option<Vec<we_hazards::local::HazardHour>> {
        let d = start.minute().0.div_euclid(1440);
        let mut rows = Stormy.hazard_hours(lat, lon, start, hours)?;
        for r in &mut rows {
            r.thunder = r.thunder && d % 6 == 0;
            r.storm = r.thunder;
        }
        Some(rows)
    }
    fn month_climate(
        &self,
        lat: f64,
        lon: f64,
        at: Instant,
    ) -> Option<we_hazards::local::MonthClimate> {
        Stormy.month_climate(lat, lon, at)
    }
}

/// life:WB-05: lightning fires per simulated building-year stay below 1e-3 (real structure fires
/// from lightning are about 1e-4..1e-5 per building-year) even when the site stands for a town
/// of 330 000 people of which only a handful are materialised.
#[test]
fn wb05_lightning_fires_per_building_year_are_rare() {
    let mut or = WorldOracles::bare();
    or.weather = Some(Arc::new(SomeThunder));
    let (mut st, _) = world(42, &or);
    {
        let s = st.sites.get_mut(site_a()).expect("site");
        s.population = 330_000;
        s.hazard_site = Some(we_hazards::local::Site::flat(we_planet::Biome::Grassland));
    }
    // Homes as the place graph of we-world gives them: the head's household under one roof.
    for (i, pid) in st.residents(site_a()).into_iter().enumerate() {
        let home = if i < 2 { 900 } else { 900 + i as u64 };
        st.people.get_mut(pid).expect("p").ext.home = Some(we_core::id::PlaceId(home));
        place(&mut st, &or, pid, PlaceId(home));
    }
    let d0 = first_day(&st, site_a());
    let years = 2;
    let mut fires = 0usize;
    let mut thunder_days = 0usize;
    for d in d0..d0 + 365 * years {
        let at = day_end(&st, site_a(), d);
        if st
            .sites
            .get(site_a())
            .expect("site")
            .clock(st.epoch)
            .day_start(LocalDay(d))
            .minute()
            .0
            .div_euclid(1440)
            % 6
            == 0
        {
            thunder_days += 1;
        }
        for e in crate::hazards::local_day(&mut st, &or, site_a(), LocalDay(d), at) {
            if let SimEvent::Hazard { kind, detail, .. } = &e {
                if kind == "place_burning" && detail.starts_with("lightning_fire") {
                    fires += 1;
                }
            }
        }
    }
    let homes: std::collections::BTreeSet<_> = st
        .residents(site_a())
        .into_iter()
        .filter_map(|p| st.people.get(p).and_then(|p| p.ext.home))
        .collect();
    assert!(
        !homes.is_empty() && thunder_days > 100,
        "{} homes, {thunder_days} thunder days",
        homes.len()
    );
    let rate = fires as f64 / (homes.len() as f64 * years as f64);
    assert!(
        rate < 1e-3,
        "{fires} lightning fires on {} homes in {years} years",
        homes.len()
    );
}

/// stubs:S12: days the hazard stepper missed are caught up day by day, not skipped.
#[test]
fn s12_hazards_catch_up_missed_days() {
    let (mut st, or) = stormy_world(6);
    let d0 = first_day(&st, site_a());
    let at = day_end(&st, site_a(), d0);
    crate::hazards::local_day(&mut st, &or, site_a(), LocalDay(d0), at);
    let at = day_end(&st, site_a(), d0 + 10);
    let ev = crate::hazards::local_day(&mut st, &or, site_a(), LocalDay(d0 + 10), at);
    assert!(
        !ev.iter().any(
            |e| matches!(e, SimEvent::Gap { code } if code.starts_with("sim.hazards.skipped_days"))
        ),
        "{ev:?}"
    );
    let l = &st.sites.get(site_a()).expect("site").hazards;
    assert_eq!(l.state.day, Some(d0 + 10));
    let days: std::collections::BTreeSet<i64> = l.events.iter().map(|e| e.day).collect();
    assert!(
        (d0 + 1..d0 + 10).all(|d| days.contains(&d)),
        "every missed day was stepped: {days:?}"
    );
}

/// Stormy, but no hourly rows on odd days.
struct Patchy;
impl WeatherOracle for Patchy {
    fn at(&self, lat: f64, lon: f64, at: Instant) -> Option<WeatherSample> {
        Mild.at(lat, lon, at)
    }
    fn hazard_hours(
        &self,
        lat: f64,
        lon: f64,
        start: Instant,
        hours: u32,
    ) -> Option<Vec<we_hazards::local::HazardHour>> {
        if start.minute().0.div_euclid(1440) % 2 != 0 {
            return None;
        }
        Stormy.hazard_hours(lat, lon, start, hours)
    }
    fn month_climate(
        &self,
        lat: f64,
        lon: f64,
        at: Instant,
    ) -> Option<we_hazards::local::MonthClimate> {
        Stormy.month_climate(lat, lon, at)
    }
}

/// stubs:S12: a catch-up day without hourly weather is a recorded gap, not a silent calm day.
#[test]
fn s12_catch_up_day_without_weather_is_a_gap() {
    let (mut st, _) = stormy_world(6);
    let mut or = WorldOracles::bare();
    or.weather = Some(Arc::new(Patchy));
    let mut d0 = first_day(&st, site_a());
    let clock = st.sites.get(site_a()).expect("site").clock(st.epoch);
    while clock.day_start(LocalDay(d0)).minute().0.div_euclid(1440) % 2 != 0 {
        d0 += 1;
    }
    let mut d1 = d0 + 6;
    while clock.day_start(LocalDay(d1)).minute().0.div_euclid(1440) % 2 != 0 {
        d1 += 1;
    }
    let (a0, a1) = (day_end(&st, site_a(), d0), day_end(&st, site_a(), d1));
    crate::hazards::local_day(&mut st, &or, site_a(), LocalDay(d0), a0);
    let ev = crate::hazards::local_day(&mut st, &or, site_a(), LocalDay(d1), a1);
    let gaps: Vec<&String> = ev
        .iter()
        .filter_map(|e| match e {
            SimEvent::Gap { code } if code.starts_with("sim.hazards.no_hourly_weather") => {
                Some(code)
            }
            _ => None,
        })
        .collect();
    assert!(!gaps.is_empty(), "{ev:?}");
}

/// A calm dry day every day, with hourly rows: nothing happens but what a test puts into the ledger.
struct CalmDays;
impl WeatherOracle for CalmDays {
    fn at(&self, lat: f64, lon: f64, at: Instant) -> Option<WeatherSample> {
        Mild.at(lat, lon, at)
    }
    fn hazard_hours(
        &self,
        _lat: f64,
        _lon: f64,
        _start: Instant,
        hours: u32,
    ) -> Option<Vec<HazardHour>> {
        Some(vec![HazardHour::calm(15.0, 60.0); hours as usize])
    }
    fn month_climate(&self, _lat: f64, _lon: f64, _at: Instant) -> Option<MonthClimate> {
        Some(MonthClimate {
            precip_mm: 60.0,
            norm_precip_mm: 60.0,
            spi3: 0.0,
        })
    }
}

const HOUSE: PlaceId = PlaceId(301);
const ROOM: PlaceId = PlaceId(302);
const YARD: PlaceId = PlaceId(303);
const FIELD: PlaceId = PlaceId(304);
const SQUARE: PlaceId = PlaceId(305);
const WORKSHOP: PlaceId = PlaceId(306);

/// The house everybody of site A lives in (hall, room and yard), a field, the square and a workshop.
fn hazard_graph() -> PlaceGraph {
    let inside = |id: PlaceId, kind: PlaceKind| Place {
        parent: Some(HOUSE),
        ..spot(id, kind, Light::Indoor)
    };
    let places = vec![
        spot(HOUSE, PlaceKind::Hall, Light::Indoor),
        inside(ROOM, PlaceKind::Room),
        Place {
            parent: Some(HOUSE),
            ..spot(YARD, PlaceKind::Yard, Light::Outdoor)
        },
        spot(FIELD, PlaceKind::Field, Light::Outdoor),
        spot(SQUARE, PlaceKind::Market, Light::Outdoor),
        spot(WORKSHOP, PlaceKind::Work, Light::Indoor),
    ];
    PlaceGraph {
        seed: we_core::id::WorldSeed(1),
        settlement: site_a(),
        places,
        links: Vec::new(),
        doors: Vec::new(),
        home: None,
        work: None,
    }
}

/// Where a person of a hazard test stands when the pass runs.
#[derive(Copy, Clone)]
enum Stand {
    In(PlaceId),
    /// On the way from the house to the field, since the start of the day.
    Road,
    /// No row in the whereabouts registry.
    NoRow,
}

/// In the room, in the field, on the square, in the workshop, and the fifth on the road.
const SPREAD: [Stand; 5] = [
    Stand::In(ROOM),
    Stand::In(FIELD),
    Stand::In(SQUARE),
    Stand::In(WORKSHOP),
    Stand::Road,
];

fn graph_oracles() -> WorldOracles {
    let mut or = WorldOracles::bare();
    or.weather = Some(Arc::new(CalmDays));
    or.roads = Some(Arc::new(GraphRoads {
        graphs: [(site_a(), hazard_graph())].into_iter().collect(),
        opts: Default::default(),
    }));
    or
}

/// The world of a seed whose five people of site A all live in the house and stand at `stands` all through
/// day `d` of the site.
fn housed_world(
    seed: u64,
    or: &WorldOracles,
    stands: [Stand; 5],
    d: i64,
) -> (WorldState, Vec<PersonId>) {
    let (mut st, _) = world(seed, or);
    let ids = st.residents(site_a());
    assert_eq!(ids.len(), 5);
    let start = day_end(&st, site_a(), d - 1);
    for (pid, stand) in ids.iter().zip(stands) {
        st.people.get_mut(*pid).expect("p").ext.home = Some(HOUSE);
        match stand {
            Stand::In(p) => place(&mut st, or, *pid, p),
            Stand::Road => {
                place(&mut st, or, *pid, HOUSE);
                st.whereabouts
                    .start_move(
                        ActorId::Person(*pid),
                        FIELD,
                        start,
                        Some(3.0 * 1440.0),
                        we_space::transport::TransportMode::Walk,
                    )
                    .expect("on the road");
            }
            Stand::NoRow => assert!(
                st.whereabouts.where_is(ActorId::Person(*pid)).is_none(),
                "a new person has no row"
            ),
        }
    }
    (st, ids)
}

/// Whether each person was hurt or killed.
fn hurt(st: &WorldState, ids: &[PersonId]) -> Vec<bool> {
    ids.iter()
        .map(|p| {
            let p = st.person(*p).expect("p");
            !p.core.alive || !p.body.as_ref().expect("body").wounds.is_empty()
        })
        .collect()
}

/// The gaps of people in no known place.
fn no_place_gaps(ev: &[SimEvent]) -> Vec<String> {
    ev.iter()
        .filter_map(|e| match e {
            SimEvent::Gap { code }
                if code.split(':').next() == Some(crate::hazards::NO_PLACE_GAP) =>
            {
                Some(code.clone())
            }
            _ => None,
        })
        .collect()
}

/// The gap of one person of site A.
fn no_place_gap(pid: PersonId) -> String {
    format!("{}:{pid:?}:{:?}", crate::hazards::NO_PLACE_GAP, site_a())
}

/// Whether the events have a gap of exactly this code (`no_place` is not `no_place_graph`).
fn has_gap(ev: &[SimEvent], code: &str) -> bool {
    ev.iter()
        .any(|e| matches!(e, SimEvent::Gap { code: c } if c.split(':').next() == Some(code)))
}

/// `hazard_day_of` for the event "only.x" and the people spread over the site.
fn hazard_day(data: HazardKind) -> (WorldState, Vec<PersonId>, Vec<SimEvent>) {
    hazard_day_of("only.x", data, SPREAD)
}

/// Site A on a calm day with the graph and one event at 10:00 of the day.
/// The state after the day, its people and its events.
fn hazard_day_of(
    id: &str,
    data: HazardKind,
    stands: [Stand; 5],
) -> (WorldState, Vec<PersonId>, Vec<SimEvent>) {
    let or = graph_oracles();
    let d = first_day(&world(71, &or).0, site_a());
    let (mut st, ids) = housed_world(71, &or, stands, d);
    let at = day_end(&st, site_a(), d);
    let s = st.sites.get_mut(site_a()).expect("site");
    s.hazard_site = Some(we_hazards::local::Site::flat(we_planet::Biome::Grassland));
    s.hazards.state.day = Some(d - 1);
    s.hazards.events.push(HazardEvent {
        id: id.to_string(),
        day: d,
        minute: 600,
        dur_min: 60,
        near: true,
        start: d * i64::from(s.day_min) + 600,
        data,
    });
    let ev = crate::hazards::local_day(&mut st, &or, site_a(), LocalDay(d), at);
    (st, ids, ev)
}

/// stubs:S12: people meet a hazard where they are, not at home: falling trees and lightning hurt who is in
/// the field, on the square or on the road, and spare who is in a room or at work under a roof.
#[test]
fn s12_an_outdoor_hazard_hurts_who_is_outdoors() {
    // A flash density that makes the strike on anybody in the open certain.
    let thunder = HazardKind::Thunder { hours: 3, ng: 1e6 };
    for data in [falling_trees(), thunder] {
        let (st, ids, ev) = hazard_day(data);
        assert_eq!(
            hurt(&st, &ids),
            [false, true, true, false, true],
            "room, field, square, workshop, road: {ev:?}"
        );
        assert!(
            !ev.iter()
                .any(|e| matches!(e, SimEvent::Gap { code } if code.starts_with("sim.hazards"))),
            "{ev:?}"
        );
    }
}

/// A storm that fells a tree on everybody in the open and leaves the buildings whole.
fn falling_trees() -> HazardKind {
    HazardKind::Storm {
        gust_ms: 20.0,
        level: 0,
        trees: 1.0,
        cover: 1.0,
    }
}

/// stubs:S12: who has no whereabouts row, or stands in a place the site does not have, is in no place and
/// is reported; the pass does not put him under the roof of his home.
#[test]
fn s12_a_person_in_no_known_place_is_a_gap_and_not_at_home() {
    let stands = [
        Stand::NoRow,
        Stand::In(PlaceId(999)),
        Stand::In(ROOM),
        Stand::In(HOUSE),
        Stand::In(WORKSHOP),
    ];
    let (st, ids, ev) = hazard_day_of("only.x", falling_trees(), stands);
    assert_eq!(hurt(&st, &ids), [true, true, false, false, false], "{ev:?}");
    assert!(has_gap(&ev, crate::hazards::NO_PLACE_GAP), "{ev:?}");
    // One gap for each person, not one for the site (space-place-graph#4).
    assert_eq!(
        no_place_gaps(&ev).into_iter().collect::<BTreeSet<_>>(),
        ids[..2].iter().map(|p| no_place_gap(*p)).collect(),
        "{ev:?}"
    );
    // Each of the two cases is reported by itself.
    for lost in [Stand::NoRow, Stand::In(PlaceId(999))] {
        let (_, _, ev) = hazard_day_of(
            "only.x",
            falling_trees(),
            [
                lost,
                Stand::In(ROOM),
                Stand::In(ROOM),
                Stand::In(ROOM),
                Stand::In(ROOM),
            ],
        );
        assert!(has_gap(&ev, crate::hazards::NO_PLACE_GAP), "{ev:?}");
    }
}

/// space-place-graph#4: who is lost on a later day is reported too, by each of the passes that ask where people
/// are, and a person already reported is not again. A traveller between two sites is no gap.
#[test]
fn s12_each_lost_person_is_one_gap() {
    use we_hazards::cataclysm::{example_planet, years_of, CataclysmWorld, ForcedEventSpec, Kind};
    let mut or = graph_oracles();
    let (st, _) = world(71, &or);
    let d = first_day(&st, site_a()) + 1;
    // It shakes the site for days.
    let quake = ForcedEventSpec::new(
        Kind::Earthquake,
        years_of(&st.epoch, day_end(&st, site_a(), d - 1)),
    )
    .at(45.0, 10.0)
    .with_scale(5)
    .num("mw", 9.0)
    .flag("offshore", false);
    or.cataclysm = Some(Arc::new(
        CataclysmWorld::new(3, example_planet(3, 8e9, 48), vec![], vec![quake])
            .expect("cataclysm world"),
    ));
    type Pass = fn(&mut WorldState, &WorldOracles, LocalDay, Instant) -> Vec<SimEvent>;
    let passes: [Pass; 3] = [
        |st, or, day, at| crate::hazards::local_day(st, or, site_a(), day, at),
        |st, or, day, at| crate::hazards::cataclysm_day(st, or, site_a(), day, at),
        |st, or, day, at| crate::wide::house_fires(st, or, site_a(), day, at, 1.0),
    ];
    for (n, pass) in passes.into_iter().enumerate() {
        // A world whose second person lives through the first day.
        let second_lives = (71..171).any(|seed| {
            let (mut st, ids) = housed_world(seed, &or, [Stand::In(ROOM); 5], d);
            st.sites.get_mut(site_a()).expect("site").hazard_site =
                Some(we_hazards::local::Site::flat(we_planet::Biome::Grassland));
            // The last one has left for another site.
            st.whereabouts
                .depart(ActorId::Person(ids[4]), st.now)
                .expect("on the road");
            st.whereabouts.remove(ActorId::Person(ids[0]));
            let at = day_end(&st, site_a(), d);
            let ev = pass(&mut st, &or, LocalDay(d), at);
            assert_eq!(
                no_place_gaps(&ev),
                [no_place_gap(ids[0])],
                "pass {n}, seed {seed}: {ev:?}"
            );
            if !st.person(ids[1]).expect("p").core.alive {
                return false;
            }
            st.whereabouts.remove(ActorId::Person(ids[1]));
            let at = day_end(&st, site_a(), d + 1);
            let ev = pass(&mut st, &or, LocalDay(d + 1), at);
            assert_eq!(
                no_place_gaps(&ev),
                [no_place_gap(ids[1])],
                "pass {n}, seed {seed}: {ev:?}"
            );
            true
        });
        assert!(second_lives, "pass {n}");
    }
}

/// NEW:wildfire-rate (DECISIONS 65): a season of daily dry thunder does not fill the heads of the people: the
/// weather itself is logged and not told, a far fire is told once.
#[test]
fn a_season_of_storms_is_not_a_rumour_a_day() {
    const DAYS: i64 = 40;
    let (mut st, or) = stormy_world(5);
    for (i, pid) in st.residents(site_a()).into_iter().enumerate() {
        let home = PlaceId(900 + i as u64);
        st.people.get_mut(pid).expect("p").ext.home = Some(home);
        place(&mut st, &or, pid, home);
    }
    let d0 = first_day(&st, site_a());
    let mut thunder = 0;
    for d in d0..d0 + DAYS {
        let at = day_end(&st, site_a(), d);
        let ev = crate::hazards::local_day(&mut st, &or, site_a(), LocalDay(d), at);
        thunder += ev.iter().filter(|e| matches!(e, SimEvent::Hazard { kind, detail, .. } if kind == "event" && detail.starts_with("thunder."))).count();
    }
    assert_eq!(thunder as i64, DAYS, "the weather is on record");
    let told = &st.sites.get(site_a()).expect("site").wide.told;
    let count = |kind: &str| {
        told.iter()
            .filter(|f| f.starts_with(&format!("hazard.{kind}.d")))
            .count()
    };
    // Only a struck person or a roof set on fire is told, and either is rare.
    assert!(count("lightning") * 10 <= DAYS as usize, "{told:?}");
    assert!(count("wildfire") * 2 <= DAYS as usize, "{told:?}");
}

/// stubs:S12: the collapse of the home does not hurt who is at work, but he loses the home.
#[test]
fn s12_a_person_at_work_loses_a_collapsed_home_unhurt() {
    // Too weak to knock anybody down: only a collapse hurts.
    let quake = HazardKind::Quake {
        mw: 6.0,
        dist_km: 20.0,
        mmi: 6.5,
        collapse: 0.5,
        main: true,
        level: 0,
    };
    let level = |st: &WorldState, p: PlaceId| {
        st.sites
            .get(site_a())
            .expect("site")
            .hazards
            .damage
            .get(&p)
            .map(|d| d.level)
    };
    // The first event whose dice bring the house down and leave the workshop standing.
    let found = (0..64).find_map(|n| {
        let id = format!("only.x{n}");
        let (st, ids, ev) = hazard_day_of(&id, quake.clone(), [Stand::In(WORKSHOP); 5]);
        (level(&st, HOUSE) == Some(4) && level(&st, WORKSHOP).is_none())
            .then_some((id, st, ids, ev))
    });
    let (id, st, ids, ev) = found.expect("one event of 64 fells the house alone");
    assert_eq!(hurt(&st, &ids), [false; 5], "{ev:?}");
    assert!(
        ids.iter()
            .all(|p| st.person(*p).expect("p").ext.displaced.is_some()),
        "{ev:?}"
    );
    assert_eq!(
        ev.iter()
            .filter(|e| matches!(e, SimEvent::Displaced { .. }))
            .count(),
        5,
        "{ev:?}"
    );
    // The same collapse hurts the people who are in the house.
    let (st, ids, ev) = hazard_day_of(&id, quake, [Stand::In(HOUSE); 5]);
    assert!(hurt(&st, &ids).contains(&true), "{ev:?}");
}

/// stubs:S12: the same day gives the same events and the same world.
#[test]
fn s12_a_hazard_day_is_deterministic() {
    let run = || {
        let (st, _, ev) = hazard_day(falling_trees());
        (st.fingerprint().expect("fp"), ev)
    };
    assert_eq!(run(), run());
}

/// stubs:S12: a cataclysm spares by the roof a person is under, not by the home he has: of people with the
/// same home the ones in a room die less than the ones in the field, on the road or in no known place.
#[test]
fn s12_cataclysm_shelter_is_the_roof_a_person_is_under() {
    use we_hazards::cataclysm::{example_planet, years_of, CataclysmWorld, ForcedEventSpec, Kind};
    // Worlds start at minute 10 000; ten great quakes strike under the site 600 minutes later and shake
    // it for days. The day looked at is the one after, all of it inside the shaking.
    let strike = Instant::at_minute(10_000 + 600);
    let mut or = graph_oracles();
    let (st, _) = world(1, &or);
    let d = st
        .sites
        .get(site_a())
        .expect("site")
        .clock(st.epoch)
        .local(strike)
        .day
        .0
        + 1;
    let spec = ForcedEventSpec::new(Kind::Earthquake, years_of(&st.epoch, strike))
        .at(45.0, 10.0)
        .with_scale(5)
        .num("mw", 9.0)
        .flag("offshore", false);
    or.cataclysm = Some(Arc::new(
        CataclysmWorld::new(3, example_planet(3, 8e9, 48), vec![], vec![spec; 10])
            .expect("cataclysm world"),
    ));
    let dead = |seed: u64, stand: Stand| {
        let (mut st, ids) = housed_world(seed, &or, [stand; 5], d);
        let at = day_end(&st, site_a(), d);
        let ev = crate::hazards::cataclysm_day(&mut st, &or, site_a(), LocalDay(d), at);
        let lost = matches!(stand, Stand::NoRow);
        assert_eq!(has_gap(&ev, crate::hazards::NO_PLACE_GAP), lost, "{ev:?}");
        ids.into_iter()
            .filter(|p| !st.person(*p).expect("p").core.alive)
            .collect::<std::collections::BTreeSet<PersonId>>()
    };
    let mut spared = false;
    for seed in 0..100 {
        let (room, field) = (dead(seed, Stand::In(ROOM)), dead(seed, Stand::In(FIELD)));
        assert!(room.is_subset(&field), "seed {seed}: {room:?} {field:?}");
        assert_eq!(dead(seed, Stand::Road), field, "seed {seed}");
        assert_eq!(dead(seed, Stand::NoRow), field, "seed {seed}");
        if room != field {
            spared = true;
            break;
        }
    }
    assert!(spared, "in 100 worlds no roof saved anybody");
}

/// stubs:S12: a front that burns the field and spares the houses drives out who is in the field, and he
/// keeps his home.
#[test]
fn s12_a_flight_from_the_field_keeps_the_home() {
    let front = |bldg_p: f64| HazardKind::WildfireReach {
        fire: "wf1".into(),
        fuel: we_hazards::physics::Fuel::Grass,
        moisture: 5.0,
        ros: 0.5,
        bearing: 90.0,
        bldg_p,
    };
    let fled = |ev: &[SimEvent]| {
        ev.iter()
            .filter_map(|e| match e {
                SimEvent::Hazard { kind, detail, .. } if kind == "fled" => Some(detail.clone()),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let lost = |st: &WorldState, ids: &[PersonId]| {
        ids.iter()
            .filter(|p| st.person(**p).expect("p").ext.displaced.is_some())
            .count()
    };

    let (st, ids, ev) = hazard_day(front(0.0));
    assert_eq!(fled(&ev), vec![format!("only.x:{:?}", ids[1])], "{ev:?}");
    assert_eq!(lost(&st, &ids), 0);
    assert!(
        !ev.iter().any(|e| matches!(e, SimEvent::Displaced { .. })),
        "{ev:?}"
    );

    // With the houses burning as well, whoever lives there loses the home, wherever he is.
    let (st, ids, ev) = hazard_day(front(1.0));
    assert_eq!(
        fled(&ev),
        vec![
            format!("only.x:{:?}", ids[1]),
            format!("only.x:{:?}", ids[3])
        ],
        "field and workshop: {ev:?}"
    );
    assert_eq!(lost(&st, &ids), 5);
}

/// stubs:S12: rooms and the yard belong to the home, other places to none; a home the graph does not have
/// is still a roof.
#[test]
fn s12_hazard_places_are_those_of_the_graph() {
    let tent = PlaceId(900);
    let homes: std::collections::BTreeSet<PlaceId> = [HOUSE, tent].into_iter().collect();
    let none = std::collections::BTreeSet::new();
    let rows = crate::hazards::places_of(Some(&hazard_graph()), &homes, &none, |_| false);
    let got: Vec<(PlaceId, bool, Option<PlaceId>, bool)> = rows
        .iter()
        .map(|p| (p.id, p.indoor, p.home, p.ground_burns))
        .collect();
    assert_eq!(
        got,
        vec![
            (HOUSE, true, Some(HOUSE), false),
            (ROOM, true, Some(HOUSE), false),
            (YARD, false, Some(HOUSE), true),
            (FIELD, false, None, true),
            (SQUARE, false, None, false),
            (WORKSHOP, true, None, false),
            (tent, true, Some(tent), false),
        ]
    );
    let ids = |rows: Vec<crate::hazards::SitePlace>| rows.iter().map(|p| p.id).collect::<Vec<_>>();
    assert_eq!(
        ids(crate::hazards::places_of(None, &homes, &none, |_| false)),
        vec![HOUSE, tent]
    );
    // A home its people left before is no place, nor are its room and yard; nor is any other ruin.
    let (tents, house) = ([tent].into_iter().collect(), [HOUSE].into_iter().collect());
    assert_eq!(
        ids(crate::hazards::places_of(
            Some(&hazard_graph()),
            &tents,
            &house,
            |p| p.id == WORKSHOP
        )),
        vec![FIELD, SQUARE, tent]
    );
}

/// stubs:S12: without the graph, or without a place of the people, the day says so.
#[test]
fn s12_unknown_places_are_gaps() {
    let mut or = WorldOracles::bare();
    or.weather = Some(Arc::new(CalmDays));
    let (mut st, _) = world(72, &or);
    st.sites.get_mut(site_a()).expect("site").hazard_site =
        Some(we_hazards::local::Site::flat(we_planet::Biome::Grassland));
    let d = first_day(&st, site_a());
    let at = day_end(&st, site_a(), d);
    let ev = crate::hazards::local_day(&mut st, &or, site_a(), LocalDay(d), at);
    for code in [crate::hazards::NO_GRAPH_GAP, crate::hazards::NO_PLACE_GAP] {
        assert!(has_gap(&ev, code), "{code}: {ev:?}");
    }
}

/// A day of weather that is `base` C except for `hot` C between `from` and `to` (the four
/// quarter-day samples of the old daily tick never fall in that window).
struct HotHours {
    base: f64,
    hot: f64,
    from: Instant,
    to: Instant,
}

/// The storms of `Stormy`, wet on two days of five, so the weather class of a site keeps changing.
struct WetSpells;

mod contest_matches_its_record;
use contest_matches_its_record::*;

mod wspec09_the_body_follows_the_weather_wit;
use wspec09_the_body_follows_the_weather_wit::*;

mod spec5_05_the_address_decides_flat_or_hou;
use spec5_05_the_address_decides_flat_or_hou::*;

mod f4_a_person_caught_in_a_quake_flees_home;
use f4_a_person_caught_in_a_quake_flees_home::*;
