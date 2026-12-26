//! Integration v2 regression tests of we-sim (each fails without its fix; ids name the finding).
use crate::action::{self, NoExecutor};
use crate::state::{ControlKind, Relation};
use we_contracts::effect::{Effect, Location, Party};
use we_core::id::PlaceId;
use we_core::units::Money;
use crate::events::SimEvent;
use crate::oracles::{GraphRoads, WeatherOracle, WeatherSample, WorldOracles};
use crate::state::WorldState;
use crate::tests::{oracles, req, site_a, site_b, spot, stormy_world, with_args, world, Mild, Stormy};
use std::collections::BTreeSet;
use std::sync::Arc;
use we_contracts::scales::{Light, PlaceKind};
use we_contracts::space::{Address, Place, PlaceGraph};
use we_core::id::{ActorId, PersonId, SiteId};
use we_core::time::{Instant, LocalDay};
use we_hazards::local::{HazardEvent, HazardHour, HazardKind, MonthClimate};

/// The end of local day `d` of `site` (the instant the daily pipeline settles it).
fn day_end(st: &WorldState, site: SiteId, d: i64) -> Instant {
    st.sites.get(site).expect("site").clock(st.epoch).day_start(LocalDay(d + 1))
}

fn first_day(st: &WorldState, site: SiteId) -> i64 {
    st.sites.get(site).expect("site").clock(st.epoch).local(st.now).day.0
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
    let bearings = |s: SiteId| -> Vec<f64> { st.sites.get(s).expect("site").hazards.state.fires.iter().map(|f| f.bearing_deg).collect() };
    let (a, b) = (bearings(site_a()), bearings(site_b()));
    assert!(!a.is_empty() && !b.is_empty(), "lightning lit fires at both sites: {a:?} {b:?}");
    assert_ne!(a, b, "same dice at two sites");
    let mut sorted_a = a.clone();
    sorted_a.sort_by(f64::total_cmp);
    let mut sorted_b = b.clone();
    sorted_b.sort_by(f64::total_cmp);
    assert_ne!(sorted_a, sorted_b);
    // Still deterministic per site.
    assert_eq!(crate::hazards::site_dice(st.seed, site_a()), crate::hazards::site_dice(st.seed, site_a()));
}

