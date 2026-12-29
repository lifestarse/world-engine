//! Tests of transient rates, danger radii, event queries, severe event search and the central black hole flash.

use super::*;
use crate::stars::config::StarsConfig;
use crate::stars::cosmology::t_now;
use std::sync::Arc;
use we_core::id::WorldSeed;

fn galaxy() -> Arc<Galaxy> {
    Galaxy::new(StarsConfig::default()).unwrap()
}
fn root(s: u64) -> Stream {
    Stream::root(WorldSeed(s))
}

#[test]
fn rates_today() {
    let g = galaxy();
    let r = g.rates_at(t_now()).unwrap();
    let within = |k: EventKind, lo: f64, hi: f64| {
        let v = r[&k];
        assert!(v > lo && v < hi, "{k:?} {v}");
    };
    within(EventKind::CoreCollapseSupernova, 0.008, 0.03);
    within(EventKind::TypeIaSupernova, 0.002, 0.01);
    within(EventKind::LongGammaRayBurst, 1e-6, 1e-4);
    within(EventKind::ShortGammaRayBurst, 3e-6, 5e-5);
    within(EventKind::TidalDisruption, 1e-5, 2e-4);
    assert!((r[&EventKind::CoreCollapseSupernova] / 0.01576 - 1.0).abs() < 0.03);
    assert!((r[&EventKind::DirectCollapse] / 1.82e-3 - 1.0).abs() < 0.03);
    assert_eq!(r[&EventKind::BlackHoleFinalFlash], 0.0);
    // p1 3.5.2 reference rates (defaults, today), held to 1%.
    for (k, want) in [
        (EventKind::TypeIaSupernova, 0.00416),
        (EventKind::LongGammaRayBurst, 8.79e-6),
        (EventKind::ShortGammaRayBurst, 9.39e-6),
        (EventKind::TidalDisruption, 2.96e-5),
        (EventKind::BinaryBlackHoleMerger, 1.63e-6),
        (EventKind::BlackHoleNeutronStarMerger, 3.13e-6),
        (EventKind::BrownDwarfCollision, 9.9e-12),
        (EventKind::WhiteDwarfCollision, 2.97e-12),
    ] {
        let v = r[&k];
        assert!((v / want - 1.0).abs() < 0.01, "{k:?} {v} vs {want}");
    }
    let share = r[&EventKind::DirectCollapse]
        / (r[&EventKind::DirectCollapse] + r[&EventKind::CoreCollapseSupernova]);
    let want = Imf::number(40.0, 150.0) / Imf::number(8.0, 150.0);
    assert!((share / want - 1.0).abs() < 0.01);
    // CC within 10 pc per Gyr.
    let f = g.within_fraction(10.0, EventKind::CoreCollapseSupernova, &Observer::default());
    let per_gyr = r[&EventKind::CoreCollapseSupernova] * 1e9 * f;
    assert!(per_gyr > 0.1 && per_gyr < 2.0, "{per_gyr}");
}

#[test]
fn danger_radii() {
    let p = PlanetShield::earth();
    let near = |k, b, want: f64, tol: f64| {
        let d = danger_radius_pc(k, &p, b);
        assert!((d / want - 1.0).abs() < tol, "{k:?} {b} {d}");
    };
    near(EventKind::CoreCollapseSupernova, true, 17.19, 0.01);
    near(EventKind::TypeIaSupernova, false, 17.19, 0.01);
    near(EventKind::LongGammaRayBurst, true, 6464.0, 0.01);
    near(EventKind::LongGammaRayBurst, false, 64.6, 0.01);
    near(EventKind::ShortGammaRayBurst, true, 914.0, 0.01);
    near(EventKind::TidalDisruption, true, 289.0, 0.01);
    assert_eq!(
        danger_radius_pc(EventKind::BinaryBlackHoleMerger, &p, true),
        0.0
    );
}

