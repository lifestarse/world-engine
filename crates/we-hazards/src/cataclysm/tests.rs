//! Ports of the p5 section 6 test cases plus determinism and [NEW] mechanics.

use super::*;
use crate::physics;
use std::collections::BTreeSet;

fn tech() -> Vec<TechEpoch> {
    vec![TechEpoch {
        t0: 0.0,
        t1: 500.0,
        warheads: 4000,
        warhead_kt: 100.0,
        war_risk: 0.02,
        reactors: 400,
        stations: 2,
        station_mass_t: 420.0,
        biolab: 1.0,
        grid: 1.0,
        spread_km_yr: 20000.0,
        telescopes: true,
        ..TechEpoch::default()
    }]
}

fn planet(seed: u64) -> PlanetInput {
    example_planet(seed, 8e9, 48)
}

fn forced(kind: Kind) -> ForcedEventSpec {
    ForcedEventSpec::new(kind, 100.0)
        .at(10.0, 20.0)
        .with_scale(5)
}

fn world(
    seed: u64,
    p: &PlanetInput,
    tech: Vec<TechEpoch>,
    forced: Vec<ForcedEventSpec>,
) -> CataclysmWorld {
    CataclysmWorld::new(seed, p.clone(), tech, forced).unwrap()
}

fn chain_for(spec: ForcedEventSpec) -> std::sync::Arc<Chain> {
    let kind = spec.kind;
    let w = world(11, &planet(11), vec![], vec![spec]);
    w.chain(&EventId::Forced { i: 0, kind }).unwrap()
}

fn json<T: serde::Serialize>(x: &T) -> String {
    serde_json::to_string(x).unwrap()
}

fn kinds(k: &[Kind]) -> Option<BTreeSet<Kind>> {
    Some(k.iter().copied().collect())
}

#[test]
fn tier_rates_match_reference() {
    let w = world(7, &planet(7), tech(), vec![]);
    let rate = |key: &str| {
        w.tiers()
            .iter()
            .find(|t| t.key.to_string() == key)
            .map(|t| t.rate)
            .unwrap()
    };
    let close = |a: f64, b: f64| (a - b).abs() / b < 0.02;
    // Quakes and eruptions spend what the borders and the melt of this planet give; the numbers are those of its law.
    assert!(close(rate("eq0"), 25.8), "{}", rate("eq0"));
    assert!(close(rate("eq1"), 2.179), "{}", rate("eq1"));
    assert!(close(rate("eq2"), 0.1846), "{}", rate("eq2"));
    assert!(close(rate("vo0"), 0.1797), "{}", rate("vo0"));
    assert!(close(rate("vo4"), 3.59e-5), "{}", rate("vo4"));
    assert!(close(rate("im0"), 6.10e-3));
    assert!(close(rate("im4"), 1.51e-8));
    assert!(close(rate("fl0"), 9e-3));
    assert!(close(rate("sn2"), 8.39e-9));
    assert!(close(rate("gh0"), 3.41e-8), "{}", rate("gh0"));
    // Drought, blight and plague come out of the weather, the fields and the towns, not out of the schedule.
    let drawn = |k: Kind| w.tiers().iter().any(|t| t.kind == k);
    assert!(!drawn(Kind::Drought) && !drawn(Kind::CropBlight) && !drawn(Kind::Pandemic));
    assert!(close(rate("nuar0_t0.0"), 0.014));
    assert!(close(rate("rent0_t0.0"), 0.072));
    assert!(close(rate("enic1_t0.0"), 3e-4));
    assert!(close(rate("stll0_t0.0"), 0.04));
    let t = w
        .tiers()
        .iter()
        .find(|t| t.key.to_string() == "vo4")
        .unwrap();
    assert_eq!(t.bucket_years, 1e5);
    assert_eq!(t.lookback, 3000.0);
    let total: f64 = w.tiers().iter().map(|t| t.rate).sum();
    assert!((total - 28.5).abs() < 1.0, "{total}");
}

#[test]
fn same_seed_same_events() {
    let p = planet(7);
    let a = world(7, &p, tech(), vec![])
        .events(0.0, 50.0, EventFilter::default())
        .unwrap();
    let b = world(7, &p, tech(), vec![])
        .events(0.0, 50.0, EventFilter::default())
        .unwrap();
    assert_eq!(json(&a), json(&b));
    let c = world(8, &p, tech(), vec![])
        .events(0.0, 50.0, EventFilter::default())
        .unwrap();
    let ta: Vec<f64> = a.iter().map(|e| e.t).collect();
    let tc: Vec<f64> = c.iter().map(|e| e.t).collect();
    assert_ne!(ta, tc);
}

#[test]
fn query_order_independent() {
    let p = planet(7);
    let whole = world(7, &p, tech(), vec![])
        .events(0.0, 40.0, EventFilter::default())
        .unwrap();
    let w = world(7, &p, tech(), vec![]);
    let mut parts = Vec::new();
    for (a, b) in [(30.0, 40.0), (0.0, 10.0), (20.0, 30.0), (10.0, 20.0)] {
        parts.extend(w.events(a, b, EventFilter::default()).unwrap());
    }
    parts.sort_by(|a, b| a.t.total_cmp(&b.t).then(a.id.cmp(&b.id)));
    assert_eq!(json(&whole), json(&parts));
}

#[test]
fn hazard_order_independent_and_pure() {
    let p = planet(7);
    let pts = [(10.0, 20.0, 12.5), (-30.0, 100.0, 40.0), (50.0, -70.0, 3.0)];
    let a = world(7, &p, tech(), vec![]);
    let first: Vec<Hazard> = pts
        .iter()
        .map(|&(la, lo, t)| a.hazard(la, lo, t, Detail::Near, None).unwrap())
        .collect();
    let b = world(7, &p, tech(), vec![]);
    let mut second: Vec<Hazard> = pts
        .iter()
        .rev()
        .map(|&(la, lo, t)| b.hazard(la, lo, t, Detail::Near, None).unwrap())
        .collect();
    second.reverse();
    assert_eq!(json(&first), json(&second));
    let before = a.events(0.0, 20.0, EventFilter::default()).unwrap();
    for i in 0..20 {
        let f = f64::from(i);
        a.hazard(f * 5.0 - 45.0, f * 9.0, f, Detail::Near, None)
            .unwrap();
        a.signs(f * 5.0 - 45.0, f * 9.0, f).unwrap();
    }
    assert_eq!(before, a.events(0.0, 20.0, EventFilter::default()).unwrap());
}

#[test]
fn state_round_trip() {
    let p = planet(7);
    let w = world(
        7,
        &p,
        tech(),
        vec![forced(Kind::Impact).num("diameter_km", 2.0)],
    );
    let text = json(&w.state());
    let back = CataclysmWorld::from_state(serde_json::from_str(&text).unwrap()).unwrap();
    assert_eq!(text, json(&back.state()));
    assert_eq!(
        w.events(90.0, 110.0, EventFilter::default()).unwrap(),
        back.events(90.0, 110.0, EventFilter::default()).unwrap()
    );
    assert_eq!(
        w.hazard(10.0, 20.0, 100.5, Detail::Near, None).unwrap(),
        back.hazard(10.0, 20.0, 100.5, Detail::Near, None).unwrap()
    );
    // a state of the version before the planet's air is refused, not filled with the Earth's
    let mut old = w.state();
    old.version = STATE_VERSION - 1;
    assert_eq!(
        CataclysmWorld::from_state(old).unwrap_err().field,
        "version"
    );
    // chains are shared immutable values: a caller's copy cannot leak back
    let id = EventId::Forced {
        i: 0,
        kind: Kind::Impact,
    };
    let mut c = (*w.chain(&id).unwrap()).clone();
    c.nodes[0].losses.deaths = 99.0;
    assert_ne!(w.chain(&id).unwrap().nodes[0].losses.deaths, 99.0);
}

/// What the borders gather goes out again in quakes: over a long time the moment let go is the moment stored.
#[test]
fn quakes_spend_what_the_plates_store() {
    let p = planet(3).validated().unwrap();
    let w = world(3, &p, vec![], vec![]);
    let years = 20_000.0;
    let quakes = EventFilter {
        min_scale: 1,
        kinds: kinds(&[Kind::Earthquake]),
        limit: 2e6,
    };
    let let_go: f64 = w
        .events(0.0, years, quakes)
        .unwrap()
        .iter()
        .map(|e| match e.params {
            EventParams::Earthquake { mw, .. } => physics::moment_from_mw(mw),
            _ => 0.0,
        })
        .sum();
    let stored: f64 = p.boundaries.iter().map(|b| b.stores_nm_yr).sum();
    let share = let_go / (stored * years);
    // The small shocks below the schedule spend the rest.
    assert!((0.7..1.0).contains(&share), "{share}");
}

/// Two great breaks of one stretch of border lie apart by the years that store the second.
#[test]
fn a_stretch_that_broke_must_gather_again() {
    let w = world(3, &planet(3), vec![], vec![]);
    let great = EventFilter {
        min_scale: 3,
        kinds: kinds(&[Kind::Earthquake]),
        limit: 2e6,
    };
    let evs = w.events(0.0, 5000.0, great).unwrap();
    let mut pairs = 0;
    for s in w.stores() {
        let super::stock::Place::Fault(run) = &s.place else {
            continue;
        };
        let ids: Vec<&str> = run
            .iter()
            .map(|i| w.planet().boundaries[*i].id.as_str())
            .collect();
        let here: Vec<&Event> = evs
            .iter()
            .filter(|e| ids.contains(&e.source.as_str()))
            .collect();
        for two in here.windows(2) {
            let EventParams::Earthquake { mw, .. } = two[1].params else {
                panic!()
            };
            let gathered = (two[1].t - two[0].t) * s.law.fills;
            assert!(gathered > 0.75 * physics::moment_from_mw(mw), "{mw}");
            pairs += 1;
        }
    }
    assert!(pairs > 0);
}

#[test]
fn quake_rate_matches_law() {
    let w = world(3, &planet(3), vec![], vec![]);
    let n = w
        .events(
            0.0,
            2000.0,
            EventFilter {
                min_scale: 2,
                kinds: kinds(&[Kind::Earthquake]),
                limit: 2e6,
            },
        )
        .unwrap()
        .len() as f64;
    let expected = w.expected_count(0.0, 2000.0, 2) - {
        let other = |t: &&Tier| t.scale >= 2 && t.kind != Kind::Earthquake;
        w.tiers()
            .iter()
            .filter(other)
            .map(|t| t.expected(0.0, 2000.0))
            .sum::<f64>()
    };
    assert!((n - expected).abs() / expected < 0.2, "{n} vs {expected}");
}

