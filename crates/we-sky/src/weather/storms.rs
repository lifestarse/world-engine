//! The synoptic storm catalogue (p4 3.14): a deterministic function of (seed, birth day). Extratropical
//! and tropical cyclones with birth climatology, tracks, life cycle, land decay, recurvature, fronts and
//! wind/pressure/rain/cloud footprints.

use crate::astro::{dot, unit};
use crate::weather::climate::{wrap_lon, CellSample, ClimateMap};
use crate::weather::physics::{ah77_deficit_hpa, coriolis, rossby_radius_km, PA_PER_BAR};
use crate::weather::planet::PlanetParams;
use serde::{Deserialize, Serialize};
use we_core::math::{self, PI};
use we_core::rng::{Domain, SeqRng, Stream};

/// RNG domain of storm births: `seed.domain(STORMS_DOMAIN).sub(birth_day)`.
pub const STORMS_DOMAIN: Domain = Domain("sky.weather.storms");
/// [NEW] RNG domain of storm names (p4 8: "named storms via a seeded name table (index only, no prose)").
/// A separate domain, so naming never shifts the birth/track draws.
pub const STORM_NAMES_DOMAIN: Domain = Domain("sky.weather.storm_names");
/// [NEW] Size of the abstract storm-name table. Consumers map the index into a locale name list
/// (index mod list length). [unverified]
pub const STORM_NAME_TABLE: u32 = 4096;

/// [NEW] Seeded name index of a storm: a pure function of (weather stream, id), in [0, STORM_NAME_TABLE).
pub fn storm_name_index(seed: Stream, id: StormId) -> u32 {
    let kind: u8 = match id.kind {
        StormKind::Extratropical => 0,
        StormKind::Tropical => 1,
    };
    seed.domain(STORM_NAMES_DOMAIN).below(
        (id.birth_day, kind, id.ordinal),
        u64::from(STORM_NAME_TABLE),
    ) as u32
}

pub const COARSE_DEG: f64 = 10.0;
pub const PHASES: usize = 12;
/// Tropical cyclone genesis SST threshold, C.
pub const SST_TC_C: f64 = 26.5;
pub const TC_MIN_LAT: f64 = 5.0;
/// Reference: calibrated to about 5 extratropical cyclones a day under the Earth's climate; the birth
/// weights scale it with the planet's gradients, rotation, water and air.
pub const ETC_RATE_PER_DAY: f64 = 0.52;
/// Reference: calibrated to about 90 tropical cyclones a year under the Earth's climate; scaled the
/// same way.
pub const TC_RATE_PER_DAY: f64 = 0.225;
pub const ETC_LIFE_H: (f64, f64) = (72.0, 168.0);
pub const TC_LIFE_H: (f64, f64) = (96.0, 288.0);
pub const NODE_H: f64 = 6.0;
pub const MAX_LIFE_H: f64 = 288.0;
/// Reference: sidereal day of the Earth, h, the storm birth weights are calibrated at.
pub const REFERENCE_ROTATION_H: f64 = 23.9345;
/// Reference: obliquity of the Earth, degrees, the seasonal amplitudes of [`season_terms`] are given at.
pub const REFERENCE_OBLIQUITY_DEG: f64 = 23.44;
/// Birth latitude limit (p4 7.5 fixed: the first node is clamped like the rest).
pub const MAX_STORM_LAT: f64 = 85.0;

#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StormKind {
    Extratropical,
    Tropical,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Front {
    Cold,
    Warm,
}

/// Storm id: (birth day, kind, ordinal), totally ordered.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct StormId {
    pub birth_day: i64,
    pub kind: StormKind,
    pub ordinal: u16,
}

#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StormNode {
    pub t_h: f64,
    pub lat: f64,
    /// Unwrapped.
    pub lon: f64,
    pub intensity: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Storm {
    pub id: StormId,
    pub kind: StormKind,
    pub born_h: f64,
    pub life_h: f64,
    pub end_h: f64,
    pub radius_km: f64,
    pub rmax_km: f64,
    pub dp_hpa: f64,
    pub vmax_ms: f64,
    pub nodes: Vec<StormNode>,
    pub hemisphere: f64,
    /// [NEW] Seeded name index (see storm_name_index).
    #[serde(default)]
    pub name_index: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct BirthRow {
    cum_e: Vec<f64>,
    cum_t: Vec<f64>,
    rate_e: f64,
    rate_t: f64,
}

/// One storm field sample at a point.
#[derive(Copy, Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct StormEffect {
    pub d_t: f64,
    pub d_p: f64,
    pub du: f64,
    pub dv: f64,
    pub rain_mm_h: f64,
    pub cloud: f64,
    pub front: Option<Front>,
    pub kind: Option<StormKind>,
    pub best_wind: f64,
}

