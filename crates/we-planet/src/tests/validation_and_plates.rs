//! Tests of planet validation, override ranges, cloning, seasons, biome tables, plate motion, volcanoes and the column list.

use super::*;

#[test]
#[ignore = "sweep: cargo test -p we-planet sweep -- --ignored --nocapture"]
pub(super) fn sweep_random_planets_validate() {
    let mut bad = 0;
    for seed in 0..10u64 {
        for k in 0..40u64 {
            let sub = if k % 2 == 0 { 2 } else { 3 };
            let p = generate(
                1000 + seed,
                k,
                &PlanetOverrides {
                    subdiv: Some(sub),
                    ..Default::default()
                },
            )
            .unwrap();
            let v = p.validate();
            if !v.is_empty() {
                bad += 1;
                println!(
                    "seed {} id {k} sub {sub} {:?} {:?}",
                    1000 + seed,
                    p.atmosphere.water_state,
                    v
                );
            }
            assert!(p.to_full_bytes().unwrap().len() > 100);
        }
    }
    assert_eq!(bad, 0);
}

/// s03 8.12: the debug-build check at the end of `generate` rejects an inconsistent planet.
#[test]
#[cfg(all(debug_assertions, feature = "debug-validate"))]
pub(super) fn debug_validate_rejects_broken_planet() {
    let p = generate(7, 3, &PlanetOverrides::earth_at(3)).unwrap();
    crate::planet::debug_validate(&p); // a generated planet passes
    let mut d = p.into_data();
    d.body.gravity_ms2 *= 1.5; // breaks rule 1
    let broken = Planet::from_data(d).unwrap();
    assert!(broken
        .validate()
        .contains(&crate::validate::Violation::Gravity));
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        crate::planet::debug_validate(&broken)
    }));
    assert!(r.is_err());
}

// ------------------------------------------------------------------ review regressions (pass 3)