#[test]
fn no_tech_no_technogenic() {
    let w = world(3, &planet(3), vec![], vec![]);
    let evs = w.events(0.0, 1000.0, EventFilter::default()).unwrap();
    assert!(evs.iter().all(|e| !e.kind.is_tech()));
}

#[test]
fn ice_ages() {
    let w = world(3, &planet(3), vec![], vec![]);
    let lows: Vec<Baseline> = (0..1000)
        .map(|k| w.baseline(f64::from(k) * 1000.0))
        .collect();
    let coldest = lows.iter().map(|b| b.temp_anomaly_k).fold(0.0, f64::min);
    assert!(coldest < -4.5 && coldest > -7.5, "{coldest}");
    assert!(lows.iter().map(|b| b.sea_level_m).fold(0.0, f64::min) < -90.0);
    let ages = w
        .events(
            0.0,
            1e6,
            EventFilter {
                min_scale: 4,
                kinds: kinds(&[Kind::IceAge]),
                limit: 2e6,
            },
        )
        .unwrap();
    assert!((5..=40).contains(&ages.len()), "{}", ages.len());
    assert!(ages
        .iter()
        .all(|e| e.tier == TierRef::Orbital && e.scale == 4));
}

#[test]
fn all_kinds_appear() {
    let want = [
        Kind::Earthquake,
        Kind::Volcano,
        Kind::Impact,
        Kind::ReactorAccident,
        Kind::StationFall,
    ];
    let mut ok = false;
    for seed in 0..10 {
        let w = world(seed, &planet(5), tech(), vec![]);
        let seen: BTreeSet<Kind> = w
            .events(0.0, 200.0, EventFilter::default())
            .unwrap()
            .iter()
            .map(|e| e.kind)
            .collect();
        if want.iter().all(|k| seen.contains(k)) {
            ok = true;
            break;
        }
    }
    assert!(ok);
}

#[test]
fn reactor_rate_per_epoch_and_future_epochs() {
    let p = planet(21);
    let t = vec![TechEpoch {
        t0: 0.0,
        t1: 2000.0,
        reactors: 500,
        ..TechEpoch::default()
    }];
    let w = world(4, &p, t, vec![]);
    let f = |a, b| {
        w.events(
            a,
            b,
            EventFilter {
                min_scale: 1,
                kinds: kinds(&[Kind::ReactorAccident]),
                limit: 2e6,
            },
        )
        .unwrap()
    };
    let n = f(0.0, 2000.0).len() as f64;
    assert!((n - 200.0).abs() < 60.0, "{n}");
    assert!(f(2000.0, 3000.0).is_empty());
    let base = vec![TechEpoch {
        t1: 100.0,
        ..tech()[0].clone()
    }];
    let mut more = base.clone();
    more.push(TechEpoch {
        t0: 5000.0,
        t1: 5100.0,
        war_risk: 0.5,
        reactors: 4000,
        ..tech()[0].clone()
    });
    let tk = kinds(&[
        Kind::NuclearWar,
        Kind::ReactorAccident,
        Kind::StationFall,
        Kind::EngineeredEpidemic,
    ]);
    for seed in 0..10 {
        let a = world(seed, &p, base.clone(), vec![])
            .events(
                0.0,
                100.0,
                EventFilter {
                    min_scale: 1,
                    kinds: tk.clone(),
                    limit: 2e6,
                },
            )
            .unwrap();
        let b = world(seed, &p, more.clone(), vec![])
            .events(
                0.0,
                100.0,
                EventFilter {
                    min_scale: 1,
                    kinds: tk.clone(),
                    limit: 2e6,
                },
            )
            .unwrap();
        assert_eq!(json(&a), json(&b));
    }
}

#[test]
fn reactor_lasts_thirty_years() {
    let w = world(5, &planet(21), tech(), vec![]);
    let evs = w
        .events(
            0.0,
            400.0,
            EventFilter {
                min_scale: 1,
                kinds: kinds(&[Kind::ReactorAccident]),
                limit: 2e6,
            },
        )
        .unwrap();
    assert!(!evs.is_empty());
    for e in evs.iter().take(10) {
        let n = &w.chain(&e.id).unwrap().nodes[0];
        assert!((n.t_end - n.t_start - 30.0).abs() < 1e-6);
    }
    let e = &evs[0];
    let n = w.chain(&e.id).unwrap().nodes[0].clone();
    let h = w
        .hazard(n.lat, n.lon, e.t + 10.0, Detail::Near, None)
        .unwrap();
    assert!(h.active.iter().any(|a| a.node == n.id));
}

#[test]
fn big_impact_full_chain() {
    let c = chain_for(
        forced(Kind::Impact)
            .num("diameter_km", 10.0)
            .num("density", 3000.0)
            .num("velocity_km_s", 20.0)
            .flag("ocean", true)
            .num("angle_deg", 45.0),
    );
    for s in [
        NodeKind::Impact,
        NodeKind::Tsunami,
        NodeKind::DustVeil,
        NodeKind::CropFailure,
        NodeKind::Famine,
        NodeKind::Refugees,
    ] {
        assert!(c.stages.contains(&s), "{s:?} {:?}", c.stages);
    }
    assert!(c.world_losses.deaths > 0.5, "{}", c.world_losses.deaths);
    let ids: BTreeSet<&str> = c.nodes.iter().map(|n| n.id.as_str()).collect();
    for n in &c.nodes {
        assert!(n.cause.as_deref().is_none_or(|x| ids.contains(x)));
        assert!(n.t_start <= n.t_end);
    }
    if let EventParams::Impact {
        energy_mt,
        transient_km,
        crater_km,
        ..
    } = w_params(&c)
    {
        assert!((5e7..2e8).contains(&energy_mt));
        assert!(transient_km > 40.0 && crater_km > 90.0);
    }
}

fn w_params(c: &Chain) -> EventParams {
    let w = world(
        11,
        &planet(11),
        vec![],
        vec![forced(Kind::Impact)
            .num("diameter_km", 10.0)
            .num("density", 3000.0)
            .num("velocity_km_s", 20.0)
            .flag("ocean", true)
            .num("angle_deg", 45.0)],
    );
    w.event(&c.event).unwrap().params
}

#[test]
fn causes_precede_effects() {
    let c = chain_for(forced(Kind::Volcano).num("vei", 8.0));
    for n in &c.nodes {
        if let Some(cause) = &n.cause {
            let p = c.nodes.iter().find(|m| &m.id == cause).unwrap();
            assert!(p.t_start <= n.t_start);
        }
    }
    assert!(c.world_losses.deaths > 0.01);
}

#[test]
fn losses_in_range() {
    let w = world(11, &planet(11), tech(), vec![]);
    for e in w
        .events(0.0, 300.0, EventFilter::scale(2))
        .unwrap()
        .iter()
        .take(200)
    {
        let c = w.chain(&e.id).unwrap();
        for v in c.world_losses.all() {
            assert!((0.0..=1.0).contains(&v), "{v}");
        }
        for n in &c.nodes {
            for v in n.losses.all() {
                assert!((0.0..=1.0).contains(&v), "{v} {}", n.id);
            }
        }
    }
}

#[test]
fn small_quake_stays_local_and_tsunami_rules() {
    let c = chain_for(
        forced(Kind::Earthquake)
            .num("mw", 6.6)
            .flag("offshore", false),
    );
    assert_eq!(c.stages, vec![NodeKind::Earthquake]);
    assert!(c.world_losses.deaths < 1e-3);
    let a = chain_for(
        forced(Kind::Earthquake)
            .num("mw", 8.8)
            .flag("offshore", true)
            .flag("thrust", true),
    );
    let b = chain_for(
        forced(Kind::Earthquake)
            .num("mw", 8.8)
            .flag("offshore", false)
            .flag("thrust", true),
    );
    assert!(a.stages.contains(&NodeKind::Tsunami));
    assert!(!b.stages.contains(&NodeKind::Tsunami));
    // [NEW] aftershocks exist and never exceed the Bath cap
    assert!(!a.aftershocks.is_empty());
    for n in &a.aftershocks {
        assert!(n.peak <= 8.8 - physics::BATH_DM + 1e-9);
        assert!(n.t_start >= a.t);
    }
}

#[test]
fn nuclear_war_and_yield_scaling() {
    let c = chain_for(
        forced(Kind::NuclearWar)
            .num("share_used", 1.0)
            .num("warheads", 4000.0)
            .num("warhead_kt", 100.0),
    );
    assert!(c.stages.contains(&NodeKind::DustVeil));
    assert!(c.stages.contains(&NodeKind::Famine));
    assert!(c.world_losses.deaths > 0.2, "{}", c.world_losses.deaths);
    let p = planet(21);
    let direct = |n: f64, kt: f64| {
        let w = world(
            21,
            &p,
            vec![],
            vec![forced(Kind::NuclearWar)
                .num("share_used", 1.0)
                .num("warheads", n)
                .num("warhead_kt", kt)],
        );
        let c = w
            .chain(&EventId::Forced {
                i: 0,
                kind: Kind::NuclearWar,
            })
            .unwrap();
        c.nodes[0].losses.deaths * c.nodes[0].pop_share
    };
    let out: Vec<f64> = [1.0, 15.0, 100.0]
        .iter()
        .map(|&kt| direct(24.0, kt))
        .collect();
    assert!(out[0] * 8e9 < 5e6);
    assert!(out[0] < out[1] && out[1] < out[2]);
    assert!(direct(240.0, 10.0) > 1.5 * direct(24.0, 100.0));
}

