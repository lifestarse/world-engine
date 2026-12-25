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
use std::sync::Arc;
use we_contracts::scales::{Light, PlaceKind};
use we_contracts::space::{Place, PlaceGraph};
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
    /// On the way from the house to the field.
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

/// The world of a seed whose five people of site A all live in the house and stand at `stands` at the
/// end of day `d` of the site.
fn housed_world(seed: u64, or: &WorldOracles, stands: [Stand; 5], d: i64) -> (WorldState, Vec<PersonId>) {
    let (mut st, _) = world(seed, or);
    let ids = st.residents(site_a());
    assert_eq!(ids.len(), 5);
    let at = day_end(&st, site_a(), d);
    for (pid, stand) in ids.iter().zip(stands) {
        st.people.get_mut(*pid).expect("p").ext.home = Some(HOUSE);
        match stand {
            Stand::In(p) => place(&mut st, or, *pid, p),
            Stand::Road => {
                place(&mut st, or, *pid, HOUSE);
                st.whereabouts.start_move(ActorId::Person(*pid), FIELD, at, Some(30.0), we_space::transport::TransportMode::Walk).expect("on the road");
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
    // Each of the two cases is reported by itself.
    for lost in [Stand::NoRow, Stand::In(PlaceId(999))] {
        let (_, _, ev) = hazard_day_of("only.x", falling_trees(), [lost, Stand::In(ROOM), Stand::In(ROOM), Stand::In(ROOM), Stand::In(ROOM)]);
        assert!(has_gap(&ev, crate::hazards::NO_PLACE_GAP), "{ev:?}");
    }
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
    let rows = crate::hazards::places_of(Some(&hazard_graph()), &homes);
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
    let alone = crate::hazards::places_of(None, &homes);
    assert_eq!(alone.iter().map(|p| p.id).collect::<Vec<_>>(), vec![HOUSE, tent]);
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
        let (out, ev) = action::run(&mut st, &or, &mut ex, &r, None);
        assert!(!out.done, "{verb} succeeded with no consequence");
        assert!(out.effects.is_empty(), "{verb}");
        let _ = ev;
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
        Some(crate::oracles::WeatherSample { air_c, rh: 0.5, wind_m_s: 1.0, cloud: 0.3, precip_mm_h: 0.0, snow_mm_h: 0.0 })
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