/// Corners of the accepted override ranges must generate in a debug build: the debug check of
/// s03 8.12 asserts generator invariants only, not the plausibility window of rule 2.
#[test]
pub(super) fn override_range_corners_generate() {
    // no explicit moons: a moon that cannot exist at a corner (e = 0.95 shrinks the Hill sphere)
    // is a legitimate error (s03 7.7), not what this test is about
    let e = PlanetOverrides {
        moons: Some(vec![]),
        ..PlanetOverrides::earth_at(3)
    };
    let corners: Vec<PlanetOverrides> = vec![
        PlanetOverrides {
            mass: Some(0.01),
            ..e.clone()
        },
        PlanetOverrides {
            mass: Some(20.0),
            cmf: Some(0.9),
            ..e.clone()
        },
        PlanetOverrides {
            mass: Some(20.0),
            cmf: Some(0.01),
            water_fraction: Some(0.5),
            ..e.clone()
        },
        PlanetOverrides {
            water_fraction: Some(0.5),
            cmf: Some(0.07),
            ..e.clone()
        },
        PlanetOverrides {
            water_fraction: Some(0.46),
            cmf: Some(0.07),
            ..e.clone()
        },
        PlanetOverrides {
            water_fraction: Some(0.0),
            ..e.clone()
        },
        PlanetOverrides {
            cmf: Some(0.01),
            mass: Some(0.01),
            ..e.clone()
        },
        PlanetOverrides {
            eccentricity: Some(0.95),
            ..e.clone()
        },
        PlanetOverrides {
            obliquity: Some(180.0),
            ..e.clone()
        },
        PlanetOverrides {
            obliquity: Some(90.0),
            ..e.clone()
        },
        PlanetOverrides {
            rotation_h: Some(1.0),
            ..e.clone()
        },
        PlanetOverrides {
            rotation_h: Some(1e5),
            ..e.clone()
        },
        PlanetOverrides {
            a_au: Some(0.01),
            ..e.clone()
        },
        PlanetOverrides {
            a_au: Some(100.0),
            ..e.clone()
        },
        PlanetOverrides {
            star_mass: Some(0.08),
            ..e.clone()
        },
        PlanetOverrides {
            star_mass: Some(8.0),
            ..e.clone()
        },
        PlanetOverrides {
            age_gyr: Some(0.01),
            ..e.clone()
        },
        PlanetOverrides {
            age_gyr: Some(14.0),
            ..e.clone()
        },
        PlanetOverrides {
            o2_bar: Some(10.0),
            ..e.clone()
        },
        PlanetOverrides {
            n2_factor: Some(1000.0),
            co2_factor: Some(1000.0),
            ..e.clone()
        },
        PlanetOverrides {
            n2_factor: Some(0.0),
            co2_factor: Some(0.0),
            ..e.clone()
        },
        PlanetOverrides {
            continental_fraction: Some(0.0),
            ..e.clone()
        },
        PlanetOverrides {
            continental_fraction: Some(1.0),
            ..e.clone()
        },
        PlanetOverrides {
            rad_factor: Some(100.0),
            ..e.clone()
        },
        PlanetOverrides {
            rad_factor: Some(0.0),
            ..e.clone()
        },
        PlanetOverrides {
            star_luminosity: Some(1e-6),
            ..e.clone()
        },
        PlanetOverrides {
            star_luminosity: Some(1e7),
            ..e.clone()
        },
        PlanetOverrides {
            star_teff: Some(500.0),
            ..e.clone()
        },
        PlanetOverrides {
            star_teff: Some(1e5),
            star_radius: Some(2000.0),
            ..e.clone()
        },
        PlanetOverrides {
            feh: Some(-2.0),
            ..e.clone()
        },
        PlanetOverrides {
            feh: Some(1.0),
            ..e.clone()
        },
    ];
    let mut density_flagged = 0;
    for (k, ov) in corners.iter().enumerate() {
        let p = generate(5, k as u64, ov).unwrap_or_else(|err| panic!("corner {k}: {err}"));
        let bad = p.validate();
        assert!(
            bad.iter().all(crate::validate::Violation::is_plausibility),
            "corner {k}: {bad:?}"
        );
        density_flagged += usize::from(!bad.is_empty());
    }
    assert!(
        density_flagged >= 2,
        "mass 0.01 and mass 20 / cmf 0.9 lie outside the density window"
    );
}

/// A clone carries the channel law of its own year: `sample` on the clone equals `sample` on the
/// original for a planet whose year is not 365.25 days.
#[test]
pub(super) fn clone_keeps_channel_law_of_its_year() {
    let p = generate(
        9,
        0,
        &PlanetOverrides {
            subdiv: Some(3),
            ..Default::default()
        },
    )
    .unwrap();
    assert!(
        (p.body.year_days - 365.25).abs() > 1.0,
        "test needs a non-Earth year: {}",
        p.body.year_days
    );
    let q = p.clone();
    assert_eq!(q.channel_law(), p.channel_law());
    assert_eq!(q.channel_law(), ChannelLaw::for_year(p.body.year_days));
    assert_ne!(q.channel_law(), ChannelLaw::earth());
    assert_eq!(q.bankfull_width_m(818.8), p.bankfull_width_m(818.8));
    let g = p.grid();
    let mut river_samples = 0;
    for r in p.rivers() {
        for &a in r.course.iter().step_by(2) {
            let x = g.xyz[a as usize];
            let (la, lo) = xyz_to_latlon(x);
            let s = p.sample(la, lo);
            assert_eq!(q.sample(la, lo), s);
            river_samples += usize::from(s.river);
        }
    }
    let mut r = crate::rng::stream(9, 1, "clone-test");
    for _ in 0..300 {
        let x = unit(r.normal(), r.normal(), r.normal());
        let (la, lo) = xyz_to_latlon(x);
        assert_eq!(q.sample(la, lo), p.sample(la, lo));
    }
    assert!(river_samples > 0 || p.rivers().is_empty());
}

