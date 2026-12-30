//! The static climate map (p4 2.1, 3.3): plain columns from the planet climate generator, validated,
//! with an exact k-nearest index on 5-degree bins and inverse-squared-chord interpolation.

use crate::astro::unit;
use crate::error::{SkyError, SkyResult};
use serde::{Deserialize, Serialize};
use we_core::canon::{Fingerprint, Hash128};
use we_core::math::{self, PI};

/// Climate columns (one entry per cell; cells are scattered points, no grid required).
/// `tj`/`td` and `wind_u`/`wind_v` are present for all cells or absent.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct ClimateColumns {
    /// [-90, 90].
    pub lat: Vec<f64>,
    /// [-720, 720], wrapped to [-180, 180).
    pub lon: Vec<f64>,
    /// Annual mean surface air temperature, K, [20, 1500].
    pub tm: Vec<f64>,
    /// Temperature at the northern summer solstice (year fraction 0.25), K.
    pub tj: Option<Vec<f64>>,
    /// Temperature at the southern summer solstice (year fraction 0.75), K.
    pub td: Option<Vec<f64>>,
    /// Annual precipitation, mm per 8766 h, [0, 1e6].
    pub precip: Vec<f64>,
    /// Sea flags (default land).
    pub sea: Option<Vec<bool>>,
    /// Elevation, m, [-15000, 100000] (sea cells clamped to >= 0).
    pub h: Option<Vec<f64>>,
    /// Prevailing eastward wind, m/s, [-200, 200].
    pub wind_u: Option<Vec<f64>>,
    /// Prevailing northward wind, m/s, [-200, 200].
    pub wind_v: Option<Vec<f64>>,
}

/// One interpolated sample of the map.
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CellSample {
    pub tm: f64,
    pub precip: f64,
    pub h: f64,
    pub tj: Option<f64>,
    pub td: Option<f64>,
    pub wind_u: Option<f64>,
    pub wind_v: Option<f64>,
    pub sea: bool,
}

/// Wrap a longitude to [-180, 180): unchanged bit for bit when already inside, no negative zero.
pub fn wrap_lon(lon: f64) -> f64 {
    if (-180.0..180.0).contains(&lon) {
        return lon + 0.0;
    }
    let mut x = crate::astro::pymod(lon + 180.0, 360.0) - 180.0;
    if x >= 180.0 {
        x = -180.0;
    }
    x + 0.0
}

const BIN_DEG: f64 = 5.0;
const NLAT: usize = 37;
const NLON: usize = 72;

/// The validated, indexed map.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ClimateMap {
    pub n: usize,
    pub lat: Vec<f64>,
    pub lon: Vec<f64>,
    pub tm: Vec<f64>,
    pub tj: Option<Vec<f64>>,
    pub td: Option<Vec<f64>>,
    pub precip: Vec<f64>,
    pub sea: Vec<bool>,
    pub h: Vec<f64>,
    pub wind_u: Option<Vec<f64>>,
    pub wind_v: Option<Vec<f64>>,
    /// Any precipitation anywhere (a dry map disables clouds, fog and tropical cyclones).
    pub wet: bool,
    xyz: Vec<[f64; 3]>,
    bins: Vec<Vec<usize>>,
}

fn check_col(v: &[f64], n: usize, lo: f64, hi: f64, code: &'static str) -> SkyResult<()> {
    if v.len() != n {
        return Err(SkyError::Climate("column length mismatch"));
    }
    for &x in v {
        if !x.is_finite() {
            return Err(SkyError::Climate("non-finite value"));
        }
        if x < lo || x > hi {
            return Err(SkyError::Climate(code));
        }
    }
    Ok(())
}

fn bin_of(lat: f64, lon: f64) -> (usize, usize) {
    let a = (((lat + 90.0) / BIN_DEG).floor() as i64).clamp(0, NLAT as i64 - 1) as usize;
    let o = (((wrap_lon(lon) + 180.0) / BIN_DEG).floor() as i64).rem_euclid(NLON as i64) as usize;
    (a, o)
}

