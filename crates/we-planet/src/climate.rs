//! Climate per cell (s03 3.12; Python `sim/planet/climate.py`).
//!
//! Fixes and additions of the Rust model: the latitude table is interpolated linearly instead of
//! rounded to whole degrees (7.5); the two solstice columns are named after what they are
//! (`t_north_summer` = declination +obliquity, `t_south_summer` = -obliquity); the lapse rate is
//! returned so refinement uses the same value (7.8); [NEW] (8.5) twelve monthly temperatures with an
//! orbital-distance term and twelve monthly precipitation shares with a migrating ITCZ.

use crate::consts::{SIGMA, S_E};
use crate::grid::{dot, Grid};
use crate::ocean::{self, Ocean};
use crate::records::*;
use we_core::math::{self, clamp, powf, sqrt};

/// Climate columns in kelvin and mm/yr.
#[derive(Clone, Debug, PartialEq)]
pub struct Climate {
    pub tm: Vec<f64>,
    /// Northern-summer solstice (declination +obliquity), Python "t_jul".
    pub t_north_summer: Vec<f64>,
    /// Southern-summer solstice (declination -obliquity), Python "t_jan".
    pub t_south_summer: Vec<f64>,
    /// [NEW] Monthly means, K. Month m has declination `obl*sin(2 pi (m + 0.5)/12)`.
    pub months: Vec<[f64; 12]>,
    /// [NEW] Share of the annual precipitation falling in each month (sums to 1).
    pub precip_share: Vec<[f64; 12]>,
    pub precip: Vec<f64>,
    pub pet: Vec<f64>,
    pub runoff: Vec<f64>,
    pub wind_u: Vec<f64>,
    pub wind_v: Vec<f64>,
    pub hadley_deg: f64,
    /// Lapse rate used for elevation, K/km.
    pub lapse_k_per_km: f64,
    /// \[NEW\] What the sea carries; None where no water is liquid.
    pub ocean: Option<Ocean>,
}

impl Climate {
    /// Warmest of the annual mean, both solstices and the twelve months of cell `i`, K (boiling
    /// ground, s03 3.13 with the [NEW] months of 8.5).
    pub fn warmest(&self, i: usize) -> f64 {
        let m = self.months[i]
            .iter()
            .copied()
            .fold(f64::NEG_INFINITY, f64::max);
        self.tm[i]
            .max(self.t_north_summer[i])
            .max(self.t_south_summer[i])
            .max(m)
    }
}

/// [NEW] Effective obliquity, degrees in 0..=90: a tilt above 90 degrees is the same insolation
/// geometry as `180 - obliquity` with retrograde spin (declination `asin(sin eps sin L)` is equal for
/// eps and 180 - eps; we-sky maps eps > 90 the same way, ARCHITECTURE 12.5). The s03 3.12 formula
/// feeds the obliquity straight in as a declination, which for eps > 90 makes cos(delta) negative
/// and zeroes the insolation.
pub fn effective_obliquity_deg(obliquity_deg: f64) -> f64 {
    let e = clamp(obliquity_deg, 0.0, 180.0);
    if e > 90.0 {
        180.0 - e
    } else {
        e
    }
}

/// Lapse of air over condensed water as a share of the dry adiabat g/cp. \[unverified\]
pub const WET_LAPSE_SHARE: f64 = 2.0 / 3.0;

/// Daily insolation relative to the global mean = 1.
pub fn daily_insolation(phi: f64, delta: f64) -> f64 {
    let phi = clamp(phi, -1.5691, 1.5691);
    let c = clamp(-math::tan(phi) * math::tan(delta), -1.0, 1.0);
    let hh = math::acos(c);
    let q = (hh * math::sin(phi) * math::sin(delta)
        + math::cos(phi) * math::cos(delta) * math::sin(hh))
        / math::PI;
    4.0 * q.max(0.0)
}

/// Declination of month m (0..12) as a fraction of the obliquity.
pub fn month_phase(m: usize) -> f64 {
    math::sin(2.0 * math::PI * (m as f64 + 0.5) / 12.0)
}