#[test]
fn determinism_additivity_and_counts() {
    let g = galaxy();
    let t0 = t_now();
    let q = EventQuery {
        limit: 20000,
        kinds: Some(vec![EventKind::CoreCollapseSupernova]),
        ..EventQuery::of(PlanetShield::earth())
    };
    let whole = g.events_between(root(3), t0, t0 + 2e5, &q).unwrap();
    assert!(whole.complete);
    let n = whole.events.len() as f64;
    let exp = whole.expected_in_galaxy[&EventKind::CoreCollapseSupernova];
    assert!((n - exp).abs() < 5.0 * exp.sqrt(), "{n} vs {exp}");
    // Order independence: an unrelated query first does not change the answer.
    let _ = g
        .events_between(root(9), 1e9, 2e9, &EventQuery::of(PlanetShield::earth()))
        .unwrap();
    let again = g.events_between(root(3), t0, t0 + 2e5, &q).unwrap();
    assert_eq!(whole, again);
    // Exact interval additivity.
    let mid = t0 + 7.3e4;
    let left = g.events_between(root(3), t0, mid, &q).unwrap();
    let right = g.events_between(root(3), mid, t0 + 2e5, &q).unwrap();
    let mut ids: Vec<_> = left
        .events
        .iter()
        .chain(right.events.iter())
        .map(|e| e.id.clone())
        .collect();
    ids.sort();
    let mut want: Vec<_> = whole.events.iter().map(|e| e.id.clone()).collect();
    want.sort();
    assert_eq!(ids, want);
    // Different seed, different ids.
    let other = g.events_between(root(4), t0, t0 + 2e5, &q).unwrap();
    assert_ne!(
        other.events.iter().map(|e| &e.id).collect::<Vec<_>>(),
        whole.events.iter().map(|e| &e.id).collect::<Vec<_>>()
    );
    // Radius filter is a subset.
    let near = g
        .events_between(
            root(3),
            t0,
            t0 + 2e5,
            &EventQuery {
                max_distance_pc: Some(3000.0),
                ..q.clone()
            },
        )
        .unwrap();
    assert!(near
        .events
        .iter()
        .all(|e| e.distance_pc <= 3000.0 && whole.events.iter().any(|w| w.id == e.id)));
    assert!(near.events.len() < whole.events.len());
    for e in &whole.events {
        assert!(e.t_yr >= t0 && e.t_yr < t0 + 2e5);
        assert!(e.distance_pc >= 1e-3);
        assert!(serde_json::to_string(e).is_ok());
    }
}

#[test]
fn events_belong_to_the_galaxy() {
    let g = galaxy();
    let t0 = t_now();
    let q = EventQuery {
        limit: 20000,
        kinds: Some(vec![EventKind::CoreCollapseSupernova]),
        ..EventQuery::of(PlanetShield::earth())
    };
    let a = g.events_between(root(5), t0, t0 + 5e4, &q).unwrap();
    let moved = EventQuery {
        observer: Observer {
            galactocentric_pc: 8001.0,
            ..Observer::default()
        },
        ..q.clone()
    };
    let b = g.events_between(root(5), t0, t0 + 5e4, &moved).unwrap();
    let same = a
        .events
        .iter()
        .filter(|e| {
            b.events.iter().any(|f| {
                f.id == e.id && f.t_yr == e.t_yr && (f.distance_pc - e.distance_pc).abs() <= 1.0
            })
        })
        .count();
    assert!(
        same as f64 > 0.9 * a.events.len() as f64,
        "{same} of {}",
        a.events.len()
    );
    // An observer at 60 kpc sees every CC at >= 29999 pc.
    let far = EventQuery {
        observer: Observer {
            galactocentric_pc: 60000.0,
            ..Observer::default()
        },
        ..q
    };
    let c = g.events_between(root(5), t0, t0 + 2e4, &far).unwrap();
    assert!(!c.events.is_empty());
    assert!(c.events.iter().all(|e| e.distance_pc >= 29999.0));
}

#[test]
fn huge_skip_is_fast_and_incomplete() {
    let g = galaxy();
    let q = EventQuery {
        limit: 200,
        ..EventQuery::of(PlanetShield::earth())
    };
    let b = g.events_between(root(1), 1e9, 1e100, &q).unwrap();
    assert!(!b.complete);
    assert!(b.events.len() < 100_000);
}

#[test]
fn severe_search_finds_distant_grbs_and_matches_direct_search() {
    let g = galaxy();
    let obs = Observer::default();
    let planet = PlanetShield::earth();
    let mut far_grbs = 0;
    for s in 0..6 {
        let sev = g
            .severe_events_between(root(s), 5e9, 6e9, &obs, &planet)
            .unwrap();
        assert!(sev.events.iter().all(|e| e.radiation.severity.is_severe()));
        far_grbs += sev
            .events
            .iter()
            .filter(|e| e.kind == EventKind::LongGammaRayBurst && e.distance_pc > 300.0)
            .count();
    }
    assert!(far_grbs > 5, "{far_grbs}");
    // Direct search of LGRBs to the beamed danger radius gives the same severe beamed set.
    let sev = g
        .severe_events_between(root(2), 5e9, 6e9, &obs, &planet)
        .unwrap();
    let r = danger_radius_pc(EventKind::LongGammaRayBurst, &planet, true);
    let q = EventQuery {
        max_distance_pc: Some(r),
        kinds: Some(vec![EventKind::LongGammaRayBurst]),
        limit: SEVERE_LIMIT,
        ..EventQuery::of(PlanetShield::earth())
    };
    let direct = g.events_between(root(2), 5e9, 6e9, &q).unwrap();
    let a: Vec<_> = direct
        .events
        .iter()
        .filter(|e| e.radiation.severity.is_severe() && e.radiation.beamed_at_planet)
        .map(|e| e.id.clone())
        .collect();
    let b: Vec<_> = sev
        .events
        .iter()
        .filter(|e| e.kind == EventKind::LongGammaRayBurst && e.radiation.beamed_at_planet)
        .map(|e| e.id.clone())
        .collect();
    assert_eq!(a, b);
}

