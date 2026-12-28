//! Synthetic climates for tests and demos (p4 test fixtures).
//!
//! Two families:
//! * `spec_*`: exact ports of the p4 reference fixtures (p4 8 "Data", `synth.py`): a regular
//!   `step`-degree grid of cell centres, the analytic sea mask and the closed-form columns. The p4 6
//!   climatology thresholds were calibrated on these.
//! * [NEW] `earth_like`, `tidally_locked`, `dry_planet`, `slow_rotator`: a Fibonacci-sphere variant
//!   (near-uniform cells, two rectangular continents, tm = 301.15 - 44 sin^2(lat) with -4 K over land
//!   beyond 30 deg). They are not the spec fixtures; tests that check spec numbers use `spec_*`.

use crate::weather::climate::ClimateColumns;
use crate::weather::planet::PlanetParams;
use we_core::math;

/// Lapse of the thin, light dry fixtures (0.38 g, 0.006 bar): 6.5 K/km times gravity times the share
/// 0.06 of the pressure 0.1 bar above which air convects freely.
const DRY_LAPSE_K_PER_KM: f64 = 6.5 * 0.38 * 0.06;

/// Fibonacci-sphere points (deterministic, near-uniform).
pub fn fibonacci_points(n: usize) -> Vec<(f64, f64)> {
    let golden = math::PI * (3.0 - math::sqrt(5.0));
    (0..n)
        .map(|i| {
            let z = 1.0 - 2.0 * (i as f64 + 0.5) / n as f64;
            let lat = math::to_deg(math::asin(z));
            let lon = crate::weather::climate::wrap_lon(math::to_deg(golden * i as f64));
            (lat, lon)
        })
        .collect()
}

/// Two rectangular continents: 20..70 N x -120..-60 and -40..40 x 0..60 E (plus Antarctica).
pub fn is_land(lat: f64, lon: f64) -> bool {
    (20.0..=70.0).contains(&lat) && (-120.0..=-60.0).contains(&lon)
        || (-40.0..=40.0).contains(&lat) && (0.0..=60.0).contains(&lon)
        || lat <= -70.0
}

/// Earth-like banded climate with `n` cells.
pub fn earth_like(n: usize) -> (ClimateColumns, PlanetParams) {
    let mut c = ClimateColumns::default();
    let (mut sea, mut hs) = (Vec::new(), Vec::new());
    for (lat, lon) in fibonacci_points(n) {
        let land = is_land(lat, lon);
        let s = math::sin(math::to_rad(lat));
        let tm = 273.15 + 28.0 - 44.0 * s * s - if land && lat.abs() > 30.0 { 4.0 } else { 0.0 };
        let wet = math::exp(-math::powi(lat / 12.0, 2)) * 2000.0 + math::exp(-math::powi((lat.abs() - 50.0) / 12.0, 2)) * 900.0;
        let dry = if land && (15.0..35.0).contains(&lat.abs()) { 0.15 } else { 1.0 };
        c.lat.push(lat);
        c.lon.push(lon);
        c.tm.push(tm);
        c.precip.push((150.0 + wet) * dry);
        sea.push(!land);
        hs.push(if land { 400.0 + 600.0 * math::exp(-math::powi((lon + 100.0) / 8.0, 2)) } else { 0.0 });
    }
    c.sea = Some(sea);
    c.h = Some(hs);
    (c, PlanetParams::earth())
}

/// Tidally locked world: hot day side, cold night side, substellar point at lon 0.
pub fn tidally_locked(n: usize) -> (ClimateColumns, PlanetParams) {
    let mut c = ClimateColumns::default();
    let (mut sea, mut hs) = (Vec::new(), Vec::new());
    for (lat, lon) in fibonacci_points(n) {
        let cz = math::cos(math::to_rad(lat)) * math::cos(math::to_rad(lon));
        c.lat.push(lat);
        c.lon.push(lon);
        c.tm.push(220.0 + 90.0 * cz.max(0.0));
        c.precip.push(if cz > 0.3 { 1500.0 * cz } else { 50.0 });
        sea.push(!is_land(lat, lon));
        hs.push(0.0);
    }
    c.sea = Some(sea);
    c.h = Some(hs);
    let p = PlanetParams { tidally_locked: true, rotation_h: 400.0, year_h: 400.0, obliquity_deg: 0.0, ..PlanetParams::earth() };
    (c, p)
}

