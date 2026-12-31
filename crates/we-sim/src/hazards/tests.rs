//! Tests of the harm, fear, prices, home and goods losses hazards bring, of building classes and the footprint, with shared
//! fixtures.

use super::*;
use crate::action::NoExecutor;
use crate::oracles::{Fate, GraphRoads, RoomAir, WeatherSample};
use crate::tests::{oracles, site_a, spot, world, Mild, Stormy};
use std::sync::Arc;
use we_contracts::effect::{FoodAt, Party, ThingSpec, WoundSpec};
use we_contracts::env::PlacePhysics;
use we_contracts::larder::Lot;
use we_contracts::scales::{ItemKind, Light, PlaceKind, WoundKind};
use we_core::scale::BodyPart;
use we_hazards::cataclysm::{
    ForcedEventSpec, Kind, PlanetInput, PowerLaw, RateInjection, Region, WorldOptions,
};
use we_hazards::local::HazardHour;
use we_planet::Biome;

#[test]
fn simulated_footprint_is_the_plots_of_the_residents() {
    let area = |residents: usize| {
        let r = sim_footprint_km(residents);
        core::f64::consts::PI * r * r
    };
    for residents in [1usize, 5, 3_000, 330_000] {
        let want = residents as f64 / SETTLED_PER_KM2;
        assert!(
            (area(residents) / want - 1.0).abs() < 1e-12,
            "{residents} residents: {} km2, want {want}",
            area(residents)
        );
    }
    assert!(
        sim_footprint_km(5) > sim_footprint_km(1)
            && sim_footprint_km(330_000) > sim_footprint_km(5)
    );
    // nobody materialised: the disc of one plot, never a zero area
    assert_eq!(sim_footprint_km(0), sim_footprint_km(1));
}

/// Mild days without any storm: the stepper itself brings no harm.
struct Calm;
impl WeatherOracle for Calm {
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
            months_per_year: 12.0,
        })
    }
}

/// A medieval village (timber houses) in calm weather, each resident in a home place of its own.
fn calm_village(seed: u64) -> (WorldState, WorldOracles, Vec<PersonId>) {
    let mut or = WorldOracles::bare();
    or.weather = Some(Arc::new(Calm));
    let (mut st, _) = world(seed, &or);
    let s = st.sites.get_mut(site_a()).expect("site");
    s.hazard_site = Some(hz::Site::flat(Biome::Grassland));
    s.tech = TechTier::Medieval;
    let ids = st.residents(site_a());
    for (i, pid) in ids.iter().enumerate() {
        live_in(&mut st, &[*pid], PlaceId(900 + i as u64));
    }
    (st, or, ids)
}

fn today(st: &WorldState) -> LocalDay {
    st.sites
        .get(site_a())
        .expect("site")
        .clock(st.epoch)
        .local(st.now)
        .day
}

fn end_of(st: &WorldState, day: LocalDay) -> Instant {
    st.sites
        .get(site_a())
        .expect("site")
        .clock(st.epoch)
        .day_start(LocalDay(day.0 + 1))
}

fn clock_start(st: &WorldState, day: LocalDay) -> Instant {
    end_of(st, LocalDay(day.0 - 1))
}

/// Out of focus nobody is stepped: everybody is at home and at rest until a hazard meets him.
fn off_screen(st: &mut WorldState) {
    st.set_site_lod(site_a(), Lod::Background).expect("lod");
}

/// The ground of site a, so that the planet schedule can reach it.
fn grounded(st: &mut WorldState) {
    st.sites.get_mut(site_a()).expect("site").hazard_site = Some(hz::Site::flat(Biome::Grassland));
}

/// The instant of minute `minute` of local day `day`.
fn minute_of(st: &WorldState, day: LocalDay, minute: i64) -> Instant {
    clock_start(st, day).saturating_add(Span::minutes(minute))
}

/// Puts a quake that brings every timber house down at 10:00 of local day `day` into the ledger.
fn quake(st: &mut WorldState, day: LocalDay) {
    quake_at(st, day, 600);
}

/// The same at another minute of the day.
fn quake_at(st: &mut WorldState, day: LocalDay, minute: i64) {
    let data = hz::HazardKind::Quake {
        mw: 6.5,
        dist_km: 10.0,
        mmi: 7.0,
        collapse: 1.0,
        main: true,
        level: 2,
    };
    push_event(st, site_a(), day, minute, 1, "test", data);
}

/// Puts an event into the ledger of a site before its day is drawn.
fn push_event(
    st: &mut WorldState,
    site: SiteId,
    day: LocalDay,
    minute: i64,
    dur_min: i64,
    name: &str,
    data: hz::HazardKind,
) -> String {
    let s = st.sites.get_mut(site).expect("site");
    let start = day.0 * i64::from(s.day_min()) + minute;
    let id = format!("{}.d{}.{name}{minute}", data.code(), day.0);
    s.hazards.events.push(hz::HazardEvent {
        id: id.clone(),
        day: day.0,
        minute,
        dur_min,
        near: true,
        start,
        data,
    });
    id
}

fn fear_at(st: &WorldState, or: &WorldOracles, pid: PersonId, at: Instant) -> f64 {
    st.people
        .get(pid)
        .expect("p")
        .mind
        .fear
        .at(at.minute().0, &or.mind.morale)
}

