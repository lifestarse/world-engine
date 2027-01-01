//! \[NEW\] The open water nearest to a point of a planet: what its water is like, and where it lies. The water place of a
//! settlement, the temperature of its water and the way people walk to it are of this one water.
use we_environ::water::Hydro;

/// Squared chord between two points on the unit sphere (w3 3.16 nearest wet sample).
pub fn chord2(a: (f64, f64), b: (f64, f64)) -> f64 {
    let xyz = |(lat, lon): (f64, f64)| {
        let (la, lo) = (lat.to_radians(), lon.to_radians());
        use we_core::math::{cos, sin};
        (cos(la) * cos(lo), cos(la) * sin(lo), sin(la))
    };
    let (p, q) = (xyz(a), xyz(b));
    let sq = |x: f64| x * x;
    sq(p.0 - q.0) + sq(p.1 - q.1) + sq(p.2 - q.2)
}

/// Street grid of the nearest-water search: 5 x 5 points 100 m apart (\[NEW\] \[unverified\]: the
/// scale at which a water place enters the place graph of a settlement).
pub const STREET_GRID: (usize, f64) = (5, 100.0);
/// District grid: 5 x 5 points 1 km apart (w3 3.16: the district grid is 5x5; spacing \[unverified\]).
pub const DISTRICT_GRID: (usize, f64) = (5, 1000.0);
/// Metres per degree of latitude on a sphere of `radius_m`.
fn m_per_deg(radius_m: f64) -> f64 {
    radius_m * std::f64::consts::PI / 180.0
}

/// Points of a grid around (lat, lon) in grid order (row-major, south-west first).
pub fn grid_points(lat: f64, lon: f64, grid: (usize, f64), radius_m: f64) -> Vec<(f64, f64)> {
    let (n, step) = grid;
    let half = (n as f64 - 1.0) / 2.0;
    let dlat = step / m_per_deg(radius_m);
    let dlon = dlat / we_core::math::cos(lat.to_radians()).abs().max(1e-6);
    let mut out = Vec::with_capacity(n * n);
    for i in 0..n {
        for j in 0..n {
            let la = (lat + (i as f64 - half) * dlat).clamp(-90.0, 90.0);
            let lo = lon + (j as f64 - half) * dlon;
            out.push((la, lo));
        }
    }
    out
}

/// Picks the nearest wet sample of a grid and its point (squared chord, ties -> first in grid order).
pub fn nearest_wet(
    at: (f64, f64),
    points: &[(f64, f64)],
    wet: &dyn Fn(f64, f64) -> Option<Hydro>,
) -> Option<((f64, f64), Hydro)> {
    let mut best: Option<(f64, (f64, f64), Hydro)> = None;
    for p in points {
        if let Some(h) = wet(p.0, p.1) {
            let d = chord2(at, *p);
            if best.as_ref().is_none_or(|b| d < b.0) {
                best = Some((d, *p, h));
            }
        }
    }
    best.map(|b| (b.1, b.2))
}

/// The open water nearest to a point.
#[derive(Clone, Debug, PartialEq)]
pub struct WaterNear {
    pub hydro: Hydro,
    /// A point of it.
    pub at: (f64, f64),
}

/// The water nearest to a point (w3 3.16 `hydro_of`): the planet sample at the point when wet, else the nearest wet sample
/// of the street grid, then that of the district grid or the river within a walk, whichever is nearer. None = the planet
/// shows none that near.
pub fn water_near(planet: &we_planet::Planet, lat: f64, lon: f64) -> Option<WaterNear> {
    let wet = |la: f64, lo: f64| {
        let h = Hydro::from_sample(&planet.sample(la, lo));
        h.kind.is_some().then_some(h)
    };
    let here = (lat, lon);
    if let Some(hydro) = wet(lat, lon) {
        return Some(WaterNear { hydro, at: here });
    }
    let r = planet.body.radius_km * 1000.0;
    let on = |grid| nearest_wet(here, &grid_points(lat, lon, grid, r), &wet);
    let found = on(STREET_GRID).or_else(|| {
        // The river itself, narrower than the grids: people of a town over its floods walk down to it.
        let river = planet.river_beside(lat, lon).and_then(|n| {
            let walk = n.dist_km - n.width_m / 2000.0;
            let h = (walk <= we_society::geo::DAILY_WALK_KM).then(|| wet(n.lat, n.lon))??;
            Some(((n.lat, n.lon), h))
        });
        let both = [on(DISTRICT_GRID), river].into_iter().flatten();
        both.min_by(|a, b| chord2(here, a.0).total_cmp(&chord2(here, b.0)))
    });
    found.map(|(at, hydro)| WaterNear { hydro, at })
}

/// Halvings of the line to a point of the water on which its shore is looked for: 4 km down to a metre.
const SHORE_HALVINGS: u32 = 12;

/// Where the water nearest to a point begins on the straight way to it, m to the east and to the north of that point.
/// None = the planet shows no water within a walk.
pub fn shore_near(planet: &we_planet::Planet, lat: f64, lon: f64) -> Option<(f64, f64)> {
    let (la, lo) = water_near(planet, lat, lon)?.at;
    let d = (la - lat, (lo - lon + 180.0).rem_euclid(360.0) - 180.0);
    let on = |f: f64| (lat + f * d.0, lon + f * d.1);
    let (mut dry, mut wet) = (0.0, 1.0);
    for _ in 0..SHORE_HALVINGS {
        let mid = 0.5 * (dry + wet);
        let p = on(mid);
        if Hydro::from_sample(&planet.sample(p.0, p.1)).kind.is_some() {
            wet = mid;
        } else {
            dry = mid;
        }
    }
    let m = m_per_deg(planet.body.radius_km * 1000.0);
    let east = d.1 * we_core::math::cos(lat.to_radians());
    Some((wet * east * m, wet * d.0 * m))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nearest_wet_prefers_the_closest_then_grid_order() {
        let pts = grid_points(10.0, 20.0, STREET_GRID, 6.371e6);
        assert_eq!(pts.len(), 25);
        let wet_far = pts[0];
        let wet_near = pts[7];
        let lake = |d: f64| Hydro {
            kind: Some(we_environ::water::WaterKind::Lake),
            lake_depth_m: Some(d),
            ..Hydro::default()
        };
        let f = |la: f64, lo: f64| {
            if (la, lo) == wet_far {
                Some(lake(1.0))
            } else if (la, lo) == wet_near {
                Some(lake(2.0))
            } else {
                None
            }
        };
        let (at, h) = nearest_wet((10.0, 20.0), &pts, &f).unwrap();
        assert_eq!((at, h.lake_depth_m), (wet_near, Some(2.0)));
        assert!(nearest_wet((10.0, 20.0), &pts, &|_, _| None).is_none());
        assert!(chord2((0.0, 0.0), (0.0, 0.0)).abs() < 1e-15);
    }
}