/// A world without water: precipitation 0 everywhere, thin air.
pub fn dry_planet(n: usize) -> (ClimateColumns, PlanetParams) {
    let (mut c, _) = earth_like(n);
    c.precip.iter_mut().for_each(|p| *p = 0.0);
    c.sea = Some(vec![false; c.lat.len()]);
    c.tm.iter_mut().for_each(|t| *t -= 60.0);
    let p = PlanetParams { pressure_bar: 0.006, rotation_h: 24.6, year_h: 687.0 * 24.0, obliquity_deg: 25.2, gravity_g: 0.38, radius_km: 3390.0, lapse_k_per_km: DRY_LAPSE_K_PER_KM, ..PlanetParams::earth() };
    (c, p)
}

/// Slow rotator (solar day > 48 h): day of 24 weather hours, slow diurnal term.
pub fn slow_rotator(n: usize) -> (ClimateColumns, PlanetParams) {
    let (c, _) = earth_like(n);
    (c, PlanetParams { rotation_h: 600.0, year_h: 200.0 * 24.0, ..PlanetParams::earth() })
}

// ------------------------------------------------------------------------------ spec fixtures (p4 8)

/// Regular grid of cell centres (p4 8): lat -90 + (i + 0.5) step, lon -180 + (j + 0.5) step.
pub fn spec_grid(step_deg: f64) -> Vec<(f64, f64)> {
    let step = if step_deg.is_finite() && step_deg > 0.0 { step_deg.min(90.0) } else { 6.0 };
    let (ni, nj) = ((180.0 / step) as usize, (360.0 / step) as usize);
    let mut out = Vec::with_capacity(ni * nj);
    for i in 0..ni {
        for j in 0..nj {
            out.push((-90.0 + (i as f64 + 0.5) * step, -180.0 + (j as f64 + 0.5) * step));
        }
    }
    out
}

/// Sea mask (p4 8, radians): sin(2 lon + 0.6) cos lat + 0.55 sin(3 lat + lon) + 0.25 cos(5 lon - 2 lat) < 0.42.
pub fn spec_is_sea(lat: f64, lon: f64) -> bool {
    let (r, o) = (math::to_rad(lat), math::to_rad(lon));
    math::sin(2.0 * o + 0.6) * math::cos(r) + 0.55 * math::sin(3.0 * r + o) + 0.25 * math::cos(5.0 * o - 2.0 * r) < 0.42
}

fn spec_columns(n: usize) -> ClimateColumns {
    ClimateColumns {
        lat: Vec::with_capacity(n),
        lon: Vec::with_capacity(n),
        tm: Vec::with_capacity(n),
        tj: Some(Vec::with_capacity(n)),
        td: Some(Vec::with_capacity(n)),
        precip: Vec::with_capacity(n),
        sea: Some(Vec::with_capacity(n)),
        h: Some(Vec::with_capacity(n)),
        ..ClimateColumns::default()
    }
}

#[allow(clippy::too_many_arguments)]
fn push_cell(c: &mut ClimateColumns, lat: f64, lon: f64, tm: f64, tj: f64, td: f64, precip: f64, sea: bool, h: f64) {
    c.lat.push(lat);
    c.lon.push(lon);
    c.tm.push(tm);
    if let Some(v) = c.tj.as_mut() {
        v.push(tj);
    }
    if let Some(v) = c.td.as_mut() {
        v.push(td);
    }
    c.precip.push(precip);
    if let Some(v) = c.sea.as_mut() {
        v.push(sea);
    }
    if let Some(v) = c.h.as_mut() {
        v.push(h);
    }
}

