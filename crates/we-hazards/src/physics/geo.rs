//! Sphere geometry helpers (p5 3.1).

use we_core::math::{self, acos, asin, atan2, clamp, cos, sin, sqrt, to_deg, to_rad, PI};

/// Unit vector of a (lat, lon) in degrees: (cos la cos lo, cos la sin lo, sin la).
pub fn to_xyz(lat: f64, lon: f64) -> [f64; 3] {
    let (la, lo) = (to_rad(lat), to_rad(lon));
    [cos(la) * cos(lo), cos(la) * sin(lo), sin(la)]
}

/// (lat, lon) in degrees of a vector (normalised first).
pub fn from_xyz(p: [f64; 3]) -> (f64, f64) {
    let n = sqrt(p[0] * p[0] + p[1] * p[1] + p[2] * p[2]);
    if !(n > 0.0) {
        return (0.0, 0.0);
    }
    (to_deg(asin(clamp(p[2] / n, -1.0, 1.0))), to_deg(atan2(p[1], p[0])))
}

/// Great-circle distance, km (haversine): a = sin^2(dphi/2) + cos phi1 cos phi2 sin^2(dlambda/2),
/// d = 2 R asin(min(1, sqrt a)).
pub fn distance_km(lat1: f64, lon1: f64, lat2: f64, lon2: f64, radius_km: f64) -> f64 {
    let (p1, p2) = (to_rad(lat1), to_rad(lat2));
    let dp = p2 - p1;
    let dl = to_rad(lon2 - lon1);
    let s1 = sin(dp / 2.0);
    let s2 = sin(dl / 2.0);
    let a = s1 * s1 + cos(p1) * cos(p2) * s2 * s2;
    2.0 * radius_km * asin(sqrt(a.max(0.0)).min(1.0))
}

/// Slerp between two points; returns `a` when they (nearly) coincide.
pub fn along_arc(a: (f64, f64), b: (f64, f64), f: f64) -> (f64, f64) {
    let pa = to_xyz(a.0, a.1);
    let pb = to_xyz(b.0, b.1);
    let d = clamp(pa[0] * pb[0] + pa[1] * pb[1] + pa[2] * pb[2], -1.0, 1.0);
    let ang = acos(d);
    if ang < 1e-9 {
        return a;
    }
    let s = sin(ang);
    let wa = sin((1.0 - f) * ang) / s;
    let wb = sin(f * ang) / s;
    from_xyz([wa * pa[0] + wb * pb[0], wa * pa[1] + wb * pb[1], wa * pa[2] + wb * pb[2]])
}

/// Arc length between two points on a sphere, km.
pub fn arc_length_km(a: (f64, f64), b: (f64, f64), radius_km: f64) -> f64 {
    distance_km(a.0, a.1, b.0, b.1, radius_km)
}

/// Uniform point on the sphere from two uniforms: lat = asin(2u - 1), lon = U(-180, 180).
pub fn sphere_point(u: f64, v: f64) -> (f64, f64) {
    (to_deg(asin(clamp(2.0 * u - 1.0, -1.0, 1.0))), -180.0 + 360.0 * v)
}

/// One degree of arc at the Earth's radius, km (reference of [`region_stencil`]).
const EARTH_KM_PER_DEG: f64 = 111.2;

/// Five-point stencil averaging a field over a region disc (p5 3.1):
/// k = 0.6 r / (km per degree) deg, c = max(0.2, cos lat). A degree is 111.2 km on the Earth and scales with the
/// planet's radius.
pub fn region_stencil(lat: f64, lon: f64, radius_km: f64, planet_radius_km: f64) -> [(f64, f64); 5] {
    let k = 0.6 * radius_km / (EARTH_KM_PER_DEG * (planet_radius_km / super::R_EARTH_KM));
    let c = cos(to_rad(lat)).max(0.2);
    [(lat, lon), ((lat + k).min(89.9), lon), ((lat - k).max(-89.9), lon), (lat, lon + k / c), (lat, lon - k / c)]
}

/// Planar lens area of two discs at centre distance d.
pub fn disc_overlap(d: f64, r1: f64, r2: f64) -> f64 {
    if d >= r1 + r2 {
        return 0.0;
    }
    if d <= (r1 - r2).abs() {
        let r = r1.min(r2);
        return PI * r * r;
    }
    let a1 = acos(clamp((d * d + r1 * r1 - r2 * r2) / (2.0 * d * r1), -1.0, 1.0));
    let a2 = acos(clamp((d * d + r2 * r2 - r1 * r1) / (2.0 * d * r2), -1.0, 1.0));
    let k = (-d + r1 + r2) * (d + r1 - r2) * (d - r1 + r2) * (d + r1 + r2);
    r1 * r1 * a1 + r2 * r2 * a2 - 0.5 * sqrt(k.max(0.0))
}

/// Fraction of a circle of radius r (centred at the source) inside a disc of radius R at distance d.
pub fn ring_overlap(r: f64, d: f64, big_r: f64) -> f64 {
    if d + r <= big_r {
        return 1.0;
    }
    if r >= d + big_r || d >= r + big_r || d <= 0.0 {
        return 0.0;
    }
    acos(clamp((d * d + r * r - big_r * big_r) / (2.0 * d * r), -1.0, 1.0)) / PI
}

/// Point moved `km` along the meridian (positive north), clamped to +-89.9.
pub fn meridian_offset(lat: f64, lon: f64, km: f64, radius_km: f64) -> (f64, f64) {
    let dlat = to_deg(km / radius_km);
    (clamp(lat + dlat, -89.9, 89.9), lon)
}

/// Normalise a longitude to [-180, 180).
pub fn norm_lon(lon: f64) -> f64 {
    math::wrap_pm180(lon)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn haversine_quarter() {
        let d = distance_km(0.0, 0.0, 0.0, 90.0, R);
        assert!((d - PI * R / 2.0).abs() < 1e-6);
    }
    const R: f64 = 6371.0;

    #[test]
    fn arc_midpoint() {
        let m = along_arc((0.0, 0.0), (0.0, 90.0), 0.5);
        assert!((m.0).abs() < 1e-9 && (m.1 - 45.0).abs() < 1e-9);
        let s = along_arc((10.0, 10.0), (10.0, 10.0), 0.3);
        assert!((s.0 - 10.0).abs() < 1e-9 && (s.1 - 10.0).abs() < 1e-9);
    }

    #[test]
    fn the_stencil_keeps_its_size_in_km_on_any_planet() {
        for r in [1700.0, R, 12000.0] {
            let p = region_stencil(0.0, 0.0, 500.0, r);
            let d = distance_km(p[0].0, p[0].1, p[1].0, p[1].1, r);
            assert!((d - 300.0).abs() < 0.1, "{d} km at radius {r}");
        }
    }

    #[test]
    fn overlaps() {
        assert_eq!(disc_overlap(10.0, 2.0, 3.0), 0.0);
        assert!((disc_overlap(0.0, 2.0, 3.0) - PI * 4.0).abs() < 1e-12);
        let half = disc_overlap(1.0, 1.0, 1.0);
        assert!(half > 0.0 && half < PI);
        assert_eq!(ring_overlap(1.0, 1.0, 5.0), 1.0);
        assert_eq!(ring_overlap(10.0, 1.0, 5.0), 0.0);
        let f = ring_overlap(5.0, 5.0, 5.0);
        assert!(f > 0.0 && f < 1.0);
    }
}
