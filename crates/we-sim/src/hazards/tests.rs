use super::*;
use crate::action::NoExecutor;
use crate::oracles::{GraphRoads, WeatherSample};
use crate::tests::{oracles, site_a, spot, world, Mild, Stormy};
use std::sync::Arc;
use we_contracts::effect::WoundSpec;
use we_contracts::scales::{Light, PlaceKind, WoundKind};
use we_core::scale::BodyPart;
use we_hazards::cataclysm::{
    ForcedEventSpec, Kind, PlanetInput, PowerLaw, RateInjection, Region, WorldOptions,
};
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

/// Puts a quake that brings every timber house down at 10:00 of local day `day` into the ledger.
fn quake(st: &mut WorldState, day: LocalDay) {
    let s = st.sites.get_mut(site_a()).expect("site");
    let start = day.0 * i64::from(s.day_min) + 600;
    let data = hz::HazardKind::Quake {
        mw: 6.5,
        dist_km: 10.0,
        mmi: 7.0,
        collapse: 1.0,
        main: true,
        level: 2,
    };
    s.hazards.events.push(hz::HazardEvent {
        id: format!("quake.d{}.test", day.0),
        day: day.0,
        minute: 600,
        dur_min: 1,
        near: true,
        start,
        data,
    });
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
        alive
            .into_iter()
            .map(|p| fear_at(&st, &or, p, at))
            .collect::<Vec<f64>>()
    };
    let old = run(1);
    assert!(old.iter().all(|f| *f == 0.0), "{old:?}");
    let fresh = run(10);
    assert!(fresh.iter().all(|f| *f > 0.0), "{fresh:?}");
}

/// The grain demand elasticity of the config sets the price factor of a drought in the ledger (what
/// people pay does not follow it yet, see `grain_price_factor`); one that is no demand elasticity
/// (not negative) is never replaced by the default: it is a gap, reported once, and the hazards of the
/// day are not stepped.
#[test]
fn the_configured_elasticity_prices_a_drought() {
    let run = |elasticity: Option<f64>| {
        let (mut st, mut or, _) = calm_village(69);
        or.cfg.hazards.grain_demand_elasticity = elasticity;
        let day = today(&st);
        let s = st.sites.get_mut(site_a()).expect("site");
        let start = day.0 * i64::from(s.day_min);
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
        (
            grain_price_factor(&st, site_a()),
            has_gap(&ev, "sim.hazards.config"),
        )
    };
    // half the harvest lost: 0.5^(1/-0.6) = 3.17, and 0.5^(1/-0.3) = 10.08 by default
    let (set, gap) = run(Some(-0.6));
    assert!((set - 3.1748).abs() < 1e-3 && !gap, "{set}");
    let (default, gap) = run(None);
    assert!((default - 10.0794).abs() < 1e-3 && !gap, "{default}");
    assert_eq!(run(Some(0.3)), (1.0, true));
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
    st.people
        .get_mut(ids[0])
        .and_then(|p| p.econ.job.as_mut())
        .expect("a cook has a job")
        .years = Some(-1.0);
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
        st.sites.get_mut(site_a()).expect("site").urban = urban;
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
        let ev = cataclysm_day(&mut st, &or, site_a(), day, at);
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
                )
                .expect("day");
            lasting += usize::from(day_at.exposure.iter().any(|x| x.integrated_hazard > 1e-4));
        }
    }
    assert!(lasting > 0, "the epidemic goes on killing after its onset");
}

/// Review pass 1: a deadly node of one day that starts minutes before local midnight, or at
/// midnight itself, does its harm on the next day and frightens the survivors of that day.
#[test]
fn a_short_cataclysm_that_crosses_midnight_frightens() {
    use we_core::time::Span;
    use we_hazards::cataclysm::{
        example_planet, years_of, CataclysmWorld, ForcedEventSpec, Kind, Shelter,
    };
    let planet = example_planet(3, 8e9, 48);
    let (crater, lon) = (planet.regions[20].lat, planet.regions[20].lon);
    for before_midnight in [10, 0] {
        let mut or = oracles(false);
        let (mut st, _) = world(68, &or);
        st.sites.get_mut(site_a()).expect("site").lon = lon;
        let first = LocalDay(today(&st).0 + 1);
        let next = LocalDay(first.0 + 1);
        let start = end_of(&st, first).saturating_add(Span::minutes(-before_midnight));
        let (t, over) = (
            years_of(&st.epoch, start),
            years_of(&st.epoch, start.saturating_add(Span::minutes(2 * 1440))),
        );
        let spec = ForcedEventSpec::new(Kind::Impact, t)
            .at(crater, lon)
            .num("diameter_km", 0.3)
            .flag("ocean", false);
        let cw = Arc::new(
            CataclysmWorld::new(3, planet.clone(), vec![], vec![spec]).expect("cataclysm world"),
        );
        // so far from the crater that the blast kills 10-33% of the people
        let lat = (0..100)
            .map(|k| crater + 0.1 * f64::from(k))
            .find(|lat| {
                let h: f64 = cw
                    .exposure(*lat, lon, t, over, None, &Shelter::default())
                    .expect("exposure")
                    .iter()
                    .map(|x| x.integrated_hazard)
                    .sum();
                (0.1..0.4).contains(&h)
            })
            .expect("the blast fades with the distance");
        st.sites.get_mut(site_a()).expect("site").lat = lat;
        or.cataclysm = Some(cw);
        let at = end_of(&st, first);
        let ev = cataclysm_day(&mut st, &or, site_a(), first, at);
        assert!(
            ev.iter()
                .any(|e| matches!(e, SimEvent::Hazard { kind, .. } if kind == "cataclysm")),
            "seen on the day it starts: {ev:?}"
        );
        let at = end_of(&st, next);
        cataclysm_day(&mut st, &or, site_a(), next, at);
        let fear: Vec<f64> = st
            .residents(site_a())
            .into_iter()
            .map(|p| fear_at(&st, &or, p, at))
            .collect();
        assert!(
            !fear.is_empty() && fear.iter().all(|f| *f > 5.0),
            "{before_midnight} min before midnight: {fear:?}"
        );
    }
}