/// A storm prepared for evaluation at one time.
#[derive(Clone, Debug)]
pub struct ActiveStorm {
    pub c: [f64; 3],
    pub along: [f64; 3],
    pub rr: f64,
    pub rm: f64,
    pub intensity: f64,
    pub cos_reach: f64,
    pub lat: f64,
    pub lon: f64,
    pub storm_index: (i64, usize),
}

/// Public listing row.
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StormListing {
    pub id: StormId,
    pub kind: StormKind,
    pub lat: f64,
    /// Wrapped.
    pub lon: f64,
    pub intensity: f64,
    /// vmax x intensity.
    pub wind_ms: f64,
    pub pressure_deficit_hpa: f64,
    pub radius_km: f64,
    /// Saffir-Simpson category (tropical) or 0. [NEW]
    pub category: u8,
    /// [NEW] Seeded name index of the storm (p4 8).
    pub name_index: u32,
}

/// Season terms of a cell (p4 3.5 step 1), shared with the engine.
pub fn season_terms(c: &CellSample, lat: f64, p: &PlanetParams, locked: bool) -> (f64, f64) {
    if locked {
        return (0.0, 0.0);
    }
    let (a, b) = match (c.tj, c.td) {
        (Some(tj), Some(td)) => ((tj - td) / 2.0, (tj + td) / 2.0 - c.tm),
        _ => {
            let press = p.pressure_bar.max(1e-3);
            let amp = if c.sea { 5.0 } else { 17.0 } * math::sin(math::to_rad(lat));
            (
                amp * p.obliquity_deg / REFERENCE_OBLIQUITY_DEG
                    * math::powf(press, -0.3).clamp(0.15, 1.4),
                0.0,
            )
        }
    };
    limit_season(a, b, c.tm)
}

/// Seasonal swing at most 40 % of the mean temperature in kelvin.
pub fn limit_season(a: f64, b: f64, tm: f64) -> (f64, f64) {
    let total = a.abs() + b.abs();
    let limit = 0.4 * tm;
    if total > limit {
        (a * limit / total, b * limit / total)
    } else {
        (a, b)
    }
}

/// Seasonal lag: 2 pi min((2 sea | 1 land) month_h / year_h, 0.2), 0 when locked.
pub fn season_lag(sea: bool, month_h: f64, year_h: f64, locked: bool) -> f64 {
    if locked {
        0.0
    } else {
        2.0 * PI * ((if sea { 2.0 } else { 1.0 }) * month_h / year_h).min(0.2)
    }
}

/// The catalogue (birth table plus generator; generation is cached by the engine).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StormCatalog {
    seed: Stream,
    day_h: f64,
    year_h: f64,
    radius_km: f64,
    rotation_h: f64,
    pressure_bar: f64,
    r_dry: f64,
    grid: Vec<(f64, f64, CellSample, f64, f64)>,
    table: Vec<BirthRow>,
}

const NLAT: usize = 18;
const NLON: usize = 36;