/// [NEW] [unverified] Relative insolation factor (a/r)^2 of month m, normalized to a 12-month mean
/// of 1. `perihelion_deg` is the solar longitude of perihelion: 0 = month phase 0 (northern spring
/// equinox), 270 = month phase 9 (southern-summer solstice).
pub fn distance_factors(ecc: f64, perihelion_deg: f64) -> [f64; 12] {
    let mut f = [1.0; 12];
    for (m, x) in f.iter_mut().enumerate() {
        let r =
            1.0 - ecc * math::cos(2.0 * math::PI * (m as f64 + 0.5 - perihelion_deg / 30.0) / 12.0);
        *x = 1.0 / (r * r);
    }
    let mean: f64 = f.iter().sum::<f64>() / 12.0;
    for x in &mut f {
        *x /= mean;
    }
    f
}

/// Linear interpolation in a table indexed by integer latitude + 90 (s03 7.5 fix).
fn lat_interp(tab: &[f64], lat: f64) -> f64 {
    let x = clamp(lat + 90.0, 0.0, 180.0);
    let i0 = (x.floor() as usize).min(179);
    let f = x - i0 as f64;
    tab[i0] * (1.0 - f) + tab[i0 + 1] * f
}

/// Potential evapotranspiration of a year, mm, from the mean temperature (Holdridge 1967, biotemperature).
pub fn pet_mm_y(t_mean_c: f64) -> f64 {
    58.93 * clamp(t_mean_c, 0.0, 30.0)
}

/// Rain of a planet on the mean, mm a year, from its mean heat, K, and the share of sea.
pub fn mean_rain_mm(t_k: f64, sea_share: f64) -> f64 {
    clamp(1000.0 * math::exp(0.03 * (t_k - 288.0)), 30.0, 3000.0) * (0.15 + 0.85 * sea_share)
}

/// Range of the tides of the Earth as [`Body::tide_range_m`] counts it, m.
const EARTH_TIDE_M: f64 = 1.05;
/// The air holds so much less vapour for each kelvin.
const HOLDS_LESS: f64 = 0.065;

/// Vapour that water gives to the air at a heat in K, against that at 288 K: cold air takes little, and where it is warm the light
/// bounds it.
fn gives_off(t_k: f64) -> f64 {
    let takes = clamp(math::exp(0.065 * (t_k - 288.0)), 0.02, 1.0e3);
    2.0 * takes / (1.0 + takes)
}

/// \[A\] The ways in km on which the air takes on the seasons of land and those of the sea; of the air of a place so much came with the
/// wind, the rest from all around.
const TAKES_KM: (f64, f64) = (900.0, 500.0);
const WITH_WIND: f64 = 0.6;
/// \[A\] The top of the sea that the wind stirs, m, and what it gives to the air and the sky for each kelvin, W/(m2 K).
const STIRRED_M: f64 = 50.0;
const SEA_GIVES: f64 = 10.6;
/// \[A\] How much faster what a warm place loses grows with each kelvin: by the vapour of the sea, by that of the land, and where there is
/// no water by its glow alone; and the heat from which it counts, K.
const LOSES_MORE: [f64; 3] = [HOLDS_LESS, 0.03, 0.0104];
const WARM_K: f64 = 288.0;
/// \[A\] Heat of a year in C at which snow lies on over half of the summer, how sharply that turns, and the part of the swing it takes.
const SNOW_LIES: (f64, f64) = (-17.0, 3.0);
const SNOW_TAKES_OFF: f64 = 0.55;

/// \[NEW\] The part of the swing of the seasons that the sea has: its stirred top stores the warmth of the summer for the winter, the
/// more of it the shorter the year.
fn sea_swing(year_days: f64) -> f64 {
    let stores =
        2.0 * math::PI / (year_days.max(1.0e-3) * 86_400.0) * STIRRED_M * ocean::HOLDS_J_M3_K;
    SEA_GIVES / math::hypot(SEA_GIVES, stores)
}

