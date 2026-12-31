//! Tests of point samples and refined patches on rivers, coasts and lakes, and of planets without warm land ice or boiling water.

use super::*;

#[test]
pub(super) fn sampling_cell_centres_and_random_points() {
    let p = earth_planet();
    let g = p.grid().clone();
    let c = &p.columns;
    for i in (0..g.n).step_by(37) {
        let (la, lo) = xyz_to_latlon(g.xyz[i]);
        let s = p.sample_xyz(g.xyz[i], la, lo);
        assert_eq!(s.owner, i as u32);
        assert_eq!(s.land, !c.sea[CellId(i as u32)]);
        if c.lake[CellId(i as u32)] < 0 && !s.river {
            assert!(
                (s.elev_m - c.elev_m[CellId(i as u32)]).abs() <= 0.06,
                "cell {i}: {} vs {}",
                s.elev_m,
                c.elev_m[CellId(i as u32)]
            );
        }
    }
    let mut r = crate::rng::stream(99, 0, "sample-test");
    let mut pts = Vec::new();
    for _ in 0..1500 {
        let x = unit(r.normal(), r.normal(), r.normal());
        let (la, lo) = xyz_to_latlon(x);
        let s = p.sample(la, lo);
        let raw = p.nearest(la, lo);
        assert!(s.owner == raw || g.is_neighbor(raw, s.owner));
        assert_eq!(s.land, !c.sea[CellId(s.owner)]);
        if s.water.is_none() {
            let (cs, _) = corners_of(p, latlon_to_xyz(la, lo));
            let basin = cs
                .iter()
                .any(|&k| !c.sea[CellId(k)] && c.elev_m[CellId(k)] <= 0.0);
            assert!(s.elev_m > 0.0 || basin, "dry point below sea level: {s:?}");
        }
        if s.water == Some(WaterBody::Sea) {
            assert!(s.elev_m < 0.0);
        }
        pts.push(((la, lo), s));
    }
    // order independence: a fresh planet queried in reverse order gives the same samples
    let q = earth_planet().clone();
    for ((la, lo), s) in pts.iter().rev() {
        assert_eq!(&q.sample(*la, *lo), s);
    }
}

#[test]
pub(super) fn same_point_same_elevation_at_every_level() {
    let p = earth_planet();
    let s = p.sample(10.0, 20.0);
    for level in RefineLevel::ALL {
        let patch = p.refine(10.0, 20.0, level, 3).unwrap();
        let mid = &patch.samples[1][1].s;
        assert!((mid.elev_m - s.elev_m).abs() < 0.011, "{level:?}");
        assert_eq!(mid.owner, s.owner);
    }
    let street = p.refine(10.0, 20.0, RefineLevel::Street, 5).unwrap();
    assert_eq!(street.spacing_km, 0.01);
    assert!((street.size_km - 0.04).abs() < 1e-12);
    assert!(p.refine(10.0, 20.0, RefineLevel::City, 4).is_err());
    assert!(p.refine(10.0, 20.0, RefineLevel::City, 131).is_err());
    assert!(p.refine(f64::NAN, 20.0, RefineLevel::City, 3).is_err());
}

#[test]
pub(super) fn river_cells_sample_as_rivers() {
    let p = earth_planet();
    let g = p.grid();
    let mut checked = 0;
    for r in p.rivers().iter().take(40) {
        for &cell in &r.course {
            let x = g.xyz[cell as usize];
            let (la, lo) = xyz_to_latlon(x);
            let s = p.sample_xyz(x, la, lo);
            assert!(s.river, "river {} cell {cell} not a river: {s:?}", r.id);
            assert_eq!(s.river_id, r.id as i32);
            let w = p.bankfull_width_m(p.columns.flow_km3y[CellId(s.river_edge_cell(p))]);
            assert!(w > 0.0);
            checked += 1;
        }
    }
    assert!(checked > 10);
}

impl Sample {
    /// Test helper: the edge cell of the river this sample is on (its own cell when on a course).
    pub(super) fn river_edge_cell(&self, p: &Planet) -> u32 {
        let id = self.river_id;
        let near = p.rivers()[id as usize]
            .course
            .iter()
            .copied()
            .min_by(|&a, &b| {
                let pa = p.grid().xyz[a as usize];
                let pb = p.grid().xyz[b as usize];
                let x = latlon_to_xyz(self.lat, self.lon);
                dot(pb, x).total_cmp(&dot(pa, x))
            });
        near.unwrap_or(0)
    }
}

#[test]
pub(super) fn sampled_river_width_is_bankfull_width_of_own_flow() {
    let p = earth_planet();
    let g = p.grid();
    let r = &p.rivers()[0];
    let cell = r.course[r.course.len() / 2];
    let x = g.xyz[cell as usize];
    let (la, lo) = xyz_to_latlon(x);
    let s = p.sample_xyz(x, la, lo);
    let want = we_core::math::round_to(p.bankfull_width_m(p.columns.flow_km3y[CellId(cell)]), 1);
    assert_eq!(s.river_width_m, want);
}