#[test]
fn pandemic_arrival_delay() {
    let spec = forced(Kind::Pandemic).num("mortality", 0.3).num("r0", 2.5);
    let w = world(
        11,
        &planet(11),
        vec![TechEpoch {
            t0: 0.0,
            t1: 1000.0,
            spread_km_yr: 1000.0,
            ..TechEpoch::default()
        }],
        vec![spec],
    );
    let c = w
        .chain(&EventId::Forced {
            i: 0,
            kind: Kind::Pandemic,
        })
        .unwrap();
    let n = &c.nodes[0];
    let (fl, fo) = (-n.lat, n.lon + 180.0);
    let before = w.hazard(fl, fo, 100.5, Detail::Near, None).unwrap();
    assert!(!before.channels.contains_key(&HazardChannel::Disease));
    let after = w
        .hazard(fl, fo, 100.0 + 20015.0 / 1000.0 + 0.1, Detail::Near, None)
        .unwrap();
    assert!(after.channels.contains_key(&HazardChannel::Disease));
    assert!(c.t_end_effective >= c.nodes[0].t_end + 19.0);
}

#[test]
fn forced_pandemic_rejects_unknown_param() {
    let spec = forced(Kind::Pandemic)
        .num("mortality", 0.3)
        .num("speed_km_yr", 1000.0);
    let e = CataclysmWorld::new(1, planet(11), vec![], vec![spec]).unwrap_err();
    assert!(e.field.contains("speed_km_yr"), "{e}");
}

#[test]
fn historical_scales() {
    let at = |s: ForcedEventSpec| chain_for(s.at(20.0, 40.0));
    let chel = at(forced(Kind::Impact)
        .num("diameter_km", 0.019)
        .num("density", 3300.0)
        .num("velocity_km_s", 19.0)
        .flag("ocean", false));
    assert_eq!(chel.stages, vec![NodeKind::Impact]);
    assert!(chel.world_losses.deaths < 1e-6);
    let pina = at(forced(Kind::Volcano).num("vei", 6.0));
    assert!(!pina.stages.contains(&NodeKind::Famine));
    assert!(
        pina.world_losses.deaths < 1e-4,
        "{}",
        pina.world_losses.deaths
    );
    // Review fix (spec-body-env:SPEC5-01): Tambora and Mw 9 match the p5 3.9 references (0.00075,
    // 0.00022) within 10 % with their p5 stage lists, not only an upper bound 7-9x the reference.
    let tamb = at(forced(Kind::Volcano).num("vei", 7.18));
    assert!(
        (tamb.world_losses.deaths - 0.00075).abs() < 0.1 * 0.00075,
        "{}",
        tamb.world_losses.deaths
    );
    assert_eq!(
        tamb.stages,
        vec![
            NodeKind::Volcano,
            NodeKind::DustVeil,
            NodeKind::CropFailure,
            NodeKind::Famine
        ]
    );
    let flu = at(forced(Kind::Pandemic)
        .num("mortality", 0.027)
        .num("r0", 2.0));
    assert!(
        (0.02..=0.04).contains(&flu.world_losses.deaths),
        "{}",
        flu.world_losses.deaths
    );
    let q = at(forced(Kind::Earthquake)
        .num("mw", 9.0)
        .flag("offshore", true)
        .flag("thrust", true));
    assert!(
        (q.world_losses.deaths - 0.00022).abs() < 0.1 * 0.00022,
        "{}",
        q.world_losses.deaths
    );
    assert_eq!(
        q.stages,
        vec![NodeKind::Earthquake, NodeKind::Tsunami, NodeKind::Refugees]
    );
    let r = at(forced(Kind::ReactorAccident).num("severity", 1.0));
    assert!(!r.stages.contains(&NodeKind::War) && !r.stages.contains(&NodeKind::StateCollapse));
    assert!(r.world_losses.deaths < 1e-4);
}

#[test]
fn full_chain_reachable() {
    let want = vec![
        NodeKind::Impact,
        NodeKind::Tsunami,
        NodeKind::DustVeil,
        NodeKind::CropFailure,
        NodeKind::Famine,
        NodeKind::Refugees,
        NodeKind::War,
        NodeKind::StateCollapse,
        NodeKind::KnowledgeLoss,
    ];
    let p = planet(11);
    let spec = forced(Kind::Impact)
        .num("diameter_km", 10.0)
        .num("density", 3000.0)
        .num("velocity_km_s", 20.0)
        .flag("ocean", true);
    let hits = (0..30)
        .filter(|&s| {
            let w = world(s, &p, vec![], vec![spec.clone()]);
            w.chain(&EventId::Forced {
                i: 0,
                kind: Kind::Impact,
            })
            .unwrap()
            .stages
                == want
        })
        .count();
    assert!(hits > 0);
}

#[test]
fn subcritical_pandemic_kills_nobody() {
    for r0 in [0.9, 1.0] {
        let c = chain_for(forced(Kind::Pandemic).num("mortality", 0.01).num("r0", r0));
        assert_eq!(c.stages, vec![NodeKind::Pandemic]);
        assert_eq!(c.world_losses.deaths, 0.0);
    }
}

#[test]
fn runaway_greenhouse() {
    let mut out = Vec::new();
    for flux in [1361.0, 1700.0] {
        let mut p = planet(21);
        p.star.flux_w_m2 = flux;
        let w = world(
            21,
            &p,
            vec![],
            vec![forced(Kind::Greenhouse).num("gtc", 20000.0)],
        );
        out.push(
            w.chain(&EventId::Forced {
                i: 0,
                kind: Kind::Greenhouse,
            })
            .unwrap(),
        );
    }
    assert!(!out[0].stages.contains(&NodeKind::RunawayGreenhouse));
    assert!(out[1].stages.contains(&NodeKind::RunawayGreenhouse));
    assert!(out[1].world_losses.deaths > out[0].world_losses.deaths + 0.5);
    let n = out[1]
        .nodes
        .iter()
        .find(|n| n.kind == NodeKind::RunawayGreenhouse)
        .unwrap();
    assert!(n.t_start > out[1].t);
    assert_eq!(
        n.cause.as_deref(),
        Some(format!("{}/greenhouse", out[1].event).as_str())
    );
}

#[test]
fn supernova_closer_is_worse() {
    let loss: Vec<f64> = [6.4, 3.0, 1.0, 0.3]
        .iter()
        .map(|&d| {
            chain_for(forced(Kind::Supernova).num("distance_pc", d))
                .world_losses
                .deaths
        })
        .collect();
    let mut s = loss.clone();
    s.sort_by(f64::total_cmp);
    assert_eq!(loss, s);
    assert!(loss[3] > loss[0] + 0.3);
    assert!(CataclysmWorld::new(
        1,
        planet(21),
        vec![],
        vec![forced(Kind::Supernova).num("distance_pc", 0.001)]
    )
    .is_err());
}

#[test]
fn no_tsunami_on_dry_planet() {
    let mut p = planet(21);
    p.ocean_fraction = 0.0;
    p.ocean_depth_m = 0.0;
    let w = world(
        21,
        &p,
        vec![],
        vec![forced(Kind::Impact)
            .num("diameter_km", 5.0)
            .flag("ocean", true)],
    );
    for e in w
        .events(
            0.0,
            100.0,
            EventFilter {
                min_scale: 2,
                kinds: kinds(&[Kind::Earthquake]),
                limit: 2e6,
            },
        )
        .unwrap()
    {
        assert!(!w.chain(&e.id).unwrap().stages.contains(&NodeKind::Tsunami));
    }
    assert!(!w
        .chain(&EventId::Forced {
            i: 0,
            kind: Kind::Impact
        })
        .unwrap()
        .stages
        .contains(&NodeKind::Tsunami));
}

/// The event of a forced spec and its chain on a planet.
fn on(p: &PlanetInput, spec: ForcedEventSpec) -> (Event, std::sync::Arc<Chain>) {
    let id = EventId::Forced {
        i: 0,
        kind: spec.kind,
    };
    let w = world(11, p, vec![], vec![spec]);
    (w.event(&id).unwrap(), w.chain(&id).unwrap())
}

fn dust_veil(c: &Chain) -> f64 {
    c.nodes
        .iter()
        .find(|n| n.kind == NodeKind::DustVeil)
        .map_or(0.0, |n| n.peak)
}

#[test]
fn an_airless_planet_has_craters_but_no_blast_airburst_or_veil() {
    let earth = planet(11);
    let bare = PlanetInput {
        pressure_bar: 0.0,
        o2_bar: 0.0,
        co2_bar: 0.0,
        ..earth.clone()
    };
    let stone = |d: f64| {
        forced(Kind::Impact)
            .num("diameter_km", d)
            .num("density", 3000.0)
            .num("velocity_km_s", 20.0)
            .flag("ocean", false)
    };
    let of = |p: &PlanetInput, d: f64| {
        let (e, c) = on(p, stone(d));
        let EventParams::Impact {
            airburst,
            crater_km,
            ..
        } = e.params
        else {
            panic!()
        };
        (airburst, crater_km, c)
    };
    let (burst, crater, _) = of(&earth, 0.05);
    assert!(burst && crater == 0.0);
    let (burst, crater, c) = of(&bare, 0.05);
    assert!(!burst && crater > 0.0, "{crater}");
    assert_eq!(c.nodes[0].peak, 0.0, "no air carries a blast wave");
    assert!(dust_veil(&of(&earth, 5.0).2) > 0.3);
    assert_eq!(dust_veil(&of(&bare, 5.0).2), 0.0);
    assert_eq!(
        dust_veil(&on(&bare, forced(Kind::Volcano).num("vei", 8.0)).1),
        0.0
    );
}

#[test]
fn a_veil_thins_over_a_larger_planet() {
    let earth = planet(11);
    let big = PlanetInput {
        radius_km: 2.0 * earth.radius_km,
        ..earth.clone()
    };
    let vei7 = || forced(Kind::Volcano).num("vei", 7.5);
    let EventParams::Volcano { so2_mt, .. } = on(&earth, vei7()).0.params else {
        panic!()
    };
    assert_eq!(
        dust_veil(&on(&earth, vei7()).1),
        physics::sulfate_cooling_k(so2_mt)
    );
    assert!(
        (dust_veil(&on(&big, vei7()).1) - physics::sulfate_cooling_k(so2_mt / 4.0)).abs() < 1e-12
    );
}

#[test]
fn a_blast_reaches_farther_in_thicker_air() {
    let earth = planet(11);
    let thick = PlanetInput {
        pressure_bar: 64.0 * earth.pressure_bar,
        ..earth.clone()
    };
    let site = QuerySite {
        coast_km: 1e9,
        elev_m: 0.0,
    };
    let f = Field::Blast {
        yield_kt: 1000.0,
        height_km: 0.0,
    };
    let psi = |p: &PlanetInput| field_at(&f, 0.0, 0.0, 0.0, 0.2, site, p).0;
    assert!((psi(&thick) / psi(&earth) - 4.0).abs() < 1e-9);
}