fn body(st: &mut WorldState, pid: PersonId) -> &mut we_body::body::Body {
    st.people
        .get_mut(pid)
        .and_then(|p| p.body.as_mut())
        .expect("body")
}

fn crush(bleed_ml_min: f64) -> WoundSpec {
    WoundSpec {
        id: None,
        part: Some(BodyPart::LeftLeg),
        kind: WoundKind::Crush,
        severity: 4,
        bleed_ml_min,
        dirty_water: false,
    }
}

/// The s06 threat level of the newest wound of a person, as the fear store keeps it.
fn wound_threat(st: &WorldState, or: &WorldOracles, pid: PersonId) -> f64 {
    let b = st
        .people
        .get(pid)
        .and_then(|p| p.body.as_ref())
        .expect("body");
    let w = b.wounds.last().expect("wound");
    we_mind::mind::morale::round3(we_body::arousal::threat_level(
        &we_body::arousal::ThreatKind::Strike(w),
        &b.phys,
        b.blood_volume_l(),
        &or.body,
    ))
}

fn has_gap(ev: &[SimEvent], prefix: &str) -> bool {
    ev.iter()
        .any(|e| matches!(e, SimEvent::Gap { code } if code.starts_with(prefix)))
}

/// Review pass 1: a quake of a day the stepper missed brings the houses down when it is caught up,
/// but nobody is frightened by it days later; the same quake on the settled day does frighten.
#[test]
fn a_catch_up_brings_harm_but_no_fear_of_old_events() {
    let run = |quake_day: i64| {
        let (mut st, or, ids) = calm_village(61);
        off_screen(&mut st);
        let d0 = today(&st);
        let at = end_of(&st, d0);
        local_day(&mut st, &or, site_a(), d0, at);
        quake(&mut st, LocalDay(d0.0 + quake_day));
        let last = LocalDay(d0.0 + 10);
        let at = end_of(&st, last);
        local_day(&mut st, &or, site_a(), last, at);
        let alive: Vec<PersonId> = ids
            .into_iter()
            .filter(|p| st.people.get(*p).is_some_and(|p| p.core.alive))
            .collect();
        assert!(!alive.is_empty());
        assert!(
            alive
                .iter()
                .all(|p| st.people.get(*p).is_some_and(|p| p.ext.displaced.is_some())),
            "every house came down"
        );
        // read at the minute of a quake of the last day: fear halves every ten minutes
        let then = minute_of(&st, last, 600);
        alive
            .into_iter()
            .map(|p| fear_at(&st, &or, p, then))
            .collect::<Vec<f64>>()
    };
    let old = run(1);
    assert!(old.iter().all(|f| *f == 0.0), "{old:?}");
    let fresh = run(10);
    assert!(fresh.iter().all(|f| *f > 0.0), "{fresh:?}");
}

/// The grain demand elasticity of the config sets the price a drought drives grain to, over a season; one that is no demand elasticity
/// (not negative) is never replaced by the default: it is a gap, reported once, and the hazards of the
/// day are not stepped.
#[test]
fn the_configured_elasticity_prices_a_drought() {
    let run = |elasticity: Option<f64>| {
        let (mut st, mut or, _) = calm_village(69);
        or.cfg.hazards.grain_demand_elasticity = elasticity;
        // today began before the world did
        let day = LocalDay(today(&st).0 + 1);
        let s = st.sites.get_mut(site_a()).expect("site");
        let start = day.0 * i64::from(s.day_min());
        let data = hz::HazardKind::Drought {
            loss: 0.5,
            spi3: -2.0,
        };
        s.hazards.events.push(hz::HazardEvent {
            id: "drought.test".into(),
            day: day.0,
            minute: 0,
            dur_min: 1440,
            near: true,
            start,
            data,
        });
        let at = end_of(&st, day);
        let ev = local_day(&mut st, &or, site_a(), day, at);
        let season = at.saturating_add(Span::std_days(120));
        (
            grain_price_factor(&st, site_a(), season),
            grain_price_factor(&st, site_a(), at),
            has_gap(&ev, "sim.hazards.config"),
        )
    };
    // half the harvest lost: 0.5^(1/-0.6) = 3.17, and 0.5^(1/-0.3) = 10.08 by default
    let (set, day_one, gap) = run(Some(-0.6));
    assert!((set - 3.1748).abs() < 1e-3 && !gap, "{set}");
    // one day of the 120 the price takes to get there
    assert!((day_one - (1.0 + 2.1748 / 120.0)).abs() < 1e-3, "{day_one}");
    let (default, _, gap) = run(None);
    assert!((default - 10.0794).abs() < 1e-3 && !gap, "{default}");
    assert_eq!(run(Some(0.3)), (1.0, 1.0, true));
}