impl ClimateMap {
    pub fn new(c: &ClimateColumns) -> SkyResult<ClimateMap> {
        let n = c.lat.len();
        if n == 0 {
            return Err(SkyError::Climate("empty map"));
        }
        check_col(&c.lat, n, -90.0, 90.0, "lat out of range")?;
        check_col(&c.lon, n, -720.0, 720.0, "lon out of range")?;
        check_col(&c.tm, n, 20.0, 1500.0, "tm out of range (Kelvin expected)")?;
        check_col(&c.precip, n, 0.0, 1e6, "precip out of range")?;
        match (&c.tj, &c.td) {
            (Some(a), Some(b)) => {
                check_col(a, n, 20.0, 1500.0, "tj out of range")?;
                check_col(b, n, 20.0, 1500.0, "td out of range")?;
            }
            (None, None) => {}
            _ => {
                return Err(SkyError::Climate(
                    "tj and td must both be present or absent",
                ))
            }
        }
        match (&c.wind_u, &c.wind_v) {
            (Some(a), Some(b)) => {
                check_col(a, n, -200.0, 200.0, "wind_u out of range")?;
                check_col(b, n, -200.0, 200.0, "wind_v out of range")?;
            }
            (None, None) => {}
            _ => {
                return Err(SkyError::Climate(
                    "wind_u and wind_v must both be present or absent",
                ))
            }
        }
        let sea = c.sea.clone().unwrap_or_else(|| vec![false; n]);
        if sea.len() != n {
            return Err(SkyError::Climate("column length mismatch"));
        }
        let mut h = c.h.clone().unwrap_or_else(|| vec![0.0; n]);
        check_col(&h, n, -15_000.0, 100_000.0, "h out of range")?;
        for i in 0..n {
            if sea[i] {
                h[i] = h[i].max(0.0);
            }
        }
        let lon: Vec<f64> = c.lon.iter().map(|&x| wrap_lon(x)).collect();
        let xyz: Vec<[f64; 3]> = (0..n).map(|i| unit(c.lat[i], lon[i])).collect();
        let mut bins = vec![Vec::new(); NLAT * NLON];
        for i in 0..n {
            let (a, o) = bin_of(c.lat[i], lon[i]);
            bins[a * NLON + o].push(i);
        }
        Ok(ClimateMap {
            n,
            lat: c.lat.clone(),
            lon,
            tm: c.tm.clone(),
            tj: c.tj.clone(),
            td: c.td.clone(),
            precip: c.precip.clone(),
            wet: c.precip.iter().any(|&p| p > 0.0),
            sea,
            h,
            wind_u: c.wind_u.clone(),
            wind_v: c.wind_v.clone(),
            xyz,
            bins,
        })
    }

    /// \[NEW\] The warmest sea of the planet in its warmest season, C; None = it has no sea. The air above it sets how much heat
    /// and vapour together the air near the ground can hold anywhere.
    pub fn warmest_sea_c(&self) -> Option<f64> {
        let at = |v: &Option<Vec<f64>>, i: usize| v.as_ref().map_or(f64::NEG_INFINITY, |v| v[i]);
        (0..self.n)
            .filter(|&i| self.sea[i])
            .map(|i| self.tm[i].max(at(&self.tj, i)).max(at(&self.td, i)) - 273.15)
            .reduce(f64::max)
    }

    pub fn has_wind(&self) -> bool {
        self.wind_u.is_some()
    }

    pub fn has_solstices(&self) -> bool {
        self.tj.is_some()
    }

    fn push_bin(&self, a: i64, o: i64, out: &mut Vec<usize>, seen: &mut [bool]) {
        if a < 0 || a >= NLAT as i64 {
            return;
        }
        let o = o.rem_euclid(NLON as i64) as usize;
        let b = a as usize * NLON + o;
        if !seen[b] {
            seen[b] = true;
            out.extend_from_slice(&self.bins[b]);
        }
    }