impl StormCatalog {
    pub fn new(
        cmap: &ClimateMap,
        p: &PlanetParams,
        seed: Stream,
        day_h: u32,
        month_h: f64,
        locked: bool,
    ) -> StormCatalog {
        let mut grid = Vec::with_capacity(NLAT * NLON);
        for a in 0..NLAT {
            let la = -90.0 + (a as f64 + 0.5) * COARSE_DEG;
            for o in 0..NLON {
                let lo = -180.0 + (o as f64 + 0.5) * COARSE_DEG;
                let c = cmap.sample(la, lo);
                let (sa, sb) = season_terms(&c, la, p, locked);
                grid.push((la, lo, c, sa, sb));
            }
        }
        let km_deg = PI * p.radius_km / 180.0;
        let rot_rel = (REFERENCE_ROTATION_H / p.rotation_h.abs()).clamp(0.0, 4.0);
        let press = p.pressure_bar.clamp(0.0, 3.0);
        let air = press / (press + 0.05);
        let total_area: f64 = grid.iter().map(|g| math::cos(math::to_rad(g.0))).sum();
        let mut table = Vec::with_capacity(PHASES);
        for ph in 0..PHASES {
            let phase = (ph as f64 + 0.5) / PHASES as f64;
            let temps: Vec<f64> = grid
                .iter()
                .map(|(_, _, c, a, b)| {
                    let th =
                        2.0 * PI * (phase - 0.25) - season_lag(c.sea, month_h, p.year_h, locked);
                    c.tm + a * math::cos(th) + b * math::cos(2.0 * th)
                })
                .collect();
            let mut we = Vec::with_capacity(grid.len());
            let mut wt = Vec::with_capacity(grid.len());
            for a in 0..NLAT {
                for o in 0..NLON {
                    let (la, _, c, _, _) = &grid[a * NLON + o];
                    let area = math::cos(math::to_rad(*la));
                    let t = temps[a * NLON + o];
                    let tn = temps[(a + 1).min(NLAT - 1) * NLON + o];
                    let ts = temps[a.saturating_sub(1) * NLON + o];
                    let te = temps[a * NLON + (o + 1) % NLON];
                    let tw = temps[a * NLON + (o + NLON - 1) % NLON];
                    let dy = (((a + 1).min(NLAT - 1) - a.saturating_sub(1)) as f64
                        * COARSE_DEG
                        * km_deg)
                        .max(1.0);
                    let dx = (2.0 * COARSE_DEG * km_deg * area).max(1.0);
                    let grad = math::hypot((tn - ts) / dy, (te - tw) / dx) * 1000.0;
                    let sinl = math::sin(math::to_rad(*la)).abs();
                    let wet = if c.precip > 0.0 { 1.0 } else { 0.25 };
                    let fc = (sinl / 0.5).min(1.0) * rot_rel;
                    let baro = (grad - 2.0).max(0.0) / 6.0;
                    we.push(area * baro * fc * wet * air);
                    let sst = t - 273.15;
                    let ok = c.sea && la.abs() >= 5.0 && la.abs() <= 35.0;
                    let tc = if ok {
                        area * (sst - SST_TC_C).max(0.0) * (sinl / 0.2).min(1.0) * rot_rel
                    } else {
                        0.0
                    };
                    wt.push(if cmap.wet { tc } else { 0.0 });
                }
            }
            let scale = f64::from(day_h) / 24.0;
            let rate_e =
                (ETC_RATE_PER_DAY * we.iter().sum::<f64>() / total_area * 18.0).min(14.0) * scale;
            let rate_t =
                (TC_RATE_PER_DAY * wt.iter().sum::<f64>() / total_area * 18.0).min(2.0) * scale;
            let cum = |w: &[f64]| {
                let mut s = 0.0;
                w.iter()
                    .map(|x| {
                        s += x;
                        s
                    })
                    .collect::<Vec<f64>>()
            };
            table.push(BirthRow {
                cum_e: cum(&we),
                cum_t: cum(&wt),
                rate_e,
                rate_t,
            });
        }
        StormCatalog {
            seed,
            day_h: f64::from(day_h),
            year_h: p.year_h,
            radius_km: p.radius_km,
            rotation_h: p.rotation_h,
            pressure_bar: p.pressure_bar,
            r_dry: p.r_dry,
            grid,
            table,
        }
    }

    /// Birth rates (extratropical, tropical) per weather day at a year phase.
    pub fn rates_at_phase(&self, phase: f64) -> (f64, f64) {
        let row = &self.table[((phase * PHASES as f64).floor() as usize) % PHASES];
        (row.rate_e, row.rate_t)
    }

    pub fn land_at(&self, lat: f64, lon: f64) -> bool {
        let a = (((lat + 90.0) / COARSE_DEG).floor() as i64).clamp(0, NLAT as i64 - 1) as usize;
        let o = ((crate::astro::pymod(lon + 180.0, 360.0) / COARSE_DEG).floor() as usize) % NLON;
        !self.grid[a * NLON + o].2.sea
    }

    fn norm_at_phase(&self, cell: usize, phase: f64, month_h: f64, locked: bool) -> f64 {
        let (_, _, c, a, b) = &self.grid[cell];
        let th = 2.0 * PI * (phase - 0.25) - season_lag(c.sea, month_h, self.year_h, locked);
        c.tm + a * math::cos(th) + b * math::cos(2.0 * th)
    }