/// Review pass 1: a hazard wound never takes the id of a wound still open. The older wound stays,
/// and the new one frightens by its own threat level.
#[test]
fn a_hazard_wound_keeps_the_open_wounds_and_frightens() {
    let or = oracles(false);
    let (mut st, _) = world(62, &or);
    let me = st.residents(site_a())[0];
    // two wounds, the first one healed: one is open
    for _ in 0..2 {
        assert!(crate::daily::wound_body(
            body(&mut st, me),
            &WoundSpec {
                severity: 2,
                ..crush(0.0)
            }
        ));
    }
    body(&mut st, me).wounds.remove(0);
    let open = body(&mut st, me).wounds[0].id;
    let (day, at) = (today(&st), st.now);
    apply_world_effects(
        &mut st,
        &or,
        site_a(),
        day,
        at,
        &[WorldEffect::Wound {
            event: "quake.test".into(),
            person: me,
            wound: crush(9.0),
            fresh: true,
        }],
    );
    let ids: Vec<_> = body(&mut st, me).wounds.iter().map(|w| w.id).collect();
    assert!(
        ids.len() == 2 && ids[0] == open && ids[1] != open,
        "{ids:?}"
    );
    let (fear, want) = (fear_at(&st, &or, me, at), wound_threat(&st, &or, me));
    assert!(
        want > 0.0 && (fear == want || fear == 90.0),
        "fear {fear}, wound {want}"
    );
}

/// Review pass 1: the fear is that of the strongest threat, the event's lethality or the wound; a
/// wound of an earlier day adds none.
#[test]
fn the_stronger_of_event_and_wound_frightens() {
    let or = oracles(false);
    let run = |lethality: f64, fresh: bool| -> (f64, f64) {
        let (mut st, _) = world(63, &or);
        let me = st.residents(site_a())[0];
        let (day, at) = (today(&st), st.now);
        let fx = [
            WorldEffect::Threat {
                event: "slide.test".into(),
                person: me,
                lethality,
            },
            WorldEffect::Wound {
                event: "slide.test".into(),
                person: me,
                wound: crush(9.0),
                fresh,
            },
        ];
        apply_world_effects(&mut st, &or, site_a(), day, at, &fx);
        (fear_at(&st, &or, me, at), wound_threat(&st, &or, me))
    };
    // 0.1 is under the d100 resolution: never rolled, so never a panic
    let (fear, wound) = run(0.001, true);
    assert!(
        wound > 0.1 && wound < 50.0 && (fear == wound || fear == 90.0),
        "fear {fear}, wound {wound}"
    );
    assert_eq!(run(0.001, false).0, 0.1, "an old wound");
    let (fear, _) = run(0.5, true);
    assert!(fear == 50.0 || fear == 90.0, "fear {fear}");
}

/// Review pass 1: a person with a body whose character sheet cannot be built is a gap, not a
/// silent skip of the fear save; a person without a body has nothing to roll.
#[test]
fn a_fear_save_without_a_sheet_is_a_gap() {
    let or = oracles(false);
    let (mut st, ids) = world(64, &or);
    let at = st.now;
    let now = at.minute().0;
    let mind = &mut st.people.get_mut(ids[0]).expect("a cook").mind;
    mind.set_level(we_core::scale::SkillId(u16::MAX), 5, now);
    let ev = frighten(&mut st, &or, at, "test", [(ids[0], 10.0)]);
    assert!(has_gap(&ev, "sim.hazards.fear:"), "{ev:?}");
    assert_eq!(
        fear_at(&st, &or, ids[0], at),
        10.0,
        "the threat itself still counts"
    );
    st.people.get_mut(ids[3]).expect("p").body = None;
    let ev = frighten(&mut st, &or, at, "test", [(ids[3], 10.0)]);
    assert!(!has_gap(&ev, "sim.hazards"), "{ev:?}");
    assert_eq!(fear_at(&st, &or, ids[3], at), 10.0);
}

/// Review pass 1: a config without a panic level cannot turn the panic off unnoticed.
#[test]
fn a_missing_panic_level_is_a_gap() {
    let run = |or: &WorldOracles| {
        let (mut st, _) = world(65, or);
        let (at, ids) = (st.now, st.residents(site_a()));
        let mut ev = Vec::new();
        for k in 0..40 {
            for who in &ids {
                st.people.get_mut(*who).expect("p").mind.fear = Default::default();
            }
            ev.extend(frighten(
                &mut st,
                or,
                at,
                &format!("k{k}"),
                ids.iter().map(|p| (*p, 50.0)),
            ));
        }
        has_gap(&ev, "sim.hazards.fear_level")
    };
    let mut or = oracles(false);
    assert!(!run(&or));
    or.body.cfg.arousal_fear_level.remove(&FearState::Panic);
    assert!(run(&or));
}

/// Review pass 1 (spec-body-env:SPEC5-05): the address of the residents, not the site, says whether
/// a home is a house or a flat, for the daily pass and for the scene, which takes its class from the
/// same rows; a home whose residents have no address has the site's housing.
#[test]
fn a_home_is_a_flat_or_a_house_by_its_address() {
    let (mut st, _, ids) = calm_village(66);
    let hsite = hz::Site::flat(Biome::Grassland);
    for urban in [true, false] {
        st.sites.get_mut(site_a()).expect("site").urban_share = if urban { 1.0 } else { 0.0 };
        for (pid, address) in [
            (
                ids[0],
                Some(Address {
                    street: 1,
                    house: 2,
                    flat: None,
                }),
            ),
            (
                ids[1],
                Some(Address {
                    street: 1,
                    house: 3,
                    flat: Some(4),
                }),
            ),
            (ids[2], None),
        ] {
            st.people.get_mut(pid).expect("p").ext.address = address;
        }
        let places = home_places(&st, None, site_a(), TechTier::Modern, &hsite);
        let class = |home: u64| {
            places
                .iter()
                .find(|p| p.id == PlaceId(home))
                .expect("home")
                .class
        };
        let of = |flat: bool| {
            if flat {
                BuildingClass::Concrete
            } else {
                BuildingClass::Masonry
            }
        };
        for (home, flat) in [(900, false), (901, true), (902, urban)] {
            assert_eq!(class(home), of(flat), "home {home}, urban {urban}");
        }
    }
}

