use super::*;

#[test]
pub(in super::super) fn locked_planets_tides() {
    let mut locked = 0;
    for k in 0..80u64 {
        let f = describe(259, k, &PlanetOverrides::default()).unwrap();
        let b = &f.body;
        if b.tidally_locked {
            locked += 1;
            assert!(b.tide_range_m <= b.static_tide_m * 1.0f64.min(3.0 * b.eccentricity) + 1e-6);
            assert!(b.moons.is_empty());
            assert!(b.solar_day_h.is_none());
        }
    }
    assert!(locked > 5, "{locked}");
}

#[test]
pub(in super::super) fn generated_moon_pairs_are_hill_stable() {
    let mut pairs = 0;
    for k in 0..200u64 {
        let b = describe(11, k, &PlanetOverrides::default()).unwrap().body;
        let r_km = b.radius_km;
        for w in b.moons.windows(2) {
            pairs += 1;
            let r_hill = math::powf((w[0].mass_ratio + w[1].mass_ratio) / 3.0, 1.0 / 3.0)
                * 0.5
                * (w[0].distance_km + w[1].distance_km);
            assert!(
                w[1].distance_km - w[0].distance_km
                    >= 0.999 * crate::consts::MOON_MIN_GAP_HILL * r_hill
            );
            assert!(w[0].distance_km > 1.05 * 2.44 * r_km);
        }
    }
    assert!(pairs > 5, "{pairs}");
}

#[test]
pub(in super::super) fn airless_locked_world() {
    let ov = PlanetOverrides {
        star_mass: Some(0.5),
        age_gyr: Some(5.0),
        a_au: Some(0.12),
        mass: Some(0.3),
        water_fraction: Some(0.0),
        n2_factor: Some(0.0),
        co2_factor: Some(0.0),
        moons: Some(vec![]),
        subdiv: Some(3),
        ..Default::default()
    };
    let p = generate(2, 0, &ov).unwrap();
    assert!(p.body.tidally_locked);
    assert!(p.atmosphere.pressure_bar < 1e-3);
    let s = p.card().surface;
    assert!(s.t_min_c < -150.0, "{}", s.t_min_c);
    assert!(s.t_max_c - s.t_min_c > 150.0);
    assert_eq!(p.validate(), vec![]);
}

#[test]
pub(in super::super) fn sea_level_conserves_volume() {
    let g = grid(4);
    let mut r = crate::rng::stream(8, 0, "sea-level-test");
    let h: Vec<f64> = (0..g.n).map(|_| r.range_f64(-5000.0, 3000.0)).collect();
    let area = 5.1e8;
    let vol = 1e9;
    let sl = apply_sea_level(&g, &h, area, vol);
    let level = sl.level.unwrap();
    let got: f64 = (0..g.n)
        .filter(|&i| sl.sea[i])
        .map(|i| g.frac[i] * area * (level - h[i]) / 1000.0)
        .sum();
    assert!((got / vol - 1.0).abs() <= 0.02, "{got}");
    for i in 0..g.n {
        if sl.sea[i] {
            assert!(sl.h[i] <= -1.0);
        }
    }
}

#[test]
pub(in super::super) fn unconnected_basins_keep_their_elevation() {
    // s03 7.3 fix: an isolated basin below the sea level is not lifted to +1 m
    let g = grid(3);
    let mut h = vec![500.0; g.n];
    let mut basin = None;
    for i in 0..g.n {
        if g.lat[i] < -30.0 {
            h[i] = -3000.0;
        }
    }
    for i in 0..g.n {
        if g.lat[i] > 60.0 && basin.is_none() {
            basin = Some(i);
            h[i] = -2500.0;
        }
    }
    let b = basin.unwrap();
    let sl = apply_sea_level(&g, &h, 5.1e8, 2e8);
    assert!(!sl.sea[b]);
    assert!(sl.h[b] < 0.0, "{}", sl.h[b]);
}

#[test]
pub(in super::super) fn steam_worlds_are_consistent() {
    let mut steam = 0;
    for k in 0..120u64 {
        let a = describe(365, k, &PlanetOverrides::default())
            .unwrap()
            .atmosphere;
        if a.water_state == WaterState::Steam {
            steam += 1;
            assert!(a.t_surface_k >= boiling_k(a.pressure_bar) - 0.5);
            assert!(a.partial(Gas::H2O) <= 1.001 * es_bar(a.t_surface_k));
        }
    }
    assert!(steam > 0);
}