    /// Storms born on weather day `day` (pure in (seed, day)).
    pub fn generate(&self, day: i64, month_h: f64, locked: bool) -> Vec<Storm> {
        let mut rng = self.seed.domain(STORMS_DOMAIN).sub(day).seq();
        let t0 = day as f64 * self.day_h;
        let phase = crate::astro::pymod(t0 / self.year_h, 1.0);
        let row = &self.table[((phase * PHASES as f64).floor() as usize) % PHASES];
        let mut out = Vec::new();
        for (kind, rate, cum) in [
            (StormKind::Extratropical, row.rate_e, &row.cum_e),
            (StormKind::Tropical, row.rate_t, &row.cum_t),
        ] {
            let mut count = if rate > 0.0 { rng.poisson(rate) } else { 0 };
            let last = cum.last().copied().unwrap_or(0.0);
            if last <= 0.0 {
                count = 0;
            }
            for n in 0..count.min(u64::from(u16::MAX)) {
                let u = rng.unit() * last;
                let cell = cum.partition_point(|&x| x < u).min(cum.len() - 1);
                let (clat, clon, _, _, _) = self.grid[cell];
                let mut lat = clat + rng.range_f64(-5.0, 5.0);
                let lon = clon + rng.range_f64(-5.0, 5.0);
                if kind == StormKind::Tropical && lat.abs() < TC_MIN_LAT {
                    lat = (2.0 * TC_MIN_LAT - lat.abs()).copysign(clat);
                }
                let lat = lat.clamp(-MAX_STORM_LAT, MAX_STORM_LAT);
                let born = t0 + rng.range_f64(0.0, self.day_h);
                let id = StormId {
                    birth_day: day,
                    kind,
                    ordinal: n as u16,
                };
                out.push(self.track(&mut rng, id, lat, lon, born, cell, phase, month_h, locked));
            }
        }
        out
    }

    fn track(
        &self,
        rng: &mut SeqRng,
        id: StormId,
        lat: f64,
        lon: f64,
        born: f64,
        cell: usize,
        phase: f64,
        month_h: f64,
        locked: bool,
    ) -> Storm {
        let rkm = self.radius_km;
        let deg_per_h = |ms: f64| ms * 3.6 / (PI * rkm / 180.0);
        let p_rel = self.pressure_bar.clamp(0.01, 5.0);
        let sgn = if lat >= 0.0 { 1.0 } else { -1.0 };
        let rot = if self.rotation_h > 0.0 { 1.0 } else { -1.0 };
        let tropical = id.kind == StormKind::Tropical;
        let (life, dp, vmax, radius, rmax, ue, vn);
        if !tropical {
            life = rng.range_f64(ETC_LIFE_H.0, ETC_LIFE_H.1);
            dp = (10.0 + 35.0 * rng.beta(2.0, 4.0)) * p_rel;
            let air_density = PA_PER_BAR * p_rel
                / (self.r_dry * self.norm_at_phase(cell, phase, month_h, locked));
            vmax = 0.62 * math::sqrt(dp * 100.0 / (air_density * core::f64::consts::E));
            radius = rossby_radius_km(lat.abs().max(15.0), self.rotation_h)
                .clamp(250.0, 1600.0f64.min(0.35 * rkm).max(250.0));
            ue = rot * rng.range_f64(7.0, 15.0);
            vn = sgn * rng.range_f64(0.5, 3.0);
            rmax = radius;
        } else {
            life = rng.range_f64(TC_LIFE_H.0, TC_LIFE_H.1);
            let sst = self.norm_at_phase(cell, phase, month_h, locked) - 273.15;
            let pot = (30.0 + 9.0 * (sst - SST_TC_C)).clamp(25.0, 85.0);
            vmax = (pot * (0.45 + 0.55 * rng.beta(1.6, 2.4))).clamp(18.0, 85.0);
            dp = ah77_deficit_hpa(vmax) * p_rel;
            radius = rng
                .range_f64(250.0, 550.0)
                .clamp(100.0, (0.2 * rkm).max(100.0));
            rmax = (radius * rng.range_f64(0.08, 0.16)).clamp(15.0, 120.0);
            ue = -rot * rng.range_f64(3.0, 7.0);
            vn = sgn * rng.range_f64(1.0, 3.0);
        }
        let steps = (life / NODE_H).floor() as usize + 1;
        let (mut la, mut lo) = (lat, lon);
        let mut land_h = 0.0;
        let recurve = rng.range_f64(0.35, 0.6);
        let mut nodes = Vec::with_capacity(steps + 1);
        for i in 0..=steps {
            let frac = (i as f64 * NODE_H / life).min(1.0);
            let shape = math::powf(
                math::sin(PI * frac).max(0.0),
                if tropical { 1.3 } else { 1.0 },
            );
            let decay = if tropical {
                if self.land_at(la, lo) {
                    land_h += NODE_H;
                }
                math::exp(-land_h / 14.0)
            } else {
                1.0
            };
            nodes.push(StormNode {
                t_h: born + i as f64 * NODE_H,
                lat: la,
                lon: lo,
                intensity: (shape * decay).max(0.0),
            });
            let (e, v) = if tropical && frac > recurve {
                (-ue * 1.2, vn * 1.6)
            } else {
                (ue, vn)
            };
            la = (la + deg_per_h(v) * NODE_H).clamp(-MAX_STORM_LAT, MAX_STORM_LAT);
            lo += deg_per_h(e) * NODE_H / math::cos(math::to_rad(la)).max(0.15);
        }
        Storm {
            id,
            kind: id.kind,
            born_h: born,
            life_h: life,
            end_h: born + life,
            radius_km: radius,
            rmax_km: rmax,
            dp_hpa: dp,
            vmax_ms: vmax,
            nodes,
            hemisphere: if coriolis(lat, self.rotation_h) >= 0.0 {
                1.0
            } else {
                -1.0
            },
            name_index: storm_name_index(self.seed, id),
        }
    }