/// Review pass 1 (spec-body-env:SPEC5-05): turf walls follow the cold season (s09 3.2), not the
/// annual mean: a village on cold wet grassland lives in earthen houses.
#[test]
fn a_cold_winter_makes_turf_houses() {
    let mut cold = hz::Site::flat(Biome::Grassland);
    (cold.t_mean_c, cold.precip_mm, cold.t_cold_c) = (3.0, 400.0, -15.0);
    assert_eq!(
        building_class(TechTier::Medieval, &cold, false).0,
        BuildingClass::Earthen
    );
    cold.t_cold_c = -5.0;
    assert_eq!(
        building_class(TechTier::Medieval, &cold, false).0,
        BuildingClass::Timber
    );
}

/// Review pass 1: an epidemic that goes on for two years frightens the residents on the day it
/// reaches them, not again every midnight with a new fear event each.
#[test]
fn a_lasting_cataclysm_frightens_at_its_onset_only() {
    use we_hazards::cataclysm::{
        example_planet, years_of, CataclysmWorld, Detail, ForcedEventSpec, Kind, Shelter,
    };
    let mut or = oracles(false);
    let (mut st, _) = world(67, &or);
    let planet = example_planet(3, 8e9, 48);
    let source = planet.regions[20].clone();
    {
        // the epidemic starts at the site: no arrival delay
        grounded(&mut st);
        let s = st.sites.get_mut(site_a()).expect("site");
        (s.lat, s.lon) = (source.lat, source.lon);
    }
    let d0 = today(&st);
    // one hour into the first whole local day
    let start = years_of(
        &st.epoch,
        end_of(&st, d0).saturating_add(we_core::time::Span::minutes(60)),
    );
    let spec = ForcedEventSpec::new(Kind::Pandemic, start)
        .with_scale(5)
        .num("mortality", 0.3)
        .num("r0", 2.5)
        .num("duration_years", 2.0)
        .text("region", &source.id);
    let cw = Arc::new(CataclysmWorld::new(3, planet, vec![], vec![spec]).expect("cataclysm world"));
    or.cataclysm = Some(cw.clone());
    let mut lasting = 0;
    for d in 1..=8 {
        let day = LocalDay(d0.0 + d);
        let at = end_of(&st, day);
        let lived = was_lived(&st, site_a(), at);
        let ev = cataclysm_day(&mut st, &or, site_a(), day, at, lived);
        let onset = ev
            .iter()
            .any(|e| matches!(e, SimEvent::Hazard { kind, .. } if kind == "cataclysm"));
        let scared: BTreeSet<PersonId> = ev
            .iter()
            .filter_map(|e| {
                if let SimEvent::Mind(we_mind::events::MindEvent::FearChanged(f)) = e {
                    Some(f.pid)
                } else {
                    None
                }
            })
            .collect();
        if d == 1 {
            let alive: BTreeSet<PersonId> = st.residents(site_a()).into_iter().collect();
            assert!(
                onset && !alive.is_empty() && scared == alive,
                "everybody is frightened at the onset: {ev:?}"
            );
        } else if !onset {
            assert!(scared.is_empty(), "day {d}: {ev:?}");
            let day_at = cw
                .day_at(
                    source.lat,
                    source.lon,
                    years_of(&st.epoch, clock_start(&st, day)),
                    years_of(&st.epoch, at),
                    Detail::Near,
                    &Shelter::default(),
                    hz::Site::flat(Biome::Grassland).query_site(),
                )
                .expect("day");
            lasting += usize::from(day_at.exposure.iter().any(|x| x.integrated_hazard > 1e-4));
        }
    }
    assert!(lasting > 0, "the epidemic goes on killing after its onset");
}