/// \[NEW\] How warm a place gets that would stand at `t` K if it lost heat evenly: the warmer, the faster it glows and gives off vapour.
struct Settles([Vec<f64>; 3]);

impl Settles {
    fn new() -> Settles {
        Settles(LOSES_MORE.map(|k| {
            let mut over = 0.0;
            (0..=400)
                .map(|x| {
                    for _ in 0..8 {
                        let e = math::exp(k * over);
                        let gives = 0.5 * (over + (e - 1.0) / k);
                        over -= (gives - f64::from(x)) / (0.5 * (1.0 + e));
                    }
                    over
                })
                .collect()
        }))
    }
    fn at(&self, t: f64, kind: usize) -> f64 {
        let x = clamp(t - WARM_K, 0.0, 399.0);
        if x <= 0.0 {
            return t;
        }
        let (i, of) = (x.floor() as usize, &self.0[kind]);
        WARM_K + of[i] + (of[i + 1] - of[i]) * (x - i as f64) + (t - WARM_K - x)
    }
}

/// \[NEW\] The part of the swing of the seasons that the land of each cell has; `of_sea` is that of the sea: a shore that the wind
/// reaches from the sea has mild winters, one that it reaches from the land has those of the land.
fn far_from_sea(
    g: &Grid,
    sea: &[bool],
    up: &[Vec<(u32, f64)>],
    radius_km: f64,
    of_sea: f64,
) -> Vec<f64> {
    let step_km = g.edge * radius_km;
    let keeps = (
        math::exp(-step_km / TAKES_KM.0),
        math::exp(-step_km / TAKES_KM.1),
    );
    let mut has: Vec<f64> = sea.iter().map(|&s| if s { of_sea } else { 1.0 }).collect();
    for _ in 0..16 {
        has = (0..g.n)
            .map(|i| {
                let near = &g.nbr[i];
                let round =
                    near.iter().map(|&j| has[j as usize]).sum::<f64>() / near.len().max(1) as f64;
                let comes = if up[i].is_empty() {
                    round
                } else {
                    let wind: f64 = up[i].iter().map(|&(j, a)| a * has[j as usize]).sum();
                    WITH_WIND * wind + (1.0 - WITH_WIND) * round
                };
                if sea[i] {
                    of_sea + (comes - of_sea) * keeps.1
                } else {
                    1.0 + (comes - 1.0) * keeps.0
                }
            })
            .collect();
    }
    has
}