    /// Birth days whose storms may be alive at t.
    pub fn birth_days_for(&self, t: f64) -> core::ops::RangeInclusive<i64> {
        let d1 = (t / self.day_h).floor() as i64;
        let d0 = ((t - MAX_LIFE_H) / self.day_h).floor() as i64;
        d0..=d1
    }

    pub fn radius_km(&self) -> f64 {
        self.radius_km
    }
}

/// Position at t: (lat, lon, intensity, dlat, dlon of the segment), None outside the life.
pub fn position(s: &Storm, t: f64) -> Option<(f64, f64, f64, f64, f64)> {
    let n0 = s.nodes.first()?;
    if t < n0.t_h || t > s.end_h || s.nodes.len() < 2 {
        return None;
    }
    let i = (((t - n0.t_h) / NODE_H).floor() as usize).min(s.nodes.len() - 2);
    let (a, b) = (&s.nodes[i], &s.nodes[i + 1]);
    let f = ((t - a.t_h) / NODE_H).clamp(0.0, 1.0);
    Some((
        a.lat + f * (b.lat - a.lat),
        a.lon + f * (b.lon - a.lon),
        a.intensity + f * (b.intensity - a.intensity),
        b.lat - a.lat,
        b.lon - a.lon,
    ))
}

/// Prepare one storm for evaluation at t (None if inactive or intensity <= 0.01).
pub fn prepare(s: &Storm, t: f64, radius_km: f64, key: (i64, usize)) -> Option<ActiveStorm> {
    let (la, lo, inten, dla, dlo) = position(s, t)?;
    if inten <= 0.01 {
        return None;
    }
    let c = unit(la, lo);
    let (pr, lr) = (math::to_rad(la), math::to_rad(lo));
    let east = [-math::sin(lr), math::cos(lr), 0.0];
    let north = [
        -math::sin(pr) * math::cos(lr),
        -math::sin(pr) * math::sin(lr),
        math::cos(pr),
    ];
    let de = dlo * math::cos(pr);
    let mut nrm = math::hypot(de, dla);
    if nrm == 0.0 {
        nrm = 1.0;
    }
    let along = [
        (de * east[0] + dla * north[0]) / nrm,
        (de * east[1] + dla * north[1]) / nrm,
        (de * east[2] + dla * north[2]) / nrm,
    ];
    let rr = s.radius_km / radius_km;
    let reach = (3.5 * rr).min(1.5);
    Some(ActiveStorm {
        c,
        along,
        rr,
        rm: s.rmax_km / radius_km,
        intensity: inten,
        cos_reach: math::cos(reach),
        lat: la,
        lon: lo,
        storm_index: key,
    })
}

/// Contribution of every active storm at unit vector x (local basis east/north).
pub fn effect(
    active: &[(ActiveStorm, &Storm)],
    x: [f64; 3],
    east: [f64; 3],
    north: [f64; 3],
) -> StormEffect {
    effect_of(active.iter().map(|(a, s)| (a, *s)), x, east, north)
}