    /// The k nearest cells as (cos of the angle, index), sorted by (-cos, index). Exact (equals brute force).
    pub fn nearest(&self, lat: f64, lon: f64, k: usize) -> Vec<(f64, usize)> {
        let k = k.min(self.n).max(1);
        let x = unit(lat, lon);
        let (ia, io) = bin_of(lat, lon);
        let (ia, io) = (ia as i64, io as i64);
        let mut seen = vec![false; NLAT * NLON];
        let mut cand = Vec::new();
        let mut r: i64 = 0;
        loop {
            if r == 0 {
                self.push_bin(ia, io, &mut cand, &mut seen);
            } else {
                for o in (io - r)..=(io + r) {
                    self.push_bin(ia - r, o, &mut cand, &mut seen);
                    self.push_bin(ia + r, o, &mut cand, &mut seen);
                }
                for a in (ia - r + 1)..=(ia + r - 1) {
                    self.push_bin(a, io - r, &mut cand, &mut seen);
                    self.push_bin(a, io + r, &mut cand, &mut seen);
                }
            }
            if cand.len() >= k || r > NLON as i64 {
                break;
            }
            r += 1;
        }
        let mut best: Vec<(f64, usize)> = cand
            .iter()
            .map(|&i| (crate::astro::dot(x, self.xyz[i]), i))
            .collect();
        best.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
        let kth = best[k.min(best.len()) - 1].0;
        let radius = math::acos(kth.clamp(-1.0, 1.0)) * 180.0 / PI + 1e-6;
        // Every bin intersecting the cap.
        let a0 = (((lat - radius + 90.0) / BIN_DEG).floor() as i64).clamp(0, NLAT as i64 - 1);
        let a1 = (((lat + radius + 90.0) / BIN_DEG).floor() as i64).clamp(0, NLAT as i64 - 1);
        let all_lon = lat.abs() + radius >= 89.999;
        let span = if all_lon {
            NLON as i64
        } else {
            let s = math::sin(math::to_rad(radius)) / math::cos(math::to_rad(lat));
            (math::to_deg(math::asin(s.min(1.0))) / BIN_DEG).ceil() as i64 + 1
        };
        let mut extra = Vec::new();
        for a in a0..=a1 {
            if all_lon || 2 * span + 1 >= NLON as i64 {
                for o in 0..NLON as i64 {
                    self.push_bin(a, o, &mut extra, &mut seen);
                }
            } else {
                for o in (io - span)..=(io + span) {
                    self.push_bin(a, o, &mut extra, &mut seen);
                }
            }
        }
        best.extend(
            extra
                .iter()
                .map(|&i| (crate::astro::dot(x, self.xyz[i]), i)),
        );
        best.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
        best.truncate(k);
        best
    }

    /// Brute-force k nearest (reference for tests).
    pub fn nearest_brute(&self, lat: f64, lon: f64, k: usize) -> Vec<(f64, usize)> {
        let x = unit(lat, lon);
        let mut best: Vec<(f64, usize)> = (0..self.n)
            .map(|i| (crate::astro::dot(x, self.xyz[i]), i))
            .collect();
        best.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
        best.truncate(k.min(self.n));
        best
    }