/// s03 8.5 with eccentricity: the twelve months average to the annual mean, land ice has no month
/// at or above 5 C, and the planet validates.
#[test]
pub(super) fn monthly_climatology_with_eccentricity() {
    for (e, s) in [(0.0167, 4u8), (0.1, 4), (0.3, 3), (0.6, 3)] {
        let p = generate(
            1,
            0,
            &PlanetOverrides {
                eccentricity: Some(e),
                subdiv: Some(s),
                moons: Some(vec![]),
                ..earth()
            },
        )
        .unwrap();
        assert!(p.validate().is_empty(), "e {e}: {:?}", p.validate());
        let c = &p.columns;
        let mut checked = 0;
        let mut worst: f64 = 0.0;
        for i in 0..p.n_cells() as u32 {
            let id = CellId(i);
            let m = c.t_month_c[id];
            if !c.sea[id] {
                let mean = m.iter().sum::<f64>() / 12.0;
                worst = worst.max((mean - c.t_mean_c[id]).abs());
                checked += 1;
                if c.ice[id] {
                    assert!(
                        m.iter().all(|&t| t < 5.01),
                        "e {e}: glacier cell {i} has a warm month {m:?}"
                    );
                    assert!(c.t_north_summer_c[id].max(c.t_south_summer_c[id]) < 5.01);
                }
            }
        }
        assert!(checked > 50);
        assert!(
            worst < 0.01,
            "e {e}: monthly mean differs from t_mean by {worst}"
        );
        // perihelion in the southern summer: at 45 S the southern summer month is warmer with e
        if e >= 0.1 {
            let base = generate(
                1,
                0,
                &PlanetOverrides {
                    eccentricity: Some(0.0),
                    subdiv: Some(s),
                    moons: Some(vec![]),
                    ..earth()
                },
            )
            .unwrap();
            let i = CellId(p.nearest(-45.0, 140.0));
            let hot = |pl: &Planet| {
                pl.columns.t_month_c[i]
                    .iter()
                    .copied()
                    .fold(f64::NEG_INFINITY, f64::max)
            };
            assert!(hot(&p) > hot(&base), "e {e}: {} vs {}", hot(&p), hot(&base));
        }
    }
}

/// Obliquity x and 180 - x are the same insolation geometry (retrograde spin): identical columns.
#[test]
pub(super) fn obliquity_above_ninety_mirrors_below() {
    for (lo, hi) in [(30.0, 150.0), (0.0, 180.0), (60.0, 120.0), (3.0, 177.0)] {
        let a = generate(
            2,
            0,
            &PlanetOverrides {
                obliquity: Some(lo),
                subdiv: Some(3),
                ..earth()
            },
        )
        .unwrap();
        let b = generate(
            2,
            0,
            &PlanetOverrides {
                obliquity: Some(hi),
                subdiv: Some(3),
                ..earth()
            },
        )
        .unwrap();
        assert_eq!(a.columns, b.columns, "obliquity {lo} vs {hi}");
        assert_eq!(a.rivers(), b.rivers());
        assert_eq!(a.lakes(), b.lakes());
    }
    assert_eq!(climate::effective_obliquity_deg(120.0), 60.0);
    assert_eq!(climate::effective_obliquity_deg(90.0), 90.0);
    // the equator still gets sunlight at a 120-degree tilt
    let eps = math::to_rad(climate::effective_obliquity_deg(120.0));
    assert!(climate::daily_insolation(0.0, eps) > 0.5);
}