#[test]
fn central_flash_is_scheduled_once() {
    let g = galaxy();
    let cfg = g.config();
    let end = black_hole_state(cfg.central_black_hole_msun, 0.0, cfg.first_stars_yr())
        .unwrap()
        .evaporation_end_yr;
    assert!(end > 1e86 && end < 1e88, "{end}");
    let q = EventQuery {
        kinds: Some(vec![EventKind::CentralBlackHoleFinalFlash]),
        ..EventQuery::of(PlanetShield::earth())
    };
    let b = g.events_between(root(1), end / 2.0, 2.0 * end, &q).unwrap();
    assert_eq!(b.events.len(), 1);
    assert_eq!(b.events[0].id.0, "central_black_hole_final_flash:0");
    assert!(g
        .events_between(root(1), 2.0 * end, 4.0 * end, &q)
        .unwrap()
        .events
        .is_empty());
}

#[test]
fn bad_input() {
    let g = galaxy();
    assert!(g
        .events_between(root(1), 2.0, 1.0, &EventQuery::of(PlanetShield::earth()))
        .is_err());
    assert!(g
        .events_between(
            root(1),
            f64::NAN,
            1.0,
            &EventQuery::of(PlanetShield::earth())
        )
        .is_err());
    assert!(g
        .events_between(root(1), -5.0, 1.0, &EventQuery::of(PlanetShield::earth()))
        .is_err());
    assert!(EventKind::from_name("nova").is_err());
    assert_eq!(
        EventKind::from_name("tidal_disruption").unwrap(),
        EventKind::TidalDisruption
    );
    let id = EventId::sampled(
        EventKind::CoreCollapseSupernova,
        Beam::Beamed,
        2154,
        203176,
        0,
    );
    assert_eq!(id.to_string(), "core_collapse_supernova:b:2154:203176:0");
    assert_eq!(id.kind(), Some(EventKind::CoreCollapseSupernova));
}

#[test]
fn flash_rate_and_census_agree() {
    let g = galaxy();
    // Integral of the flash rate over all time equals the number of stellar holes ever formed.
    let total = g.rates.total(EventKind::BlackHoleFinalFlash);
    let holes: f64 = g
        .pop
        .remnant_bins
        .iter()
        .filter(|b| b.kind == super::super::stellar::RemnantKind::BlackHole)
        .map(|b| b.per_msun * g.pop.formed_total)
        .sum();
    assert!((total / holes - 1.0).abs() < 0.02, "{total} vs {holes}");
}

#[test]
fn flash_count_tracks_census_evaporation_over_time() {
    let g = Galaxy::new(StarsConfig {
        flash_model: FlashModel::RemnantBins,
        ..StarsConfig::default()
    })
    .unwrap();
    let bins: Vec<_> = g
        .pop
        .remnant_bins
        .iter()
        .filter(|b| b.kind == super::super::stellar::RemnantKind::BlackHole)
        .collect();
    let holes: f64 = bins.iter().map(|b| b.per_msun * g.pop.formed_total).sum();
    for lt in [67.0, 68.0, 69.0, 69.5, 70.0, 71.0, 73.0] {
        let t = pow10(lt);
        let flashes = g.rates.expected_before(EventKind::BlackHoleFinalFlash, t);
        let gone: f64 = bins
            .iter()
            .map(|b| b.per_msun * g.pop.formed_total * (1.0 - g.pop.bh_surviving(b, t)))
            .sum();
        assert!(
            (flashes - gone).abs() < 0.03 * holes,
            "t=1e{lt}: {flashes} flashes vs {gone} evaporated of {holes}"
        );
    }
}

#[test]
fn central_flash_has_expected_entry() {
    let g = galaxy();
    let cfg = g.config();
    let end = black_hole_state(cfg.central_black_hole_msun, 0.0, cfg.first_stars_yr())
        .unwrap()
        .evaporation_end_yr;
    let q = EventQuery {
        kinds: Some(vec![EventKind::CentralBlackHoleFinalFlash]),
        ..EventQuery::of(PlanetShield::earth())
    };
    let b = g.events_between(root(1), end / 2.0, 2.0 * end, &q).unwrap();
    assert_eq!(
        b.expected_in_galaxy[&EventKind::CentralBlackHoleFinalFlash],
        1.0
    );
    let b = g.events_between(root(1), 1e9, 2e9, &q).unwrap();
    assert_eq!(
        b.expected_in_galaxy[&EventKind::CentralBlackHoleFinalFlash],
        0.0
    );
}