#[test]
pub(in super::super) fn dry_planets_have_no_lakes_rivers_or_wetlands() {
    // s03 7.1: the Mars-like planet had 49 lakes in Python
    let m = generate(
        4,
        0,
        &PlanetOverrides {
            subdiv: Some(4),
            ..mars()
        },
    )
    .unwrap();
    assert_eq!(m.atmosphere.water_state, WaterState::None);
    assert!(m.lakes().is_empty());
    assert!(m.rivers().is_empty());
    assert!(!m.columns.wetland.as_slice().contains(&true));
    assert!(!m.columns.biome.as_slice().contains(&Biome::Lake));
    assert_eq!(
        m.columns.res[Resource::FreshWater.index()]
            .as_slice()
            .iter()
            .cloned()
            .fold(0.0, f64::max),
        0.0
    );
    let mut dry = 0;
    for k in 0..34u64 {
        let p = generate(
            21,
            k,
            &PlanetOverrides {
                subdiv: Some(2),
                ..Default::default()
            },
        )
        .unwrap();
        if !p.atmosphere.water_state.is_condensed() {
            dry += 1;
            assert!(p.lakes().is_empty() && p.rivers().is_empty());
        }
        assert_eq!(p.validate(), vec![], "planet {k}");
    }
    assert!(dry > 0);
}

// ------------------------------------------------------------------ 6.6 invariants

#[test]
pub(in super::super) fn describe_equals_generate_card() {
    let ov = PlanetOverrides {
        subdiv: Some(3),
        ..Default::default()
    };
    for k in 0..5u64 {
        let f = describe(42, k, &ov).unwrap();
        let p = generate(42, k, &ov).unwrap();
        let c = p.card();
        assert_eq!(f.star, c.star);
        assert_eq!(f.body, c.body);
        assert_eq!(f.interior, c.interior);
        assert_eq!(f.atmosphere, c.atmosphere);
        assert_eq!(f, p.far_card());
    }
}