/// A quake of the planet schedule is one event of the ledger, at its own minute: one an hour before midnight
/// frightens on its own day, not again on the next.
#[test]
fn a_strike_frightens_on_its_own_day() {
    let (mut st, mut or, _) = calm_village(68);
    off_screen(&mut st);
    let first = LocalDay(today(&st).0 + 1);
    let next = LocalDay(first.0 + 1);
    let start = minute_of(&st, first, 23 * 60);
    let (lat, lon) = st
        .sites
        .get(site_a())
        .map(|s| (s.lat, s.lon))
        .expect("site");
    let spec = ForcedEventSpec::new(Kind::Earthquake, years_of(&st.epoch, start))
        .at(lat, lon)
        .num("mw", 7.5)
        .flag("offshore", false);
    or.cataclysm = Some(schedule_with(&st, vec![spec], Some(false)));
    let scared = |ev: &[SimEvent]| {
        ev.iter()
            .filter(|e| {
                matches!(
                    e,
                    SimEvent::Mind(we_mind::events::MindEvent::FearChanged(_))
                )
            })
            .count()
    };
    let at = end_of(&st, first);
    let ev = local_day(&mut st, &or, site_a(), first, at);
    assert!(ev.iter().any(|e| matches!(e, SimEvent::Hazard { kind, detail, .. } if kind == "event" && detail.starts_with("quake."))), "{ev:?}");
    let alive = st.residents(site_a());
    assert!(!alive.is_empty());
    assert_eq!(scared(&ev), alive.len(), "{ev:?}");
    for pid in alive {
        assert!(fear_at(&st, &or, pid, start) > 0.0, "{pid:?}");
    }
    let at = end_of(&st, next);
    let ev = local_day(&mut st, &or, site_a(), next, at);
    assert_eq!(scared(&ev), 0, "{ev:?}");
    // the shaking lasts for days in the schedule, but nobody rolls for it a second time
    let lived = was_lived(&st, site_a(), at);
    let ev = cataclysm_day(&mut st, &or, site_a(), next, at, lived);
    assert!(
        !ev.iter().any(|e| matches!(e, SimEvent::PersonDied { .. })),
        "{ev:?}"
    );
}

/// Review pass 1: a resident without an address yet (they came from another site) who loses the
/// home is given one, so the loss is recorded and they are rehoused.
#[test]
fn a_resident_without_an_address_is_displaced_and_rehoused() {
    let (mut st, or, ids) = calm_village(61);
    for pid in &ids {
        st.people.get_mut(*pid).expect("p").ext.address = None;
    }
    let day = today(&st);
    quake(&mut st, day);
    let at = end_of(&st, day);
    let ev = local_day(&mut st, &or, site_a(), day, at);
    let alive = st.residents(site_a());
    assert!(!alive.is_empty());
    for me in alive {
        let p = st.people.get(me).expect("p");
        let lost = p.ext.displaced.as_ref().expect("the loss is recorded");
        assert!(
            p.ext.address.as_ref().is_some_and(|a| *a != lost.from),
            "{me:?} still lives in the ruin"
        );
        assert!(
            ev.iter()
                .any(|e| matches!(e, SimEvent::Displaced { who, .. } if *who == me)),
            "{ev:?}"
        );
    }
    assert!(!has_gap(&ev, "sim.hazards.displaced"), "{ev:?}");
}

/// Review pass 1: a loss that cannot be recorded (the home plan has no address for the person) is a
/// gap, not a `Displaced` event nothing stands behind.
#[test]
fn a_loss_without_any_address_is_a_gap() {
    let (mut st, or, _) = calm_village(61);
    // heads that name each other in a circle give nobody a home
    let ids = st.residents(site_a());
    for (pid, head) in [(ids[0], Some(ids[1])), (ids[1], Some(ids[0]))] {
        st.people.get_mut(pid).expect("p").core.head = head;
    }
    st.people.get_mut(ids[0]).expect("p").ext.address = None;
    let (day, at) = (today(&st), st.now);
    let displaced = hz::Displaced {
        day: day.0,
        cause: hz::HazardCause::Quake,
        home: Some(PlaceId(900)),
    };
    let ev = apply_world_effects(
        &mut st,
        &or,
        site_a(),
        day,
        at,
        &[WorldEffect::Displaced {
            event: "quake.test".into(),
            person: ids[0],
            displaced,
            inside: true,
        }],
    );
    assert!(has_gap(&ev, "sim.hazards.displaced:"), "{ev:?}");
    assert!(
        !ev.iter().any(|e| matches!(e, SimEvent::Displaced { .. })),
        "{ev:?}"
    );
}

/// The head of `calm_village` and a wife, at one address and in the home place 900.
fn couple(seed: u64) -> (WorldState, WorldOracles, [PersonId; 2]) {
    use crate::state::Relation;
    let (mut st, or, ids) = calm_village(seed);
    let find = |r: Relation| {
        ids.iter()
            .copied()
            .find(|p| {
                st.people
                    .get(*p)
                    .is_some_and(|p| p.core.relation == Some(r))
            })
            .expect("resident")
    };
    let both = [find(Relation::Head), find(Relation::Mother)];
    let wife = st.people.get_mut(both[1]).expect("p");
    wife.core.relation = Some(Relation::Wife);
    // Only who has no address gets one: she moves in with her husband.
    wife.ext.address = None;
    crate::homes::assign(&mut st);
    live_in(&mut st, &both, PlaceId(900));
    (st, or, both)
}

/// Gives people the home place `home` and puts them into it.
fn live_in(st: &mut WorldState, who: &[PersonId], home: PlaceId) {
    for pid in who {
        st.people.get_mut(*pid).expect("p").ext.home = Some(home);
        st.whereabouts.remove(ActorId::Person(*pid));
        st.whereabouts
            .place(ActorId::Person(*pid), home, None, None)
            .expect("placed");
    }
}