#[test]
pub(super) fn rivers_do_not_climb_along_polylines() {
    let p = earth_planet();
    let mut used = 0;
    let mut climbing = 0;
    for r in p.rivers().iter().take(60) {
        for &a in &r.course {
            if p.columns.next[CellId(a)] < 0 {
                continue;
            }
            used += 1;
            let poly = p.river_polyline(a);
            let mut prev: Option<f64> = None;
            let mut rises = false;
            for pt in poly.iter().step_by(8) {
                let x = [pt[0], pt[1], pt[2]];
                let (la, lo) = xyz_to_latlon(x);
                let z = p.sample_xyz(x, la, lo).elev_m;
                if let Some(pz) = prev {
                    if z > pz + 0.5 {
                        rises = true;
                    }
                }
                prev = Some(z);
            }
            climbing += usize::from(rises);
        }
    }
    assert!(used > 30);
    assert!(
        climbing <= 1usize.max(used / 30),
        "{climbing} of {used} edges climb"
    );
}

pub(super) fn bisect_pair(
    p: &Planet,
    mut a: [f64; 3],
    mut b: [f64; 3],
    f: &dyn Fn(&Sample) -> bool,
) -> (Sample, Sample) {
    let s = |x: [f64; 3]| {
        let (la, lo) = xyz_to_latlon(x);
        p.sample_xyz(x, la, lo)
    };
    let fa = f(&s(a));
    for _ in 0..40 {
        let m = unit(a[0] + b[0], a[1] + b[1], a[2] + b[2]);
        if f(&s(m)) == fa {
            a = m;
        } else {
            b = m;
        }
        let dd = [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
        let d = math::sqrt(dot(dd, dd)) * p.body.radius_km * 1000.0;
        if d < 1.0 {
            break;
        }
    }
    (s(a), s(b))
}

#[test]
pub(super) fn coast_continuity() {
    let p = earth_planet();
    let g = p.grid();
    let mut r = crate::rng::stream(5, 0, "coast-test");
    let mut pairs = 0;
    let mut tries = 0;
    while pairs < 40 && tries < 20000 {
        tries += 1;
        // start at a random coastal cell and step a few km
        let i = r.below(g.n as u64) as usize;
        let sea_i = p.columns.sea[CellId(i as u32)];
        let Some(&j) = g.nbr[i]
            .iter()
            .find(|&&j| p.columns.sea[CellId(j)] != sea_i)
        else {
            continue;
        };
        let a = g.xyz[i];
        let b = g.xyz[j as usize];
        let sa = p.sample_xyz(a, 0.0, 0.0);
        let sb = p.sample_xyz(b, 0.0, 0.0);
        if sa.land == sb.land
            || sa.water == Some(WaterBody::Lake)
            || sb.water == Some(WaterBody::Lake)
            || sa.river
            || sb.river
        {
            continue;
        }
        let (x, y) = bisect_pair(p, a, b, &|s| s.land);
        if x.river
            || y.river
            || x.water == Some(WaterBody::Lake)
            || y.water == Some(WaterBody::Lake)
        {
            continue;
        }
        assert!(
            (x.elev_m - y.elev_m).abs() < 5.0,
            "coast jump {} vs {}",
            x.elev_m,
            y.elev_m
        );
        pairs += 1;
    }
    assert!(pairs >= 20, "only {pairs} coast pairs");
}

#[test]
pub(super) fn lake_shore_continuity() {
    let mut pairs = 0;
    for p in earth_planets() {
        let g = p.grid();
        let c = &p.columns;
        for lk in p.lakes() {
            for &k in &lk.cells {
                for &j in &g.nbr[k as usize] {
                    if c.lake[CellId(j)] >= 0 || c.sea[CellId(j)] {
                        continue;
                    }
                    let a = g.xyz[k as usize];
                    let b = g.xyz[j as usize];
                    let sa = p.sample_xyz(a, 0.0, 0.0);
                    let sb = p.sample_xyz(b, 0.0, 0.0);
                    if sa.water != Some(WaterBody::Lake) || sb.water.is_some() || sb.river {
                        continue;
                    }
                    let (x, y) = bisect_pair(p, a, b, &|s| s.water == Some(WaterBody::Lake));
                    let (wet, dry) = if x.water == Some(WaterBody::Lake) {
                        (x, y)
                    } else {
                        (y, x)
                    };
                    // river valleys converge to their channel (s03 3.22) and are not shores
                    let in_valley = dry
                        .river_dist_km
                        .is_some_and(|d| d < 0.5 + (3.0 * dry.river_width_m / 1000.0).max(1.0));
                    if dry.river
                        || in_valley
                        || dry.water.is_some()
                        || wet.water != Some(WaterBody::Lake)
                    {
                        continue;
                    }
                    let (cs, _) = corners_of(p, latlon_to_xyz(dry.lat, dry.lon));
                    if cs.iter().any(|&q| c.sea[CellId(q)]) {
                        continue;
                    }
                    assert!(
                        (wet.elev_m - dry.elev_m).abs() < 5.0,
                        "lake shore jump {} vs {}",
                        wet.elev_m,
                        dry.elev_m
                    );
                    let level = wet.elev_m + wet.depth_m.unwrap_or(0.0);
                    assert!(
                        dry.elev_m > level - 1.0,
                        "dry shore {} below lake level {level}",
                        dry.elev_m
                    );
                    pairs += 1;
                }
            }
        }
    }
    assert!(pairs > 0);
}

#[test]
pub(super) fn land_share_of_samples_matches_grid() {
    let p = earth_planet();
    let mut r = crate::rng::stream(6, 0, "share-test");
    let land = (0..3000)
        .filter(|_| {
            let x = unit(r.normal(), r.normal(), r.normal());
            let (la, lo) = xyz_to_latlon(x);
            p.sample(la, lo).land
        })
        .count() as f64
        / 3000.0;
    assert!(
        (land - p.card().surface.land_fraction).abs() <= 0.035,
        "{land}"
    );
}

#[test]
pub(super) fn lake_depths_at_points_and_means() {
    let mut lake_points = 0;
    let mut river_points = 0;
    let mut refine_checks = 0;
    for p in earth_planets() {
        let g = p.grid();
        let c = &p.columns;
        let fp = p.fingerprint();
        for lk in p.lakes() {
            // mean depth
            let cells: Vec<u32> = lk
                .cells
                .iter()
                .copied()
                .filter(|&k| c.lake[CellId(k)] == lk.id as i32)
                .collect();
            let num: f64 = cells
                .iter()
                .map(|&k| {
                    g.frac[k as usize] * (c.surface_m[CellId(k)] - c.elev_m[CellId(k)]).max(0.0)
                })
                .sum();
            let den: f64 = cells.iter().map(|&k| g.frac[k as usize]).sum();
            let want = num / den;
            match p.lake_mean_depth(lk.id) {
                Some(m) => close!(m, want),
                None => assert!(!(want > 0.0) || !(lk.max_depth_m > 0.0)),
            }
            assert_eq!(p.lake_mean_depth(lk.id), p.lake_mean_depth(lk.id));
            for &k in &lk.cells {
                let mut pts = vec![g.xyz[k as usize]];
                for &j in &g.nbr[k as usize] {
                    let q = g.xyz[j as usize];
                    let a = g.xyz[k as usize];
                    pts.push(unit(
                        0.7 * a[0] + 0.3 * q[0],
                        0.7 * a[1] + 0.3 * q[1],
                        0.7 * a[2] + 0.3 * q[2],
                    ));
                }
                for x in pts {
                    let (la, lo) = xyz_to_latlon(x);
                    let s = p.sample_xyz(x, la, lo);
                    // s03 6.3: a river channel (an inland river cutting the lake included) has no depth
                    if s.river {
                        assert!(
                            s.water.is_none() && s.depth_m.is_none() && s.lake_depth_m.is_none(),
                            "{s:?}"
                        );
                        river_points += 1;
                    }
                    // s03 6.3: `sample` and `refine` agree on the point
                    if refine_checks < 120 && (refine_checks == 0 || lake_points % 7 == 0) {
                        refine_checks += 1;
                        let patch = p.refine(la, lo, RefineLevel::City, 3).unwrap();
                        let mid = &patch.samples[1][1].s;
                        assert_eq!(mid.water, s.water, "refine vs sample water at {la},{lo}");
                        assert_eq!(mid.river, s.river);
                        assert_eq!(mid.depth_m.is_some(), s.depth_m.is_some());
                        if let (Some(a), Some(b)) = (mid.depth_m, s.depth_m) {
                            assert!(
                                (a - b).abs() <= 0.011,
                                "refine depth {a} vs sample depth {b}"
                            );
                        }
                        assert_eq!(mid.lake_depth_m, s.lake_depth_m);
                    }
                    match s.water {
                        Some(WaterBody::Lake) => {
                            lake_points += 1;
                            let d = s.depth_m.expect("lake point has a depth");
                            assert!(d > 0.0);
                            let limit = 0.01f64.max(lk.max_depth_m) + 0.1;
                            assert!(d <= limit, "depth {d} > {limit}");
                            let (cs, _) = corners_of(p, x);
                            let plain = cs.iter().all(|&q| !c.sea[CellId(q)]);
                            let lid = c.lake[CellId(s.owner)];
                            if plain && lid >= 0 {
                                let level = p.lakes()[lid as usize].level_m;
                                let key_level = cs
                                    .iter()
                                    .filter(|&&q| c.lake[CellId(q)] == lid)
                                    .map(|&q| c.surface_m[CellId(q)])
                                    .next()
                                    .unwrap_or(level);
                                assert!(
                                    (s.elev_m + d - key_level).abs() <= 0.0101,
                                    "elev {} + depth {d} != {key_level}",
                                    s.elev_m
                                );
                            }
                            assert_eq!(s.lake_depth_m, p.lake_mean_depth(lid as u32));
                        }
                        _ => {
                            assert!(s.depth_m.is_none());
                            assert!(s.lake_depth_m.is_none());
                        }
                    }
                }
            }
        }
        assert_eq!(
            p.fingerprint(),
            fp,
            "computing lake depths does not change the fingerprint"
        );
    }
    assert!(lake_points > 0);
    assert!(refine_checks > 10, "{refine_checks}");
    // inland rivers cutting lakes: river channel points next to lake cells carry no lake depth
    for p in earth_planets() {
        let g = p.grid();
        let c = &p.columns;
        for a in 0..p.n_cells() as u32 {
            let nx = c.next[CellId(a)];
            if c.river[CellId(a)] < 0 || nx < 0 || c.sea[CellId(nx as u32)] {
                continue;
            }
            let near_lake =
                c.lake[CellId(a)] >= 0 || g.nbr[a as usize].iter().any(|&j| c.lake[CellId(j)] >= 0);
            if !near_lake {
                continue;
            }
            for q in p.river_polyline(a).iter().step_by(4) {
                let x = unit(q[0], q[1], q[2]);
                let (la, lo) = xyz_to_latlon(x);
                let s = p.sample_xyz(x, la, lo);
                if s.river {
                    river_points += 1;
                    assert!(
                        s.depth_m.is_none() && s.lake_depth_m.is_none() && s.water.is_none(),
                        "{s:?}"
                    );
                }
            }
        }
    }
    assert!(
        river_points > 0,
        "no river channel point near a lake was sampled"
    );
}

// ------------------------------------------------------------------ 6.3 regressions

#[test]
pub(super) fn no_warm_land_ice() {
    for p in earth_planets() {
        let c = &p.columns;
        for i in 0..p.n_cells() as u32 {
            if c.ice[CellId(i)] && !c.sea[CellId(i)] {
                assert!(c.t_north_summer_c[CellId(i)].max(c.t_south_summer_c[CellId(i)]) < 5.01);
            }
        }
    }
}

#[test]
pub(super) fn random_planets_have_no_boiling_water_and_validate() {
    for k in 0..60u64 {
        let p = generate(
            144,
            k,
            &PlanetOverrides {
                subdiv: Some(3),
                ..Default::default()
            },
        )
        .unwrap();
        let c = &p.columns;
        let limit = p.atmosphere.t_boil_k - 273.15;
        for i in 0..p.n_cells() as u32 {
            let id = CellId(i);
            if !c.sea[id] && (c.river[id] >= 0 || c.lake[id] >= 0) {
                assert!(
                    c.t_mean_c[id]
                        .max(c.t_north_summer_c[id])
                        .max(c.t_south_summer_c[id])
                        < limit + 0.02
                );
            }
        }
        assert_eq!(p.validate(), vec![], "planet {k}");
    }
}

/// The land of the Earth is mostly gentle, and a part of it is steep enough for slides.
#[test]
pub(super) fn land_has_gentle_and_steep_ground() {
    let p = earth_planet();
    let c = &p.columns;
    let (mut land, mut steep, mut gentle) = (0.0, 0.0, 0.0);
    for i in (0..p.n_cells() as u32).filter(|&i| !c.sea[CellId(i)] && c.lake[CellId(i)] < 0) {
        // Off the middle of the cell, where the hills fade out.
        let j = p.neighbors(i)[0] as usize;
        let (a, b) = (p.grid().xyz[i as usize], p.grid().xyz[j]);
        let (lat, lon) = xyz_to_latlon(unit(
            3.0 * a[0] + b[0],
            3.0 * a[1] + b[1],
            3.0 * a[2] + b[2],
        ));
        let slope = p.gradient(lat, lon, 0.3).unwrap().slope_deg;
        land += 1.0;
        steep += f64::from(u8::from(slope > 15.0));
        gentle += f64::from(u8::from(slope < 5.0));
    }
    assert!((0.03..0.25).contains(&(steep / land)), "{}", steep / land);
    assert!(gentle / land > 0.5, "{}", gentle / land);
}