#[test]
fn a_drawn_impactor_falls_at_the_speed_of_the_planet() {
    let earth = planet(11);
    let small = PlanetInput {
        g: 3.72,
        radius_km: 3389.5,
        orbital_speed_kms: 24.07,
        ..earth.clone()
    };
    let speed = |p: &PlanetInput| {
        let EventParams::Impact {
            velocity_km_s,
            body,
            ..
        } = on(p, forced(Kind::Impact).num("diameter_km", 1.0)).0.params
        else {
            panic!()
        };
        (velocity_km_s, body)
    };
    let ((ve, be), (vs, bs)) = (speed(&earth), speed(&small));
    assert_eq!(be, bs, "the same draws");
    assert!(ve >= 13.0);
    assert!(
        (vs - physics::entry_speed_kms(ve, 3.72, 3389.5, 24.07)).abs() < 1e-9 && vs < ve,
        "{vs} {ve}"
    );
}

#[test]
fn ozone_and_greenhouse_need_their_gases() {
    let earth = planet(11);
    let sn = |p: &PlanetInput| {
        let EventParams::Supernova {
            ozone_loss,
            dose_gy,
            ..
        } = on(p, forced(Kind::Supernova).num("distance_pc", 6.0))
            .0
            .params
        else {
            panic!()
        };
        (ozone_loss, dose_gy)
    };
    let no_o2 = PlanetInput {
        o2_bar: 0.0,
        ..earth.clone()
    };
    assert!(sn(&earth).0 > 0.1);
    assert_eq!(sn(&no_o2), (0.0, sn(&earth).1));
    let opts = WorldOptions {
        rates: RateInjection {
            stellar: Some(vec![StellarInput {
                t: 50.0,
                distance_pc: 3.0,
                ozone_loss: Some(0.4),
                dose_gy: None,
            }]),
            ..RateInjection::default()
        },
        ..WorldOptions::default()
    };
    let w = CataclysmWorld::with_options(3, no_o2, vec![], vec![], opts).unwrap();
    assert!(
        matches!(w.event(&EventId::Stellar(0)).unwrap().params, EventParams::Supernova { ozone_loss, .. } if ozone_loss == 0.0)
    );

    let no_co2 = PlanetInput {
        co2_bar: 0.0,
        ..earth.clone()
    };
    let has = |p: &PlanetInput| {
        world(3, p, vec![], vec![])
            .tiers()
            .iter()
            .any(|t| t.kind == Kind::Greenhouse)
    };
    assert!(has(&earth) && !has(&no_co2));
    assert!(CataclysmWorld::new(
        1,
        no_co2,
        vec![],
        vec![forced(Kind::Greenhouse).num("gtc", 5000.0)]
    )
    .is_err());
    let warm = |p: &PlanetInput| {
        let EventParams::Greenhouse { warming_k, .. } =
            on(p, forced(Kind::Greenhouse).num("gtc", 5000.0)).0.params
        else {
            panic!()
        };
        warming_k
    };
    let rich = PlanetInput {
        co2_bar: 0.05,
        ..earth.clone()
    };
    let small = PlanetInput {
        radius_km: 0.5 * earth.radius_km,
        ..earth.clone()
    };
    assert!(warm(&rich) < 0.1 * warm(&earth) && warm(&small) > warm(&earth));
}

#[test]
fn volcanism_sets_the_eruptions_and_a_planet_without_cool_land_has_no_ice_ages() {
    let earth = planet(3);
    let rate = |p: &PlanetInput| {
        world(3, p, vec![], vec![])
            .tiers()
            .iter()
            .find(|t| t.key.to_string() == "vo0")
            .map_or(0.0, |t| t.rate)
    };
    let hot = PlanetInput {
        volcanism_index: 2.5,
        ..earth.clone()
    };
    assert!((rate(&hot) / rate(&earth) - 2.5).abs() < 1e-12);
    // The same volcanism on a quarter of the surface: a quarter of the eruptions.
    let small = PlanetInput {
        radius_km: 0.5 * earth.radius_km,
        ..earth.clone()
    };
    assert!((rate(&small) / rate(&earth) - 0.25).abs() < 1e-12);
    let alien = PlanetInput {
        glacial_sensitivity: 0.0,
        ..earth
    };
    let w = world(3, &alien, vec![], vec![]);
    assert!(w
        .events(
            0.0,
            1e6,
            EventFilter {
                min_scale: 4,
                kinds: kinds(&[Kind::IceAge]),
                limit: 2e6
            }
        )
        .unwrap()
        .is_empty());
    assert!((0..200).all(|k| {
        let b = w.baseline(f64::from(k) * 1000.0);
        b.temp_anomaly_k == 0.0 && !b.glacial
    }));
}

#[test]
fn hazard_near_far_quake() {
    let spec = ForcedEventSpec::new(Kind::Earthquake, 100.0)
        .at(0.0, 0.0)
        .with_scale(5)
        .num("mw", 8.5)
        .flag("offshore", false);
    let w = world(13, &planet(13), vec![], vec![spec]);
    let site = Some(QuerySite {
        coast_km: 300.0,
        elev_m: 50.0,
    });
    let near = w.hazard(0.5, 0.5, 100.001, Detail::Near, site).unwrap();
    let far = w.hazard(0.0, 90.0, 100.001, Detail::Near, site).unwrap();
    assert!(
        near.channels
            .get(&HazardChannel::Shaking)
            .copied()
            .unwrap_or(0.0)
            > 7.0
    );
    assert!(near.death_rate_per_year > far.death_rate_per_year);
    assert!(
        !far.channels.contains_key(&HazardChannel::Shaking)
            || far.active.iter().all(|a| !a.node.starts_with("F0"))
    );
}

#[test]
fn wave_arrives_later_and_on_coast() {
    let spec = ForcedEventSpec::new(Kind::Earthquake, 100.0)
        .at(0.0, 0.0)
        .with_scale(5)
        .num("mw", 9.0)
        .flag("offshore", true)
        .flag("thrust", true);
    let w = world(13, &planet(13), vec![], vec![spec]);
    let coast = Some(QuerySite {
        coast_km: 1.0,
        elev_m: 2.0,
    });
    let inland = Some(QuerySite {
        coast_km: 200.0,
        elev_m: 300.0,
    });
    let arrival = physics::tsunami_arrival_years(3000.0, 3700.0, physics::G0);
    let lon = we_core::math::to_deg(3000.0 / 6371.0);
    let early = w
        .hazard(0.0, lon, 100.0 + arrival * 0.5, Detail::Near, coast)
        .unwrap();
    let hit = w
        .hazard(0.0, lon, 100.0 + arrival * 1.01, Detail::Near, coast)
        .unwrap();
    let dry = w
        .hazard(0.0, lon, 100.0 + arrival * 1.01, Detail::Near, inland)
        .unwrap();
    assert!(!early.channels.contains_key(&HazardChannel::Wave));
    assert!(hit.channels.contains_key(&HazardChannel::Wave));
    assert!(!dry.channels.contains_key(&HazardChannel::Wave));
}

#[test]
fn spatial_filter_changes_nothing() {
    let w = world(
        13,
        &planet(13),
        tech(),
        vec![ForcedEventSpec::new(Kind::Earthquake, 44.0)
            .at(-35.0, 121.0)
            .num("mw", 8.5)
            .flag("offshore", false)],
    );
    let pts = [
        (10.0, 20.0, 12.5),
        (-35.0, 120.0, 44.001),
        (-35.0, 150.0, 44.001),
        (48.0, -60.0, 81.0),
    ];
    for (la, lo, t) in pts {
        let a = w.hazard(la, lo, t, Detail::Near, None).unwrap();
        let b = w.hazard_unfiltered(la, lo, t, Detail::Near, None).unwrap();
        assert_eq!(json(&a), json(&b));
    }
}

#[test]
fn no_danger_before_event() {
    let w = world(
        13,
        &planet(13),
        vec![],
        vec![ForcedEventSpec::new(Kind::Impact, 100.0)
            .at(0.0, 0.0)
            .num("diameter_km", 5.0)],
    );
    let h = w.hazard(0.0, 0.0, 99.9, Detail::Near, None).unwrap();
    assert!(h.active.iter().all(|a| !a.node.starts_with("F0")));
}

#[test]
fn rates_integrate_to_shares() {
    let w = world(
        13,
        &planet(13),
        vec![],
        vec![ForcedEventSpec::new(Kind::ReactorAccident, 100.0)
            .at(0.0, 0.0)
            .num("severity", 1.0)],
    );
    let n = w
        .chain(&EventId::Forced {
            i: 0,
            kind: Kind::ReactorAccident,
        })
        .unwrap()
        .nodes[0]
        .clone();
    let h = w.hazard(n.lat, n.lon, 110.0, Detail::Near, None).unwrap();
    let got = h
        .active
        .iter()
        .find(|a| a.node == n.id)
        .unwrap()
        .death_rate_per_year;
    let Field::Radial { death, .. } = n.field else {
        panic!()
    };
    assert!((got * (n.t_end - n.t_start) + we_core::math::ln_1p(-death)).abs() < 1e-9);
    let s = ForcedEventSpec::new(Kind::Impact, 100.0)
        .at(0.0, 0.0)
        .num("diameter_km", 10.0)
        .num("density", 3000.0)
        .num("velocity_km_s", 20.0)
        .flag("ocean", false);
    let w = world(21, &planet(21), vec![], vec![s]);
    let n = w
        .chain(&EventId::Forced {
            i: 0,
            kind: Kind::Impact,
        })
        .unwrap()
        .nodes[0]
        .clone();
    let h = w
        .hazard(
            0.0,
            0.0,
            100.0,
            Detail::Near,
            Some(QuerySite {
                coast_km: 500.0,
                elev_m: 100.0,
            }),
        )
        .unwrap();
    let got = h.active.iter().find(|a| a.node == n.id).unwrap();
    let risk = 1.0 - we_core::math::exp(-got.death_rate_per_year * (n.t_end - n.t_start));
    assert!((risk - 0.98).abs() < 1e-6, "{risk}");
}