/// The dice of a stranger's day give `who` another free address, though they lost nothing: `ext.home` still names the
/// old dwelling until the place graph is rebuilt.
fn readdress(st: &mut WorldState, who: &[PersonId], old: &Address) -> Address {
    let used: BTreeSet<Address> = st
        .people
        .iter()
        .filter_map(|(_, p)| p.ext.address)
        .collect();
    let mut new = *old;
    while used.contains(&new) {
        new.house = 1 + new.house % crate::homes::HOUSE_MAX as u32;
    }
    for pid in who {
        st.people.get_mut(*pid).expect("p").ext.address = Some(new);
    }
    new
}

/// The one address of a household.
fn shared_address(st: &WorldState, both: [PersonId; 2]) -> Address {
    let [a, b] = both.map(|p| {
        st.people
            .get(p)
            .and_then(|p| p.ext.address)
            .expect("address")
    });
    assert_eq!(a, b, "the household stays together");
    a
}

/// A quake brings the home place `home` of `who` down: the ledger row and the effects of the stepper.
fn fall(st: &mut WorldState, or: &WorldOracles, who: &[PersonId], home: PlaceId) -> Vec<SimEvent> {
    let (day, at, cause) = (today(st), st.now, hz::HazardCause::Quake);
    st.sites
        .get_mut(site_a())
        .expect("site")
        .hazards
        .damage
        .insert(
            home,
            hz::PlaceDamage {
                level: 4,
                cause,
                day: day.0,
            },
        );
    let displaced = hz::Displaced {
        day: day.0,
        cause,
        home: Some(home),
    };
    let fx: Vec<WorldEffect> = who
        .iter()
        .map(|p| WorldEffect::Displaced {
            event: "quake.test".into(),
            person: *p,
            displaced,
            inside: true,
        })
        .collect();
    apply_world_effects(st, or, site_a(), day, at, &fx)
}

/// The place graph we-world would build now, taken into use: a street (place 80), a dwelling per
/// address behind a door, and everybody registered in his home there (`register_home`).
fn rebuild_graph(st: &mut WorldState, or: &mut WorldOracles) {
    use we_contracts::scales::LinkKind;
    use we_contracts::space::Link;
    let street = PlaceId(80);
    let mut homes: BTreeMap<PlaceId, Place> = BTreeMap::new();
    let mut home_of: Vec<(PersonId, PlaceId)> = Vec::new();
    for pid in st.residents(site_a()) {
        let p = st.people.get(pid).expect("p");
        let (id, address) = (
            home_place_id(st.seed, site_a(), &dwelling_key(p)),
            p.ext.address,
        );
        homes.insert(
            id,
            Place {
                address,
                ..spot(id, PlaceKind::Room, Light::Indoor)
            },
        );
        home_of.push((pid, id));
    }
    for (pid, home) in home_of {
        let registered = st.people.get(pid).and_then(|p| p.ext.home);
        let known = |h| h == street || homes.contains_key(&h);
        let p = st.people.get(pid).expect("p");
        let (label, address) = (dwelling_key(p), p.ext.address);
        register_home(st, pid, registered, Some(home), known, label, address);
        assert!(
            st.whereabouts
                .bound_for(ActorId::Person(pid))
                .is_some_and(|h| h == street || homes.contains_key(&h)),
            "{pid:?} stands in no place of the graph"
        );
    }
    let links = homes
        .keys()
        .map(|h| Link {
            a: street,
            b: *h,
            kind: LinkKind::Door,
            length_m: Some(10.0),
            door_id: None,
        })
        .collect();
    let places = std::iter::once(spot(street, PlaceKind::Street, Light::Outdoor))
        .chain(homes.into_values())
        .collect();
    let graph = PlaceGraph {
        seed: st.seed,
        settlement: site_a(),
        places,
        links,
        doors: Vec::new(),
        home: None,
        work: None,
    };
    or.roads = Some(Arc::new(GraphRoads {
        graphs: [(site_a(), graph)].into_iter().collect(),
        opts: Default::default(),
    }));
}

/// A room burns so long that nothing of the food in it is left; how much that is by the laws is asked in we-world. Food
/// that only lies there stays as it is.
struct AllGas;
impl crate::oracles::MatterOracle for AllGas {
    fn keep(&self, lot: &Lot, _: &RoomAir, long: Span) -> Result<Fate, String> {
        let mut lump = lot.lump.clone();
        lump.aged_to = lump.aged_to + long;
        Ok(Fate {
            lump,
            along_h: None,
            gained: Default::default(),
        })
    }
    fn keep_exactly(&self, lot: &Lot, cells: &[(RoomAir, Span)]) -> Result<Fate, String> {
        let long = cells.iter().fold(Span::ZERO, |sum, c| sum + c.1);
        self.keep(lot, &cells[0].0, long)
    }
    fn heat(&self, _: &Lot, _: &str, _: &RoomAir, _: f64) -> Result<Fate, String> {
        Err("nobody cooks here".to_string())
    }
    fn seconds_to(&self, _: &Lot, _: &str, _: &RoomAir, _: f64) -> Option<f64> {
        None
    }
    fn burnt(&self, lot: &Lot, _: &PlacePhysics, _: Span) -> Result<Fate, String> {
        let mut lump = lot.lump.clone();
        let gained = std::mem::take(&mut lump.stuff);
        Ok(Fate {
            lump,
            along_h: None,
            gained,
        })
    }
}