/// Climate of every cell.
pub fn make_climate(
    g: &Grid,
    body: &Body,
    atm: &Atmosphere,
    h: &[f64],
    sea: &[bool],
    heat_flow: f64,
) -> Climate {
    let n = g.n;
    let obl_eff_deg = effective_obliquity_deg(body.obliquity_deg);
    let obl = math::to_rad(obl_eff_deg);
    let p_bar = atm.pressure_bar;
    let ts = atm.t_surface_k;
    let wet = atm.water_state.is_condensed();
    let locked = body.tidally_locked;
    let t_boil = atm.t_boil_k;
    let dfac = distance_factors(body.eccentricity, body.perihelion_deg);
    let mut tab_m = vec![0.0; 181];
    let mut tab_j = vec![0.0; 181];
    let mut tab_d = vec![0.0; 181];
    let mut tab_month = vec![[0.0; 12]; 181];
    // [NEW] mean of the distance-weighted months of a latitude row: the monthly anomalies are taken
    // against it, so the twelve months average to the annual mean column whatever the eccentricity
    let mut tab_month_mean = vec![0.0; 181];
    for d in 0..181 {
        let phi = math::to_rad(d as f64 - 90.0);
        let mut sum = 0.0;
        let mut wsum = 0.0;
        for m in 0..12 {
            let v = daily_insolation(phi, obl * month_phase(m));
            sum += v;
            tab_month[d][m] = v * dfac[m];
            wsum += v * dfac[m];
        }
        tab_m[d] = sum / 12.0;
        tab_month_mean[d] = wsum / 12.0;
        tab_j[d] = daily_insolation(phi, obl);
        tab_d[d] = daily_insolation(phi, -obl);
    }
    let pb = p_bar.max(1e-4);
    let damp = clamp(powf(pb, -0.35), 0.2, 1.6);
    let rot = clamp(powf(24.0 / body.rotation_h.max(1.0), 0.15), 0.6, 1.4);
    let k_lat = 78.0 * damp * rot; // K per unit of relative insolation, before the currents of the sea
    let season =
        45.0 * clamp(powf(pb, -0.3), 0.15, 1.4) * (1.0 - math::exp(-body.year_days / 120.0));
    // Adiabat of the planet's own air, g/cp; condensing water cuts it to the share the Earth's mean
    // lapse has of its dry adiabat. K/km
    let dry_lapse = 1000.0 * body.gravity_ms2 / atm.heat_capacity();
    let lapse = dry_lapse * if wet { WET_LAPSE_SHARE } else { 1.0 } * 1.0f64.min(p_bar / 0.1);
    let k_lock = 45.0 / (1.0 + p_bar);
    let carry = p_bar / (p_bar + 0.1); // share of heat redistributed by the air
    let absorbed = S_E * body.flux_earth * (1.0 - atm.albedo); // W/m2 at the substellar point
    let t_night = powf(heat_flow.max(1e-3) / SIGMA, 0.25); // airless night side warmed by the interior only
                                                           // circulation
    let hadley = clamp(
        30.0 * powf(body.rotation_h.max(1.0) / 24.0, 0.33),
        20.0,
        85.0,
    );
    let ferrel = 88.0f64.min(2.0 * hadley);
    let mut wind_u = vec![0.0; n];
    let mut wind_v = vec![0.0; n];
    let mut up: Vec<Vec<(u32, f64)>> = vec![Vec::new(); n];
    for i in 0..n {
        let la = g.lat[i];
        let al = la.abs();
        let sgn = if la >= 0.0 { 1.0 } else { -1.0 };
        let e = g.east[i];
        let nn = g.north[i];
        let (uu, ww, wvec);
        if locked {
            let v = g.xyz[i];
            let raw = [1.0 - v[0] * v[0], -v[0] * v[1], -v[0] * v[2]];
            let r = sqrt(dot(raw, raw));
            let r = if r > 0.0 { r } else { 1.0 };
            let w3 = [raw[0] / r, raw[1] / r, raw[2] / r];
            uu = dot(w3, e);
            ww = dot(w3, nn);
            wvec = w3;
        } else {
            let (a, b) = if al < hadley {
                (-1.0, -0.45 * sgn) // trades, toward the equator
            } else if al < ferrel {
                (1.0, 0.35 * sgn) // westerlies
            } else {
                (-0.7, -0.3 * sgn) // polar easterlies
            };
            uu = a;
            ww = b;
            wvec = [
                a * e[0] + b * nn[0],
                a * e[1] + b * nn[1],
                a * e[2] + b * nn[2],
            ];
        }
        wind_u[i] = uu;
        wind_v[i] = ww;
        let xi = g.xyz[i];
        let mut items = Vec::new();
        let mut total = 0.0;
        for &j in &g.nbr[i] {
            let xj = g.xyz[j as usize];
            let a = dot([xi[0] - xj[0], xi[1] - xj[1], xi[2] - xj[2]], wvec);
            if a > 0.0 {
                items.push((j, a));
                total += a;
            }
        }
        if total > 0.0 {
            up[i] = items.into_iter().map(|(j, a)| (j, a / total)).collect();
        }
    }

    let inland = far_from_sea(g, sea, &up, body.radius_km, sea_swing(body.year_days));
    let settles = Settles::new();
    let mut tm = vec![0.0; n];
    let mut tj = vec![0.0; n];
    let mut td = vec![0.0; n];
    let mut months = vec![[0.0; 12]; n];
    for i in 0..n {
        if locked {
            let x = g.xyz[i][0].max(0.0);
            let mixed = ts + k_lock * (4.0 * x - 1.0);
            let rad = t_night.max(powf(absorbed * x / SIGMA, 0.25));
            let base = carry * mixed + (1.0 - carry) * rad;
            tm[i] = base;
            tj[i] = base;
            td[i] = base;
            months[i] = [base; 12];
        } else {
            let lat = g.lat[i];
            let sm = lat_interp(&tab_m, lat);
            let base = ts + k_lat * (sm - 1.0);
            // Where it is so cold that snow lies on into the summer, it gives the light back.
            let ground = base - 273.15 - lapse * h[i].max(0.0) / 1000.0;
            let lies =
                1.0 / (1.0 + math::exp(clamp((ground - SNOW_LIES.0) / SNOW_LIES.1, -40.0, 40.0)));
            let white = if sea[i] || !wet {
                0.0
            } else {
                SNOW_TAKES_OFF * lies
            };
            let cc = if sea[i] {
                sea_swing(body.year_days)
            } else {
                inland[i] * (1.0 - white)
            };
            let kind = if !wet { 2 } else { usize::from(!sea[i]) };
            tj[i] = base + season * cc * (lat_interp(&tab_j, lat) - sm);
            td[i] = base + season * cc * (lat_interp(&tab_d, lat) - sm);
            let x = clamp(lat + 90.0, 0.0, 180.0);
            let i0 = (x.floor() as usize).min(179);
            let f = x - i0 as f64;
            let row_mean = tab_month_mean[i0] * (1.0 - f) + tab_month_mean[i0 + 1] * f;
            for m in 0..12 {
                let ins = tab_month[i0][m] * (1.0 - f) + tab_month[i0 + 1][m] * f;
                months[i][m] = settles.at(base + season * cc * (ins - row_mean), kind);
            }
            tm[i] = months[i].iter().sum::<f64>() / 12.0;
            tj[i] = settles.at(tj[i], kind);
            td[i] = settles.at(td[i], kind);
        }
        let drop = lapse * h[i].max(0.0) / 1000.0;
        tm[i] -= drop;
        tj[i] -= drop;
        td[i] -= drop;
        for v in &mut months[i] {
            *v -= drop;
        }
    }
    let cap = t_boil - 1.0;
    let fix = |v: f64, s: bool| {
        let x = 30.0f64.max(v);
        if s {
            x.min(cap)
        } else {
            x
        }
    };
    // How far the mean of the cells stands off the heat of the whole.
    let off = |tm: &[f64]| {
        let mean: f64 = (0..n).map(|i| tm[i] * g.frac[i]).sum();
        (ts - mean) * if locked { carry } else { 1.0 }
    };

    // precipitation (only with condensed water)
    let conv_at = |lat: f64, x: f64, itcz: f64| -> f64 {
        if locked {
            0.25 + 1.6 * x.max(0.0)
        } else {
            let al = lat.abs();
            let q = (lat - itcz) / 12.0;
            let r = (al - 1.6 * hadley) / 14.0;
            1.6 * math::exp(-(q * q)) + 0.9 * math::exp(-(r * r)) + 0.15 // ITCZ + storm track
        }
    };
    let rain_at = |tm: &[f64]| -> Vec<f64> {
        let mut precip = vec![0.0; n];
        if !wet {
            return precip;
        }
        let mut src = vec![0.0; n];
        let mut rate = vec![0.0; n];
        for i in 0..n {
            let ev = gives_off(tm[i]);
            src[i] = if sea[i] { ev } else { 0.32 * ev };
            let conv = conv_at(g.lat[i], g.xyz[i][0], 0.0);
            let hi = h[i].max(0.0);
            let lift = if up[i].is_empty() {
                0.0
            } else {
                (hi - up[i]
                    .iter()
                    .map(|&(j, a)| a * h[j as usize].max(0.0))
                    .sum::<f64>())
                    / 1000.0
            }; // km, orographic
            let mut r = 0.10 * conv + 0.45 * lift.max(0.0);
            if lift < 0.0 {
                r *= 0.6; // rain shadow
            }
            // Air that comes to a colder country cannot hold what it brought.
            let cools: f64 = up[i]
                .iter()
                .map(|&(j, a)| a * (tm[j as usize] - tm[i]))
                .sum();
            r += 1.0 - math::exp(-HOLDS_LESS * cools.max(0.0));
            rate[i] = clamp(r, 0.02, 0.9);
        }
        let mut m = src.clone();
        for _ in 0..12 {
            let mut nxt = vec![0.0; n];
            for i in 0..n {
                let inflow: f64 = up[i].iter().map(|&(j, a)| a * m[j as usize]).sum();
                let avail = inflow + src[i];
                let rain = rate[i] * avail;
                precip[i] = rain;
                nxt[i] = avail - rain;
            }
            m = nxt;
        }
        let mean: f64 = (0..n).map(|i| precip[i] * g.frac[i]).sum();
        let sf: f64 = (0..n).filter(|&i| sea[i]).map(|i| g.frac[i]).sum();
        let target = mean_rain_mm(ts, sf);
        if mean > 0.0 {
            let scale = target / mean;
            for x in &mut precip {
                *x = 8000.0f64.min(*x * scale);
            }
        }
        precip
    };
    // What is left of the rain after sun and plants [ATTR: Turc 1954 / Pike 1964].
    let runs_off = |p: f64, e: f64| {
        if p <= 0.0 {
            0.0
        } else if e > 0.0 {
            p - p * e / sqrt(p * p + e * e)
        } else {
            p
        }
    };
    let shift = off(&tm);
    let first: Vec<f64> = (0..n).map(|i| fix(tm[i] + shift, sea[i])).collect();
    let mut precip = rain_at(&first);
    let has_sea = sea.iter().any(|&s| s);
    let ocean = (atm.water_state == WaterState::Liquid && has_sea).then(|| {
        // The sea gives the air all that rains less what the land gives back; the rest comes home in the rivers.
        let ev = |i: usize| gives_off(first[i]);
        let of_sea = |f: &dyn Fn(usize) -> f64| -> f64 {
            (0..n).filter(|&i| sea[i]).map(|i| f(i) * g.frac[i]).sum()
        };
        let rivers: f64 = (0..n)
            .filter(|&i| !sea[i])
            .map(|i| runs_off(precip[i], pet_mm_y(first[i] - 273.15)) * g.frac[i])
            .sum();
        let coast = |i: usize| f64::from(u8::from(g.nbr[i].iter().any(|&j| !sea[j as usize])));
        let brings = rivers / of_sea(&coast).max(f64::MIN_POSITIVE);
        let gives = (of_sea(&|i| precip[i]) + rivers) / of_sea(&ev);
        let dries: Vec<f64> = (0..n)
            .map(|i| {
                if sea[i] {
                    gives * ev(i) - precip[i] - brings * coast(i)
                } else {
                    0.0
                }
            })
            .collect();
        // The salt came with the water, and stays when water is lost to the star.
        let water_km3 = body.water_fraction * body.mass_earth * crate::consts::M_E / 1.0e12;
        let salt = ocean::EARTH_SALT * (water_km3 / atm.surface_water_km3.max(1.0e-9)).max(1.0);
        let ferrel = 88.0f64.min(2.0 * hadley);
        let level: Vec<f64> = (0..n)
            .map(|i| first[i] - 273.15 + lapse * h[i].max(0.0) / 1000.0)
            .collect();
        ocean::flow(&ocean::Moved {
            g,
            sea,
            radius_m: body.radius_km * 1000.0,
            turns: (!locked).then(|| (2.0 * math::PI / (body.rotation_h * 3600.0), hadley, ferrel)),
            wind: (&wind_u, &wind_v),
            up: &up,
            pressure_bar: p_bar,
            light: body.flux_earth,
            tides: powf(body.tide_range_m / EARTH_TIDE_M, 2.0)
                * (24.0 / body.rotation_h.max(1.0)).min(4.0),
            t_c: &level,
            dries_mm: &dries,
            salt: salt.min(ocean::FULL_OF_SALT),
        })
    });
    if let Some(o) = &ocean {
        for (i, k) in o.warmer_k.iter().enumerate() {
            tm[i] += k;
            tj[i] += k;
            td[i] += k;
            for v in &mut months[i] {
                *v += k;
            }
        }
    }
    let shift = off(&tm); // the currents carry heat and make none
    for i in 0..n {
        tm[i] = fix(tm[i] + shift, sea[i]);
        tj[i] = fix(tj[i] + shift, sea[i]);
        td[i] = fix(td[i] + shift, sea[i]);
        for v in &mut months[i] {
            *v = fix(*v + shift, sea[i]);
        }
    }
    if ocean.is_some() {
        precip = rain_at(&tm);
    }
    // [NEW] [unverified] monthly precipitation shares: the ITCZ follows half the sub-solar latitude
    let mut precip_share = vec![[1.0 / 12.0; 12]; n];
    if !locked {
        let obl_deg = obl_eff_deg;
        for i in 0..n {
            let mut c = [0.0; 12];
            let mut sum = 0.0;
            for (m, cm) in c.iter_mut().enumerate() {
                *cm = conv_at(g.lat[i], 0.0, 0.5 * obl_deg * month_phase(m));
                sum += *cm;
            }
            if sum > 0.0 {
                for (m, cm) in c.iter().enumerate() {
                    precip_share[i][m] = cm / sum;
                }
            }
        }
    }
    // PET and runoff
    let pet: Vec<f64> = tm.iter().map(|&t| pet_mm_y(t - 273.15)).collect();
    let runoff: Vec<f64> = (0..n).map(|i| runs_off(precip[i], pet[i])).collect();
    Climate {
        tm,
        t_north_summer: tj,
        t_south_summer: td,
        months,
        precip_share,
        precip,
        pet,
        runoff,
        wind_u,
        wind_v,
        hadley_deg: hadley,
        lapse_k_per_km: lapse,
        ocean,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stirred_sea_keeps_the_summer_and_a_long_year_reaches_it() {
        assert!((sea_swing(365.25) - 0.25).abs() < 0.01);
        assert!(sea_swing(100.0) < sea_swing(365.25) && sea_swing(365.25) < sea_swing(3000.0));
        assert!(sea_swing(1.0e9) <= 1.0);
    }

    #[test]
    fn a_warm_place_settles_lower_and_a_sea_the_lowest() {
        let s = Settles::new();
        for kind in 0..3 {
            assert_eq!(s.at(270.0, kind), 270.0);
            let mut last = 288.0;
            for t in 289..700 {
                let now = s.at(f64::from(t), kind);
                assert!(now > last && now < f64::from(t), "{kind} {t}: {now}");
                last = now;
            }
        }
        assert!(s.at(330.0, 0) < s.at(330.0, 1) && s.at(330.0, 1) < s.at(330.0, 2));
    }

    #[test]
    fn a_shore_under_the_wind_of_the_sea_has_milder_winters() {
        let g = crate::grid::grid(4);
        // One land from pole to pole over half of the planet, and a wind to the east.
        let sea: Vec<bool> = g.lon.iter().map(|&l| l < 0.0).collect();
        let up: Vec<Vec<(u32, f64)>> = (0..g.n)
            .map(|i| {
                let west: Vec<u32> = (g.nbr[i].iter().copied())
                    .filter(|&j| {
                        let d: f64 = (0..3)
                            .map(|k| (g.xyz[j as usize][k] - g.xyz[i][k]) * g.east[i][k])
                            .sum();
                        d < -0.3 * g.edge
                    })
                    .collect();
                let part = 1.0 / west.len().max(1) as f64;
                west.into_iter().map(|j| (j, part)).collect()
            })
            .collect();
        let has = far_from_sea(&g, &sea, &up, 6371.0, 0.25);
        let at = |lon: f64| has[g.nearest_xyz(crate::grid::latlon_to_xyz(0.0, lon)) as usize];
        assert!(
            at(8.0) < at(172.0) && at(172.0) < at(90.0) + 0.05,
            "{} {} {}",
            at(8.0),
            at(172.0),
            at(90.0)
        );
    }
}