#[test]
fn short_node_day_risk_bounded() {
    let s = ForcedEventSpec::new(Kind::Earthquake, 100.0)
        .at(0.0, 0.0)
        .num("mw", 9.0)
        .flag("offshore", true)
        .flag("thrust", true);
    let w = world(21, &planet(21), vec![], vec![s]);
    let site = QuerySite {
        coast_km: 1.0,
        elev_m: 0.0,
    };
    let lon = we_core::math::to_deg(500.0 / 6371.0);
    let c = w
        .chain(&EventId::Forced {
            i: 0,
            kind: Kind::Earthquake,
        })
        .unwrap();
    let tsu = c
        .nodes
        .iter()
        .find(|n| n.kind == NodeKind::Tsunami)
        .unwrap();
    let (_, share, delay) = field_at(&tsu.field, tsu.lat, tsu.lon, 0.0, lon, site, w.planet());
    let h = w
        .hazard(0.0, lon, 100.0 + delay + 1e-6, Detail::Near, Some(site))
        .unwrap();
    let wave = h
        .active
        .iter()
        .find(|a| a.kind == NodeKind::Tsunami)
        .unwrap();
    let left = tsu.t_end + delay - h.t;
    assert!(
        1.0 - we_core::math::exp(-wave.death_rate_per_year * left.min(physics::DAY_YEARS))
            <= share + 1e-9
    );
    assert!(h.death_risk_per_day <= 1.0);
}

#[test]
fn hazard_has_no_individual_outcome() {
    let w = world(13, &planet(13), tech(), vec![]);
    let text = json(&w.hazard(10.0, 10.0, 50.0, Detail::Near, None).unwrap()).to_lowercase();
    for word in ["dies", "survives", "killed", "outcome"] {
        assert!(!text.contains(word));
    }
}

#[test]
fn signs_hide_cause_and_are_coarse() {
    let w = world(
        13,
        &planet(13),
        vec![],
        vec![ForcedEventSpec::new(Kind::Volcano, 100.0)
            .at(5.0, 5.0)
            .num("vei", 7.0)],
    );
    let mut seen = Vec::new();
    for k in 1..40 {
        seen.extend(w.signs(5.0, 5.0, 100.0 - f64::from(k) * 0.02).unwrap());
    }
    assert!(!seen.is_empty());
    for s in &seen {
        let v = serde_json::to_value(s).unwrap();
        let keys: BTreeSet<String> = v.as_object().unwrap().keys().cloned().collect();
        assert_eq!(
            keys,
            ["sign", "strength"].iter().map(|s| s.to_string()).collect()
        );
        assert!((0.0..=1.0).contains(&s.strength));
    }
    let w = world(
        21,
        &planet(21),
        tech(),
        vec![forced(Kind::NuclearWar)
            .num("share_used", 0.5)
            .num("warheads", 1000.0)
            .num("warhead_kt", 100.0)],
    );
    let mut levels = BTreeSet::new();
    for k in 1..200 {
        for r in w.signs(10.0, 20.0, 100.0 - f64::from(k) * 0.0049).unwrap() {
            levels.insert(r.strength.to_bits());
        }
    }
    assert!(!levels.is_empty() && levels.len() <= 5);
}

#[test]
fn false_alarms_exist_and_signs_ambiguous() {
    let w = world(13, &planet(13), vec![], vec![]);
    let mut r = we_core::rng::Stream::root(we_core::id::WorldSeed(1)).seq();
    let hits = (0..300)
        .filter(|_| {
            let (la, lo, t) = (
                r.range_f64(-60.0, 60.0),
                r.range_f64(-180.0, 180.0),
                r.range_f64(0.0, 5000.0),
            );
            !w.signs(la, lo, t).unwrap().is_empty()
        })
        .count();
    assert!(hits > 0);
    let false_set: BTreeSet<Sign> = FALSE_SIGNS.iter().map(|f| f.0).collect();
    for s in Sign::ALL {
        let owners = Kind::ALL
            .iter()
            .filter(|k| fill::precursor_rows(**k).iter().any(|r| r.0 == s))
            .count();
        assert!(owners >= 2, "{s:?}");
        assert!(false_set.contains(&s));
    }
}

#[test]
fn skips() {
    let w = world(13, &planet(13), vec![], vec![]);
    let s = w.skip(0.0, 1e6, Some(4)).unwrap();
    assert!(s.count > 0);
    assert!((0.0..=1.0).contains(&s.mean_annual_deaths));
    for span in [5e4, 1e7] {
        let s = w.skip(0.0, span, None).unwrap();
        assert!(s.count <= 1500, "{}", s.count);
        assert!(s.auto_scale && s.min_scale >= 1);
        let v = serde_json::to_value(&s).unwrap();
        assert!(
            v.get("expected_below").is_some()
                && v.get("mean_annual_deaths").is_some()
                && v.get("cumulative_deaths").is_none()
        );
    }
}