/// Random override sets drawn over the whole accepted ranges always generate in a debug build
/// (s03 8.12 debug check) and only ever violate plausibility rules. Some of them must violate one:
/// otherwise the draws never leave the plausible region and the second claim checks nothing.
#[test]
pub(super) fn random_overrides_over_accepted_ranges_generate() {
    let mut r = crate::rng::stream(2024, 0, "override-fuzz");
    let mut flagged = 0;
    for k in 0..240u64 {
        let mut ov = PlanetOverrides {
            subdiv: Some(2),
            moons: Some(vec![]),
            ..Default::default()
        };
        for &(key, lo, hi) in crate::overrides::RANGES {
            if r.unit() < 0.5 {
                continue;
            }
            let x = r.unit();
            let v = if lo > 0.0 && hi / lo > 1e3 {
                lo * math::powf(hi / lo, x)
            } else {
                lo + x * (hi - lo)
            };
            let v = v.clamp(lo, hi);
            match key {
                "star_mass" => ov.star_mass = Some(v),
                "companion_mass" => ov.companion_mass = Some(v),
                "age_gyr" => ov.age_gyr = Some(v),
                "feh" => ov.feh = Some(v),
                "a_au" => ov.a_au = Some(v),
                "eccentricity" => ov.eccentricity = Some(v),
                "mass" => ov.mass = Some(v),
                "cmf" => ov.cmf = Some(v),
                "water_fraction" => ov.water_fraction = Some(v),
                "rotation_h" => ov.rotation_h = Some(v),
                "obliquity" => ov.obliquity = Some(v),
                "perihelion_deg" => ov.perihelion_deg = Some(v),
                "o2_bar" => ov.o2_bar = Some(v),
                "n2_factor" => ov.n2_factor = Some(v),
                "co2_factor" => ov.co2_factor = Some(v),
                "continental_fraction" => ov.continental_fraction = Some(v),
                "rad_factor" => ov.rad_factor = Some(v),
                "neighbour_life_gyr" => ov.neighbour_life_gyr = Some(v),
                "star_luminosity" => ov.star_luminosity = Some(v),
                "star_radius" => ov.star_radius = Some(v),
                "star_teff" => ov.star_teff = Some(v),
                other => panic!("unknown range key {other}"),
            }
        }
        let p = generate(31, k, &ov).unwrap_or_else(|e| panic!("planet {k} {ov:?}: {e}"));
        let bad = p.validate();
        assert!(
            bad.iter().all(crate::validate::Violation::is_plausibility),
            "planet {k} {ov:?}: {bad:?}"
        );
        flagged += usize::from(!bad.is_empty());
    }
    assert!(
        flagged > 0,
        "no random override set left the density window: the plausibility check is vacuous"
    );
}

/// s03 8.4: biomes and resources read the embedded tables (same numbers as the s03 text).
#[test]
pub(super) fn biome_thresholds_come_from_the_table() {
    let b = crate::tables::biomes();
    assert_eq!(
        classify_biome(
            25.0,
            b.tropical_rainforest_p_min_mm,
            true,
            false,
            false,
            false,
            false,
            0.0
        ),
        Biome::TropicalRainforest
    );
    assert_eq!(
        classify_biome(
            25.0,
            b.tropical_rainforest_p_min_mm - 1.0,
            true,
            false,
            false,
            false,
            false,
            0.0
        ),
        Biome::TropicalSeasonalForest
    );
    assert_eq!(
        classify_biome(
            b.tundra_t_max_c - 0.1,
            800.0,
            true,
            false,
            false,
            false,
            false,
            0.0
        ),
        Biome::Tundra
    );
    assert_eq!(
        classify_biome(
            0.0,
            800.0,
            true,
            false,
            false,
            false,
            false,
            b.alpine_elev_m + 1.0
        ),
        Biome::Alpine
    );
    assert_eq!(
        classify_biome(10.0, 100.0, true, false, false, false, false, 0.0),
        Biome::Desert
    );
}

// ---- [NEW] plate Euler vectors and the volcano list (we-cosmos request 8) ----

pub(super) fn tect_planet(seed: u64, plates: Option<u32>) -> Planet {
    generate(
        seed,
        3,
        &PlanetOverrides {
            subdiv: Some(3),
            tectonics: Some(true),
            n_plates: plates,
            ..Default::default()
        },
    )
    .unwrap()
}