    /// Interpolated sample (4 nearest, inverse squared chord).
    pub fn sample(&self, lat: f64, lon: f64) -> CellSample {
        let near = self.nearest(lat, lon, 4);
        let first = near[0];
        let weights: Vec<(f64, usize)> = if first.0 > 1.0 - 1e-12 {
            vec![(1.0, first.1)]
        } else {
            let raw: Vec<(f64, usize)> = near
                .iter()
                .map(|&(c, i)| (1.0 / (2.0 * (1.0 - c)).max(1e-12), i))
                .collect();
            let s: f64 = raw.iter().map(|w| w.0).sum();
            raw.into_iter().map(|(w, i)| (w / s, i)).collect()
        };
        let mix = |col: &[f64]| weights.iter().map(|&(w, i)| w * col[i]).sum::<f64>();
        CellSample {
            tm: mix(&self.tm),
            precip: mix(&self.precip),
            h: mix(&self.h),
            tj: self.tj.as_deref().map(mix),
            td: self.td.as_deref().map(mix),
            wind_u: self.wind_u.as_deref().map(mix),
            wind_v: self.wind_v.as_deref().map(mix),
            sea: self.sea[first.1],
        }
    }

    /// Land share among the 12 nearest cells.
    pub fn land_share(&self, lat: f64, lon: f64) -> f64 {
        let near = self.nearest(lat, lon, 12);
        near.iter().filter(|&&(_, i)| !self.sea[i]).count() as f64 / near.len() as f64
    }
}

/// Content hash of the climate (canonical JSON, BLAKE2b-128).
pub fn climate_hash<T: Serialize>(climate: &T) -> Hash128 {
    climate.fingerprint()
}

#[cfg(test)]
mod tests {
    use super::*;
    use we_core::id::WorldSeed;
    use we_core::rng::Stream;

    fn random_map(n: usize, seed: u64) -> ClimateMap {
        let mut r = Stream::root(WorldSeed(seed)).sub("map").seq();
        let mut c = ClimateColumns::default();
        for _ in 0..n {
            c.lat.push(math::to_deg(math::asin(r.range_f64(-1.0, 1.0))));
            c.lon.push(r.range_f64(-180.0, 180.0));
            c.tm.push(280.0);
            c.precip.push(500.0);
        }
        ClimateMap::new(&c).unwrap()
    }

    #[test]
    fn knn_equals_brute_force() {
        for (n, seed) in [(12, 1), (60, 2), (300, 3)] {
            let m = random_map(n, seed);
            let mut r = Stream::root(WorldSeed(seed + 10)).sub("q").seq();
            for _ in 0..200 {
                let lat = r.range_f64(-90.0, 90.0);
                let lon = r.range_f64(-200.0, 200.0);
                for k in [1, 4, 12] {
                    let a = m.nearest(lat, lon, k);
                    let b = m.nearest_brute(lat, lon, k);
                    assert_eq!(
                        a.iter().map(|x| x.1).collect::<Vec<_>>(),
                        b.iter().map(|x| x.1).collect::<Vec<_>>(),
                        "n {n} k {k} at {lat},{lon}"
                    );
                }
            }
        }
    }

    #[test]
    fn wrap_and_validation() {
        assert_eq!(wrap_lon(180.0), -180.0);
        assert_eq!(wrap_lon(-0.0).to_bits(), 0.0f64.to_bits());
        assert_eq!(wrap_lon(190.0), -170.0);
        assert_eq!(wrap_lon(-540.0), -180.0);
        let mut c = ClimateColumns {
            lat: vec![0.0],
            lon: vec![0.0],
            tm: vec![15.0],
            precip: vec![1.0],
            ..Default::default()
        };
        assert!(ClimateMap::new(&c).is_err(), "tm in Celsius is rejected");
        c.tm = vec![288.0];
        assert!(ClimateMap::new(&c).is_ok());
        c.precip = vec![f64::NAN];
        assert!(ClimateMap::new(&c).is_err());
        c.precip = vec![1.0];
        c.tj = Some(vec![290.0]);
        assert!(ClimateMap::new(&c).is_err());
        c.td = Some(vec![280.0]);
        assert!(ClimateMap::new(&c).is_ok());
        c.lat = vec![200.0];
        assert!(ClimateMap::new(&c).is_err());
        assert!(ClimateMap::new(&ClimateColumns::default()).is_err());
    }
}