#[test]
fn bad_inputs_rejected() {
    let p = planet(21);
    assert!(CataclysmWorld::new(1, PlanetInput::earthlike(vec![]), vec![], vec![]).is_err());
    assert!(serde_json::from_str::<ForcedEventSpec>(r#"{"kind":"magic","t":1.0}"#).is_err());
    let w = world(1, &p, vec![], vec![]);
    assert!(matches!(
        w.events(0.0, 1e9, EventFilter::default()),
        Err(QueryError::TooWide { .. })
    ));
    for (kind, key, v) in [
        (Kind::Impact, "diameter_km", f64::NAN),
        (Kind::Earthquake, "mw", f64::NAN),
        (Kind::Supernova, "distance_pc", -5.0),
        (Kind::NuclearWar, "share_used", 5.0),
        (Kind::Pandemic, "mortality", 2.0),
        (Kind::Impact, "diameter_km", -1.0),
    ] {
        let e =
            CataclysmWorld::new(1, p.clone(), vec![], vec![forced(kind).num(key, v)]).unwrap_err();
        assert!(e.field.contains(key), "{e}");
    }
    for t in [f64::INFINITY, f64::NAN] {
        let mut s = forced(Kind::Impact).num("diameter_km", 1.0);
        s.t = t;
        assert!(CataclysmWorld::new(1, p.clone(), vec![], vec![s]).is_err());
    }
    let bad_tech = vec![TechEpoch {
        t1: f64::INFINITY,
        ..tech()[0].clone()
    }];
    assert!(CataclysmWorld::new(1, p.clone(), bad_tech, vec![]).is_err());
    for (key, f) in [("radius_km", 0usize), ("population", 1), ("lat", 2)] {
        let mut q = p.clone();
        match f {
            0 => q.regions[0].radius_km = 0.0,
            1 => q.regions[0].population = -1.0,
            _ => q.regions[0].lat = 91.0,
        }
        let e = CataclysmWorld::new(1, q, vec![], vec![]).unwrap_err();
        assert!(e.field.contains(key), "{e}");
    }
    for lat in [91.0, f64::NAN] {
        assert!(w.hazard(lat, 0.0, 1.0, Detail::Near, None).is_err());
        assert!(w.signs(lat, 0.0, 1.0).is_err());
    }
}

#[test]
fn input_is_copied() {
    let mut p = planet(21);
    let w = world(21, &p, vec![], vec![]);
    let before = json(&w.state());
    p.boundaries[0].a.0 = 1.0;
    assert_eq!(before, json(&w.state()));
}

#[test]
fn stellar_and_impact_injection() {
    let p = planet(21);
    let opts = WorldOptions {
        rates: RateInjection {
            impact: Some(PowerLaw {
                coeff: 1.5e-6,
                slope: 2.2,
            }),
            stellar: Some(vec![StellarInput {
                t: 50.0,
                distance_pc: 3.0,
                ozone_loss: None,
                dose_gy: None,
            }]),
            ..RateInjection::default()
        },
        ..WorldOptions::default()
    };
    let w = CataclysmWorld::with_options(3, p, vec![], vec![], opts).unwrap();
    assert!(w.tiers().iter().all(|t| t.kind != Kind::Supernova));
    let im0 = w
        .tiers()
        .iter()
        .find(|t| t.key.to_string() == "im0")
        .unwrap();
    let want = 1.5e-6 * (we_core::math::powf(0.02, -2.2) - we_core::math::powf(0.1, -2.2));
    assert!((im0.rate - want).abs() / want < 1e-9);
    let evs = w
        .events(
            0.0,
            100.0,
            EventFilter {
                min_scale: 1,
                kinds: kinds(&[Kind::Supernova]),
                limit: 2e6,
            },
        )
        .unwrap();
    assert_eq!(evs.len(), 1);
    assert_eq!(evs[0].id, EventId::Stellar(0));
    assert!(w.chain(&EventId::Stellar(0)).unwrap().world_losses.deaths > 0.1);
}

#[test]
fn physical_cascade_and_shocks() {
    let spec = forced(Kind::Impact)
        .num("diameter_km", 10.0)
        .num("density", 3000.0)
        .num("velocity_km_s", 20.0)
        .flag("ocean", true);
    let opts = WorldOptions {
        cascade: CascadeMode::Physical,
        ..WorldOptions::default()
    };
    let w = CataclysmWorld::with_options(11, planet(11), vec![], vec![spec], opts).unwrap();
    let id = EventId::Forced {
        i: 0,
        kind: Kind::Impact,
    };
    let c = w.chain(&id).unwrap();
    assert!(c.stages.iter().all(|s| !s.is_social()));
    assert!(c.stages.contains(&NodeKind::Famine));
    let sh = w.shocks(&id).unwrap();
    assert!(!sh.is_empty());
    assert!(sh
        .iter()
        .all(|s| (0.0..=1.0).contains(&s.food_deficit) && (0.0..=1.0).contains(&s.deaths)));
}

#[test]
fn deflection_with_telescopes() {
    let t = vec![TechEpoch {
        t0: 0.0,
        t1: 1e6,
        telescopes: true,
        deflection: 1.0,
        deflection_lead_years: 1.0,
        ..TechEpoch::default()
    }];
    let w = world(3, &planet(3), t, vec![]);
    let evs = w
        .events(
            0.0,
            5000.0,
            EventFilter {
                min_scale: 1,
                kinds: kinds(&[Kind::Impact]),
                limit: 2e6,
            },
        )
        .unwrap();
    let seen: Vec<&Event> = evs
        .iter()
        .filter(|e| e.precursors.iter().any(|p| p.sign == Sign::SkyAnomaly))
        .collect();
    assert!(!seen.is_empty());
    for e in &evs {
        let detected = e
            .precursors
            .iter()
            .any(|p| p.sign == Sign::SkyAnomaly && p.lead_years >= 1.0);
        assert_eq!(e.deflected, detected);
        if e.deflected {
            assert!(w.chain(&e.id).unwrap().nodes.is_empty());
        }
    }
}

#[test]
fn exposure_and_transitions() {
    let w = world(
        13,
        &planet(13),
        vec![],
        vec![ForcedEventSpec::new(Kind::ReactorAccident, 100.0)
            .at(0.0, 0.0)
            .num("severity", 1.0)],
    );
    let n = w
        .chain(&EventId::Forced {
            i: 0,
            kind: Kind::ReactorAccident,
        })
        .unwrap()
        .nodes[0]
        .clone();
    let open = w
        .exposure(n.lat, n.lon, 100.0, 130.0, None, &Shelter::default())
        .unwrap();
    let e = open.iter().find(|x| x.node == n.id).unwrap();
    let Field::Radial { death, .. } = n.field else {
        panic!()
    };
    assert!((e.integrated_hazard + we_core::math::ln_1p(-death)).abs() < 1e-9);
    let sh = w
        .exposure(n.lat, n.lon, 100.0, 130.0, None, &Shelter::reinforced())
        .unwrap();
    assert!(
        sh.iter()
            .find(|x| x.node == n.id)
            .unwrap()
            .integrated_hazard
            < e.integrated_hazard
    );
    let tr = w.node_transitions(99.0, 101.0, 1).unwrap();
    assert!(tr.iter().any(
        |t| matches!(t, NodeTransition::CataclysmNodeStarted { node_id, .. } if *node_id == n.id)
    ));
    let tr = w.node_transitions(129.0, 131.0, 1).unwrap();
    assert!(tr.iter().any(
        |t| matches!(t, NodeTransition::CataclysmNodeEnded { node_id, .. } if *node_id == n.id)
    ));
}

/// `Exposure.start` is the local arrival of the node, whatever the window: at its source its own start,
/// far from it that plus the travel delay, the instant from which `acting` names the node there.
#[test]
fn exposure_starts_at_the_local_arrival() {
    let at_source = world(
        13,
        &planet(13),
        vec![],
        vec![ForcedEventSpec::new(Kind::ReactorAccident, 100.0)
            .at(0.0, 0.0)
            .num("severity", 1.0)],
    );
    let n = at_source
        .chain(&EventId::Forced {
            i: 0,
            kind: Kind::ReactorAccident,
        })
        .unwrap()
        .nodes[0]
        .clone();
    for (t0, t1) in [(100.0, 130.0), (110.0, 120.0)] {
        let ex = at_source
            .exposure(n.lat, n.lon, t0, t1, None, &Shelter::default())
            .unwrap();
        let x = ex.iter().find(|x| x.node == n.id).unwrap();
        assert_eq!((x.start, x.end), (n.t_start, n.t_end), "window {t0}..{t1}");
    }

    let epochs = vec![TechEpoch {
        t0: 0.0,
        t1: 1000.0,
        spread_km_yr: 1000.0,
        ..TechEpoch::default()
    }];
    let w = world(
        11,
        &planet(11),
        epochs,
        vec![forced(Kind::Pandemic).num("mortality", 0.3).num("r0", 2.5)],
    );
    let n = w
        .chain(&EventId::Forced {
            i: 0,
            kind: Kind::Pandemic,
        })
        .unwrap()
        .nodes[0]
        .clone();
    let (lat, lon) = (-n.lat, n.lon + 180.0);
    let ex = w
        .exposure(
            lat,
            lon,
            n.t_start,
            n.t_end + 30.0,
            None,
            &Shelter::default(),
        )
        .unwrap();
    let start = ex.iter().find(|x| x.node == n.id).unwrap().start;
    assert!(
        start > n.t_start + 19.0,
        "half way round the planet at 1000 km a year: {start}"
    );
    let acts = |t: f64| {
        w.acting(lat, lon, t, t, Detail::Near, None)
            .unwrap()
            .iter()
            .any(|a| a.node == n.id)
    };
    assert!(
        !acts(start - 1e-6) && acts(start + 1e-6),
        "acting from {start}"
    );
}

#[test]
fn force_appends_and_replays() {
    let mut w = world(3, &planet(3), vec![], vec![]);
    let id = w
        .force(ForcedEventSpec::new(Kind::Volcano, 10.0).num("vei", 6.0))
        .unwrap();
    assert_eq!(id.to_string(), "F0:volcano");
    let back = CataclysmWorld::from_state(w.state()).unwrap();
    assert_eq!(back.event(&id), w.event(&id));
}

fn reference_chains() -> Vec<(&'static str, ForcedEventSpec)> {
    vec![
        (
            "chicxulub",
            forced(Kind::Impact)
                .num("diameter_km", 10.0)
                .num("density", 3000.0)
                .num("velocity_km_s", 20.0)
                .flag("ocean", true),
        ),
        ("vei8", forced(Kind::Volcano).num("vei", 8.0)),
        (
            "nuclear",
            forced(Kind::NuclearWar)
                .num("share_used", 1.0)
                .num("warheads", 4000.0)
                .num("warhead_kt", 100.0),
        ),
        ("sn3pc", forced(Kind::Supernova).num("distance_pc", 3.0)),
    ]
}

/// p5 3.9 reference chains. DECISIONS #3: no Python bit-compatibility, so the exact values are Rust
/// goldens regenerated here (Python reference in comments).
///
/// Review note (spec-body-env:SPEC5-01): under the Rust RNG, seed 11 misses the War roll (p5 3.9
/// step 8) for Chicxulub, VEI 8 and the 3 pc supernova, so these goldens are the no-war branch and
/// their stage lists below have no War (p5's seed-11 Chicxulub chain has it). That branch is why
/// VEI 8 sits at 0.181 against the 0.248 reference; its band is 0.08 for that reason only. The
/// war branch is checked against the references in `reference_chains_with_war_match_p5`.
#[test]
fn reference_chain_goldens() {
    use NodeKind::*;
    // (rust golden, python reference, band to the reference, seed-11 stages)
    let want: [(&str, f64, f64, f64, Vec<NodeKind>); 4] = [
        (
            "chicxulub",
            0.913309588796,
            0.923,
            0.04,
            vec![
                Impact,
                Tsunami,
                DustVeil,
                CropFailure,
                Famine,
                Refugees,
                StateCollapse,
                KnowledgeLoss,
            ],
        ),
        (
            "vei8",
            0.181362444946,
            0.248,
            0.08,
            vec![
                Volcano,
                DustVeil,
                CropFailure,
                Famine,
                Refugees,
                StateCollapse,
                KnowledgeLoss,
            ],
        ),
        (
            "nuclear",
            0.822327512067,
            0.796,
            0.04,
            vec![
                NuclearWar,
                DustVeil,
                CropFailure,
                Famine,
                Refugees,
                StateCollapse,
                KnowledgeLoss,
            ],
        ),
        (
            "sn3pc",
            0.393860754550,
            0.436,
            0.05,
            vec![
                Supernova,
                CropFailure,
                Famine,
                Refugees,
                StateCollapse,
                KnowledgeLoss,
            ],
        ),
    ];
    for ((name, s), (wn, gold, py, band, stages)) in reference_chains().into_iter().zip(want) {
        assert_eq!(name, wn);
        let c = chain_for(s);
        let d = c.world_losses.deaths;
        assert!((d - gold).abs() < 1e-9, "{name}: {d} vs golden {gold}");
        assert!((d - py).abs() < band, "{name}: {d} far from reference {py}");
        assert_eq!(c.stages, stages, "{name}");
    }
}

/// Review fix (spec-body-env:SPEC5-01): when the War roll of p5 3.9 step 8 succeeds (most seeds),
/// the Chicxulub, VEI 8 and supernova chains match the p5 3.9 references within 7 %; the nuclear
/// war (war by kind, no War node) does for every seed.
#[test]
fn reference_chains_with_war_match_p5() {
    let p = planet(11);
    let refs = [
        ("chicxulub", 0.923),
        ("vei8", 0.248),
        ("nuclear", 0.796),
        ("sn3pc", 0.436),
    ];
    for ((name, s), (rn, py)) in reference_chains().into_iter().zip(refs) {
        assert_eq!(name, rn);
        let kind = s.kind;
        let mut war_runs = 0;
        for seed in 0..40 {
            let c = world(seed, &p, vec![], vec![s.clone()])
                .chain(&EventId::Forced { i: 0, kind })
                .unwrap();
            if c.stages.contains(&NodeKind::War) || kind == Kind::NuclearWar {
                war_runs += 1;
                let d = c.world_losses.deaths;
                assert!(
                    (d - py).abs() < 0.07 * py,
                    "{name} seed {seed}: {d} vs reference {py}"
                );
            }
        }
        assert!(war_runs >= 20, "{name}: war in only {war_runs} of 40 seeds");
    }
}

#[test]
fn vei8_chain_matches_reference_shape() {
    let c = chain_for(forced(Kind::Volcano).num("vei", 8.0));
    assert_eq!(
        c.stages[..4],
        [
            NodeKind::Volcano,
            NodeKind::DustVeil,
            NodeKind::CropFailure,
            NodeKind::Famine
        ]
    );
    assert!(
        (0.15..0.3).contains(&c.world_losses.deaths),
        "{}",
        c.world_losses.deaths
    );
    let veil = c
        .nodes
        .iter()
        .find(|n| n.kind == NodeKind::DustVeil)
        .unwrap();
    let famine = c.nodes.iter().find(|n| n.kind == NodeKind::Famine).unwrap();
    let volcano = &c.nodes[0];
    assert!(volcano.t_start <= veil.t_start && veil.t_start <= famine.t_start);
    // famine dominates deaths, not the local eruption
    assert!(famine.losses.deaths * famine.pop_share > volcano.losses.deaths * volcano.pop_share);
}

/// p5 7.1 property test: the spatial prefilter never changes a hazard answer.
#[test]
fn spatial_filter_property_random_points() {
    let specs = vec![
        ForcedEventSpec::new(Kind::Earthquake, 44.0)
            .at(-35.0, 121.0)
            .num("mw", 8.5)
            .flag("offshore", false),
        ForcedEventSpec::new(Kind::Earthquake, 60.0)
            .at(12.0, -40.0)
            .num("mw", 9.0)
            .flag("offshore", true),
        ForcedEventSpec::new(Kind::Volcano, 70.0)
            .at(30.0, 60.0)
            .num("vei", 7.0),
        ForcedEventSpec::new(Kind::Impact, 50.0)
            .at(-10.0, 10.0)
            .num("diameter_km", 1.0)
            .flag("ocean", false),
    ];
    let w = world(17, &planet(17), tech(), specs);
    let mut x: u64 = 0x9E37_79B9_7F4A_7C15;
    let mut next = || {
        x = x
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (x >> 11) as f64 / (1u64 << 53) as f64
    };
    for _ in 0..60 {
        let la = we_core::math::to_deg(we_core::math::asin(2.0 * next() - 1.0));
        let lo = 360.0 * next() - 180.0;
        let t = 40.0 + 40.0 * next();
        let site = QuerySite {
            coast_km: 200.0 * next(),
            elev_m: 50.0 * next(),
        };
        let a = w.hazard(la, lo, t, Detail::Near, Some(site)).unwrap();
        let b = w
            .hazard_unfiltered(la, lo, t, Detail::Near, Some(site))
            .unwrap();
        assert_eq!(json(&a), json(&b), "{la} {lo} {t}");
    }
}

/// Review fix: a region's infrastructure / displacement loss scales with the local field, so a small
/// impact does not wreck the far side of the planet.
#[test]
fn shocks_are_local_for_small_events() {
    let p = planet(11);
    for spec in [
        forced(Kind::Impact)
            .num("diameter_km", 0.15)
            .num("density", 3000.0)
            .num("velocity_km_s", 20.0)
            .flag("ocean", false),
        forced(Kind::Volcano).num("vei", 6.0),
    ] {
        let kind = spec.kind;
        let w = world(11, &p, vec![], vec![spec]);
        let id = EventId::Forced { i: 0, kind };
        let c = w.chain(&id).unwrap();
        let sh = w.shocks(&id).unwrap();
        for s in &sh {
            let r = p.regions.iter().find(|r| r.id == s.region).unwrap();
            let d = physics::geo::distance_km(c.lat, c.lon, r.lat, r.lon, p.radius_km);
            if d > 5000.0 {
                assert!(
                    s.infra_loss < 1e-9 && s.displaced < 1e-9,
                    "{kind:?} {} at {d} km: {s:?}",
                    s.region
                );
            }
        }
        let infra: BTreeSet<u64> = sh.iter().map(|s| s.infra_loss.to_bits()).collect();
        assert!(
            sh.len() < p.regions.len() || infra.len() > 1,
            "{kind:?}: every region got the same loss"
        );
    }
}

/// p5 8.10: on a very large planet the pandemic lookback covers the slowest arrival delay.
#[test]
fn lookback_covers_arrival_delay_on_big_planets() {
    let mut p = planet(5);
    p.radius_km = 400_000.0;
    let w = world(5, &p, tech(), vec![]);
    let need = we_core::math::PI * p.radius_km / 500.0;
    let pa: Vec<&Tier> = w
        .tiers()
        .iter()
        .filter(|t| matches!(t.kind, Kind::Pandemic | Kind::EngineeredEpidemic))
        .collect();
    assert!(!pa.is_empty());
    for t in pa {
        assert!(t.lookback >= need, "{} {}", t.key, t.lookback);
    }
    assert!(w.max_lookback() >= need);
}

#[test]
fn a_day_query_finds_every_node_the_samples_find() {
    let w = world(42, &planet(42), tech(), vec![]);
    let shelter = Shelter {
        factor: Default::default(),
    };
    let site = QuerySite {
        coast_km: 1.0,
        elev_m: 3.0,
    };
    let mut seen = 0;
    for (lat, lon) in [(-45.0, -125.0), (10.0, 20.0), (60.0, 100.0)] {
        for k in 0..60 {
            let t0 = 100.0 + k as f64 * 3.7 / 365.0;
            let t1 = t0 + 1.0 / 365.0;
            let d = w
                .day_at(lat, lon, t0, t1, Detail::Near, &shelter, site)
                .unwrap();
            assert_eq!(
                d.exposure,
                w.exposure(lat, lon, t0, t1, Some(site), &shelter).unwrap()
            );
            assert_eq!(
                d.acting,
                w.acting(lat, lon, t0, t1, Detail::Near, Some(site))
                    .unwrap()
            );
            for t in [t0, 0.5 * (t0 + t1), t1] {
                for a in w
                    .hazard(lat, lon, t, Detail::Near, Some(site))
                    .unwrap()
                    .active
                {
                    seen += 1;
                    let found = d
                        .acting
                        .iter()
                        .find(|x| x.node == a.node)
                        .expect("a sampled node is acting in the window");
                    assert!(
                        found.level >= a.level - 1e-12,
                        "the window level is the highest"
                    );
                    assert_eq!(found.death_rate_per_year, a.death_rate_per_year);
                }
            }
        }
    }
    println!("sampled active nodes: {seen}");
    assert!(w
        .day_at(0.0, 0.0, 2.0, 1.0, Detail::Near, &shelter, site)
        .is_err());
}

/// A planet with few causes of its own that move the temperature: no volcano, no CO2, no glacial cycle.
fn quiet() -> PlanetInput {
    PlanetInput {
        volcanoes: vec![],
        co2_bar: 0.0,
        glacial_sensitivity: 0.0,
        ..planet(3)
    }
}

/// A war of 1500 warheads of 100 kt: 79.2 Tg of soot, a veil of 5.598 K.
fn soot_war(t: f64) -> ForcedEventSpec {
    ForcedEventSpec::new(Kind::NuclearWar, t)
        .at(10.0, 20.0)
        .with_scale(5)
        .num("share_used", 1.0)
        .num("warheads", 1500.0)
        .num("warhead_kt", 100.0)
}

fn anomaly(w: &CataclysmWorld, t: f64) -> f64 {
    w.temperature_anomaly_k(10.0, 20.0, t).unwrap()
}

#[test]
fn a_war_cools_the_air_by_its_soot_and_the_air_recovers() {
    let w = world(3, &quiet(), vec![], vec![soot_war(100.0)]);
    let calm = world(3, &quiet(), vec![], vec![]);
    // the veil starts at +0.02, is whole at +0.27 and gone at +15.02
    for (dt, want) in [
        (0.01, 0.0),
        (0.145, -2.7991),
        (0.27, -5.5981),
        (0.30, -5.5641),
        (7.645, -1.2491),
        (15.03, 0.0),
    ] {
        let t = 100.0 + dt;
        assert!(
            (anomaly(&w, t) - want).abs() < 1e-3,
            "{dt}: {} against {want}",
            anomaly(&w, t)
        );
        assert_eq!(
            w.temperature_anomaly_k(-60.0, -150.0, t).unwrap(),
            anomaly(&w, t),
            "the veil is over the whole planet"
        );
        assert_eq!(anomaly(&calm, t), 0.0);
    }
    assert!(
        w.temperature_anomaly_k(91.0, 0.0, 1.0).is_err()
            && w.temperature_anomaly_k(0.0, 0.0, f64::NAN).is_err()
    );
}

#[test]
fn an_ice_age_and_the_glacial_cycle_count_from_the_start_of_the_world() {
    let ice = |t: f64| {
        ForcedEventSpec::new(Kind::IceAge, t)
            .at(0.0, 0.0)
            .num("cooling_k", 6.0)
            .num("duration_years", 20000.0)
    };
    let calm = world(3, &quiet(), vec![], vec![]);
    // what the ice alone does: a rare impact of the schedule may hang in both worlds
    let by_ice = |w: &CataclysmWorld, t: f64| anomaly(w, t) - anomaly(&calm, t);
    let later = world(3, &quiet(), vec![], vec![ice(100.0)]);
    for (t, want) in [
        (0.0, 0.0),
        (1100.0, -3.0),
        (2100.0, -6.0),
        (11100.0, -1.3388),
    ] {
        assert!(
            (by_ice(&later, t) - want).abs() < 1e-3,
            "{t}: {}",
            by_ice(&later, t)
        );
    }
    // an ice age under way at the start is in the climate of the map already
    let before = world(3, &quiet(), vec![], vec![ice(-1000.0)]);
    assert!(by_ice(&before, 0.0).abs() < 1e-9);
    assert!((by_ice(&before, 1000.0) + 3.0).abs() < 1e-9);

    let cycle = world(
        3,
        &PlanetInput {
            glacial_sensitivity: 1.0,
            ..quiet()
        },
        vec![],
        vec![],
    );
    let base = |t: f64| cycle.baseline(t).temp_anomaly_k;
    assert!((anomaly(&cycle, 0.0) - anomaly(&calm, 0.0)).abs() < 1e-9);
    assert!(
        (anomaly(&cycle, 20000.0) - anomaly(&calm, 20000.0) - (base(20000.0) - base(0.0))).abs()
            < 1e-9
    );
}

#[test]
fn a_veil_that_hangs_at_the_start_counts_whole() {
    let w = world(3, &quiet(), vec![], vec![soot_war(-0.30)]);
    assert!(
        (anomaly(&w, 0.0) + 5.5641).abs() < 1e-3,
        "{}",
        anomaly(&w, 0.0)
    );
}

#[test]
fn two_veils_add_and_a_runaway_counts_once() {
    let w = world(3, &quiet(), vec![], vec![soot_war(100.0), soot_war(100.0)]);
    assert!(
        (anomaly(&w, 100.27) + 11.1963).abs() < 1e-3,
        "{}",
        anomaly(&w, 100.27)
    );

    let mut p = PlanetInput {
        co2_bar: planet(3).co2_bar,
        ..quiet()
    };
    p.star.flux_w_m2 = 2600.0;
    let id = EventId::Forced {
        i: 0,
        kind: Kind::Greenhouse,
    };
    let w = world(
        3,
        &p,
        vec![],
        vec![forced(Kind::Greenhouse).num("gtc", 5000.0)],
    );
    let calm = world(3, &p, vec![], vec![]);
    let c = w.chain(&id).unwrap();
    let t = c
        .nodes
        .iter()
        .find(|n| n.kind == NodeKind::RunawayGreenhouse)
        .expect("a runaway")
        .t_start
        + 500.0;
    let heat: Vec<f64> = w
        .acting(10.0, 20.0, t, t, Detail::Near, None)
        .unwrap()
        .iter()
        .filter(|a| a.node.starts_with("F0") && a.channel == HazardChannel::Heat)
        .map(|a| a.level)
        .collect();
    assert!(heat.len() == 2 && heat.iter().all(|x| *x > 0.0), "{heat:?}");
    let most = heat.iter().copied().fold(0.0, f64::max);
    assert!(
        (anomaly(&w, t) - anomaly(&calm, t) - most).abs() < 1e-9,
        "{} against {heat:?}",
        anomaly(&w, t)
    );
}

#[test]
fn the_order_of_questions_changes_no_anomaly() {
    let w = world(3, &planet(3), vec![], vec![soot_war(100.0)]);
    let at = |k: i32| 95.0 + 0.13 * f64::from(k);
    let there: Vec<u64> = (0..200).map(|k| anomaly(&w, at(k)).to_bits()).collect();
    let mut back: Vec<u64> = (0..200)
        .rev()
        .map(|k| anomaly(&w, at(k)).to_bits())
        .collect();
    back.reverse();
    assert_eq!(there, back);
    let copy = w.clone();
    let mut again: Vec<u64> = (0..200)
        .rev()
        .map(|k| anomaly(&copy, at(k)).to_bits())
        .collect();
    again.reverse();
    assert_eq!(there, again);
}

/// The coast and the height of the settlement decide what a wave does there, not those of its region.
#[test]
fn the_coast_of_the_town_decides_the_wave() {
    let spec = ForcedEventSpec::new(Kind::Earthquake, 100.0)
        .at(0.0, 0.0)
        .with_scale(5)
        .num("mw", 9.0)
        .flag("offshore", true)
        .flag("thrust", true);
    let w = world(13, &planet(13), vec![], vec![spec]);
    let lon = we_core::math::to_deg(50.0 / 6371.0);
    let wave = |site: QuerySite| {
        w.nodes_at(0.0, lon, 100.0, 100.01, site)
            .unwrap()
            .into_iter()
            .find(|n| n.kind == NodeKind::Tsunami && n.node.starts_with("F0"))
    };
    let hit = wave(QuerySite {
        coast_km: 1.0,
        elev_m: 3.0,
    })
    .expect("a town on the shore meets the wave");
    assert!((hit.dist_km - 50.0).abs() < 1e-6 && hit.start > 100.0 && hit.end > hit.start);
    assert_eq!(hit.death, physics::wave_death_share(hit.value, 3.0));
    assert_eq!(
        hit.event,
        EventId::Forced {
            i: 0,
            kind: Kind::Earthquake
        }
    );
    assert!(wave(QuerySite {
        coast_km: 400.0,
        elev_m: 3.0
    })
    .is_none());
    assert!(
        wave(QuerySite {
            coast_km: f64::INFINITY,
            elev_m: 3.0
        })
        .is_none(),
        "no coast, no wave"
    );
    // by hand: a wave of 20 m runs 13.3 km inland and kills 0.015 x (20 - 3) of those 3 m up
    assert!((physics::tsunami_reach_km(20.0) - 13.333).abs() < 1e-3);
    assert!((physics::wave_death_share(20.0, 3.0) - 0.255).abs() < 1e-12);
    // the nodes come in the order of their arrival, the shaking first
    let all = w
        .nodes_at(
            0.0,
            lon,
            100.0,
            100.01,
            QuerySite {
                coast_km: 1.0,
                elev_m: 3.0,
            },
        )
        .unwrap();
    assert!(all.windows(2).all(|p| p[0].start <= p[1].start));
    assert!(all
        .iter()
        .any(|n| n.kind == NodeKind::Earthquake && n.start == 100.0));
    assert!(w
        .nodes_at(
            0.0,
            0.0,
            2.0,
            1.0,
            QuerySite {
                coast_km: 1.0,
                elev_m: 3.0
            }
        )
        .is_err());
}

/// An event to come is told only inside the time and the reach of the sign it was given.
#[test]
fn a_coming_eruption_is_noticed_by_its_own_sign() {
    let mut signed = 0;
    for seed in 0..20 {
        let spec = ForcedEventSpec::new(Kind::Volcano, 100.0)
            .at(5.0, 5.0)
            .with_scale(4)
            .num("vei", 7.0);
        let w = world(seed, &quiet(), vec![], vec![spec]);
        let ev = w
            .event(&EventId::Forced {
                i: 0,
                kind: Kind::Volcano,
            })
            .unwrap();
        let told = |lat: f64, t0: f64, t1: f64| {
            w.coming(lat, 5.0, t0, t1, Kind::Volcano, Sign::GroundTremor)
                .unwrap()
        };
        let Some(p) = ev.precursors.iter().find(|p| p.sign == Sign::GroundTremor) else {
            assert!(
                told(5.0, 99.99, 100.0).is_empty(),
                "an eruption without the sign is not foretold"
            );
            continue;
        };
        signed += 1;
        let from = 100.0 - p.lead_years;
        assert_eq!(
            told(5.0, 99.99, 100.0),
            vec![Coming {
                event: ev.id,
                t: 100.0,
                lead_years: p.lead_years,
                dist_km: 0.0
            }]
        );
        assert_eq!(told(5.0, from - 0.002, from + 0.001).len(), 1);
        assert!(
            told(5.0, from - 0.002, from - 0.001).is_empty(),
            "too early"
        );
        assert!(told(5.0, 100.001, 100.002).is_empty(), "it is over");
        assert!(told(60.0, 99.99, 100.0).is_empty(), "too far off");
    }
    assert!(signed > 8, "{signed} of 20 with the sign");
}

/// The harvest of a year under a drought of the schedule: the loss of its chain at the strength of that year.
#[test]
fn a_drought_of_the_schedule_takes_the_harvest_of_its_land() {
    let spec = forced(Kind::Drought)
        .num("deficit", 0.5)
        .num("duration_years", 3.0);
    let w = world(3, &quiet(), vec![], vec![spec]);
    let calm = world(3, &quiet(), vec![], vec![]);
    let c = w
        .chain(&EventId::Forced {
            i: 0,
            kind: Kind::Drought,
        })
        .unwrap();
    let n = c
        .nodes
        .iter()
        .find(|n| n.kind == NodeKind::CropFailure)
        .expect("a failed harvest");
    assert!(
        (n.losses.crops - 0.6).abs() < 1e-12,
        "min(1.2 x 0.5, 0.95): {}",
        n.losses.crops
    );
    let points = [(c.lat, c.lon), (-c.lat, c.lon + 180.0)];
    let (t0, t1) = (101.0, 102.0);
    assert!(n.t_start < t0 && n.t_end > t1, "a year inside the node");
    let (with, without) = (
        w.year_shocks(&points, t0, t1).unwrap(),
        calm.year_shocks(&points, t0, t1).unwrap(),
    );
    let hand = 0.6 * we_core::math::exp(-3.0 * (101.5 - n.t_peak) / (n.t_end - n.t_peak));
    assert!(hand > 0.0 && hand <= 0.6);
    assert!(
        (with[0].crops - hand.max(without[0].crops)).abs() < 1e-9,
        "{:?} against {hand}",
        with[0]
    );
    assert_eq!(with[1], without[1], "nothing at the antipode");
    assert!(
        w.year_shocks(&points, 5.0, 5.0).is_err()
            && w.year_shocks(&[(91.0, 0.0)], 0.0, 1.0).is_err()
    );
}

#[test]
fn refugees_count_in_one_year_only() {
    let quake = forced(Kind::Earthquake)
        .at(20.0, 40.0)
        .num("mw", 9.0)
        .flag("offshore", true)
        .flag("thrust", true);
    let w = world(11, &planet(11), vec![], vec![quake]);
    let calm = world(11, &planet(11), vec![], vec![]);
    let c = w
        .chain(&EventId::Forced {
            i: 0,
            kind: Kind::Earthquake,
        })
        .unwrap();
    assert!(!c.stages.contains(&NodeKind::War));
    let n = c
        .nodes
        .iter()
        .find(|n| n.kind == NodeKind::Refugees)
        .expect("refugees");
    let at = [(n.lat, n.lon)];
    let arrival = n.t_start.floor();
    let mut left = 1.0;
    for k in 0..12 {
        let t0 = 100.0 + f64::from(k);
        let (a, b) = (
            w.year_shocks(&at, t0, t0 + 1.0).unwrap()[0],
            calm.year_shocks(&at, t0, t0 + 1.0).unwrap()[0],
        );
        // what this event alone drove out in the year
        let stay = (1.0 - a.displaced) / (1.0 - b.displaced);
        let want = if t0 == arrival {
            1.0 - n.losses.displaced
        } else {
            1.0
        };
        assert!(
            (stay - want).abs() < 1e-9,
            "year {t0}: {stay} against {want}"
        );
        left *= stay;
    }
    assert!((1.0 - left - n.losses.displaced).abs() < 1e-9);

    // the dead of a node that kills for years: the years together take its death share, no more
    let w = world(
        13,
        &planet(13),
        vec![],
        vec![ForcedEventSpec::new(Kind::ReactorAccident, 100.0)
            .at(0.0, 0.0)
            .with_scale(5)
            .num("severity", 1.0)],
    );
    let calm = world(13, &planet(13), vec![], vec![]);
    let c = w
        .chain(&EventId::Forced {
            i: 0,
            kind: Kind::ReactorAccident,
        })
        .unwrap();
    let (at, site) = (
        [(c.lat, c.lon)],
        QuerySite {
            coast_km: 500.0,
            elev_m: 100.0,
        },
    );
    let want: f64 = c
        .nodes
        .iter()
        .filter(|n| n.kind != NodeKind::Famine)
        .map(|n| 1.0 - field_at(&n.field, n.lat, n.lon, c.lat, c.lon, site, w.planet()).1)
        .product();
    let (mut a, mut b) = (1.0, 1.0);
    for k in 0..80 {
        let t0 = 100.0 + f64::from(k);
        a *= 1.0 - w.year_shocks(&at, t0, t0 + 1.0).unwrap()[0].deaths;
        b *= 1.0 - calm.year_shocks(&at, t0, t0 + 1.0).unwrap()[0].deaths;
    }
    assert!(
        want < 1.0 && (a / b - want).abs() < 1e-9,
        "{} against {want}",
        a / b
    );
}