/// A family of two in the dwelling 301 with a room and a yard, the others in no home; goods in their stock and three
/// things: a cloth and a bread on the floor of the room and a rake in the yard.
fn furnished(seed: u64) -> (WorldState, WorldOracles, [PersonId; 2]) {
    let part = |id: PlaceId, kind: PlaceKind, light: Light| Place {
        parent: Some(HOUSE),
        ..spot(id, kind, light)
    };
    let places = vec![
        spot(HOUSE, PlaceKind::Hall, Light::Indoor),
        part(ROOM, PlaceKind::Room, Light::Indoor),
        part(YARD, PlaceKind::Yard, Light::Outdoor),
        spot(FIELD, PlaceKind::Field, Light::Outdoor),
    ];
    let graph = PlaceGraph {
        seed: WorldSeed(1),
        settlement: site_a(),
        places,
        links: Vec::new(),
        doors: Vec::new(),
        home: None,
        work: None,
    };
    let (mut st, mut or, both) = couple(seed);
    or.matter = Some(Arc::new(AllGas));
    or.roads = Some(Arc::new(GraphRoads {
        graphs: [(site_a(), graph)].into_iter().collect(),
        opts: Default::default(),
    }));
    for pid in st.residents(site_a()) {
        if both.contains(&pid) {
            live_in(&mut st, &[pid], HOUSE);
            crate::tests::empty_handed(&mut st, pid);
            // Each has a larder of his own here, so that each has one to lose.
            let his = FoodAt::Of(Party::Person(pid));
            crate::larder::stock(&mut st, his, &[("portion", 4.8), ("groceries", 7.5)]);
            let stock = &mut st.people.get_mut(pid).expect("p").econ.stock.0;
            for (good, n) in [("soap", 4), ("knife", 1)] {
                stock.insert(GoodId::new(good).expect("good"), n);
            }
            crate::gear::materialize_items(&mut st, pid);
        } else {
            st.people.get_mut(pid).expect("p").ext.home = None;
            st.whereabouts.remove(ActorId::Person(pid));
            st.whereabouts
                .place(ActorId::Person(pid), FIELD, None, None)
                .expect("placed");
        }
    }
    let now = st.now;
    for (key, kind, at) in [
        ("cloth", ItemKind::Clothing, ROOM),
        ("bread", ItemKind::Food, ROOM),
        ("rake", ItemKind::Tool, YARD),
    ] {
        let spec = ThingSpec {
            spec: we_contracts::keys::SpecKey::new(key).expect("key"),
            kind,
            mass_kg: 1.0,
            from: Vec::new(),
            state: ItemState::Whole,
        };
        apply_effects(
            &mut st,
            &or,
            &[Effect::ItemMade {
                spec,
                by: ActorId::Person(both[0]),
                at,
            }],
            None,
            now,
        )
        .expect("made");
    }
    (st, or, both)
}

/// What is left of the food in the larder of a person, g of portions and of groceries, and of his soap.
fn left_of(st: &WorldState, pid: PersonId) -> [u32; 3] {
    let econ = &st.people.get(pid).expect("p").econ;
    let g = |k: &str| {
        econ.larder
            .grams(&we_contracts::keys::SpecKey::new(k).expect("spec"))
    };
    let soap = GoodId::new("soap").expect("good");
    [g("portion"), g("groceries"), econ.stock.count(&soap)]
}

fn things_at(st: &WorldState, place: PlaceId) -> Vec<(String, ItemState)> {
    st.items
        .at_place(place)
        .iter()
        .map(|i| (i.spec.as_str().to_string(), i.state))
        .collect()
}

/// One event of the afternoon of tomorrow, applied whole; None when one of the family died in it, so that
/// what they keep is a matter of the goods alone. Who was in a fallen house is hurt.
fn afternoon(
    seed: u64,
    name: &str,
    data: hz::HazardKind,
    away: bool,
) -> Option<(WorldState, Vec<SimEvent>, [PersonId; 2])> {
    let (mut st, or, both) = furnished(seed);
    let day = LocalDay(today(&st).0 + 1);
    if away {
        let now = st.now;
        st.whereabouts
            .relocate(ActorId::Person(both[0]), FIELD, None, now);
    } else {
        off_screen(&mut st);
    }
    let id = push_event(&mut st, site_a(), day, 870, 60, name, data);
    let (at, ev) = (
        minute_of(&st, day, 870),
        st.sites
            .get(site_a())
            .expect("site")
            .hazards
            .events
            .iter()
            .find(|e| e.id == id)
            .cloned()
            .expect("event"),
    );
    let rows = strike_one(&mut st, &or, site_a(), &ev, at, away, true);
    let whole = both
        .iter()
        .all(|p| st.people.get(*p).is_some_and(|p| p.core.alive));
    whole.then_some((st, rows, both))
}