/// p4 earth_like(step): tm = 300.15 - 45 sin^2(lat); amp = 2 + 6|sin lat| (sea) or 3 + 24|sin lat|
/// (land); tj = tm + sgn amp, td = tm - sgn amp; precip = (250 + 1900 exp(-(|lat|/11)^2) +
/// 850 exp(-((|lat| - 48)/15)^2)) x 0.75 on land; h = 0 sea, 350 land. Planet: R 6371, g 1,
/// rot 23.9345 h, year 365.2422 d, obl 23.44, 1 bar.
pub fn spec_earth_like(step_deg: f64) -> (ClimateColumns, PlanetParams) {
    let grid = spec_grid(step_deg);
    let mut c = spec_columns(grid.len());
    for (lat, lon) in grid {
        let s = math::sin(math::to_rad(lat));
        let sea = spec_is_sea(lat, lon);
        let tm = 273.15 + 27.0 - 45.0 * s * s;
        let amp = if sea { 2.0 + 6.0 * s.abs() } else { 3.0 + 24.0 * s.abs() };
        let sgn = if lat >= 0.0 { 1.0 } else { -1.0 };
        let al = lat.abs();
        let mut p = 250.0 + 1900.0 * math::exp(-math::powi(al / 11.0, 2)) + 850.0 * math::exp(-math::powi((al - 48.0) / 15.0, 2));
        if !sea {
            p *= 0.75;
        }
        push_cell(&mut c, lat, lon, tm, tm + sgn * amp, tm - sgn * amp, p, sea, if sea { 0.0 } else { 350.0 });
    }
    (c, PlanetParams::earth())
}

/// p4 tidally_locked(step, period_days): mu = cos lat cos lon; tm = 250 + 45 max(mu, 0)^0.5 - 18 [mu < 0];
/// tj = td = tm; precip = 60 + 2400 max(mu, 0)^2; all sea, h 0. Planet: R 7100, g 1.1, rot = year =
/// period; obl 0; locked.
pub fn spec_tidally_locked(step_deg: f64, period_days: f64) -> (ClimateColumns, PlanetParams) {
    let grid = spec_grid(step_deg);
    let mut c = spec_columns(grid.len());
    for (lat, lon) in grid {
        let mu = math::cos(math::to_rad(lat)) * math::cos(math::to_rad(lon));
        let tm = 250.0 + 45.0 * math::sqrt(mu.max(0.0)) - if mu < 0.0 { 18.0 } else { 0.0 };
        push_cell(&mut c, lat, lon, tm, tm, tm, 60.0 + 2400.0 * mu.max(0.0) * mu.max(0.0), true, 0.0);
    }
    let p = PlanetParams {
        radius_km: 7100.0,
        gravity_g: 1.1,
        lapse_k_per_km: 6.5 * 1.1,
        rotation_h: period_days * 24.0,
        year_h: period_days * 24.0,
        obliquity_deg: 0.0,
        tidally_locked: true,
        ..PlanetParams::earth()
    };
    (c, p)
}

/// p4 dry_planet(step): tm = 215 - 45 sin^2(lat), amp = 28|sin lat|; precip 0; all land, h 0. Planet:
/// R 3390, g 0.38, rot 24.62 h, year 687 d, obl 25.2, 0.006 bar.
pub fn spec_dry_planet(step_deg: f64) -> (ClimateColumns, PlanetParams) {
    let grid = spec_grid(step_deg);
    let mut c = spec_columns(grid.len());
    for (lat, lon) in grid {
        let s = math::sin(math::to_rad(lat));
        let tm = 215.0 - 45.0 * s * s;
        let amp = 28.0 * s.abs();
        let sgn = if lat >= 0.0 { 1.0 } else { -1.0 };
        push_cell(&mut c, lat, lon, tm, tm + sgn * amp, tm - sgn * amp, 0.0, false, 0.0);
    }
    let p = PlanetParams {
        radius_km: 3390.0,
        gravity_g: 0.38,
        rotation_h: 24.62,
        year_h: 687.0 * 24.0,
        obliquity_deg: 25.2,
        pressure_bar: 0.006,
        lapse_k_per_km: DRY_LAPSE_K_PER_KM,
        ..PlanetParams::earth()
    };
    (c, p)
}

/// p4 slow_rotator(step): spec_earth_like with rot 600 h, year 200 d, obl 5, R 6000.
pub fn spec_slow_rotator(step_deg: f64) -> (ClimateColumns, PlanetParams) {
    let (c, p) = spec_earth_like(step_deg);
    (c, PlanetParams { rotation_h: 600.0, year_h: 200.0 * 24.0, obliquity_deg: 5.0, radius_km: 6000.0, ..p })
}