/// Review pass 1: a quake that shakes for three days frightens by the danger of a day of it, not by
/// the hours left in the day it starts: one at 23:00 or at midnight as much as one at 01:00.
#[test]
fn a_quake_before_midnight_frightens_like_one_after_it() {
    use we_core::time::Span;
    use we_hazards::cataclysm::{
        example_planet, years_of, CataclysmWorld, ForcedEventSpec, Kind, NodeKind, Shelter,
        WorldOptions,
    };
    for before_midnight in [60, 0, -60] {
        let mut or = oracles(false);
        let (mut st, _) = world(70, &or);
        for (i, pid) in st.residents(site_a()).into_iter().enumerate() {
            live_in(&mut st, &[pid], PlaceId(900 + i as u64));
            // no composure to roll: the fear is the threat itself, never the panic floor
            st.people.get_mut(pid).expect("p").body = None;
        }
        let (lat, lon) = st
            .sites
            .get(site_a())
            .map(|s| (s.lat, s.lon))
            .expect("site");
        let first = LocalDay(today(&st).0 + 1);
        let start = end_of(&st, first).saturating_add(Span::minutes(-before_midnight));
        let (t, day_later) = (
            years_of(&st.epoch, start),
            years_of(&st.epoch, start.saturating_add(Span::minutes(1440))),
        );
        let spec = ForcedEventSpec::new(Kind::Earthquake, t)
            .at(lat, lon)
            .with_scale(5)
            .num("mw", 9.0)
            .flag("offshore", false);
        // no aftershocks: each would bring a fear of its own
        let options = WorldOptions {
            aftershocks: Some(false),
            ..WorldOptions::default()
        };
        let cw = Arc::new(
            CataclysmWorld::with_options(
                3,
                example_planet(3, 8e9, 48),
                vec![],
                vec![spec],
                options,
            )
            .expect("cataclysm world"),
        );
        let ex = cw
            .exposure(lat, lon, t, day_later, None, &Shelter::default())
            .expect("exposure");
        let day_hazard: f64 = ex
            .iter()
            .filter(|x| x.kind == NodeKind::Earthquake)
            .map(|x| x.integrated_hazard)
            .sum();
        // the quake at 01:00 has 23 hours of its first day; a little less for the rounding
        let want = 100.0 * (1.0 - we_core::math::exp(-day_hazard * HOME_SHELTER * 22.9 / 24.0));
        assert!(want > 2.0, "a deadly quake: {want}");
        or.cataclysm = Some(cw.clone());
        let mut strongest: BTreeMap<PersonId, f64> = BTreeMap::new();
        // the danger at home of the worse of the two days, whole: no fear is above it
        let mut most = 0.0f64;
        for day in [first, LocalDay(first.0 + 1)] {
            let at = end_of(&st, day);
            let (t0, t1) = (
                years_of(&st.epoch, clock_start(&st, day)),
                years_of(&st.epoch, at),
            );
            let hazard: f64 = cw
                .exposure(lat, lon, t0, t1, None, &Shelter::default())
                .expect("exposure")
                .iter()
                .map(|x| x.integrated_hazard)
                .sum();
            most = most.max(100.0 * (1.0 - we_core::math::exp(-hazard * HOME_SHELTER)));
            cataclysm_day(&mut st, &or, site_a(), day, at);
            for pid in st.residents(site_a()) {
                let fear = fear_at(&st, &or, pid, at);
                let f = strongest.entry(pid).or_insert(0.0);
                *f = f.max(fear);
            }
        }
        let fear: Vec<f64> = st
            .residents(site_a())
            .iter()
            .map(|p| strongest[p])
            .collect();
        // the stored fear has three decimals
        assert!(
            !fear.is_empty() && fear.iter().all(|f| *f >= want && *f <= most + 0.001),
            "{before_midnight} min before midnight: want {want}..{most}, got {fear:?}"
        );
    }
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
    // the head of the first in id order is itself a member of a household, placed later
    let ids = st.residents(site_a());
    for (pid, head) in [
        (ids[0], Some(ids[1])),
        (ids[1], Some(ids[2])),
        (ids[2], None),
    ] {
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
    st.people.get_mut(both[1]).expect("p").core.relation = Some(Relation::Wife);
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
        register_home(st, pid, registered, Some(home), |h| {
            h == street || homes.contains_key(&h)
        });
        assert!(
            st.whereabouts
                .place_of(ActorId::Person(pid))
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

/// Stormy hours on every day, but no month climate on odd standard days.
struct OddDaysWithoutMonth;

/// Minutes of the timeline years the windows of `cataclysm_span` are cut at.
const YEAR: i64 = MINUTES_PER_YEAR;

const HOUSE: PlaceId = PlaceId(301);
const FIELD: PlaceId = PlaceId(304);

/// The clock of a slice that steps through the end of the day.
const LIVED: i64 = -600;

mod the_next_home_is_lost_without_a_rebuilt;
use the_next_home_is_lost_without_a_rebuilt::*;

mod the_dead_of_a_year_are_keyed;
use the_dead_of_a_year_are_keyed::*;