/// Fire takes a home whole, whoever brought it: the entry and the room are ruins and the yard is not, all goods are gone, the
/// things in the room burnt, both are displaced once, and the loss is told once.
#[test]
fn fire_takes_a_home_whatever_lit_it() {
    let fires = [
        ("hearth", hz::HazardKind::HouseFire { place: HOUSE }),
        // the only roofs of the village: any strike that finds one burns the whole dwelling
        (
            "ember",
            hz::HazardKind::WildfireReach {
                fire: "f".to_string(),
                fuel: we_hazards::physics::sky::Fuel::Timber,
                moisture: 5.0,
                ros: 1.0,
                bearing: 0.0,
                bldg_p: 1.0,
            },
        ),
    ];
    for (name, data) in fires {
        let (st, ev, both) = (61..200)
            .find_map(|seed| afternoon(seed, name, data.clone(), false))
            .expect("a family that gets out");
        let s = st.sites.get(site_a()).expect("site");
        let level = |p: PlaceId| s.hazards.damage.get(&p).map_or(0, |d| d.level);
        assert_eq!((level(HOUSE), level(ROOM)), (4, 4), "{name}");
        for pid in both {
            assert_eq!(left_of(&st, pid), [0, 0, 0], "{name}: {pid:?}");
            assert_eq!(
                ev.iter()
                    .filter(|e| matches!(e, SimEvent::Displaced { who, .. } if *who == pid))
                    .count(),
                1,
                "{name}: {ev:?}"
            );
        }
        // The bread lay in the fire, and the laws of matter say what is left of it; the cloth has no matter yet and is gone.
        for it in st.items.at_place(ROOM) {
            let burnt = |l: &we_contracts::lump::Lump| l.past.iter().any(|s| s.fire.is_some());
            let lost = it
                .lump
                .as_ref()
                .map_or(it.state == ItemState::Broken, burnt);
            assert!(lost, "{name}: {it:?}");
        }
        assert_eq!(
            ev.iter()
                .filter(|e| matches!(e, SimEvent::HomeDamaged { .. }))
                .count(),
            1,
            "{name}: {ev:?}"
        );
        let room = ROOM.to_string();
        assert_eq!(ev.iter().filter(|e| matches!(e, SimEvent::ThingsBurnt { place, goods, .. } if *place == room && goods.len() == 2)).count(), 1, "{name}: {ev:?}");
        if name == "hearth" {
            assert_eq!(
                (level(YARD), things_at(&st, YARD)),
                (0, vec![("rake".to_string(), ItemState::Whole)])
            );
        }
    }
}

/// The cause decides what is lost: under rubble the food is gone and the things are broken, soap lasts; who only ran
/// from a home that still stands loses nothing.
#[test]
fn the_cause_decides_what_is_lost() {
    let fall = hz::HazardKind::Quake {
        mw: 6.5,
        dist_km: 10.0,
        mmi: 7.0,
        collapse: 1.0,
        main: true,
        level: 2,
    };
    let (st, ev, both) = (61..200)
        .find_map(|seed| afternoon(seed, "fall", fall.clone(), false))
        .expect("a family that gets out");
    for pid in both {
        assert_eq!(left_of(&st, pid), [0, 0, 4], "{ev:?}");
    }
    let room = things_at(&st, ROOM);
    assert!(
        room.len() == 2 && room.iter().all(|(_, s)| *s == ItemState::Broken),
        "{room:?}"
    );
    assert_eq!(
        things_at(&st, YARD),
        [("rake".to_string(), ItemState::Whole)]
    );

    let (mut st, or, both) = furnished(61);
    let (day, at) = (today(&st), st.now);
    let displaced = hz::Displaced {
        day: day.0,
        cause: hz::HazardCause::Wildfire,
        home: Some(HOUSE),
    };
    apply_world_effects(
        &mut st,
        &or,
        site_a(),
        day,
        at,
        &[WorldEffect::Fled {
            event: "wildfire_reach.test".into(),
            person: both[0],
            displaced: Some(displaced),
        }],
    );
    assert_eq!(left_of(&st, both[0]), [4800, 7500, 4]);
}

/// Who was in the field when his home burnt has with him what he carries as things, and no more than the other has of what
/// lay at home.
#[test]
fn the_absent_keep_what_they_carry() {
    let fire = hz::HazardKind::HouseFire { place: HOUSE };
    let (st, _, [out, inside]) = (61..200)
        .find_map(|seed| afternoon(seed, "hearth", fire.clone(), true))
        .expect("a family that gets out");
    assert_eq!((left_of(&st, out), left_of(&st, inside)), ([0; 3], [0; 3]));
    let carried = |pid: PersonId| st.items.on(ActorId::Person(pid)).len();
    assert_eq!(
        (carried(out), carried(inside)),
        (1, 1),
        "the knife at his belt"
    );
}

/// Stormy hours on every day, but no month climate on odd standard days.
struct OddDaysWithoutMonth;

/// Minutes of the timeline years the windows of `cataclysm_span` are cut at.
const YEAR: i64 = MINUTES_PER_YEAR;

const HOUSE: PlaceId = PlaceId(301);
const ROOM: PlaceId = PlaceId(302);
const YARD: PlaceId = PlaceId(303);
const FIELD: PlaceId = PlaceId(304);

/// The clock of a slice that steps through the end of the day.
const LIVED: i64 = -600;

mod lost_homes_and_panic;
use lost_homes_and_panic::*;

mod one_schedule;

mod year_spans_and_shelter;