/// \[NEW\] [`effect`] of storms that stand elsewhere.
pub(super) fn effect_of<'a>(
    active: impl Iterator<Item = (&'a ActiveStorm, &'a Storm)>,
    x: [f64; 3],
    east: [f64; 3],
    north: [f64; 3],
) -> StormEffect {
    let mut e = StormEffect::default();
    let mut deepest: f64 = 0.0;
    for (a, s) in active {
        let d = dot(a.c, x);
        if d < a.cos_reach {
            continue;
        }
        let r = math::acos(d.clamp(-1.0, 1.0));
        let q = r / a.rr;
        let gauss = math::exp(-q * q);
        let o = [x[0] - a.c[0] * d, x[1] - a.c[1] * d, x[2] - a.c[2] * d];
        let xi = dot(o, a.along) / a.rr;
        let inten = a.intensity;
        let drop = s.dp_hpa * inten * gauss;
        e.d_p -= drop;
        deepest = deepest.max(drop);
        let (speed, rate, cl);
        if s.kind == StormKind::Tropical {
            let ratio = r / a.rm.max(1e-9);
            let mut sp = s.vmax_ms
                * inten
                * if ratio < 1.0 {
                    ratio
                } else {
                    math::powf(ratio, -0.6)
                };
            sp *= math::exp(-math::powi(q / 2.2, 4));
            speed = sp;
            e.d_t += inten * gauss;
            rate = 3.0 * inten * math::exp(-math::powi(q / 0.8, 2));
            cl = 0.75 * inten * math::exp(-math::powi(q / 1.2, 2));
        } else {
            speed = s.vmax_ms * inten * q * math::exp(0.5 * (1.0 - q * q));
            e.d_t += 5.5 * inten * xi * math::exp(-0.5 * q * q);
            let band = math::exp(-math::powi((xi + 0.35) / 0.22, 2))
                + 0.6 * math::exp(-math::powi((xi - 0.55) / 0.3, 2));
            rate = inten * (0.35 * gauss + 1.1 * band * math::exp(-0.35 * q * q));
            cl = 0.7 * inten * math::exp(-0.45 * q * q);
            if q < 1.6 && inten > 0.25 {
                if (xi + 0.35).abs() < 0.14 {
                    e.front = Some(Front::Cold);
                } else if (xi - 0.55).abs() < 0.14 && e.front.is_none() {
                    e.front = Some(Front::Warm);
                }
            }
        }
        e.rain_mm_h += rate;
        e.cloud += cl;
        if r > 1e-9 {
            let div = if r > 1e-6 { r } else { 1.0 };
            let t = [
                (a.c[1] * o[2] - a.c[2] * o[1]) / div,
                (a.c[2] * o[0] - a.c[0] * o[2]) / div,
                (a.c[0] * o[1] - a.c[1] * o[0]) / div,
            ];
            let mut tn = crate::astro::norm(t);
            if tn == 0.0 {
                tn = 1.0;
            }
            e.du += s.hemisphere * speed * dot(t, east) / tn;
            e.dv += s.hemisphere * speed * dot(t, north) / tn;
        }
        if speed > e.best_wind {
            e.best_wind = speed;
            e.kind = Some(s.kind);
        }
    }
    e.d_p = e.d_p.max(-1.25 * deepest);
    let total = math::hypot(e.du, e.dv);
    if e.best_wind > 0.0 && total > 1.15 * e.best_wind {
        e.du *= 1.15 * e.best_wind / total;
        e.dv *= 1.15 * e.best_wind / total;
    }
    e.cloud = e.cloud.min(1.0);
    e
}

/// Listing row of one active storm.
pub fn listing_row(a: &ActiveStorm, s: &Storm) -> StormListing {
    StormListing {
        id: s.id,
        kind: s.kind,
        lat: a.lat,
        lon: wrap_lon(a.lon),
        intensity: a.intensity,
        wind_ms: s.vmax_ms * a.intensity,
        pressure_deficit_hpa: s.dp_hpa * a.intensity,
        radius_km: s.radius_km,
        category: if s.kind == StormKind::Tropical {
            crate::weather::physics::saffir_simpson(s.vmax_ms * a.intensity)
        } else {
            0
        },
        name_index: s.name_index,
    }
}