#[test]
pub(super) fn plate_euler_is_the_relief_models_pole() {
    for (seed, plates) in [(5u64, None), (11, Some(4)), (23, Some(17))] {
        let ov = PlanetOverrides {
            subdiv: Some(3),
            tectonics: Some(true),
            n_plates: plates,
            ..Default::default()
        };
        let p = generate(seed, 3, &ov).unwrap();
        // the relief stage exactly as generate runs it
        let (star, body, inner, _) = crate::planet::physics(seed, 3, &ov).unwrap();
        let g = grid(3);
        let noise = Noise::new(&mut crate::rng::stream(
            seed,
            3,
            crate::rng::names::RELIEF_NOISE,
        ));
        let rel = make_relief(
            &g,
            &mut crate::rng::stream(seed, 3, crate::rng::names::RELIEF),
            &noise,
            &body,
            &inner,
            &star,
            if p.atmosphere.water_state == WaterState::Liquid {
                p.atmosphere.surface_water_km3 / p.body.area_km2 * 1000.0
            } else {
                0.0
            },
            &ov,
        );
        assert_eq!(rel.plate, p.columns.plate.as_slice());
        assert_eq!(rel.poles.len(), p.n_plates as usize);
        let s = math::to_rad(PLATE_POLE_DEG_MYR) / 1.0e6;
        for (k, w) in rel.poles.iter().enumerate() {
            let e = p.plate_euler(k as u32).unwrap();
            for a in 0..3 {
                close!(e[a], w[a] * s, 1e-12);
            }
            // 1..10 model units: 0.12..1.2 deg/Myr
            let deg_myr = math::to_deg(math::sqrt(dot(e, e))) * 1.0e6;
            assert!((0.12 - 1e-9..=1.2 + 1e-9).contains(&deg_myr), "{deg_myr}");
        }
        assert_eq!(p.plate_euler(p.n_plates), None);
    }
}

#[test]
pub(super) fn plate_euler_reproduces_the_boundary_column() {
    // Transform / convergent / divergent class of every boundary cell from the exposed poles.
    #[derive(PartialEq, Debug, Clone, Copy)]
    enum Class {
        Transform,
        Converge,
        Diverge,
    }
    let class = |b: Boundary| match b {
        Boundary::None => None,
        Boundary::Transform => Some(Class::Transform),
        Boundary::Collision | Boundary::IslandArc | Boundary::Subduction => Some(Class::Converge),
        Boundary::Ridge | Boundary::Rift => Some(Class::Diverge),
    };
    for seed in [5u64, 6, 7] {
        let p = tect_planet(seed, None);
        let g = p.grid();
        let plate = p.columns.plate.as_slice();
        let vel: Vec<[f64; 3]> = (0..g.n)
            .map(|i| crate::grid::cross(p.plate_euler(plate[i]).unwrap(), g.xyz[i]))
            .collect();
        let mut checked = 0;
        for i in 0..g.n {
            let mut best: Option<(f64, Class)> = None;
            for &jj in &g.nbr[i] {
                let j = jj as usize;
                if plate[j] == plate[i] {
                    continue;
                }
                let d = [
                    g.xyz[j][0] - g.xyz[i][0],
                    g.xyz[j][1] - g.xyz[i][1],
                    g.xyz[j][2] - g.xyz[i][2],
                ];
                let rv = [
                    vel[i][0] - vel[j][0],
                    vel[i][1] - vel[j][1],
                    vel[i][2] - vel[j][2],
                ];
                let c = dot(rv, d) / math::sqrt(dot(d, d));
                let sp = math::sqrt(dot(rv, rv));
                if best.is_some_and(|(b, _)| c.abs() <= b.abs()) {
                    continue;
                }
                let k = if c.abs() / sp < 0.3 {
                    Class::Transform
                } else if c > 0.0 {
                    Class::Converge
                } else {
                    Class::Diverge
                };
                best = Some((c, k));
            }
            // the column copies the kind of the nearest boundary cell inland; compare the cells on it
            assert_eq!(
                best.is_some(),
                p.columns.boundary_dist.as_slice()[i] == 0,
                "seed {seed} cell {i}"
            );
            if best.is_some() {
                assert_eq!(
                    best.map(|b| b.1),
                    class(p.columns.boundary.as_slice()[i]),
                    "seed {seed} cell {i}"
                );
                checked += 1;
            }
        }
        assert!(checked > 0);
    }
}