/// Thunder on one day in six, otherwise the dry afternoons of `Stormy`.
struct SomeThunder;
impl WeatherOracle for SomeThunder {
    fn at(&self, lat: f64, lon: f64, at: Instant) -> Option<WeatherSample> {
        Mild.at(lat, lon, at)
    }
    fn hazard_hours(&self, lat: f64, lon: f64, start: Instant, hours: u32) -> Option<Vec<we_hazards::local::HazardHour>> {
        let d = start.minute().0.div_euclid(1440);
        let mut rows = Stormy.hazard_hours(lat, lon, start, hours)?;
        for r in &mut rows {
            r.thunder = r.thunder && d % 6 == 0;
            r.storm = r.thunder;
        }
        Some(rows)
    }
    fn month_climate(&self, lat: f64, lon: f64, at: Instant) -> Option<we_hazards::local::MonthClimate> {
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
        if st.sites.get(site_a()).expect("site").clock(st.epoch).day_start(LocalDay(d)).minute().0.div_euclid(1440) % 6 == 0 {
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
    let homes: std::collections::BTreeSet<_> = st.residents(site_a()).into_iter().filter_map(|p| st.people.get(p).and_then(|p| p.ext.home)).collect();
    assert!(!homes.is_empty() && thunder_days > 100, "{} homes, {thunder_days} thunder days", homes.len());
    let rate = fires as f64 / (homes.len() as f64 * years as f64);
    assert!(rate < 1e-3, "{fires} lightning fires on {} homes in {years} years", homes.len());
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
    assert!(!ev.iter().any(|e| matches!(e, SimEvent::Gap { code } if code.starts_with("sim.hazards.skipped_days"))), "{ev:?}");
    let l = &st.sites.get(site_a()).expect("site").hazards;
    assert_eq!(l.state.day, Some(d0 + 10));
    let days: std::collections::BTreeSet<i64> = l.events.iter().map(|e| e.day).collect();
    assert!((d0 + 1..d0 + 10).all(|d| days.contains(&d)), "every missed day was stepped: {days:?}");
}

/// Stormy, but no hourly rows on odd days.
struct Patchy;
impl WeatherOracle for Patchy {
    fn at(&self, lat: f64, lon: f64, at: Instant) -> Option<WeatherSample> {
        Mild.at(lat, lon, at)
    }
    fn hazard_hours(&self, lat: f64, lon: f64, start: Instant, hours: u32) -> Option<Vec<we_hazards::local::HazardHour>> {
        if start.minute().0.div_euclid(1440) % 2 != 0 {
            return None;
        }
        Stormy.hazard_hours(lat, lon, start, hours)
    }
    fn month_climate(&self, lat: f64, lon: f64, at: Instant) -> Option<we_hazards::local::MonthClimate> {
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
    let gaps: Vec<&String> = ev.iter().filter_map(|e| match e {
        SimEvent::Gap { code } if code.starts_with("sim.hazards.no_hourly_weather") => Some(code),
        _ => None,
    }).collect();
    assert!(!gaps.is_empty(), "{ev:?}");
}

/// A calm dry day every day, with hourly rows: nothing happens but what a test puts into the ledger.
struct CalmDays;
impl WeatherOracle for CalmDays {
    fn at(&self, lat: f64, lon: f64, at: Instant) -> Option<WeatherSample> {
        Mild.at(lat, lon, at)
    }
    fn hazard_hours(&self, _lat: f64, _lon: f64, _start: Instant, hours: u32) -> Option<Vec<HazardHour>> {
        Some(vec![HazardHour::calm(15.0, 60.0); hours as usize])
    }
    fn month_climate(&self, _lat: f64, _lon: f64, _at: Instant) -> Option<MonthClimate> {
        Some(MonthClimate { precip_mm: 60.0, norm_precip_mm: 60.0, spi3: 0.0 })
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
    let inside = |id: PlaceId, kind: PlaceKind| Place { parent: Some(HOUSE), ..spot(id, kind, Light::Indoor) };
    let places = vec![
        spot(HOUSE, PlaceKind::Hall, Light::Indoor),
        inside(ROOM, PlaceKind::Room),
        Place { parent: Some(HOUSE), ..spot(YARD, PlaceKind::Yard, Light::Outdoor) },
        spot(FIELD, PlaceKind::Field, Light::Outdoor),
        spot(SQUARE, PlaceKind::Market, Light::Outdoor),
        spot(WORKSHOP, PlaceKind::Work, Light::Indoor),
    ];
    PlaceGraph { seed: we_core::id::WorldSeed(1), settlement: site_a(), places, links: Vec::new(), doors: Vec::new(), home: None, work: None }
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
const SPREAD: [Stand; 5] = [Stand::In(ROOM), Stand::In(FIELD), Stand::In(SQUARE), Stand::In(WORKSHOP), Stand::Road];

fn graph_oracles() -> WorldOracles {
    let mut or = WorldOracles::bare();
    or.weather = Some(Arc::new(CalmDays));
    or.roads = Some(Arc::new(GraphRoads { graphs: [(site_a(), hazard_graph())].into_iter().collect(), opts: Default::default() }));
    or
}

/// The world of a seed whose five people of site A all live in the house and stand at `stands` all through
/// day `d` of the site.
fn housed_world(seed: u64, or: &WorldOracles, stands: [Stand; 5], d: i64) -> (WorldState, Vec<PersonId>) {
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
                st.whereabouts.start_move(ActorId::Person(*pid), FIELD, start, Some(3.0 * 1440.0), we_space::transport::TransportMode::Walk).expect("on the road");
            }
            Stand::NoRow => assert!(st.whereabouts.where_is(ActorId::Person(*pid)).is_none(), "a new person has no row"),
        }
    }
    (st, ids)
}

/// Whether each person was hurt or killed.
fn hurt(st: &WorldState, ids: &[PersonId]) -> Vec<bool> {
    ids.iter().map(|p| {
        let p = st.person(*p).expect("p");
        !p.core.alive || !p.body.as_ref().expect("body").wounds.is_empty()
    }).collect()
}

/// The gaps of people in no known place.
fn no_place_gaps(ev: &[SimEvent]) -> Vec<String> {
    ev.iter().filter_map(|e| match e {
        SimEvent::Gap { code } if code.split(':').next() == Some(crate::hazards::NO_PLACE_GAP) => Some(code.clone()),
        _ => None,
    }).collect()
}

/// The gap of one person of site A.
fn no_place_gap(pid: PersonId) -> String {
    format!("{}:{pid:?}:{:?}", crate::hazards::NO_PLACE_GAP, site_a())
}

/// Whether the events have a gap of exactly this code (`no_place` is not `no_place_graph`).
fn has_gap(ev: &[SimEvent], code: &str) -> bool {
    ev.iter().any(|e| matches!(e, SimEvent::Gap { code: c } if c.split(':').next() == Some(code)))
}

/// `hazard_day_of` for the event "only.x" and the people spread over the site.
fn hazard_day(data: HazardKind) -> (WorldState, Vec<PersonId>, Vec<SimEvent>) {
    hazard_day_of("only.x", data, SPREAD)
}

/// Site A on a calm day with the graph and one event at 10:00 of the day.
/// The state after the day, its people and its events.
fn hazard_day_of(id: &str, data: HazardKind, stands: [Stand; 5]) -> (WorldState, Vec<PersonId>, Vec<SimEvent>) {
    let or = graph_oracles();
    let d = first_day(&world(71, &or).0, site_a());
    let (mut st, ids) = housed_world(71, &or, stands, d);
    let at = day_end(&st, site_a(), d);
    let s = st.sites.get_mut(site_a()).expect("site");
    s.hazard_site = Some(we_hazards::local::Site::flat(we_planet::Biome::Grassland));
    s.hazards.state.day = Some(d - 1);
    s.hazards.events.push(HazardEvent { id: id.to_string(), day: d, minute: 600, dur_min: 60, near: true, start: d * i64::from(s.day_min) + 600, data });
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
        assert_eq!(hurt(&st, &ids), [false, true, true, false, true], "room, field, square, workshop, road: {ev:?}");
        assert!(!ev.iter().any(|e| matches!(e, SimEvent::Gap { code } if code.starts_with("sim.hazards"))), "{ev:?}");
    }
}

/// A storm that fells a tree on everybody in the open and leaves the buildings whole.
fn falling_trees() -> HazardKind {
    HazardKind::Storm { gust_ms: 20.0, level: 0, trees: 1.0, cover: 1.0 }
}

/// stubs:S12: who has no whereabouts row, or stands in a place the site does not have, is in no place and
/// is reported; the pass does not put him under the roof of his home.
#[test]
fn s12_a_person_in_no_known_place_is_a_gap_and_not_at_home() {
    let stands = [Stand::NoRow, Stand::In(PlaceId(999)), Stand::In(ROOM), Stand::In(HOUSE), Stand::In(WORKSHOP)];
    let (st, ids, ev) = hazard_day_of("only.x", falling_trees(), stands);
    assert_eq!(hurt(&st, &ids), [true, true, false, false, false], "{ev:?}");
    assert!(has_gap(&ev, crate::hazards::NO_PLACE_GAP), "{ev:?}");
    // One gap for each person, not one for the site (space-place-graph#4).
    assert_eq!(no_place_gaps(&ev).into_iter().collect::<BTreeSet<_>>(), ids[..2].iter().map(|p| no_place_gap(*p)).collect(), "{ev:?}");
    // Each of the two cases is reported by itself.
    for lost in [Stand::NoRow, Stand::In(PlaceId(999))] {
        let (_, _, ev) = hazard_day_of("only.x", falling_trees(), [lost, Stand::In(ROOM), Stand::In(ROOM), Stand::In(ROOM), Stand::In(ROOM)]);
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
    let quake = ForcedEventSpec::new(Kind::Earthquake, years_of(&st.epoch, day_end(&st, site_a(), d - 1))).at(45.0, 10.0).with_scale(5).num("mw", 9.0).flag("offshore", false);
    or.cataclysm = Some(Arc::new(CataclysmWorld::new(3, example_planet(3, 8e9, 48), vec![], vec![quake]).expect("cataclysm world")));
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
            st.sites.get_mut(site_a()).expect("site").hazard_site = Some(we_hazards::local::Site::flat(we_planet::Biome::Grassland));
            // The last one has left for another site.
            st.whereabouts.depart(ActorId::Person(ids[4]), st.now).expect("on the road");
            st.whereabouts.remove(ActorId::Person(ids[0]));
            let at = day_end(&st, site_a(), d);
            let ev = pass(&mut st, &or, LocalDay(d), at);
            assert_eq!(no_place_gaps(&ev), [no_place_gap(ids[0])], "pass {n}, seed {seed}: {ev:?}");
            if !st.person(ids[1]).expect("p").core.alive {
                return false;
            }
            st.whereabouts.remove(ActorId::Person(ids[1]));
            let at = day_end(&st, site_a(), d + 1);
            let ev = pass(&mut st, &or, LocalDay(d + 1), at);
            assert_eq!(no_place_gaps(&ev), [no_place_gap(ids[1])], "pass {n}, seed {seed}: {ev:?}");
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
    let count = |kind: &str| told.iter().filter(|f| f.starts_with(&format!("hazard.{kind}.d"))).count();
    // Only a struck person or a roof set on fire is told, and either is rare.
    assert!(count("lightning") * 10 <= DAYS as usize, "{told:?}");
    assert!(count("wildfire") * 2 <= DAYS as usize, "{told:?}");
}

/// stubs:S12: the collapse of the home does not hurt who is at work, but he loses the home.
#[test]
fn s12_a_person_at_work_loses_a_collapsed_home_unhurt() {
    // Too weak to knock anybody down: only a collapse hurts.
    let quake = HazardKind::Quake { mw: 6.0, dist_km: 20.0, mmi: 6.5, collapse: 0.5, main: true, level: 0 };
    let level = |st: &WorldState, p: PlaceId| st.sites.get(site_a()).expect("site").hazards.damage.get(&p).map(|d| d.level);
    // The first event whose dice bring the house down and leave the workshop standing.
    let found = (0..64).find_map(|n| {
        let id = format!("only.x{n}");
        let (st, ids, ev) = hazard_day_of(&id, quake.clone(), [Stand::In(WORKSHOP); 5]);
        (level(&st, HOUSE) == Some(4) && level(&st, WORKSHOP).is_none()).then_some((id, st, ids, ev))
    });
    let (id, st, ids, ev) = found.expect("one event of 64 fells the house alone");
    assert_eq!(hurt(&st, &ids), [false; 5], "{ev:?}");
    assert!(ids.iter().all(|p| st.person(*p).expect("p").ext.displaced.is_some()), "{ev:?}");
    assert_eq!(ev.iter().filter(|e| matches!(e, SimEvent::Displaced { .. })).count(), 5, "{ev:?}");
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
    let d = st.sites.get(site_a()).expect("site").clock(st.epoch).local(strike).day.0 + 1;
    let spec = ForcedEventSpec::new(Kind::Earthquake, years_of(&st.epoch, strike)).at(45.0, 10.0).with_scale(5).num("mw", 9.0).flag("offshore", false);
    or.cataclysm = Some(Arc::new(CataclysmWorld::new(3, example_planet(3, 8e9, 48), vec![], vec![spec; 10]).expect("cataclysm world")));
    let dead = |seed: u64, stand: Stand| {
        let (mut st, ids) = housed_world(seed, &or, [stand; 5], d);
        let at = day_end(&st, site_a(), d);
        let ev = crate::hazards::cataclysm_day(&mut st, &or, site_a(), LocalDay(d), at);
        let lost = matches!(stand, Stand::NoRow);
        assert_eq!(has_gap(&ev, crate::hazards::NO_PLACE_GAP), lost, "{ev:?}");
        ids.into_iter().filter(|p| !st.person(*p).expect("p").core.alive).collect::<std::collections::BTreeSet<PersonId>>()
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
    let front = |bldg_p: f64| HazardKind::WildfireReach { fire: "wf1".into(), fuel: we_hazards::physics::Fuel::Grass, moisture: 5.0, ros: 0.5, bearing: 90.0, bldg_p };
    let fled = |ev: &[SimEvent]| ev.iter().filter_map(|e| match e {
        SimEvent::Hazard { kind, detail, .. } if kind == "fled" => Some(detail.clone()),
        _ => None,
    }).collect::<Vec<_>>();
    let lost = |st: &WorldState, ids: &[PersonId]| ids.iter().filter(|p| st.person(**p).expect("p").ext.displaced.is_some()).count();

    let (st, ids, ev) = hazard_day(front(0.0));
    assert_eq!(fled(&ev), vec![format!("only.x:{:?}", ids[1])], "{ev:?}");
    assert_eq!(lost(&st, &ids), 0);
    assert!(!ev.iter().any(|e| matches!(e, SimEvent::Displaced { .. })), "{ev:?}");

    // With the houses burning as well, whoever lives there loses the home, wherever he is.
    let (st, ids, ev) = hazard_day(front(1.0));
    assert_eq!(fled(&ev), vec![format!("only.x:{:?}", ids[1]), format!("only.x:{:?}", ids[3])], "field and workshop: {ev:?}");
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
    let got: Vec<(PlaceId, bool, Option<PlaceId>, bool)> = rows.iter().map(|p| (p.id, p.indoor, p.home, p.ground_burns)).collect();
    assert_eq!(got, vec![
        (HOUSE, true, Some(HOUSE), false),
        (ROOM, true, Some(HOUSE), false),
        (YARD, false, Some(HOUSE), true),
        (FIELD, false, None, true),
        (SQUARE, false, None, false),
        (WORKSHOP, true, None, false),
        (tent, true, Some(tent), false),
    ]);
    let ids = |rows: Vec<crate::hazards::SitePlace>| rows.iter().map(|p| p.id).collect::<Vec<_>>();
    assert_eq!(ids(crate::hazards::places_of(None, &homes, &none, |_| false)), vec![HOUSE, tent]);
    // A home its people left before is no place, nor are its room and yard; nor is any other ruin.
    let (tents, house) = ([tent].into_iter().collect(), [HOUSE].into_iter().collect());
    assert_eq!(ids(crate::hazards::places_of(Some(&hazard_graph()), &tents, &house, |p| p.id == WORKSHOP)), vec![FIELD, SQUARE, tent]);
}

/// stubs:S12: without the graph, or without a place of the people, the day says so.
#[test]
fn s12_unknown_places_are_gaps() {
    let mut or = WorldOracles::bare();
    or.weather = Some(Arc::new(CalmDays));
    let (mut st, _) = world(72, &or);
    st.sites.get_mut(site_a()).expect("site").hazard_site = Some(we_hazards::local::Site::flat(we_planet::Biome::Grassland));
    let d = first_day(&st, site_a());
    let at = day_end(&st, site_a(), d);
    let ev = crate::hazards::local_day(&mut st, &or, site_a(), LocalDay(d), at);
    for code in [crate::hazards::NO_GRAPH_GAP, crate::hazards::NO_PLACE_GAP] {
        assert!(has_gap(&ev, code), "{code}: {ev:?}");
    }
}

/// life:WB-01: a body fed by the off-screen ration keeps its weight within 2 kg over 365
/// standard days, on short, standard and long local days, resting or lightly active.
#[test]
fn wb01_a_fed_adult_keeps_its_weight_over_a_standard_year() {
    use we_body::body::{Body, BodyAction, StepCtx};
    let or = WorldOracles::bare();
    for day_min in [1130u32, 1440, 1706] {
        for met in [None, Some(1.3)] {
            let ctx = StepCtx { day_min: f64::from(day_min), local_min: 0.0 };
            let seed = we_core::id::WorldSeed(3);
            let pid = PersonId(1);
            let prof = we_body::profile::make_profile(seed, pid, 30.0, Some(we_contracts::scales::Sex::Male), None, false, &we_body::profile::PopulationParams::default(), &[], &or.body).expect("profile");
            let mut b = Body::new(ActorId::Person(pid), seed, prof, Instant::at_minute(0), &ctx, &or.body).expect("body");
            let kg0 = b.needs.reserves.kg;
            let days = (365.0 * 1440.0 / f64::from(day_min)).ceil() as i64;
            let env = we_contracts::body::BodyEnv::default();
            for _ in 0..days {
                crate::daily::ration(&mut b, &or.cfg, &or.body, f64::from(day_min), met);
                let mut sink = Vec::new();
                b.step(f64::from(day_min) * 60.0, &env, &BodyAction { met, ..BodyAction::default() }, &ctx, &or.body, &mut sink);
                assert!(b.vit.alive, "day_min {day_min} met {met:?}");
            }
            let kg = b.needs.reserves.kg;
            assert!((kg - kg0).abs() <= 2.0, "day_min {day_min} met {met:?}: {kg0:.1} -> {kg:.1} kg");
        }
    }
}

fn place(st: &mut WorldState, or: &WorldOracles, pid: PersonId, at: PlaceId) {
    let now = st.now;
    crate::effects::apply_effects(st, or, &[Effect::Move { who: ActorId::Person(pid), to: Location { place: at, pos: None } }], None, now).expect("move");
}

/// stubs:S11 + F12: a talk logs its tie changes, and a kin tie starts from its kin base.
#[test]
fn s11_talk_logs_tie_changes_from_the_kin_base() {
    let or = oracles(false);
    let (mut st, ids) = world(21, &or);
    let (head, mother) = (ids[0], ids[1]);
    // No tie stored yet between the two (as for kin met for the first time).
    for (a, b) in [(head, mother), (mother, head)] {
        if let Some(row) = st.ties.0.get_mut(&a) {
            row.remove(&b);
        }
    }
    let r = we_contracts::actions::ActionRequest { target: Some(we_contracts::actions::TargetRef::Actor(ActorId::Person(mother))), ..req(head, "talk") };
    let (out, ev) = action::run(&mut st, &or, &mut NoExecutor, &r, None);
    assert!(out.done, "{:?}", out.verdict);
    let changes: Vec<_> = ev.iter().filter_map(|e| match e {
        SimEvent::Mind(we_mind::events::MindEvent::TieChanged(t)) => Some(t.change),
        _ => None,
    }).collect();
    assert!(changes.iter().any(|c| c.a == head && c.b == mother), "{changes:?}");
    assert!(changes.iter().any(|c| c.a == mother && c.b == head), "{changes:?}");
    // The head-mother kin base is (35, 35) (`kin_bases_cover_household_kin_only`): +2 close from it.
    let close = st.ties.get(head, mother).expect("tie").close;
    assert_eq!(close, 37);
}

/// stubs:S11 (the same ordering for rent): a refused batch leaves no state change of the handler.
#[test]
fn s11_rent_is_not_marked_paid_when_the_payment_fails() {
    let or = oracles(false);
    let (mut st, ids) = world(22, &or);
    let me = ids[2];
    let today = st.clock_of(me).local(st.now).day;
    {
        let p = st.people.get_mut(me).expect("me");
        p.econ.wallet.cash = Money(10_000);
        // A landlord no store knows: the router refuses the payment.
        p.econ.home = Some(we_mind::person::money::Home { place: None, housing: we_mind::person::money::Housing::Rented, rent: Money(50), paid_to: LocalDay(today.0 - 3), landlord: Party::Person(PersonId(987_654_321)) });
    }
    let before = st.people.get(me).expect("me").econ.home.clone();
    let (out, _) = action::run(&mut st, &or, &mut NoExecutor, &req(me, "pay_rent"), None);
    assert!(!out.done, "the payment to an unknown landlord fails");
    assert_eq!(st.people.get(me).expect("me").econ.home, before, "rent not marked paid");
}

/// spec-mind-perc:F2: sleep rolls and clears the success marks and reports the gains.
#[test]
fn f2_sleep_grows_marked_skills() {
    let or = oracles(false);
    let (mut st, ids) = world(23, &or);
    let me = ids[3];
    use we_core::scale::SkillId;
    let marked = [SkillId::CRAFT, SkillId::ATTENTION, SkillId::STEALTH, SkillId::DECEPTION, SkillId::INSIGHT, SkillId::WRESTLING];
    st.people.get_mut(me).expect("me").mind.marks.extend(marked);
    let (out, ev) = action::run(&mut st, &or, &mut NoExecutor, &req(me, "sleep"), None);
    assert!(out.done, "{:?}", out.verdict);
    let p = st.people.get(me).expect("me");
    assert!(p.mind.marks.is_empty(), "marks cleared");
    let gains: Vec<_> = ev.iter().filter_map(|e| match e {
        SimEvent::Mind(we_mind::events::MindEvent::SkillGained(g)) => Some((g.skill, g.gain)),
        _ => None,
    }).collect();
    assert!(!gains.is_empty(), "six marked skills, none grew");
    for (s, g) in gains {
        assert!(g > 0 && p.mind.learned.contains_key(&s));
    }
}

/// spec-world:WSPEC-02: a contest verb is decided by its p6 contest rule; a lie that is seen
/// through is not done, and the listener remembers it.
#[test]
fn wspec02_a_lie_seen_through_is_not_done() {
    let or = oracles(false);
    let (mut st, ids) = world(24, &or);
    let (me, other) = (ids[2], ids[1]);
    let mut lost = 0;
    for i in 0..6 {
        let mut r = with_args(req(me, "lie"), serde_json::json!({"plausibility": -40, "evidence": 40}));
        r.versus = Some(ActorId::Person(other));
        r.key = format!("lie{i}");
        let (out, _) = action::run(&mut st, &or, &mut NoExecutor, &r, None);
        assert!(out.n > 0);
        if !out.done {
            lost += 1;
            assert_eq!(out.verdict.reason.as_ref().map(|c| c.as_str()), Some("seen_through"));
        }
    }
    assert!(lost >= 5, "an implausible lie against all the evidence was believed {} of 6 times", 6 - lost);
    assert!(st.marks.lies.iter().any(|l| !l.believed), "the seen-through lie is recorded");
}

/// The check record, the degrees and the consequence (effects, failure reason) of one contest action,
/// next to the contest recomputed from the same sheets and the same dice key.
fn contest_matches_its_record(st: &mut WorldState, or: &WorldOracles, verb: &str, me: PersonId, other: PersonId, key: String) -> (Option<we_core::scale::Degree>, bool) {
    use we_checks::resolve::{act_key, Role};
    use we_checks::{DiceScope, DiceSource};
    // Non-zero and unequal: a lie that drops or swaps them is not the contest recomputed below.
    let (plausibility, evidence) = (15.0, 30.0);
    // Only a lie has arguments; those of another verb would be refused.
    let args = if verb == "lie" { serde_json::json!({"plausibility": plausibility, "evidence": evidence}) } else { serde_json::json!({}) };
    let mut r = with_args(req(me, verb), args);
    r.versus = Some(ActorId::Person(other));
    r.key = key;
    let start = st.now.max(Instant::at_minute(st.people.get(me).expect("me").plan.busy_until));
    let mine = action::sheet_of(st, or, me, start).expect("my sheet").expect("a body");
    let theirs = action::sheet_of(st, or, other, start).expect("their sheet").expect("a body");
    let (out, ev) = action::run(st, or, &mut NoExecutor, &r, None);
    assert!(out.n > 0, "{verb}: {:?}", out.verdict);
    let dice = DiceSource::new(st.seed, DiceScope::Act);
    let roll = act_key(out.n, Role::Actor).expect("a numbered action");
    let (own, versus, won) = match verb {
        "hide" => {
            let c = or.judge.stealth_vs_attention(&mine, &theirs, &dice, &roll, None, false, None, None).expect("hide");
            assert!(c.seek.is_none(), "passive attention does not roll");
            (Some(c.hide.degree()), None, !c.detected)
        }
        "lie" => {
            let c = or.judge.lie_vs_insight(&mine, &theirs, &dice, &roll, plausibility, evidence).expect("lie");
            assert!(c.barrier.is_none(), "{:?}", c.barrier);
            (c.lie.map(|x| x.degree()), c.probe.map(|x| x.degree()), c.believed)
        }
        "wrestle" => {
            let c = or.judge.force_vs_force(&mine, &theirs, &dice, &roll).expect("wrestle");
            assert_eq!(c.auto, c.a_check.is_none());
            (c.a_check.map(|x| x.degree()), c.b_check.map(|x| x.degree()), c.a_wins)
        }
        _ => panic!("not a contest verb: {verb}"),
    };
    let check = out.check.as_ref().expect("check record");
    let recorded = |k: &str| check.get(k).and_then(|v| v.get().as_i64());
    let n = out.n;
    assert_eq!(check.get("won").and_then(|v| v.get().as_bool()), Some(won), "{verb} {n}: won");
    assert_eq!(out.done, won, "{verb} {n}: {:?}", out.verdict);
    // What the contest did: the effects and the reason of a loss. A lost hide ends the hidden mark and
    // a listener knows it was lied to; a lost wrestle leaves no effect.
    let (me, other) = (ActorId::Person(me), ActorId::Person(other));
    let (effect, lost_reason) = match verb {
        "hide" => (Some(Effect::Hidden { who: me, from: Some(other), hidden: won }), "detected"),
        "lie" => (Some(Effect::Lie { speaker: me, listener: other, believed: won }), "seen_through"),
        "wrestle" => (won.then_some(Effect::Grab { who: me, target: other, on: true }), "overpowered"),
        _ => panic!("not a contest verb: {verb}"),
    };
    // The pipeline adds one Time effect to every action.
    let did: Vec<&Effect> = out.effects.iter().filter(|e| !matches!(e, Effect::Time { .. })).collect();
    assert_eq!(did, effect.iter().collect::<Vec<_>>(), "{verb} {n}: effects, won {won}");
    assert_eq!(out.verdict.reason.as_ref().map(|c| c.as_str()), (!won).then_some(lost_reason), "{verb} {n}: reason");
    assert_eq!(out.degree, own, "{verb} {n}: degree");
    assert_eq!(recorded("degree"), own.map(|d| i64::from(d.value())), "{verb} {n}: recorded degree");
    assert_eq!(check.contains_key("degree"), own.is_some());
    assert_eq!(recorded("versus_degree"), versus.map(|d| i64::from(d.value())), "{verb} {n}: versus degree");
    assert_eq!(check.contains_key("versus_degree"), versus.is_some());
    let logged = ev.iter().find_map(|e| match e {
        SimEvent::Action { n: k, degree, check, versus, .. } if *k == n => Some((*degree, check.clone(), *versus)),
        _ => None,
    });
    assert_eq!(logged, Some((own, out.check.clone(), Some(other))), "{verb} {n}: logged degree, record and opponent");
    (own, won)
}

/// C6 / stubs:S19: the record of a contest verb (won, both degrees) is the contest that decided it
/// (w1 3.7.1 step 5), not a second, independent opposed roll, and its effects and failure reason
/// follow from that contest.
#[test]
fn c6_a_contest_verb_records_the_contest_that_decided_it() {
    use we_core::scale::SkillId;
    let or = oracles(false);
    let (mut st, ids) = world(27, &or);
    let (me, other) = (ids[2], ids[1]);
    st.people.get_mut(me).expect("me").mind.learned.extend([(SkillId::STEALTH, 60), (SkillId::DECEPTION, 60), (SkillId::WRESTLING, 50)]);
    st.people.get_mut(other).expect("other").mind.learned.extend([(SkillId::ATTENTION, 40), (SkillId::INSIGHT, 40), (SkillId::WRESTLING, 50)]);
    for verb in ["lie", "wrestle", "hide"] {
        let mut wins = 0;
        for i in 0..60 {
            let (own, won) = contest_matches_its_record(&mut st, &or, verb, me, other, format!("{verb}{i}"));
            assert!(own.is_some(), "{verb}: two adults roll");
            wins += usize::from(won);
        }
        assert!(wins > 0 && wins < 60, "{verb}: both outcomes occur: {wins} of 60 won");
    }
}

/// C6: a force contest decided by physics (p6 3.13, ratio of 8 or more) has no degrees to record.
#[test]
fn c6_a_force_contest_without_dice_records_no_degree() {
    let or = oracles(false);
    let (mut st, ids) = world(28, &or);
    let mut init = crate::state::PersonInit::new("baby", site_a());
    init.age = Some(0.5);
    let (baby, _) = st.add_person(&or, init).expect("baby");
    let (own, won) = contest_matches_its_record(&mut st, &or, "wrestle", ids[2], baby, "grab_baby".to_string());
    assert_eq!(own, None, "no dice were rolled");
    assert!(won, "an adult holds a baby");
}

/// C6: a lie to a listener who cannot understand it is no contest (p6 3.13 speech barrier): the action
/// fails, and its record names the skill but neither a degree nor a winner.
#[test]
fn c6_a_lie_that_is_not_understood_records_no_contest() {
    use we_checks::contests::{speech_barrier, Barrier};
    let or = oracles(false);
    let (mut st, ids) = world(29, &or);
    let me = ids[2];
    let mut init = crate::state::PersonInit::new("baby", site_a());
    init.age = Some(0.5);
    let (baby, _) = st.add_person(&or, init).expect("baby");
    let mine = action::sheet_of(&st, &or, me, st.now).expect("my sheet").expect("a body");
    let theirs = action::sheet_of(&st, &or, baby, st.now).expect("the baby's sheet").expect("a body");
    assert_eq!(speech_barrier(&mine, &theirs), Some(Barrier::ListenerCannotUnderstand));
    let mut r = with_args(req(me, "lie"), serde_json::json!({"plausibility": 40, "evidence": 0}));
    r.versus = Some(ActorId::Person(baby));
    let (out, ev) = action::run(&mut st, &or, &mut NoExecutor, &r, None);
    assert!(out.n > 0, "the lie was told: {:?}", out.verdict);
    assert!(!out.done);
    assert_eq!(out.verdict.reason.as_ref().map(|c| c.as_str()), Some("not_understood"));
    assert_eq!(out.degree, None, "no dice were rolled");
    let check = out.check.as_ref().expect("check record");
    assert_eq!(check.keys().map(String::as_str).collect::<Vec<_>>(), ["skill"], "no degree and no winner");
    assert!(out.effects.is_empty(), "{:?}", out.effects);
    assert!(st.marks.lies.is_empty(), "a lie that was not understood is not remembered");
    assert!(ev.iter().any(|e| matches!(e, SimEvent::Action { n, done: false, degree: None, .. } if *n == out.n)), "{ev:?}");
}

/// life:WB-02 (a): an on-screen NPC with no food and no money is not fed for free.
#[test]
fn wb02_an_onscreen_npc_without_food_or_money_goes_hungry() {
    let or = oracles(true);
    let (mut st, ids) = world(25, &or);
    let me = ids[3];
    {
        let p = st.people.get_mut(me).expect("me");
        p.econ.wallet.cash = Money(0);
        p.econ.stock = Default::default();
        p.econ.job = None;
    }
    let kg0 = st.people.get(me).and_then(|p| p.body.as_ref()).expect("body").needs.reserves.kg;
    let ev = crate::daily::advance_minutes(&mut st, &or, &mut NoExecutor, 1440 * 8).expect("advance");
    let acted = ev.iter().filter(|e| matches!(e, SimEvent::Action { actor, done: true, .. } if *actor == ActorId::Person(me))).count();
    assert!(acted > 0, "the NPC lived on screen");
    let ate = ev.iter().any(|e| matches!(e, SimEvent::Action { actor, verb, done: true, .. } if *actor == ActorId::Person(me) && verb.as_str() == "eat"));
    assert!(!ate, "nothing to eat");
    let b = st.people.get(me).and_then(|p| p.body.as_ref()).expect("body");
    assert!(b.needs.reserves.kg < kg0 - 0.3, "{kg0:.2} -> {:.2} kg", b.needs.reserves.kg);
}

/// life:WB-02 (b): a dependent with nothing of its own eats from the household purse.
#[test]
fn wb02_a_dependent_eats_from_the_household_purse() {
    let or = oracles(true);
    let (mut st, ids) = world(26, &or);
    let (head, child) = (ids[0], ids[4]);
    let home = PlaceId(900);
    for (pid, cash) in [(head, 50_000), (child, 0)] {
        let p = st.people.get_mut(pid).expect("p");
        p.ext.home = Some(home);
        p.econ.wallet.cash = Money(cash);
        if pid == child {
            p.core.relation = Some(Relation::Son);
            p.core.head = Some(head);
            p.econ.stock = Default::default();
            p.econ.job = None;
        }
    }
    place(&mut st, &or, head, home);
    place(&mut st, &or, child, home);
    assert_eq!(crate::household::purse_head(&st, child), Some(head));
    assert_eq!(st.people.get(child).expect("c").control, ControlKind::Npc);
    let ev = crate::daily::advance_minutes(&mut st, &or, &mut NoExecutor, 1440 * 6).expect("advance");
    let meals = ev.iter().filter(|e| matches!(e, SimEvent::Action { actor, verb, done: true, .. } if *actor == ActorId::Person(child) && verb.as_str() == "eat")).count();
    assert!(meals > 0, "the dependent never ate");
    assert!(st.people.get(child).expect("c").econ.wallet.cash.0 >= 0);
}

/// spec-world:WSPEC-06: a role pays the road to where it is done before its request runs.
#[test]
fn wspec06_roles_pay_their_road() {
    use we_mind::agency::schedule::Role;
    struct Road(f64);
    impl crate::oracles::RoadOracle for Road {
        fn road_minutes(&self, _: SiteId, _: PlaceId, _: PlaceId, _: &crate::oracles::WalkPace) -> Option<f64> {
            Some(self.0)
        }
    }
    let mut or = oracles(false);
    or.roads = Some(Arc::new(Road(17.4)));
    let (mut st, ids) = world(27, &or);
    let me = ids[0];
    let (home, work) = (PlaceId(71), PlaceId(70));
    st.people.get_mut(me).expect("me").ext.home = Some(home);
    st.people.get_mut(me).and_then(|p| p.econ.job.as_mut()).expect("a cook has a job").place = Some(work);
    place(&mut st, &or, me, home);
    assert_eq!(crate::agents::role_road_minutes(&st, &or, me, Role::Work, st.now), 18);
    assert_eq!(crate::agents::role_road_minutes(&st, &or, me, Role::Sleep, st.now), 0, "already home");
    place(&mut st, &or, me, work);
    assert_eq!(crate::agents::role_road_minutes(&st, &or, me, Role::Work, st.now), 0, "already at work");
    assert_eq!(crate::agents::role_road_minutes(&st, &or, me, Role::Sleep, st.now), 18);
    assert_eq!(crate::agents::role_road_minutes(&st, &or, me, Role::Drink, st.now), 0, "drinks where it stands");
}

/// spec-mind-perc:F3 + F4: the NPC view has personality, decayed fear and partner closeness.
#[test]
fn f3_f4_the_npc_view_has_traits_decayed_fear_and_closeness() {
    let or = oracles(false);
    let (mut st, ids) = world(28, &or);
    let me = ids[0];
    let pm = st.now.minute().0;
    st.people.get_mut(me).expect("me").mind.fear = we_mind::mind::morale::FearAnchor { m: pm - 600, v: 80.0 };
    let actors = crate::agents::actors(&st, None);
    let v = crate::agents::agent_view(&st, &or, &actors, me, pm);
    assert_eq!(v.traits, Some(we_mind::traits_of(st.seed, me)));
    assert!(v.fear < 1.0, "an hour-old fear has decayed (half-life 10 min): {}", v.fear);
    let fresh = we_mind::mind::morale::FearAnchor { m: pm, v: 80.0 };
    st.people.get_mut(me).expect("me").mind.fear = fresh;
    assert_eq!(crate::agents::agent_view(&st, &or, &actors, me, pm).fear, 80.0);
    let stored = st.ties.get(me, ids[1]).expect("genesis tie").close;
    assert_eq!(v.partner_close.get(&ids[1]), Some(&stored), "closeness to the mother");
    assert_eq!(v.partner_close.len(), actors.len() - 1 - actors.iter().filter(|a| st.people.get(**a).map(|p| p.core.site) != Some(site_a())).count());
}

/// spec-mind-perc:F4: a frightened NPC away from home flees home.
#[test]
fn f4_a_frightened_npc_flees_home() {
    let or = oracles(false);
    let (mut st, ids) = world(29, &or);
    let me = ids[2];
    let (home, street) = (PlaceId(81), PlaceId(80));
    st.people.get_mut(me).expect("me").ext.home = Some(home);
    place(&mut st, &or, me, street);
    let pm = st.now.minute().0;
    {
        let p = st.people.get_mut(me).expect("me");
        p.mind.fear = we_mind::mind::morale::FearAnchor { m: pm, v: 90.0 };
        p.plan.busy_until = pm;
    }
    let now = st.now;
    let (_, ev) = crate::agents::run_npcs(&mut st, &or, &mut NoExecutor, now, 8);
    assert!(ev.iter().any(|e| matches!(e, SimEvent::Action { actor, verb, done: true, .. } if *actor == ActorId::Person(me) && verb.as_str() == "flee")), "{ev:?}");
    assert_eq!(st.whereabouts.place_of(ActorId::Person(me)), Some(home));
}

/// life:WB-01: an action reports the effort it cost.
#[test]
fn wb01_actions_report_their_effort() {
    let or = oracles(false);
    let (mut st, ids) = world(30, &or);
    let (out, _) = action::run(&mut st, &or, &mut NoExecutor, &req(ids[0], "rest"), None);
    assert!(out.done);
    assert!(out.cost.effort_kcal > 0, "{:?}", out.cost);
}

/// stubs:S14: a background day whose payments are refused leaves the person's books as they were.
#[test]
fn s14_refused_background_day_is_rolled_back() {
    let or = oracles(false);
    let (mut st, ids) = world(31, &or);
    let me = ids[5];
    let d = st.clock_of(me).local(st.now).day;
    {
        let p = st.people.get_mut(me).expect("me");
        assert!(p.econ.job.is_some());
        p.econ.wallet.cash = Money(100_000);
        p.econ.home = Some(we_mind::person::money::Home { place: None, housing: we_mind::person::money::Housing::Rented, rent: Money(50), paid_to: LocalDay(d.0 - 5), landlord: Party::Person(PersonId(987_654_321)) });
    }
    let before = st.people.get(me).expect("me").econ.clone();
    let at = st.sites.get(site_b()).expect("b").clock(st.epoch).day_start(LocalDay(d.0 + 1));
    let ev = crate::daily::DailySystem::Economy.run(&mut st, &or, site_b(), LocalDay(d.0 + 1), at);
    assert!(ev.iter().any(|e| matches!(e, SimEvent::Gap { code } if code.starts_with("sim.daily.economy"))), "{ev:?}");
    assert_eq!(st.people.get(me).expect("me").econ, before, "rent not marked paid, no money moved");
}

/// spec-mind-perc:F2: the growth of a background day's sleep is reported.
#[test]
fn f2_background_sleep_reports_skill_gains() {
    use we_core::scale::SkillId;
    let or = oracles(false);
    let (mut st, ids) = world(32, &or);
    let me = ids[6];
    st.people.get_mut(me).expect("me").mind.marks.extend([SkillId::CRAFT, SkillId::ATTENTION, SkillId::STEALTH, SkillId::DECEPTION, SkillId::INSIGHT, SkillId::WRESTLING]);
    let d = st.clock_of(me).local(st.now).day;
    let at = st.sites.get(site_b()).expect("b").clock(st.epoch).day_start(LocalDay(d.0 + 1));
    let ev = crate::daily::DailySystem::Economy.run(&mut st, &or, site_b(), LocalDay(d.0 + 1), at);
    let gains: Vec<_> = ev.iter().filter_map(|e| match e {
        SimEvent::Mind(we_mind::events::MindEvent::SkillGained(g)) if g.pid == me => Some((g.skill, g.gain)),
        _ => None,
    }).collect();
    assert!(!gains.is_empty(), "{ev:?}");
    let p = st.people.get(me).expect("me");
    assert!(p.mind.marks.is_empty());
    for (s, _) in gains {
        assert!(p.mind.learned.contains_key(&s));
    }
}

/// A local workday of `pid`'s job on or after `from`.
fn workday_from(st: &WorldState, pid: PersonId, from: LocalDay) -> LocalDay {
    let cal = crate::time::week_calendar(st.seed);
    let wd = st.people.get(pid).and_then(|p| p.econ.job.as_ref()).expect("job").workdays;
    (from.0..from.0 + 14).map(LocalDay).find(|d| cal.is_workday(*d, wd)).expect("a workday in two weeks")
}

/// spec-world:WSPEC-10: a person with no place events is not judged (an externally driven
/// worker whose job has no workplace used to be fined as absent every workday).
#[test]
fn wspec10_no_place_events_means_not_judged() {
    let or = oracles(false);
    let (mut st, ids) = world(33, &or);
    let me = ids[0];
    st.set_control(me, ControlKind::External(we_contracts::keys::ControllerId(1))).expect("control");
    assert!(st.people.get(me).and_then(|p| p.econ.job.as_ref()).is_some_and(|j| j.place.is_none()));
    let day = workday_from(&st, me, st.clock_of(me).local(st.now).day);
    let strikes0 = st.people.get(me).and_then(|p| p.econ.job.as_ref()).map(|j| j.strikes);
    let at = day_end(&st, site_a(), day.0);
    let ev = crate::work::judge_day(&mut st, &or, site_a(), day, at);
    assert!(!ev.iter().any(|e| matches!(e, SimEvent::Attendance { who, .. } if *who == me)), "{ev:?}");
    assert!(ev.iter().any(|e| matches!(e, SimEvent::Gap { code } if code.starts_with("sim.work.no_place_events"))));
    assert_eq!(st.people.get(me).and_then(|p| p.econ.job.as_ref()).map(|j| j.strikes), strikes0);
}

/// stubs:S8: the part of a fine the worker cannot pay is owed (an obligation to a boss who is a
/// person) and every work incident is in the journal.
#[test]
fn s8_an_unpaid_fine_is_owed_and_logged() {
    let or = oracles(false);
    let (mut st, ids) = world(34, &or);
    let (me, boss) = (ids[0], ids[1]);
    let (home, work) = (PlaceId(61), PlaceId(60));
    {
        let p = st.people.get_mut(me).expect("me");
        p.ext.home = Some(home);
        p.econ.wallet.cash = Money(0);
        let j = p.econ.job.as_mut().expect("job");
        j.place = Some(work);
        j.hirer = Party::Person(boss);
    }
    place(&mut st, &or, me, home);
    let day = workday_from(&st, me, st.clock_of(me).local(st.now).day);
    let at = day_end(&st, site_a(), day.0);
    let ev = crate::work::judge_day(&mut st, &or, site_a(), day, at);
    assert!(ev.iter().any(|e| matches!(e, SimEvent::Attendance { who, arrived: None, .. } if *who == me)), "{ev:?}");
    assert!(ev.iter().any(|e| matches!(e, SimEvent::Mind(we_mind::events::MindEvent::WorkIncident(w)) if matches!(w.event, we_mind::person::work::WorkEvent::Absent { .. }))), "{ev:?}");
    let short = ev.iter().find_map(|e| match e {
        SimEvent::FineUnpaid { who, to, amount } if *who == me && *to == Party::Person(boss) => Some(amount.0),
        _ => None,
    });
    let short = short.expect("the absent worker with no cash owes the fine");
    assert!(short > 0);
    let owed: i64 = st.obligations.open_of(me).iter().filter(|o| o.debtor == me && o.creditor == boss).map(|o| i64::from(o.amount)).sum();
    assert_eq!(owed, short);
}

/// stubs:S13: verbs with no local consequence are not reported as done.
#[test]
fn s13_turn_knock_ring_look_out_are_not_silent_successes() {
    let or = oracles(false);
    let (mut st, ids) = world(35, &or);
    let me = ids[2];
    let mut ex = crate::ports::LocalExecutor;
    for verb in ["turn", "knock", "ring", "look_out"] {
        let mut r = req(me, verb);
        if verb != "turn" {
            r.target = Some(we_contracts::actions::TargetRef::Door(we_contracts::keys::DoorId(5)));
        }
        let (out, _) = action::run(&mut st, &or, &mut ex, &r, None);
        assert!(!out.done, "{verb} succeeded with no consequence");
        assert!(out.effects.is_empty(), "{verb}");
    }
    // A door verb with a local consequence still works.
    let mut r = req(me, "open");
    r.target = Some(we_contracts::actions::TargetRef::Door(we_contracts::keys::DoorId(5)));
    assert!(action::run(&mut st, &or, &mut ex, &r, None).0.done);
}

/// spec-world:WSPEC-08: soldiers get the gear rows of the site's muster, by index; without a
/// muster model there is a gap and no kit (no stand-in spear).
#[test]
fn wspec08_enlisted_kit_comes_from_the_muster() {
    use we_contracts::keys::PolityId;
    let or = oracles(false);
    let (mut st, ids) = world(36, &or);
    let enemy = PolityId(7);
    let soldiers = [ids[0], ids[2]];
    let d = st.clock_of(ids[0]).local(st.now).day;
    let draft = |st: &mut WorldState| {
        for p in soldiers {
            st.society.drafted.insert(p, crate::law::Drafted { day: d, enemy });
            let x = st.people.get_mut(p).expect("p");
            x.ext.squad = None;
            x.econ.stock = Default::default();
        }
    };
    // No country facts: gap, no kit.
    draft(&mut st);
    let now = st.now;
    let ev = crate::polity::enlist(&mut st, site_a(), now);
    assert!(ev.iter().any(|e| matches!(e, SimEvent::Gap { code } if code.starts_with("sim.polity.no_muster"))), "{ev:?}");
    for p in soldiers {
        let x = st.people.get(p).expect("p");
        assert_eq!(x.ext.squad.as_ref().map(|m| m.kit), Some(false));
        assert!(x.econ.stock.0.is_empty(), "no stand-in kit: {:?}", x.econ.stock);
    }
    // With the site's country facts: soldier i gets muster row i.
    st.sites.get_mut(site_a()).expect("a").polity_now = Some(crate::polity::PolityNow { year: 0, polity: PolityId(1), wars: [enemy].into_iter().collect(), allies: Default::default(), army: 100, conscription: we_contracts::world_acts::LevyWay::Levy, guard: 0, since: Default::default() });
    draft(&mut st);
    crate::polity::enlist(&mut st, site_a(), now);
    let rows = crate::polity::muster_gear(&st, site_a(), soldiers.len()).expect("muster");
    assert!(rows.iter().any(|r| !r.is_empty()), "the levy is armed: {rows:?}");
    let mut sorted = soldiers;
    sorted.sort();
    for (i, p) in sorted.iter().enumerate() {
        let x = st.people.get(*p).expect("p");
        let want = crate::polity::things_of(&rows[i]);
        let mut got: Vec<String> = x.econ.stock.0.iter().flat_map(|(g, n)| std::iter::repeat_n(g.as_str().to_string(), *n as usize)).collect();
        let mut want_sorted = want.clone();
        want_sorted.sort();
        got.sort();
        assert_eq!(got, want_sorted, "soldier {i}");
        assert_eq!(x.ext.squad.as_ref().map(|m| m.kit), Some(!rows[i].is_empty()));
    }
}

/// life:WB-01 (on screen): an NPC who lives by its own meals and drinks keeps its weight over 90
/// days (it eats until sated instead of laying every meal on top of a full store down as fat).
#[test]
fn wb01_an_onscreen_npc_keeps_its_weight_on_its_own_meals() {
    let or = oracles(true);
    let (mut st, ids) = world(40, &or);
    let me = ids[0];
    let kg0 = st.people.get(me).and_then(|p| p.body.as_ref()).expect("body").needs.reserves.kg;
    let mut meals = 0;
    for _ in 0..90 {
        let ev = crate::daily::advance_minutes(&mut st, &or, &mut NoExecutor, 1440).expect("advance");
        meals += ev.iter().filter(|e| matches!(e, SimEvent::Action { actor, verb, done: true, .. } if *actor == ActorId::Person(me) && verb.as_str() == "eat")).count();
        let p = st.people.get(me).expect("p");
        assert!(p.core.alive, "{:?}", p.body.as_ref().map(|b| b.vit.death_cause));
    }
    assert!(meals > 90, "it ate on screen: {meals}");
    let kg = st.people.get(me).and_then(|p| p.body.as_ref()).expect("body").needs.reserves.kg;
    assert!((kg - kg0).abs() <= 1.0, "{kg0:.2} -> {kg:.2} kg in 90 days");
}


/// spec-world:WSPEC-04: a case's steps are the society chain (`we_society::law::consequences`),
/// recomputed at intake with the tellers and the settlement (guard, area of the local people), not
/// a fixed 30 min / 90 min table; every teller (the witness and the living victim) learns the report.
#[test]
fn wspec04_law_steps_come_from_the_society_chain() {
    use crate::law::{LawStepKind, RawCase};
    use we_contracts::keys::PolityId;
    use we_core::time::Span;
    let or = oracles(false);
    let (mut st, ids) = world(44, &or);
    let (a, b, c) = (ids[0], ids[2], ids[3]);
    let raw = |st: &WorldState| RawCase { at: st.now, kind: we_contracts::effect::OffenceKind::Stole, actor: a, victim: Some(b), witnesses: vec![c], victim_alive: true, actor_left: false, self_defence: false, at_war_with_victim: false };
    // No guard: a rumour only (nobody walks to a guard, nobody is detained).
    let r = raw(&st);
    crate::law::record_offence(&mut st, r).expect("an offence");
    crate::law::take_new(&mut st);
    let kinds: Vec<LawStepKind> = st.society.cases[0].steps.iter().map(|s| s.kind).collect();
    assert_eq!(kinds, vec![LawStepKind::Rumor], "{:?}", st.society.cases[0].steps);
    // Ten guards: the report walks the Clark-Evans distance in the settled area of the residents.
    let guard = 10u32;
    st.sites.get_mut(site_a()).expect("a").polity_now = Some(crate::polity::PolityNow { year: 0, polity: PolityId(1), wars: Default::default(), allies: Default::default(), army: 0, conscription: we_contracts::world_acts::LevyWay::Levy, guard, since: Default::default() });
    let r = raw(&st);
    crate::law::record_offence(&mut st, r).expect("an offence");
    crate::law::take_new(&mut st);
    let case = st.society.cases[1].clone();
    let area_m2 = we_environ::consts::settlement_area_km2(st.residents(site_a()).len() as f64) * 1.0e6;
    let walk_min = 0.5 / (f64::from(guard) / area_m2).sqrt() / 1.4 / 60.0;
    let secs = |m: f64| Span::seconds((we_core::math::round_to(m, 1) * 60.0).round() as i64);
    let after = |k: LawStepKind| case.steps.iter().find(|s| s.kind == k).and_then(|s| s.after);
    assert_eq!(after(LawStepKind::Report), Some(secs(walk_min)), "{:?}", case.steps);
    assert_eq!(after(LawStepKind::Guard), Some(secs(2.0 * walk_min)));
    // Recomputed with actor_left = true: a search starts with the guard.
    assert_eq!(after(LawStepKind::Search), Some(secs(2.0 * walk_min)));
    assert_ne!(after(LawStepKind::Report), Some(Span::minutes(30)));
    assert!(case.steps.iter().any(|s| s.kind == LawStepKind::Court && s.after.is_none()));
    // The report reaches the guard: both tellers learn it, and the actor (still here) is detained.
    let at = st.now + Span::minutes(5);
    let day = st.clock_of(a).local(at).day;
    let ev = crate::law::step(&mut st, &or, site_a(), day, at);
    assert!(ev.iter().any(|e| matches!(e, SimEvent::Law { case: 2, step } if step == "report")), "{ev:?}");
    let fact = we_contracts::keys::FactId::new("law.case2.reported").expect("fact");
    for t in [b, c] {
        assert!(st.knowledge.belief(ActorId::Person(t), &fact, at).is_some(), "teller {t:?} learned the report");
    }
    assert!(st.knowledge.belief(ActorId::Person(a), &fact, at).is_none());
    assert!(st.society.cases[1].held, "detained by the guard");
}

/// The first local day from `from` on which `mother` draws a birth (the birth dice of
/// `vital::births`), so a test can run that day.
fn birth_day(st: &WorldState, mother: PersonId, from: i64) -> i64 {
    let day_min = st.sites.get(site_a()).expect("a").day_min;
    let p_day = crate::vital::BIRTHS_PER_WOMAN_YEAR * f64::from(day_min) / we_core::time::MINUTES_PER_YEAR as f64;
    (from..from + 200_000).find(|d| crate::det::stream(st.seed, crate::det::D_VITAL).sub(mother).sub(*d).unit("birth") < p_day).expect("a birth day")
}

/// spec-mind-perc:F10 and requests:REQ-LINKS-11 (births): a newborn is named through the kin-aware
/// `NameService::person_name` (a patronymic from the real father's given name, the father's line as
/// surname, shared with the father) and its body inherits from the recorded parents.
#[test]
fn f10_a_newborn_is_named_and_built_from_its_parents() {
    use we_names::{ParentName, PartRole, SurnameRule};
    let or = oracles(false);
    let (mut st, ids) = world(46, &or);
    let (father, mother) = (ids[0], ids[1]);
    // A language with patrilineal surnames and patronymics from the father.
    let k = (0..400u32).find(|k| or.names.language(we_names::LanguageId::base(st.seed, *k)).is_ok_and(|l| l.convention.surname == SurnameRule::Patrilineal && l.convention.patronymic == ParentName::Father)).expect("such a language");
    st.sites.get_mut(site_a()).expect("a").name_lang = Some(k);
    for (p, sex, rel) in [(father, we_contracts::scales::Sex::Male, Relation::Head), (mother, we_contracts::scales::Sex::Female, Relation::Wife)] {
        let x = st.people.get_mut(p).expect("p");
        x.core.sex = Some(sex);
        x.core.relation = Some(rel);
        x.core.head = if p == father { None } else { Some(father) };
    }
    assert_eq!(crate::vital::partner_of(&st, mother), Some(father));
    let d = birth_day(&st, mother, first_day(&st, site_a()));
    let at = day_end(&st, site_a(), d);
    let ev = crate::vital::births(&mut st, &or, site_a(), LocalDay(d), at);
    let (child, sex) = ev.iter().find_map(|e| match e { SimEvent::PersonBorn { who, mother: m, sex, .. } if *m == mother => Some((*who, *sex)), _ => None }).expect("a birth");
    let c = st.people.get(child).expect("child").clone();
    assert_eq!((c.core.mother, c.core.father), (Some(mother), Some(father)));
    // Heredity: the profile is the one made with the parents, not the parentless one.
    let prof = &c.body.as_ref().expect("body").profile;
    let with = we_body::profile::make_profile(st.seed, child, 0.0, Some(sex), None, false, &we_body::profile::PopulationParams::default(), &[mother, father], &or.body).expect("profile");
    let without = we_body::profile::make_profile(st.seed, child, 0.0, Some(sex), None, false, &we_body::profile::PopulationParams::default(), &[], &or.body).expect("profile");
    assert_eq!(prof.cm, with.cm);
    assert_ne!(prof.cm, without.cm, "the parents shape the body");
    // The name: a patronymic and the father's family name.
    let rec = crate::vital::name_record(&st, &or, site_a(), child, sex).expect("a name");
    assert_eq!(c.core.name.as_deref(), Some(rec.display()));
    let part = |r: &we_names::NameRecord, role: PartRole| r.draft.parts.iter().find(|p| p.role == role).map(|p| p.draft.display.clone());
    assert!(part(&rec, PartRole::Patronymic).is_some(), "a patronymic: {:?}", rec.draft.parts);
    let dad = crate::vital::name_record(&st, &or, site_a(), father, we_contracts::scales::Sex::Male).expect("a name");
    let lexeme = |r: &we_names::NameRecord| r.draft.parts.iter().find(|p| p.role == PartRole::Family).map(|p| p.draft.lexeme.as_ref().map_or(p.draft.display.clone(), |l| l.display.clone()));
    assert!(lexeme(&rec).is_some() && lexeme(&rec) == lexeme(&dad), "the father's line: {:?} / {:?}", rec.draft.parts, dad.draft.parts);
    let other = crate::vital::name_record(&st, &or, site_a(), ids[2], st.people.get(ids[2]).and_then(|p| p.core.sex).expect("sex")).expect("a name");
    assert_ne!(lexeme(&other), lexeme(&rec), "an unrelated neighbour has another line");
}

/// A day of weather that is `base` C except for `hot` C between `from` and `to` (the four
/// quarter-day samples of the old daily tick never fall in that window).
struct HotHours {
    base: f64,
    hot: f64,
    from: Instant,
    to: Instant,
}
impl crate::oracles::WeatherOracle for HotHours {
    fn at(&self, _lat: f64, _lon: f64, at: Instant) -> Option<crate::oracles::WeatherSample> {
        let air_c = if at >= self.from && at < self.to { self.hot } else { self.base };
        Some(crate::oracles::WeatherSample { air_c, rh: 0.5, wind_m_s: 1.0, cloud: 0.3, precip_mm_h: 0.0, snow_mm_h: 0.0, fog: false })
    }
}

/// spec-world:WSPEC-09: the daily body tick lives the day in slices of at most an hour, each in
/// the dwelling's air of its own outside sample, so weather between the four quarter-day samples
/// reaches the body (it used to be one step in the day's mean room).
#[test]
fn wspec09_the_body_follows_the_weather_within_the_day() {
    use we_core::time::Span;
    let probe = oracles(false);
    let (st0, ids) = world(48, &probe);
    let d = first_day(&st0, site_a()) + 1;
    let at = day_end(&st0, site_a(), d);
    let day_min = st0.sites.get(site_a()).expect("a").day_min;
    let start = at.saturating_add(Span::minutes(-i64::from(day_min)));
    // A hot afternoon from the second to the sixth hour of the day: no quarter-day sample in it.
    let (from, to) = (start.saturating_add(Span::minutes(60)), start.saturating_add(Span::minutes(300)));
    let run = |hot: f64| {
        let mut or = oracles(false);
        or.weather = Some(Arc::new(HotHours { base: 16.0, hot, from, to }));
        let (mut st, _) = world(48, &or);
        for (_, p) in st.people.iter_mut() {
            p.cursor = start;
        }
        crate::daily::DailySystem::Bodies.run(&mut st, &or, site_a(), LocalDay(d), at);
        let wx = or.weather.clone().expect("wx");
        let s = st.sites.get(site_a()).expect("a");
        let slices = crate::sky::shelter_slices(wx.as_ref(), s.lat, s.lon, day_min, at).expect("slices");
        let b = st.people.get(ids[0]).and_then(|p| p.body.clone()).expect("body");
        (b, slices)
    };
    let (calm, calm_slices) = run(16.0);
    let (hot, hot_slices) = run(40.0);
    // Slices of at most an hour, end to end over the local day.
    assert_eq!(hot_slices.first().map(|s| s.from), Some(start));
    assert_eq!(hot_slices.last().map(|s| s.to), Some(at));
    assert!(hot_slices.windows(2).all(|w| w[0].to == w[1].from));
    assert!(hot_slices.iter().all(|s| s.to.since(s.from) <= Span::minutes(crate::sky::SLICE_MIN)));
    // The room warms in the hot hours, less than the outside air (the house lags it), and cools after.
    let air = |s: &crate::sky::RoomSlice| s.env.air_c.expect("air");
    let peak = hot_slices.iter().map(air).fold(f64::MIN, f64::max);
    assert!(calm_slices.iter().all(|s| (air(s) - 16.0).abs() < 1e-9));
    assert!(peak > 18.0 && peak < 40.0, "room peak {peak}");
    assert!(air(hot_slices.last().expect("last")) < peak);
    // Same quarter-day samples, so the day's mean room is the same: only the slices differ.
    let mean = |hot: f64| {
        let w = HotHours { base: 16.0, hot, from, to };
        crate::sky::shelter_at(&w, 45.0, 10.0, day_min, at).and_then(|e| e.air_c)
    };
    assert_eq!(mean(16.0), mean(40.0));
    // The body lived the hot hours: at the end of the day the room is still warmer than on the
    // calm day, and the person is dressed lighter for it (one step in the mean room dressed both
    // alike, `dress_clo` of the same 16 C).
    let end = air(hot_slices.last().expect("last"));
    assert!(end > 16.5, "the house still holds the heat: {end}");
    let (cc, ch) = (calm.clothing.clo, hot.clothing.clo);
    assert!((cc - crate::sky::dress_clo(16.0, 1.0, crate::sky::INDOOR_WIND_M_S)).abs() < 1e-9, "calm {cc}");
    assert!(ch < cc - 0.01, "clothing calm {cc:.3} clo, after the hot hours {ch:.3} clo");
}

/// life:WB-12 (a): the purse split counts what the member receives earlier in the same batch as
/// its own. A background day buys groceries (paid from the head), then cooks them: the cooked
/// groceries leave the member, who holds them, not the head, who never had them.
#[test]
fn wb12_the_purse_split_counts_goods_received_in_the_batch() {
    let or = oracles(false);
    let (mut st, ids) = world(41, &or);
    let (head, child) = (ids[0], ids[4]);
    let home = PlaceId(900);
    for pid in [head, child] {
        place(&mut st, &or, pid, home);
        let p = st.people.get_mut(pid).expect("p");
        p.ext.home = Some(home);
        p.econ.stock = Default::default();
        p.econ.wallet.cash = Money(if pid == head { 1000 } else { 0 });
        if pid == child {
            p.core.relation = Some(Relation::Son);
            p.core.head = Some(head);
        }
    }
    assert_eq!(crate::household::purse_head(&st, child), Some(head));
    let gro = we_mind::person::money::good(we_mind::person::money::goods::GROCERIES);
    let me = Party::Person(child);
    let fx = vec![
        Effect::Money { from: me, to: Party::World, amount: Money(10) },
        Effect::Thing { from: Party::World, to: me, good: gro.clone(), count: 2 },
        Effect::Thing { from: me, to: Party::World, good: gro.clone(), count: 2 },
    ];
    let out = crate::household::pay_from_purse(&st, child, fx);
    assert_eq!(
        out,
        vec![
            Effect::Money { from: Party::Person(head), to: Party::World, amount: Money(10) },
            Effect::Thing { from: Party::World, to: me, good: gro.clone(), count: 2 },
            Effect::Thing { from: me, to: Party::World, good: gro, count: 2 },
        ]
    );
    let now = st.now;
    crate::effects::apply_effects(&mut st, &or, &out, None, now).expect("the split batch is payable");
    assert_eq!(st.people.get(head).expect("h").econ.wallet.cash, Money(990));
}

/// life:WB-12 (b): off screen a jobless dependent lives the closed-form background day as a
/// worker does: it eats its own larder, then the household's purse. Its economy used to stay
/// frozen through every skip and fold.
#[test]
fn wb12_a_jobless_dependent_lives_a_background_economy_off_screen() {
    use we_core::sched::Lod;
    use we_mind::person::money::{good, goods};
    let or = oracles(true);
    let (mut st, ids) = world(42, &or);
    let (head, child) = (ids[0], ids[4]);
    let home = PlaceId(900);
    for pid in [head, child] {
        place(&mut st, &or, pid, home);
        let p = st.people.get_mut(pid).expect("p");
        p.ext.home = Some(home);
        if pid == child {
            p.core.relation = Some(Relation::Son);
            p.core.head = Some(head);
            p.econ.job = None;
            p.econ.wallet.cash = Money(0);
        } else {
            // A head without income: its cash only falls, by what the household eats.
            p.econ.job = None;
            p.econ.dues.clear();
            p.econ.wallet.cash = Money(50_000);
        }
    }
    st.sites.get_mut(site_a()).expect("site").lod = Lod::Background;
    assert_eq!(crate::household::purse_head(&st, child), Some(head));
    let food = |st: &WorldState, pid: PersonId| {
        let s = &st.people.get(pid).expect("p").econ.stock;
        s.count(&good(goods::GROCERIES)) + s.count(&good(goods::PORTION))
    };
    let (child_food0, head_cash0) = (food(&st, child), st.people.get(head).expect("h").econ.wallet.cash.0);
    assert!(child_food0 > 0, "a dependent starts with a larder of its own");
    let ev = crate::daily::advance_minutes(&mut st, &or, &mut NoExecutor, 1440 * 10).expect("advance");
    let days: Vec<u32> = ev.iter().filter_map(|e| match e {
        SimEvent::Background { who, meals, .. } if *who == child => Some(*meals),
        _ => None,
    }).collect();
    assert!(days.len() >= 9, "the dependent lives a background day each day: {days:?}");
    assert!(days.iter().all(|m| *m == 3), "fed from its larder, then the purse: {days:?}");
    assert!(!ev.iter().any(|e| matches!(e, SimEvent::Gap { code } if code.contains("economy"))), "every day's batch is payable");
    // Its own larder (8 meals) cannot feed it for 10 days: the rest came from the purse.
    assert!(food(&st, child) <= child_food0, "the dependent's larder is eaten, never refilled for free");
    assert!(st.people.get(head).expect("h").econ.wallet.cash.0 < head_cash0, "the head's purse pays the dependent's groceries");
    assert_eq!(st.people.get(child).expect("c").econ.wallet.cash, Money(0));
}

/// life:WB-12 (c): the sampled part of a very long fold (beyond `ROLLUP_EXACT_DAYS`) covers
/// jobless residents as the exact part does: a dependent's sampled groceries are paid from the
/// head's purse. Jobless residents used to be skipped, so the household's cash never moved.
#[test]
fn wb12_the_sampled_fold_charges_a_dependents_living_to_the_purse() {
    let or = oracles(true);
    let run = |child_lives: bool| -> (i64, i64, Vec<SimEvent>) {
        let (mut st, ids) = world(42, &or);
        let (head, child) = (ids[0], ids[4]);
        let home = PlaceId(900);
        for pid in [head, child] {
            place(&mut st, &or, pid, home);
            let p = st.people.get_mut(pid).expect("p");
            p.ext.home = Some(home);
            p.econ.job = None;
            p.econ.dues.clear();
            p.econ.stock = Default::default();
            if pid == child {
                p.core.relation = Some(Relation::Son);
                p.core.head = Some(head);
                p.core.alive = child_lives;
                p.econ.wallet.cash = Money(0);
            } else {
                p.econ.wallet.cash = Money(50_000);
            }
        }
        // Only the household lives at the site.
        for pid in st.residents(site_a()) {
            if pid != head && pid != child {
                st.people.get_mut(pid).expect("p").core.alive = false;
            }
        }
        let first = LocalDay(first_day(&st, site_a()) + 1);
        let to = day_end(&st, site_a(), first.0 + 69);
        let ev = crate::daily::sampled_economy(&mut st, &or, site_a(), first, 70, to);
        let cash = |pid: PersonId| st.people.get(pid).expect("p").econ.wallet.cash.0;
        (50_000 - cash(head), cash(child), ev)
    };
    let (alone, _, ev_alone) = run(false);
    let (with_child, child_cash, ev) = run(true);
    for e in ev.iter().chain(&ev_alone) {
        assert!(!matches!(e, SimEvent::Gap { .. }), "every sampled share is payable: {e:?}");
    }
    assert!(alone > 0, "a jobless head lives the sampled days too: it buys its food ({alone})");
    assert!(with_child > alone, "the dependent's sampled living is paid from the purse: {with_child} vs head alone {alone}");
    assert_eq!(child_cash, 0, "the dependent holds no cash; the head pays");
}

/// The storms of `Stormy`, wet on two days of five, so the weather class of a site keeps changing.
struct WetSpells;
impl WeatherOracle for WetSpells {
    fn at(&self, lat: f64, lon: f64, at: Instant) -> Option<WeatherSample> {
        let wet = at.minute().0.div_euclid(1440).rem_euclid(5) < 2;
        Stormy.at(lat, lon, at).map(|w| WeatherSample { precip_mm_h: if wet { 1.0 } else { 0.0 }, ..w })
    }
    fn hazard_hours(&self, lat: f64, lon: f64, start: Instant, hours: u32) -> Option<Vec<we_hazards::local::HazardHour>> {
        Stormy.hazard_hours(lat, lon, start, hours)
    }
    fn month_climate(&self, lat: f64, lon: f64, at: Instant) -> Option<we_hazards::local::MonthClimate> {
        Stormy.month_climate(lat, lon, at)
    }
}

/// `stormy_world` under `WetSpells` with both sites off screen. Nobody dies of age and no trees fall on
/// anybody (a fold steps only the bodies of the unwell, so a wound is not lived alike in both paths). The
/// first resident of site A bears the second a grudge: close and trust have no decay, a grudge does.
fn off_screen_storms(seed: u64, max_catchup_days: u32) -> (WorldState, WorldOracles) {
    use we_contracts::scales::TieScale;
    use we_core::sched::Lod;
    use we_mind::person::ties::Tie;
    let (mut st, mut or) = stormy_world(seed);
    or.weather = Some(Arc::new(WetSpells));
    or.cfg.max_catchup_days = max_catchup_days;
    for site in [site_a(), site_b()] {
        st.set_site_lod(site, Lod::Background).expect("lod");
        st.sites.get_mut(site).and_then(|s| s.hazard_site.as_mut()).expect("hazard site").cover = 0.0;
    }
    for (_, p) in st.people.iter_mut() {
        p.core.dies = Instant::MAX;
    }
    let ids = st.residents(site_a());
    let m = st.now.minute().0;
    let mut tie = Tie::new(0, 0, m);
    tie.sparse.insert(TieScale::Grudge, (60, m));
    st.ties.insert(ids[0], ids[1], tie);
    (st, or)
}

/// Every local day in `days` of both sites has its thunder, stamped with the end of that day, and
/// every weather row is stamped with the end of the day it names. Returns the days with a weather row.
fn assert_rows_of_their_days(st: &WorldState, ev: &[(Instant, SimEvent)], days: std::ops::Range<i64>) -> Vec<(SiteId, i64)> {
    for site in [site_a(), site_b()] {
        for d in days.clone() {
            let id = format!("thunder.d{d}.all");
            let stamps: Vec<Instant> = ev.iter().filter(|(_, e)| matches!(e, SimEvent::Hazard { site: s, detail, .. } if *s == site && *detail == id)).map(|(t, _)| *t).collect();
            assert_eq!(stamps, [day_end(st, site, d)], "{site:?}: the thunder of day {d}");
        }
    }
    let mut out = Vec::new();
    for (t, e) in ev {
        if let SimEvent::Weather { site, day, .. } = e {
            assert_eq!(*t, day_end(st, *site, day.0), "{e:?}");
            out.push((*site, day.0));
        }
    }
    out
}

/// life:WB-12: a month off screen is the same month whether every day runs the whole pipeline or all of
/// them are one fold: the same weather and hazard rows on the same days, the same ties, the same cash.
#[test]
fn wb12_a_folded_month_is_the_month_lived_day_by_day() {
    use we_core::time::Span;
    const DAYS: i64 = 30;
    let start = off_screen_storms(44, 400).0;
    let run = |max_catchup_days: u32, steps: i64| {
        let (mut st, or) = off_screen_storms(44, max_catchup_days);
        let mut ev = Vec::new();
        for _ in 0..steps {
            let until = st.now.saturating_add(Span::std_days(DAYS / steps));
            ev.extend(crate::daily::advance_timed(&mut st, &or, &mut NoExecutor, until).expect("advance"));
        }
        (st, ev)
    };
    let (daily, ev_daily) = run(400, DAYS);
    // With no day of catch-up the fold ends on the target: nothing is left for the pipeline.
    let (folded, ev_folded) = run(0, 1);
    assert_eq!(folded.now, daily.now);
    let rolled = |ev: &[(Instant, SimEvent)]| -> Vec<u32> { ev.iter().filter_map(|(_, e)| if let SimEvent::RolledUp { days, .. } = e { Some(*days) } else { None }).collect() };
    assert_eq!((rolled(&ev_daily), rolled(&ev_folded)), (vec![], vec![DAYS as u32; 2]), "one run is all days, the other one fold of each site");

    for kind in ["sim.weather", "sim.hazard"] {
        let rows = |ev: &[(Instant, SimEvent)]| -> Vec<(Instant, SimEvent)> { ev.iter().filter(|(_, e)| e.kind() == kind).cloned().collect() };
        assert_eq!(rows(&ev_folded), rows(&ev_daily), "{kind}");
    }
    let weather = assert_rows_of_their_days(&start, &ev_folded, 0..DAYS);
    for site in [site_a(), site_b()] {
        assert!(weather.iter().filter(|(s, _)| *s == site).count() >= 10, "{site:?}: {weather:?}");
    }

    // values and anchors, also those of the fading grudge
    assert_eq!(folded.ties, daily.ties);
    for site in [site_a(), site_b()] {
        for pid in start.residents(site) {
            assert!(folded.ties.of(pid).any(|(_, t)| t.close > 0), "{pid:?} talked to somebody");
        }
    }

    let cash = |st: &WorldState| -> Vec<(PersonId, i64)> { st.people.iter().map(|(id, p)| (id, p.econ.wallet.cash.0)).collect() };
    assert_eq!(cash(&folded), cash(&daily));
    assert_ne!(cash(&folded), cash(&start), "the month was paid and spent");
}

/// life:WB-12, the gap it names: the folded first 330 days of a two-year skip had no weather, hazard or
/// tie at all. Each of these days has its rows now, stamped with the day and not with the end of the
/// fold, in time order, also where the first simulated days follow the fold.
#[test]
fn wb12_the_folded_days_of_a_two_year_skip_have_weather_hazards_and_ties() {
    use we_core::time::Span;
    const FOLDED: i64 = 330;
    let start = off_screen_storms(45, FOLDED as u32).0;
    let (mut st, or) = off_screen_storms(45, FOLDED as u32);
    // The fold ends on the grid of `max_catchup_days`: one block of the 730 days lies behind the horizon.
    let end = start.now.saturating_add(Span::std_days(FOLDED));
    let mut ev = crate::daily::fold_timed(&mut st, &or, start.now.saturating_add(Span::std_days(2 * 365)));
    assert_eq!(st.now, end);
    let rolled: Vec<u32> = ev.iter().filter_map(|(_, e)| if let SimEvent::RolledUp { days, .. } = e { Some(*days) } else { None }).collect();
    assert_eq!(rolled, [FOLDED as u32; 2]);

    let weather = assert_rows_of_their_days(&start, &ev, 0..FOLDED);
    for site in [site_a(), site_b()] {
        for month in 0..FOLDED / 30 {
            let n = weather.iter().filter(|(s, d)| *s == site && d.div_euclid(30) == month).count();
            assert!(n >= 10, "{site:?}: {n} weather rows in month {month}");
        }
        // The talks of a fold are not logged one by one: their result is the tie, with its last change.
        for pid in start.residents(site) {
            let talked = st.ties.of(pid).any(|(_, t)| t.close > 0 && t.last_m > start.now.minute().0 && t.last_m < end.minute().0);
            assert!(talked, "{pid:?} talked to somebody in the fold");
        }
    }

    // The skip goes on day by day from the end of the fold, without a hole and without a day twice.
    let until = end.saturating_add(Span::std_days(3));
    ev.extend(crate::daily::advance_timed(&mut st, &or, &mut NoExecutor, until).expect("advance"));
    assert_rows_of_their_days(&start, &ev, 0..FOLDED + 3);
    assert!(ev.windows(2).all(|w| w[0].0 <= w[1].0), "the rows never go back in time");
}

/// life:WB-05: the lightning roof-strike roll of a big town with a handful of materialised
/// residents is made for the disc of their plots (`sim_footprint_km`), not for the disc of the
/// whole town (110 km2 for 330 000 people at `SETTLED_PER_KM2`): the chance of a strike in a
/// thunder hour is 1 - exp(-flashes per km2 x disc area x 0.2), about 70 % for the whole-town disc
/// and about 2e-5 for the footprint of five plots. The whole-town disc is stepped beside the
/// site over the same days, weather and dice as the positive control: it does roll strikes.
#[test]
fn wb05_roof_strikes_are_rolled_for_the_simulated_footprint() {
    use we_hazards::local as hz;
    let mut or = WorldOracles::bare();
    or.weather = Some(Arc::new(SomeThunder));
    let (mut st, _) = world(42, &or);
    {
        let s = st.sites.get_mut(site_a()).expect("site");
        s.population = 330_000;
        s.hazard_site = Some(we_hazards::local::Site::flat(we_planet::Biome::Grassland));
    }
    for (i, pid) in st.residents(site_a()).into_iter().enumerate() {
        st.people.get_mut(pid).expect("p").ext.home = Some(PlaceId(900 + i as u64));
    }
    let d0 = first_day(&st, site_a());
    // Positive control: the day stepper with the whole-town radius on the same kind of site.
    let hsite = hz::Site::flat(we_planet::Biome::Grassland);
    let (lat, lon, day_min) = st.sites.get(site_a()).map(|s| (s.lat, s.lon, s.day_min)).expect("site");
    let clock = st.sites.get(site_a()).expect("site").clock(st.epoch);
    let tables = hz::tables_for(&hsite, f64::from(day_min));
    let dice = crate::hazards::site_dice(st.seed, site_a());
    let params = hz::HazardParams::default();
    let town_km = (330_000.0 / crate::hazards::SETTLED_PER_KM2 / core::f64::consts::PI).sqrt();
    let mut town = hz::new_state();
    let mut town_strikes = 0usize;
    let mut strikes = 0usize;
    let mut thunder_days = 0usize;
    for d in d0..d0 + 365 {
        let at = day_end(&st, site_a(), d);
        if st.sites.get(site_a()).expect("site").clock(st.epoch).day_start(LocalDay(d)).minute().0.div_euclid(1440) % 6 == 0 {
            thunder_days += 1;
        }
        for e in crate::hazards::local_day(&mut st, &or, site_a(), LocalDay(d), at) {
            if matches!(&e, SimEvent::Hazard { kind, detail, .. } if kind == "event" && detail.starts_with("lightning_fire")) {
                strikes += 1;
            }
        }
        let start = clock.day_start(LocalDay(d));
        let rows = SomeThunder.hazard_hours(lat, lon, start, day_min.div_ceil(60)).expect("hourly rows");
        let month = SomeThunder.month_climate(lat, lon, start).expect("month");
        let evs = hz::step_day(&mut town, &hsite, &tables, &rows, &month, d, i64::from(day_min), town_km, &dice, &params);
        town_strikes += evs.iter().filter(|e| matches!(e.data, hz::HazardKind::LightningFire { .. })).count();
    }
    let residents = st.residents(site_a()).len();
    assert!(thunder_days > 50, "{thunder_days} thunder days");
    // pi r^2 of the footprint is residents / SETTLED_PER_KM2 km2.
    let r = crate::hazards::sim_footprint_km(residents);
    let area = core::f64::consts::PI * r * r;
    assert!((area - residents as f64 / crate::hazards::SETTLED_PER_KM2).abs() < 1e-12);
    assert!(strikes * 10 < thunder_days, "{strikes} roof strikes rolled on {thunder_days} thunder days for {residents} residents");
    // The same roll over the whole town breaks that limit by far (about 0.7 x the dry thunder days),
    // so few strikes above mean a small disc, not wet roofs or a roll that never fires.
    assert!(town_strikes * 3 > thunder_days, "the whole-town disc rolls only {town_strikes} roof strikes on {thunder_days} thunder days");
}

/// spec-body-env:SPEC5-05: the daily hazard graph gives each home the building class of its
/// housing at the site's tech level, so the same storm brings down the wattle houses of a
/// stone-age village and leaves the concrete flats of a modern town standing.
#[test]
fn spec5_05_homes_get_their_building_class() {
    use we_hazards::local::{BuildingClass, HazardEvent, HazardKind};
    use we_hazards::physics::volcano::RoofClass;
    let grass = we_hazards::local::Site::flat(we_planet::Biome::Grassland);
    assert_eq!(crate::hazards::building_class(we_contracts::genesis::TechTier::Modern, &grass, true), (BuildingClass::Concrete, RoofClass::RcOld));
    assert_eq!(crate::hazards::building_class(we_contracts::genesis::TechTier::Industrial, &grass, false), (BuildingClass::Masonry, RoofClass::Sap));
    let collapsed = |tech: we_contracts::genesis::TechTier, urban: bool| {
        let (mut st, or) = stormy_world(33);
        // town housing: flats at addresses with a flat number (w1 3.18.1)
        st.sites.get_mut(site_a()).expect("site").urban = urban;
        crate::homes::assign(&mut st);
        for (i, pid) in st.residents(site_a()).into_iter().enumerate() {
            st.people.get_mut(pid).expect("p").ext.home = Some(PlaceId(900 + i as u64));
        }
        let d0 = first_day(&st, site_a());
        let day_min = i64::from(st.sites.get(site_a()).expect("site").day_min);
        let storm = HazardEvent { id: "storm.test".into(), day: d0, minute: 600, dur_min: 60, near: true, start: d0 * day_min + 600, data: HazardKind::Storm { gust_ms: 70.0, level: 4, trees: 0.0, cover: 0.0 } };
        {
            let s = st.sites.get_mut(site_a()).expect("site");
            s.tech = tech;
            s.hazards.events.push(storm);
        }
        let at = day_end(&st, site_a(), d0);
        crate::hazards::local_day(&mut st, &or, site_a(), LocalDay(d0), at)
            .iter()
            .filter(|e| matches!(e, SimEvent::Hazard { kind, detail, .. } if kind == "place_damaged" && detail.starts_with("storm.test:") && detail.ends_with(":4")))
            .count()
    };
    let (old, modern) = (collapsed(we_contracts::genesis::TechTier::Neolithic, false), collapsed(we_contracts::genesis::TechTier::Modern, true));
    assert!(old >= 3 && modern == 0, "70 m/s gust: {old} stone-age houses down, {modern} modern flats down");
}

/// spec-body-env:SPEC5-05 (DECISIONS 29): flat or house comes from the address of the living
/// residents, not from the `urban` flag of the site, which only decides for a place nobody lives in.
/// A modern town and a modern village hold the same flats and houses here: the class of a home
/// (`home_places`) follows the address in both, and the daily pass ruins exactly the same homes in both,
/// the brick houses by their own wind curve (about 0.62 at 70 m/s) and next to no concrete flat.
#[test]
fn spec5_05_the_address_decides_flat_or_house_not_the_urban_flag() {
    use we_contracts::genesis::TechTier;
    use we_hazards::local::{BuildingClass, HazardEvent, HazardKind};
    // The flats and the houses of the site, and those of them the storm brought down.
    let storm = |seed: u64, urban: bool| -> (Vec<PlaceId>, Vec<PlaceId>, Vec<PlaceId>) {
        let (mut st, or) = stormy_world(seed);
        {
            let s = st.sites.get_mut(site_a()).expect("site");
            s.urban = urban;
            s.tech = TechTier::Modern;
        }
        let (mut flats, mut houses) = (Vec::new(), Vec::new());
        for (i, pid) in st.residents(site_a()).into_iter().enumerate() {
            let home = PlaceId(900 + i as u64);
            let flat = (i % 2 == 0).then_some(1 + i as u32);
            let p = st.people.get_mut(pid).expect("p");
            p.ext.home = Some(home);
            p.ext.address = Some(Address { street: 0, house: 1 + i as u32, flat });
            if flat.is_some() {
                flats.push(home);
            } else {
                houses.push(home);
            }
        }
        let hsite = st.sites.get(site_a()).and_then(|s| s.hazard_site.clone()).expect("hazard site");
        let places = crate::hazards::home_places(&st, or.place_graph(site_a()), site_a(), TechTier::Modern, &hsite);
        for (homes, class) in [(&flats, BuildingClass::Concrete), (&houses, BuildingClass::Masonry)] {
            for h in homes {
                assert_eq!(places.iter().find(|p| p.id == *h).map(|p| p.class), Some(class), "urban={urban} {h:?}");
            }
        }
        let d0 = first_day(&st, site_a());
        let day_min = i64::from(st.sites.get(site_a()).expect("site").day_min);
        st.sites.get_mut(site_a()).expect("site").hazards.events.push(HazardEvent { id: "storm.test".into(), day: d0, minute: 600, dur_min: 60, near: true, start: d0 * day_min + 600, data: HazardKind::Storm { gust_ms: 70.0, level: 4, trees: 0.0, cover: 0.0 } });
        let at = day_end(&st, site_a(), d0);
        let ev = crate::hazards::local_day(&mut st, &or, site_a(), LocalDay(d0), at);
        let fell = |h: &PlaceId| {
            let want = format!("storm.test:{h:?}:4");
            ev.iter().any(|e| matches!(e, SimEvent::Hazard { kind, detail, .. } if kind == "place_damaged" && *detail == want))
        };
        let down = flats.iter().chain(&houses).copied().filter(fell).collect();
        (flats, houses, down)
    };
    let (mut flats, mut houses, mut flats_down, mut houses_down) = (0, 0, 0, 0);
    for seed in 60..80 {
        let (f, h, down) = storm(seed, false);
        assert_eq!(storm(seed, true).2, down, "seed {seed}: the urban flag changes nothing for lived-in homes");
        flats += f.len();
        houses += h.len();
        flats_down += down.iter().filter(|p| f.contains(p)).count();
        houses_down += down.iter().filter(|p| h.contains(p)).count();
    }
    assert!(flats_down * 20 <= flats, "{flats_down} of {flats} concrete flats down");
    assert!(houses_down * 3 > houses && houses_down < houses, "{houses_down} of {houses} brick houses down");
}

/// spec-mind-perc:F4: hazard harm runs in the daily pass, and a person it catches is frightened:
/// a quake that brings the houses down and a house fire raise the stored fear of everyone caught
/// who survives.
#[test]
fn f4_a_person_caught_by_a_hazard_is_frightened() {
    use we_hazards::local::{HazardEvent, HazardKind};
    let (mut st, or) = stormy_world(34);
    let residents = st.residents(site_a());
    for (i, pid) in residents.iter().enumerate() {
        st.people.get_mut(*pid).expect("p").ext.home = Some(PlaceId(900 + i as u64));
        place(&mut st, &or, *pid, PlaceId(900 + i as u64));
    }
    let d0 = first_day(&st, site_a());
    let day_min = i64::from(st.sites.get(site_a()).expect("site").day_min);
    let ev = |id: &str, minute: i64, dur: i64, data: HazardKind| HazardEvent { id: id.into(), day: d0, minute, dur_min: dur, near: true, start: d0 * day_min + minute, data };
    st.sites.get_mut(site_a()).expect("site").hazards.events.extend([
        ev("quake.test", 600, 1, HazardKind::Quake { mw: 7.5, dist_km: 5.0, mmi: 10.0, collapse: 1.0, main: true, level: 4 }),
        ev("house_fire.test", 700, 60, HazardKind::HouseFire { place: PlaceId(900) }),
    ]);
    let at = day_end(&st, site_a(), d0);
    let now = at.minute().0;
    let out = crate::hazards::local_day(&mut st, &or, site_a(), LocalDay(d0), at);
    let mut frightened = 0;
    for pid in &residents {
        let p = st.people.get(*pid).expect("p");
        if !p.core.alive {
            continue;
        }
        let fear = p.mind.fear.at(now, &or.mind.morale);
        assert!(fear >= 100.0 * we_hazards::physics::quake::COLLAPSE_LETHALITY, "{pid:?} caught in a collapse: fear {fear}");
        assert!(out.iter().any(|e| matches!(e, SimEvent::Mind(we_mind::events::MindEvent::FearChanged(f)) if f.pid == *pid)), "{pid:?}");
        frightened += 1;
    }
    assert!(frightened > 0, "someone survived the quake");
    // A house fire alone frightens its residents too.
    let (mut st2, or2) = stormy_world(35);
    let res2 = st2.residents(site_a());
    for (i, pid) in res2.iter().enumerate() {
        st2.people.get_mut(*pid).expect("p").ext.home = Some(PlaceId(900 + i as u64));
        place(&mut st2, &or2, *pid, PlaceId(900 + i as u64));
    }
    st2.sites.get_mut(site_a()).expect("site").hazards.events.push(ev("house_fire.test", 700, 60, HazardKind::HouseFire { place: PlaceId(900) }));
    crate::hazards::local_day(&mut st2, &or2, site_a(), LocalDay(d0), at);
    let fear_of = |st: &WorldState, p: PersonId| st.people.get(p).expect("p").mind.fear.at(now, &or2.mind.morale);
    assert!(fear_of(&st2, res2[0]) > 0.0, "the resident of the burning house is frightened");
    assert_eq!(fear_of(&st2, res2[1]), 0.0, "the neighbour is not");
}

/// spec-mind-perc:F4: the whole chain from the event to the flight, driven by the world clock alone.
/// People who are busy until after midnight (most of them asleep until morning) are in the shop next
/// door a minute before it, put there because the evening's household verbs lead everybody home. Then
/// the daily pass at local midnight applies a quake of that last minute, which brings down half of the houses
/// and meets them in the shop (DECISIONS 63, 65). The survivors meet the s06 fear save. Who is frightened past the flee threshold and still has a home
/// breaks off the current action, also a sleep, and runs there at that same minute, before the night's
/// sleep and before the thirst of the hours since supper (`f4_a_panic_comes_before_every_need`). The
/// bodies have ended their sleep on their own clock by then: `f4_a_panic_wakes_a_sleeping_body` covers
/// the body that has not. Who lost the home does not run into its ruins, and the rest keep the fear
/// of the threat itself (5 in a standing shop, 10 in a collapsed one) and do not run. Nothing
/// touches the plans or the needs by hand after the hazard.
#[test]
fn f4_a_person_caught_in_a_quake_flees_home() {
    use we_hazards::local::{burning_at, HazardEvent, HazardKind};
    let (mut fled, mut kept_calm, mut broke_sleep, mut homeless) = (0, 0, 0, 0);
    for seed in 40..100 {
        let (mut st, mut or) = stormy_world(seed);
        let residents = st.residents(site_a());
        let (street, shop) = (PlaceId(80), PlaceId(81));
        let indoors: Vec<PlaceId> = (0..residents.len() as u64).map(|i| PlaceId(900 + i)).chain([shop]).collect();
        or.roads = Some(Arc::new(one_street(&st, site_a(), street, &indoors)));
        for (i, pid) in residents.iter().enumerate() {
            st.people.get_mut(*pid).expect("p").ext.home = Some(PlaceId(900 + i as u64));
            place(&mut st, &or, *pid, PlaceId(900 + i as u64));
        }
        let d0 = first_day(&st, site_a());
        let day_min = i64::from(st.sites.get(site_a()).expect("site").day_min);
        {
            let s = st.sites.get_mut(site_a()).expect("site");
            // wattle houses: the class that takes the collapse share of the event itself
            s.tech = we_contracts::genesis::TechTier::Neolithic;
            s.hazards.events.push(HazardEvent { id: "quake.test".into(), day: d0, minute: day_min - 1, dur_min: 1, near: true, start: d0 * day_min + day_min - 1, data: HazardKind::Quake { mw: 7.0, dist_km: 10.0, mmi: 7.5, collapse: 0.5, main: true, level: 2 } });
        }
        let at = day_end(&st, site_a(), d0);
        let pm = at.minute().0;
        let minute = |n: i64| at.saturating_add(we_core::time::Span::minutes(n));
        let mut ev = crate::daily::advance(&mut st, &or, &mut NoExecutor, minute(-1)).expect("advance");
        // who would decide again by the end of the test anyway is left out
        let busy: Vec<PersonId> = residents.into_iter().filter(|pid| st.people.get(*pid).is_some_and(|p| p.core.alive && p.plan.busy_until > pm + 1)).collect();
        for pid in &busy {
            place(&mut st, &or, *pid, shop);
        }
        ev.extend(crate::daily::advance(&mut st, &or, &mut NoExecutor, minute(1)).expect("advance"));
        let limit = or.mind.morale.flee_threshold;
        let flights = |me: PersonId| -> Vec<Instant> {
            ev.iter()
                .filter_map(|e| match e {
                    SimEvent::Action { actor, verb, done: true, start, .. } if *actor == ActorId::Person(me) && verb.as_str() == "flee" => Some(*start),
                    _ => None,
                })
                .collect()
        };
        // asleep at midnight: the sleep began before it and was to end after it
        let slept = |me: PersonId| ev.iter().any(|e| matches!(e, SimEvent::Action { actor, verb, done: true, start, end, .. } if *actor == ActorId::Person(me) && verb.as_str() == "sleep" && *start < at && *end > at));
        for me in busy {
            let p = st.people.get(me).expect("p");
            if !p.core.alive {
                continue;
            }
            let here = st.whereabouts.place_of(ActorId::Person(me));
            let ledger = &st.sites.get(site_a()).expect("site").hazards;
            let home = p.ext.home.expect("home");
            let standing = p.ext.displaced.is_none() && !burning_at(ledger, home, (d0 + 1) * day_min) && ledger.damage.get(&home).is_none_or(|d| d.level < we_hazards::local::DISPLACE_LEVEL);
            let scared = p.mind.fear.at(pm, &or.mind.morale) >= limit;
            if scared && standing {
                assert_eq!(flights(me), vec![at], "seed {seed} {me:?} flees at the minute of the fear: {ev:?}");
                assert_eq!(here, Some(home), "seed {seed} {me:?}");
                fled += 1;
                broke_sleep += usize::from(slept(me));
            } else if scared {
                assert_ne!(here, Some(home), "seed {seed} {me:?} ran into a lost home");
                homeless += 1;
            } else {
                assert_eq!(flights(me), Vec::<Instant>::new(), "seed {seed} {me:?} ran without panic");
                assert_eq!(here, Some(shop), "seed {seed} {me:?}");
                kept_calm += 1;
            }
        }
    }
    assert!(fled > 0 && kept_calm > fled, "{fled} fled, {kept_calm} kept calm");
    assert!(broke_sleep > 0, "the panic broke off somebody's sleep action ({fled} fled)");
    assert!(homeless > 0, "somebody panicked in a house that fell");
}

/// spec-mind-perc:F4 (s07 8.5): a panic wakes the body too, not only the plan. Two people sleep in
/// the street on their body's own clock when the fear comes: the one the NPC loop drives wakes, the
/// player's person sleeps on, and so do both when fear has no role in the agency.
#[test]
fn f4_a_panic_wakes_a_sleeping_body() {
    for fear_role in [true, false] {
        let mut or = oracles(false);
        or.mind.agency.fear_role = fear_role;
        let (mut st, ids) = world(69, &or);
        let (npc, player) = (ids[0], ids[2]);
        st.set_control(player, ControlKind::External(we_contracts::keys::ControllerId(1))).expect("control");
        let at = st.now;
        for (pid, home) in [(npc, PlaceId(900)), (player, PlaceId(901))] {
            place(&mut st, &or, pid, PlaceId(80));
            let ctx = st.step_ctx(pid, at);
            let p = st.people.get_mut(pid).expect("p");
            p.ext.home = Some(home);
            p.plan.busy_until = at.minute().0 + 600;
            let b = p.body.as_mut().expect("body");
            b.fall_asleep(Some(600.0), None, &ctx, &mut Vec::new());
            assert!(b.asleep(), "{pid:?} sleeps before the fear");
        }
        crate::hazards::frighten(&mut st, &or, at, "test", [(npc, 100.0), (player, 100.0)]);
        for pid in [npc, player] {
            assert!(st.people.get(pid).expect("p").mind.fear.at(at.minute().0, &or.mind.morale) >= or.mind.morale.flee_threshold, "{pid:?} panics");
            assert!(action::flee_target(&st, &or, pid, at).is_some(), "{pid:?} has a home to run to");
        }
        let asleep = |pid: PersonId| st.people.get(pid).expect("p").body.as_ref().expect("body").asleep();
        assert_eq!(asleep(npc), !fear_role, "fear_role={fear_role}: the NPC");
        assert!(asleep(player), "fear_role={fear_role}: the player's person sleeps on");
    }
}

/// spec-mind-perc:F4 (s07 8.5): flight comes before every need. People stand in the street with no
/// drink, food, sleep, wash or talk for a day, so each of these needs is at its cap. Fear at the flee
/// threshold or at the panic floor (90) sends each of them home at that minute; just under the
/// threshold nobody runs and the needs decide.
#[test]
fn f4_a_panic_comes_before_every_need() {
    use we_mind::agency::choose::{urgency, LIMIT_DRINK, LIMIT_EAT, LIMIT_SLEEP};
    let or = oracles(false);
    let limit = or.mind.morale.flee_threshold;
    for (fear, runs) in [(limit - 1.0, false), (limit, true), (90.0, true)] {
        for seed in 40..50 {
            let (mut st, _) = world(seed, &or);
            let now = st.now;
            let m = now.minute().0;
            let residents = st.residents(site_a());
            let home = |i: usize| PlaceId(900 + i as u64);
            for (i, pid) in residents.iter().enumerate() {
                place(&mut st, &or, *pid, PlaceId(80));
                let p = st.people.get_mut(*pid).expect("p");
                p.ext.home = Some(home(i));
                let long_ago = m - 1440;
                (p.ext.last_drink, p.ext.last_meal, p.ext.woke, p.ext.last_wash, p.ext.last_talk) = (long_ago, long_ago, long_ago, long_ago, long_ago);
                we_mind::effects::raise_fear(&mut p.mind, *pid, m, fear, &or.mind);
                let old = std::mem::replace(&mut p.plan.busy_until, m);
                st.schedule_wake(*pid, Some(old));
            }
            for pid in &residents {
                let v = crate::agents::agent_view(&st, &or, &residents, *pid, m);
                assert_eq!((urgency(v.drink_min, LIMIT_DRINK), urgency(v.food_min, LIMIT_EAT), urgency(v.awake_min, LIMIT_SLEEP)), (1000, 1000, 1000), "seed {seed} {pid:?}");
            }
            let ev = crate::daily::advance_minutes(&mut st, &or, &mut NoExecutor, 1).expect("advance");
            for (i, me) in residents.iter().enumerate() {
                let ran: Vec<Instant> = ev
                    .iter()
                    .filter_map(|e| match e {
                        SimEvent::Action { actor, verb, done: true, start, .. } if *actor == ActorId::Person(*me) && verb.as_str() == "flee" => Some(*start),
                        _ => None,
                    })
                    .collect();
                assert_eq!(ran, if runs { vec![now] } else { Vec::new() }, "fear {fear} seed {seed} {me:?}: {ev:?}");
                if runs {
                    assert_eq!(st.whereabouts.place_of(ActorId::Person(*me)), Some(home(i)), "fear {fear} seed {seed} {me:?}");
                }
            }
        }
    }
}

/// The place graph of a one-street settlement for the road oracle, as the world facade derives it:
/// every place of `indoors` hangs on the outdoor `street` by a door.
fn one_street(st: &WorldState, site: SiteId, street: PlaceId, indoors: &[PlaceId]) -> GraphRoads {
    use we_contracts::scales::LinkKind;
    use we_contracts::space::Link;
    let mut places = vec![spot(street, PlaceKind::Street, Light::Outdoor)];
    places.extend(indoors.iter().map(|p| spot(*p, PlaceKind::Room, Light::Indoor)));
    let links = indoors.iter().map(|p| Link { a: street, b: *p, kind: LinkKind::Door, length_m: Some(10.0), door_id: None }).collect();
    let graph = PlaceGraph { seed: st.seed, settlement: site, places, links, doors: Vec::new(), home: None, work: None };
    GraphRoads { graphs: [(site, graph)].into_iter().collect(), opts: Default::default() }
}

/// spec-mind-perc:F4: the people a hazard catches are at home, most of them asleep, and the home
/// itself is the danger. A quake ruins every home in the daily pass (damage kept by place), or a
/// household fire burns them (`wide`, damage kept by address). Who panics runs out into the street
/// at that same minute, also from the shop next door and never into the lost home; who does not
/// panic stays. Only the household fire is started by hand, right after the daily pass (its
/// daily chance needs a planet model); the clock, the plans and the needs are the world loop's own.
#[test]
fn f4_a_panic_in_a_lost_home_runs_into_the_street() {
    use we_hazards::local::{HazardEvent, HazardKind};
    for fire in [false, true] {
        let (mut fled_asleep, mut fled_shop, mut kept_calm) = (0, 0, 0);
        for seed in 40..100 {
            let (mut st, mut or) = stormy_world(seed);
            let residents = st.residents(site_a());
            let (street, shop) = (PlaceId(80), PlaceId(81));
            let homes: Vec<PlaceId> = (0..residents.len() as u64).map(|i| PlaceId(900 + i)).collect();
            for (pid, home) in residents.iter().zip(&homes) {
                st.people.get_mut(*pid).expect("p").ext.home = Some(*home);
                place(&mut st, &or, *pid, *home);
            }
            let indoors: Vec<PlaceId> = homes.iter().copied().chain([shop]).collect();
            or.roads = Some(Arc::new(one_street(&st, site_a(), street, &indoors)));
            let d0 = first_day(&st, site_a());
            let at = day_end(&st, site_a(), d0);
            if !fire {
                let s = st.sites.get_mut(site_a()).expect("site");
                let start = d0 * i64::from(s.day_min) + 600;
                s.hazards.events.push(HazardEvent { id: "quake.test".into(), day: d0, minute: 600, dur_min: 1, near: true, start, data: HazardKind::Quake { mw: 7.5, dist_km: 5.0, mmi: 10.0, collapse: 1.0, main: true, level: 4 } });
            }
            // the evening's household verbs lead home, so the visit to the shop is of the last minute
            let mut evening = crate::daily::advance(&mut st, &or, &mut NoExecutor, at.saturating_add(we_core::time::Span::minutes(-1))).expect("advance");
            place(&mut st, &or, residents[0], shop);
            evening.extend(crate::daily::advance(&mut st, &or, &mut NoExecutor, at).expect("advance"));
            if fire {
                crate::wide::house_fires(&mut st, &or, site_a(), LocalDay(d0), at, 1.0);
            }
            let scared: Vec<PersonId> = residents.iter().copied().filter(|p| st.people.get(*p).is_some_and(|p| p.core.alive && p.mind.fear.at(at.minute().0, &or.mind.morale) >= or.mind.morale.flee_threshold)).collect();
            let night = crate::daily::advance_minutes(&mut st, &or, &mut NoExecutor, 1).expect("advance");
            for (i, me) in residents.iter().enumerate().filter(|(_, p)| st.people.get(**p).is_some_and(|p| p.core.alive)) {
                let ran: Vec<Instant> = night
                    .iter()
                    .filter_map(|e| match e {
                        SimEvent::Action { actor, verb, done: true, start, .. } if *actor == ActorId::Person(*me) && verb.as_str() == "flee" => Some(*start),
                        _ => None,
                    })
                    .collect();
                if !scared.contains(me) {
                    assert_eq!(ran, Vec::<Instant>::new(), "fire={fire} seed {seed} {me:?} ran without panic");
                    kept_calm += 1;
                    continue;
                }
                assert_eq!(ran, vec![at], "fire={fire} seed {seed} {me:?} runs at the minute of the fear: {night:?}");
                assert_eq!(st.whereabouts.place_of(ActorId::Person(*me)), Some(street), "fire={fire} seed {seed} {me:?}");
                let slept = evening.iter().any(|e| matches!(e, SimEvent::Action { actor, verb, done: true, end, .. } if *actor == ActorId::Person(*me) && verb.as_str() == "sleep" && *end > at));
                if i == 0 {
                    fled_shop += 1;
                } else {
                    fled_asleep += usize::from(slept);
                }
            }
        }
        assert!(fled_asleep > 0 && fled_shop > 0 && kept_calm > 0, "fire={fire}: {fled_asleep} ran from their sleep at home, {fled_shop} from the shop, {kept_calm} kept calm");
    }
}

/// spec-mind-perc:F4: a wound frightens by itself, without any `Threat` of the event: the stored
/// fear is the s06 3.18 threat level of the body row this wound became (not of an older, graver
/// one), or the panic floor (90) of a failed fear save. A severity-0 wound makes no row and no fear.
#[test]
fn f4_a_wound_alone_frightens_by_its_threat_level() {
    use we_body::arousal::{threat_level, ThreatKind};
    use we_contracts::effect::WoundSpec;
    use we_contracts::scales::WoundKind;
    use we_core::scale::BodyPart;
    use we_hazards::local::WorldEffect;
    use we_mind::events::MindEvent;
    let or = oracles(false);
    // Everybody at the site already has an old wound that bleeds far more, then gets `new`.
    let hurt = |new: WoundSpec| -> (WorldState, Vec<PersonId>, Vec<SimEvent>) {
        let (mut st, _) = world(45, &or);
        let (at, day) = (st.now, LocalDay(first_day(&st, site_a())));
        let ids = st.residents(site_a());
        let old = WoundSpec { id: None, part: Some(BodyPart::RightLeg), kind: WoundKind::Cut, severity: 3, bleed_ml_min: 300.0, dirty_water: false };
        for pid in &ids {
            assert!(crate::daily::wound_body(st.people.get_mut(*pid).expect("p").body.as_mut().expect("body"), &old));
        }
        let fx: Vec<WorldEffect> = ids.iter().map(|pid| WorldEffect::Wound { event: "slide.test".into(), person: *pid, wound: new.clone(), fresh: true }).collect();
        let ev = crate::hazards::apply_world_effects(&mut st, &or, site_a(), day, at, &fx);
        assert!(!ev.iter().any(|e| matches!(e, SimEvent::Gap { .. })), "{ev:?}");
        (st, ids, ev)
    };
    let told = |ev: &[SimEvent], who: PersonId| ev.iter().filter(|e| matches!(e, SimEvent::Mind(MindEvent::FearChanged(f)) if f.pid == who)).count();
    let crush = WoundSpec { id: None, part: Some(BodyPart::LeftLeg), kind: WoundKind::Crush, severity: 4, bleed_ml_min: 10.0, dirty_water: false };

    let (st, ids, ev) = hurt(crush.clone());
    let mut by_threat = 0;
    for pid in &ids {
        let p = st.people.get(*pid).expect("p");
        let b = p.body.as_ref().expect("body");
        assert_eq!(b.wounds.len(), 2, "{pid:?}");
        let level = |i: usize| we_mind::mind::morale::round3(threat_level(&ThreatKind::Strike(&b.wounds[i]), &b.phys, b.blood_volume_l(), &or.body));
        let (graver, want) = (level(0), level(1));
        assert!(0.0 < want && want < 90.0 && want < graver, "{pid:?}: the new wound {want}, the old one {graver}");
        let fear = p.mind.fear.at(st.now.minute().0, &or.mind.morale);
        assert!(fear == want || fear == 90.0, "{pid:?}: fear {fear}, want {want} or a panic");
        assert_eq!(told(&ev, *pid), 1, "{pid:?}");
        by_threat += usize::from(fear == want);
    }
    assert!(by_threat > 0, "somebody keeps their head and the fear of the wound itself");

    let (st, ids, ev) = hurt(WoundSpec { severity: 0, bleed_ml_min: 0.0, ..crush });
    for pid in &ids {
        let p = st.people.get(*pid).expect("p");
        assert_eq!(p.body.as_ref().expect("body").wounds.len(), 1, "{pid:?}: no row for a severity-0 wound");
        assert_eq!(p.mind.fear.at(st.now.minute().0, &or.mind.morale), 0.0, "{pid:?}");
        assert_eq!(told(&ev, *pid), 0, "{pid:?}");
    }
}

/// spec-mind-perc:F4: the threat level of a wound is what it bleeds. One that does not bleed makes
/// its row in the body but no fear, no save and no fear event.
#[test]
fn f4_a_wound_that_does_not_bleed_brings_no_fear() {
    use we_contracts::effect::WoundSpec;
    use we_contracts::scales::WoundKind;
    use we_core::scale::BodyPart;
    use we_hazards::local::WorldEffect;
    use we_mind::events::MindEvent;
    let or = oracles(false);
    let (mut st, _) = world(45, &or);
    let (at, day) = (st.now, LocalDay(first_day(&st, site_a())));
    let ids = st.residents(site_a());
    let bruise = WoundSpec { id: None, part: Some(BodyPart::LeftLeg), kind: WoundKind::Blunt, severity: 2, bleed_ml_min: 0.0, dirty_water: false };
    let fx: Vec<WorldEffect> = ids.iter().map(|pid| WorldEffect::Wound { event: "quake.test".into(), person: *pid, wound: bruise.clone(), fresh: true }).collect();
    let ev = crate::hazards::apply_world_effects(&mut st, &or, site_a(), day, at, &fx);
    assert!(!ids.is_empty());
    for pid in &ids {
        let p = st.people.get(*pid).expect("p");
        assert_eq!(p.body.as_ref().expect("body").wounds.len(), 1, "{pid:?}");
        assert_eq!(p.mind.fear.at(at.minute().0, &or.mind.morale), 0.0, "{pid:?}");
    }
    assert!(!ev.iter().any(|e| matches!(e, SimEvent::Mind(MindEvent::FearChanged(_)))), "{ev:?}");
}

/// spec-mind-perc:F4: who runs from a lost home runs to the nearest dry place in the open: not into
/// the water next door, not on from the open, and nowhere from a place without a way out.
#[test]
fn f4_the_nearest_outdoor_place_is_dry_and_in_the_open() {
    use crate::oracles::RoadOracle;
    use we_contracts::scales::{LinkKind, PlaceMedium};
    use we_contracts::space::Link;
    let (st, ids) = world(45, &oracles(false));
    let (street, home, pond, field, cellar) = (PlaceId(80), PlaceId(900), PlaceId(81), PlaceId(82), PlaceId(901));
    let mut roads = one_street(&st, site_a(), street, &[home]);
    let g = roads.graphs.get_mut(&site_a()).expect("graph");
    let open = g.places[0].clone();
    let room = g.places[1].clone();
    g.places.push(Place { id: pond, medium: PlaceMedium::Water, ..open.clone() });
    g.places.push(Place { id: field, ..open });
    g.places.push(Place { id: cellar, ..room });
    let link = |a: PlaceId, b: PlaceId, m: f64| Link { a, b, kind: LinkKind::Door, length_m: Some(m), door_id: None };
    g.links.push(link(home, pond, 1.0));
    g.links.push(link(home, field, 200.0));
    let to = |from: PlaceId| roads.nearest_outdoor(ids[0], site_a(), from);
    assert_eq!(to(home), Some(street), "10 m to the street, 200 m to the field, 1 m into the pond");
    assert_eq!(to(street), None, "in the open already");
    assert_eq!(to(pond), None, "outdoors, if wet");
    assert_eq!(to(cellar), None, "no way out");
    assert_eq!(to(PlaceId(7)), None, "not a place of the site");
    assert_eq!(roads.nearest_outdoor(ids[0], site_b(), home), None, "no graph of the site");
}

/// spec-mind-perc:F4: a risk under the d100 resolution (`MIN_ROLLED_RISK`) is stored as it is and
/// never becomes a panic; at the limit the fear save is rolled and some people do panic.
#[test]
fn f4_a_risk_under_the_d100_resolution_is_stored_but_not_rolled() {
    let or = oracles(false);
    let (mut st, ids) = world(44, &or);
    let at = st.now;
    let now = at.minute().0;
    // the same 200 save keys for every person at both intensities
    let mut fears = |x: f64| -> Vec<f64> {
        let mut v = Vec::new();
        for k in 0..200 {
            for who in &ids {
                st.people.get_mut(*who).expect("p").mind.fear = we_mind::mind::morale::FearAnchor { m: now, v: 0.0 };
            }
            crate::hazards::frighten(&mut st, &or, at, &format!("risk{k}"), ids.iter().map(|who| (*who, x)));
            v.extend(ids.iter().map(|who| st.people.get(*who).expect("p").mind.fear.at(now, &or.mind.morale)));
        }
        v
    };
    let limit = 100.0 * we_checks::saves::MIN_ROLLED_RISK;
    let under = limit - 0.001;
    let calm = fears(under);
    assert!(calm.iter().all(|f| (f - under).abs() < 1e-9), "{calm:?}");
    let rolled = fears(limit);
    assert!(rolled.iter().all(|f| (f - limit).abs() < 1e-9 || *f == 90.0), "{rolled:?}");
    assert!(rolled.contains(&90.0) && rolled.iter().any(|f| *f < 90.0), "some panic, some do not");
}

/// spec-mind-perc:F4: the household fires of the daily pass (`wide::house_fires`, the only house
/// fires of the world: the stepper gets no hearths) frighten the residents who get out: the death
/// risk of the fire, or the panic floor for one who fails the fear save badly.
#[test]
fn f4_a_household_fire_frightens_its_survivors() {
    let or = oracles(false);
    let (mut st, _) = world(43, &or);
    for (i, pid) in st.residents(site_a()).into_iter().enumerate() {
        st.people.get_mut(pid).expect("p").ext.home = Some(PlaceId(900 + i as u64));
        place(&mut st, &or, pid, PlaceId(900 + i as u64));
    }
    let at = st.now;
    let day = LocalDay(first_day(&st, site_a()));
    crate::wide::house_fires(&mut st, &or, site_a(), day, at, 1.0);
    let fear = |s: SiteId| -> Vec<f64> { st.people.iter().filter(|(_, p)| p.core.alive && p.core.site == s).map(|(_, p)| p.mind.fear.at(at.minute().0, &or.mind.morale)).collect() };
    let burnt = fear(site_a());
    assert!(!burnt.is_empty() && burnt.iter().all(|f| *f == 100.0 * crate::wide::FIRE_DEATH_P || *f == 90.0), "{burnt:?}");
    assert!(fear(site_b()).iter().all(|f| *f == 0.0), "the other town did not burn");
}