#[test]
pub(in super::super) fn overrides_do_not_shift_other_draws() {
    let base = describe(5, 1, &PlanetOverrides::default()).unwrap();
    let m = describe(
        5,
        1,
        &PlanetOverrides {
            mass: Some(2.0),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(base.star, m.star);
    assert_eq!(base.body.a_au, m.body.a_au);
    assert_eq!(base.body.eccentricity, m.body.eccentricity);
    assert_eq!(base.body.cmf, m.body.cmf);
    assert_eq!(base.body.water_fraction, m.body.water_fraction);
    assert_eq!(base.body.obliquity_deg, m.body.obliquity_deg);
    let a = describe(
        5,
        1,
        &PlanetOverrides {
            a_au: Some(1.0),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(base.body.mass_earth, a.body.mass_earth);
    assert_eq!(base.body.eccentricity, a.body.eccentricity);
    let ecc = describe(
        5,
        1,
        &PlanetOverrides {
            eccentricity: Some(0.1),
            feh: Some(0.0),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(base.star.mass_sun, ecc.star.mass_sun);
    assert_eq!(base.star.age_gyr, ecc.star.age_gyr);
    // the plate count is drawn even when overridden: continents of the same plates stay put
    let g1 = generate(
        5,
        1,
        &PlanetOverrides {
            subdiv: Some(3),
            tectonics: Some(true),
            n_plates: Some(10),
            ..Default::default()
        },
    )
    .unwrap();
    let g2 = generate(
        5,
        1,
        &PlanetOverrides {
            subdiv: Some(3),
            tectonics: Some(true),
            n_plates: Some(10),
            o2_bar: Some(0.3),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(g1.columns.plate, g2.columns.plate);
}

#[test]
pub(in super::super) fn may_have_life_false_implies_no_life() {
    let mut no = 0;
    let mut alive = 0;
    // s03 6.6: scan 10 000 planets
    for k in 0..10_000u64 {
        let ov = PlanetOverrides::default();
        let may = may_have_life(77, k, &ov).unwrap();
        let a = describe(77, k, &ov).unwrap().atmosphere;
        if !may {
            no += 1;
            assert!(!a.life);
        }
        alive += usize::from(a.life);
        assert!(!a.life || a.water_state == WaterState::Liquid);
        assert!(!a.land_plants || a.photosynthesis);
        assert!(!a.photosynthesis || a.life);
    }
    assert!(no > 0 && alive > 0, "{no} {alive}");
}

// ------------------------------------------------------------------ [NEW] mechanics

#[test]
pub(in super::super) fn star_overrides_from_astro() {
    let ov = PlanetOverrides {
        star_luminosity: Some(0.5),
        star_radius: Some(0.8),
        star_teff: Some(5000.0),
        ..earth()
    };
    let f = describe(1, 0, &ov).unwrap();
    assert_eq!(f.star.luminosity_sun, 0.5);
    assert_eq!(f.star.radius_sun, 0.8);
    assert_eq!(f.star.teff_k, 5000.0);
    assert_eq!(f.star.spectral_class, SpectralClass::K);
    close!(f.star.hz_inner_au, math::sqrt(0.5 / 1.107));
    close!(
        f.body.flux_earth,
        0.5 / (1.0 * math::sqrt(1.0 - 0.0167 * 0.0167))
    );
    // only the luminosity: Teff follows from L and the model radius
    let g = describe(
        1,
        0,
        &PlanetOverrides {
            star_luminosity: Some(1.0),
            ..earth()
        },
    )
    .unwrap();
    close!(g.star.teff_k, 5772.0);
    let h = describe(
        1,
        0,
        &PlanetOverrides {
            star_luminosity: Some(4.0),
            star_teff: Some(5772.0),
            ..earth()
        },
    )
    .unwrap();
    close!(h.star.radius_sun, 2.0);
    // only the radius: Teff follows from L and R
    let r = describe(
        1,
        0,
        &PlanetOverrides {
            star_luminosity: Some(4.0),
            star_radius: Some(2.0),
            ..earth()
        },
    )
    .unwrap();
    close!(r.star.teff_k, 5772.0);
    // radius and Teff without L: L = R^2 (Teff/5772)^4 drives HZ, frost line and flux
    let rt = describe(
        1,
        0,
        &PlanetOverrides {
            star_radius: Some(2.0),
            star_teff: Some(5772.0),
            ..earth()
        },
    )
    .unwrap();
    close!(rt.star.luminosity_sun, 4.0);
    close!(rt.star.radius_sun, 2.0);
    close!(rt.star.teff_k, 5772.0);
    close!(rt.star.hz_inner_au, math::sqrt(4.0 / 1.107));
    close!(rt.star.frost_line_au, 2.7 * 2.0);
    close!(
        rt.body.flux_earth,
        4.0 / (1.0 * math::sqrt(1.0 - 0.0167 * 0.0167))
    );
    let rt2 = describe(
        1,
        0,
        &PlanetOverrides {
            star_radius: Some(0.5),
            star_teff: Some(2886.0),
            ..earth()
        },
    )
    .unwrap();
    close!(rt2.star.luminosity_sun, 0.25 * 0.0625);
    assert_eq!(rt2.star.spectral_class, SpectralClass::M);
}

#[test]
pub(in super::super) fn forced_tidal_lock() {
    let f = describe(
        1,
        0,
        &PlanetOverrides {
            tidally_locked: Some(true),
            ..earth()
        },
    )
    .unwrap();
    assert!(f.body.tidally_locked);
    close!(f.body.rotation_h, f.body.year_days * 24.0);
    assert!(f.body.solar_day_h.is_none());
    assert_eq!(f.body.obliquity_deg, 23.44); // overridden obliquity is kept
    let mut found = None;
    for k in 0..200 {
        let d = describe(259, k, &PlanetOverrides::default()).unwrap();
        if d.body.tidally_locked {
            found = Some(k);
            break;
        }
    }
    let k = found.expect("some planet locks");
    let free = describe(
        259,
        k,
        &PlanetOverrides {
            tidally_locked: Some(false),
            ..Default::default()
        },
    )
    .unwrap();
    assert!(!free.body.tidally_locked);
}

#[test]
pub(in super::super) fn monthly_climatology() {
    let p = generate(
        1,
        0,
        &PlanetOverrides {
            eccentricity: Some(0.0),
            subdiv: Some(4),
            ..earth()
        },
    )
    .unwrap();
    let c = &p.columns;
    let mut checked = 0;
    for i in 0..p.n_cells() as u32 {
        let id = CellId(i);
        let share: f64 = c.precip_share[id].iter().sum();
        assert!((share - 1.0).abs() < 1e-3);
        let m = c.t_month_c[id];
        let mean = m.iter().sum::<f64>() / 12.0;
        let floor_hit = m.iter().any(|&t| t <= 30.0 - 273.15 + 0.01);
        if !floor_hit && !c.sea[id] {
            assert!(
                (mean - c.t_mean_c[id]).abs() < 0.05,
                "cell {i}: {mean} vs {}",
                c.t_mean_c[id]
            );
            checked += 1;
        }
        // poleward of the tropics the warmest month is no warmer than the warmer solstice
        if p.grid().lat[i as usize].abs() > 30.0 {
            let warm = m.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
            assert!(warm <= c.t_north_summer_c[id].max(c.t_south_summer_c[id]) + 0.05);
        }
    }
    assert!(checked > 100);
    // northern months 5..7 warmer than 9..11 at 50 N on land
    let i = p.nearest(50.0, 10.0);
    let m = c.t_month_c[CellId(i)];
    assert!(m[2] > m[8], "{m:?}");
    // eccentricity shifts the seasons' insolation but keeps the mean
    let f = climate::distance_factors(0.1);
    close!(f.iter().sum::<f64>() / 12.0, 1.0, 1e-12);
    assert!(f[9] > f[3]);
}

#[test]
pub(in super::super) fn productivity_soil_and_gradient() {
    let p = earth_planet();
    let c = &p.columns;
    let mut max_npp = 0.0f64;
    for i in 0..p.n_cells() as u32 {
        let id = CellId(i);
        if c.sea[id] || c.ice[id] || c.lake[id] >= 0 {
            assert_eq!(c.npp_g_m2_y[id], 0.0);
        }
        if c.ice[id] && !c.sea[id] {
            assert_eq!(c.soil_texture[id], SoilTexture::Ice);
        }
        if c.wetland[id] {
            assert_eq!(c.soil_texture[id], SoilTexture::Peat);
        }
        assert!(c.soil_depth_m[id] >= 0.0);
        max_npp = max_npp.max(c.npp_g_m2_y[id]);
    }
    assert!(max_npp > 1000.0 && max_npp <= 3000.0, "{max_npp}");
    close!(
        surface::npp_miami(30.0, 5000.0),
        3000.0 / (1.0 + math::exp(1.315 - 0.119 * 30.0))
    );
    assert_eq!(surface::npp_miami(10.0, 0.0), 0.0);
    // gradient: open ocean far from coasts is nearly flat at 10 km
    let sea_cell = (0..p.n_cells() as u32)
        .find(|&i| c.sea[CellId(i)] && p.neighbors(i).iter().all(|&j| c.sea[CellId(j)]))
        .unwrap();
    let x = p.grid().xyz[sea_cell as usize];
    let (la, lo) = xyz_to_latlon(x);
    let gr = p.gradient(la, lo, 10.0).unwrap();
    assert!(gr.slope_deg >= 0.0 && gr.slope_deg < 5.0, "{gr:?}");
    if let Some(a) = gr.aspect_deg {
        assert!((0.0..360.0).contains(&a));
    }
    assert!(p.gradient(la, lo, 0.0).is_err());
    assert!(p.has_hydrothermal_vents());
    assert_eq!(p.snapshot_age_gyr(), 4.57);
}

#[test]
pub(in super::super) fn closed_basins_below_sea_level_are_endorheic() {
    let mut below = 0;
    for p in earth_planets() {
        let c = &p.columns;
        for i in 0..p.n_cells() {
            let id = CellId(i as u32);
            if !c.sea[id] && c.lake[id] < 0 && c.elev_m[id] <= 0.0 {
                below += 1;
                assert!(p.drains_inland(i));
            }
        }
    }
    // informative: below-sea-level dry land is rare but allowed
    assert!(below < 1000);
}

#[test]
pub(in super::super) fn life_does_not_outlive_its_ocean() {
    // s03 7.2: an anoxic biosphere whose methane boils the ocean is reset
    for k in 0..400u64 {
        let a = describe(91, k, &PlanetOverrides::default())
            .unwrap()
            .atmosphere;
        if a.life {
            assert_eq!(a.water_state, WaterState::Liquid);
        }
    }
}

#[test]
pub(in super::super) fn domains_are_unique_and_namespaced() {
    assert!(we_core::rng::assert_unique_domains(&[DOMAINS, we_core::DOMAINS]).is_ok());
    assert!(DOMAINS.iter().all(|d| d.0.starts_with("planet.")));
}

#[test]
pub(in super::super) fn planet_is_send_and_sync() {
    fn check<T: Send + Sync>() {}
    check::<Planet>();
    check::<Grid>();
}

#[test]
pub(in super::super) fn water_world_and_sampling_on_random_planets() {
    let ww = generate(
        3,
        0,
        &PlanetOverrides {
            water_fraction: Some(0.05),
            subdiv: Some(3),
            ..earth()
        },
    )
    .unwrap();
    assert!(ww.card().surface.sea_fraction > 0.99);
    assert_eq!(ww.validate(), vec![]);
    for k in 0..8u64 {
        let p = generate(
            31,
            k,
            &PlanetOverrides {
                subdiv: Some(3),
                ..Default::default()
            },
        )
        .unwrap();
        let mut r = crate::rng::stream(31, k, "sweep-sample");
        for _ in 0..200 {
            let x = unit(r.normal(), r.normal(), r.normal());
            let (la, lo) = xyz_to_latlon(x);
            let s = p.sample(la, lo);
            assert!(s.elev_m.is_finite() && s.t_mean_c.is_finite() && s.precip_mm.is_finite());
            assert!(s.owner < p.n_cells() as u32);
            assert!(we_core::canon::to_canon_bytes(&s).is_ok());
        }
        let patch = p.refine(-20.0, 140.0, RefineLevel::Region, 9).unwrap();
        assert_eq!(patch.samples.len(), 9);
        assert!(patch.owners.windows(2).all(|w| w[0] < w[1]));
    }
}