#[test]
pub(super) fn plate_euler_without_tectonics_and_after_reload() {
    let p = generate(
        5,
        3,
        &PlanetOverrides {
            subdiv: Some(3),
            tectonics: Some(false),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(p.n_plates, 0);
    assert!(p.plate_eulers().is_empty());
    assert_eq!(p.plate_euler(0), None);
    let t = tect_planet(9, Some(8));
    assert_eq!(t.plate_eulers().len(), 8);
    let back = Planet::from_full_bytes(&t.to_full_bytes().unwrap()).unwrap();
    assert_eq!(back.plate_eulers(), t.plate_eulers());
    assert_eq!(t.clone().plate_eulers(), t.plate_eulers());
    // distinct plates move differently
    assert_ne!(t.plate_euler(0), t.plate_euler(1));
}

#[test]
pub(super) fn volcano_list_follows_the_column() {
    let mut seen = 0;
    for seed in 1..=6u64 {
        let p = tect_planet(seed, None);
        let col = p.columns.volcano.as_slice();
        let list = p.volcanoes();
        let want = col.iter().filter(|&&v| v >= VOLCANO_LISTED).count();
        assert_eq!(list.len(), want);
        for w in list.windows(2) {
            assert!(
                w[0].strength > w[1].strength
                    || (w[0].strength == w[1].strength && w[0].cell < w[1].cell)
            );
        }
        for v in &list {
            assert_eq!(v.strength, col[v.cell as usize]);
            assert_eq!(
                v.kind == VolcanoKind::Caldera,
                v.strength >= VOLCANO_CALDERA
            );
            assert_eq!(p.cell(v.cell).unwrap().volcano, v.strength);
        }
        // every hotspot centre (column 1.0) is a caldera at the head of the list
        if col.iter().any(|&v| v >= 1.0) {
            assert_eq!(list[0].kind, VolcanoKind::Caldera);
        }
        seen += list.len();
    }
    assert!(seen > 0, "no volcano listed on six planets");
}

/// requests/we-planet.md item 6: ARCHITECTURE.md section 3.1 lists every field of `Columns`, and nothing else,
/// so the column list cannot drift from the struct.
#[test]
pub(super) fn architecture_lists_every_column() {
    const ARCH: &str = include_str!("../../../../ARCHITECTURE.md");
    let start = ARCH
        .find("### 3.1 `we-planet` cell columns")
        .expect("ARCHITECTURE.md section 3.1 exists");
    let rest = &ARCH[start..];
    // 3.1 ends at the next heading of any level, so the names in 3.2 are not read as columns
    let section = &rest[..rest.find("\n##").expect("a heading follows 3.1")];
    let list = section
        .split("Full field list:")
        .nth(1)
        .expect("section 3.1 has a full field list");
    let listed: Vec<&str> = list
        .split('`')
        .skip(1)
        .step_by(2)
        .filter(|w| *w != "Resource")
        .collect();
    let value = serde_json::to_value(&earth_planet().data().columns).unwrap();
    let mut fields: Vec<&str> = value
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    let mut sorted = listed.clone();
    sorted.sort_unstable();
    fields.sort_unstable();
    assert_eq!(
        sorted, fields,
        "ARCHITECTURE.md 3.1 full field list vs we_planet::Columns"
    );
}
