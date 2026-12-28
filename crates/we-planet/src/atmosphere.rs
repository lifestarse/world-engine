//! Atmosphere, water state and life (s03 3.6; Python `sim/planet/atmosphere.py`).

use crate::overrides::PlanetOverrides;
use crate::records::*;
use crate::rng::{gauss, u};
use we_core::math::{self, clamp, powf, sqrt};
use we_core::rng::SeqRng;

/// Water saturation vapour pressure, bar (Clausius-Clapeyron, L = 40.66 kJ/mol).
pub fn es_bar(t_k: f64) -> f64 {
    1.01325 * math::exp(40660.0 / 8.314 * (1.0 / 373.15 - 1.0 / t_k.max(120.0)))
}

/// Boiling point of water at a pressure, K (273.16 below the triple point, at most 647 K).
pub fn boiling_k(p_bar: f64) -> f64 {
    if p_bar <= 0.00612 {
        return 273.16;
    }
    let inv = 1.0 / 373.15 - 8.314 / 40660.0 * math::ln(p_bar / 1.01325);
    if inv > 0.0 {
        647.0f64.min(1.0 / inv)
    } else {
        647.0
    }
}

/// CO2 condensation limit, bar.
pub fn co2_cap(t_k: f64) -> f64 {
    1.013 * math::exp(clamp(3138.0 * (1.0 / 194.7 - 1.0 / t_k.max(60.0)), -60.0, 12.0))
}

/// Output of the grey radiative balance at a trial temperature.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Radiative {
    pub t: f64,
    pub tau: f64,
    pub albedo: f64,
    pub p_total: f64,
    pub p_vapour: f64,
}

/// Grey radiative-equilibrium surface temperature for a trial temperature `t`.
pub fn radiative(t: f64, s: f64, p_bg: f64, pco2: f64, wet: bool, p_ocean: f64, ch4: f64) -> Radiative {
    let (pv, th2o) = if wet {
        let pv = p_ocean.min(0.8 * es_bar(t));
        (pv, 0.56 * powf(es_bar(t).min(220.0) / es_bar(288.0), 0.55))
    } else {
        (0.0, 0.0)
    };
    let p = p_bg + pco2 + pv;
    let tco2 = 0.2 * math::ln(1.0 + pco2 / 1e-4) + 0.5 * pco2;
    let tau = (tco2 + th2o + 80.0 * ch4) * 0.05f64.max(if p > 0.0 { powf(p, 0.2) } else { 0.05 });
    let alb = if wet {
        let ice = clamp((272.0 - t) / 25.0, 0.0, 1.0);
        // ice-albedo + steam clouds
        0.30 + 0.32 * ice + if t > 330.0 { 0.2f64.min((t - 330.0) / 300.0) } else { 0.0 }
    } else {
        0.15 + 0.55 * 1.0f64.min(p / 30.0) // thick dry air is bright
    };
    let teq = 278.6 * powf(s * (1.0 - alb), 0.25);
    Radiative { t: teq * powf(1.0 + 0.75 * tau, 0.25), tau, albedo: alb, p_total: p, p_vapour: pv }
}

/// All stable fixed points of `f(T) = T` on 130..1800 K, ascending (5 K scan, 28 bisections).
pub fn roots(mut f: impl FnMut(f64) -> f64) -> Vec<f64> {
    let mut out = Vec::new();
    let mut prev_t = 130.0;
    let mut prev = f(prev_t) - prev_t;
    let mut t = 135.0;
    while t <= 1800.0 {
        let cur = f(t) - t;
        if prev > 0.0 && cur <= 0.0 {
            let (mut lo, mut hi) = (prev_t, t);
            for _ in 0..28 {
                let mid = 0.5 * (lo + hi);
                if f(mid) - mid > 0.0 {
                    lo = mid;
                } else {
                    hi = mid;
                }
            }
            out.push(0.5 * (lo + hi));
        }
        prev_t = t;
        prev = cur;
        t += 5.0;
    }
    out
}

/// One climate solution.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Solution {
    pub t: f64,
    pub pco2: f64,
    pub pv: f64,
    pub tau: f64,
    pub alb: f64,
    pub p: f64,
    pub p_ocean: f64,
    pub state: WaterState,
}

/// Inputs of the climate solve that do not change between solves.
#[derive(Copy, Clone, Debug)]
pub struct Inventory {
    pub s: f64,
    pub age: f64,
    pub co2_inv: f64,
    pub p_ocean: f64,
    pub v_out: f64,
    pub tectonics: bool,
}

impl Inventory {
    /// Carbonate-silicate thermostat [ATTR: Walker, Hays & Kasting 1981; beta 0.3, 13.7 K e-fold].
    pub fn wet_co2(&self, t: f64) -> f64 {
        if self.tectonics {
            let reg = 2.8e-4 * powf(self.v_out, 1.0 / 0.3) * math::exp(-(t - 288.0) / (0.3 * 13.7));
            self.co2_inv.min(reg).min(co2_cap(t))
        } else {
            (0.02 * self.co2_inv).min(co2_cap(t))
        }
    }

    /// Solve the surface climate for a background pressure and methane.
    pub fn solve(&self, p_bg: f64, ch4: f64) -> Solution {
        let s = self.s;
        let p_ocean = self.p_ocean;
        let mut state = WaterState::None;
        if p_ocean > 0.05 && s < 1.107 {
            // an ocean can condense
            let f = |t: f64| radiative(t, s, p_bg, self.wet_co2(t), true, p_ocean, ch4).t;
            let usable: Vec<f64> = roots(f)
                .into_iter()
                .filter(|&r| r < boiling_k(p_bg + self.wet_co2(r) + p_ocean.min(0.8 * es_bar(r))))
                .collect();
            if let Some(&t) = usable.iter().min_by(|a, b| (*a - 288.0).abs().total_cmp(&(*b - 288.0).abs())) {
                let pc = self.wet_co2(t);
                let r = radiative(t, s, p_bg, pc, true, p_ocean, ch4);
                if !(r.p_total < 0.00612 && t > 273.15) {
                    state = if t >= 240.0 { WaterState::Liquid } else { WaterState::Frozen };
                    return Solution { t, pco2: pc, pv: r.p_vapour, tau: r.tau, alb: r.albedo, p: r.p_total, p_ocean, state };
                }
            }
        }
        // dry / steam branch
        let mut remnant = 0.0;
        if p_ocean > 0.05 {
            remnant = p_ocean * math::exp(-self.age / 0.35); // steam escapes with e-fold 0.35 Gyr
            state = WaterState::Steam;
        }
        let pc = self.co2_inv;
        let mut t = 300.0;
        for _ in 0..6 {
            let f = |tt: f64| radiative(tt, s, p_bg + remnant, pc, false, 0.0, ch4).t;
            let rs = roots(f);
            t = match rs.last() {
                Some(&x) => x,
                None => f(300.0),
            };
            let sat = es_bar(t);
            if remnant <= sat {
                break;
            }
            remnant = sat; // excess vapour condenses and is lost
        }
        remnant = remnant.min(es_bar(t));
        let r = radiative(t, s, p_bg + remnant, pc, false, 0.0, ch4);
        if state == WaterState::Steam && t < boiling_k(r.p_total) {
            state = WaterState::None; // traces of vapour, no boiling ocean
        }
        Solution { t, pco2: pc, pv: remnant, tau: r.tau, alb: r.albedo, p: r.p_total, p_ocean: 0.0, state }
    }
}

/// Atmosphere (stream "atmosphere"). Draw order: uniform(ln 0.3, ln 3) for N2, the same for CO2,
/// then u_life, u_photo, gauss(2.4, 0.6) for the oxidation time, u_f (always drawn).
pub fn make_atmosphere(rng: &mut SeqRng, star: &Star, body: &Body, inner: &Interior, ov: &PlanetOverrides) -> Atmosphere {
    let s = body.flux_earth;
    let g_rel = body.gravity_ms2 / crate::consts::G_E; // the inventories are given at the reference gravity
    let age = star.age_gyr;
    let v_rel = body.escape_kms / 11.186;
    let xuv = if star.mass_sun < 0.6 { powf(0.6 / star.mass_sun, 2.0) } else { 1.0 }; // active M dwarfs
    let loss = 0.03 * sqrt(s) * xuv / powf(v_rel.max(0.05), 6.0) * if inner.dynamo { 1.0 } else { 3.0 } * age / 4.5;
    let retain = math::exp(-loss);
    let fn_s = math::exp(rng.range_f64(math::ln(0.3), math::ln(3.0)));
    let fc_s = math::exp(rng.range_f64(math::ln(0.3), math::ln(3.0)));
    let u_life = u(rng);
    let u_photo = u(rng);
    let u_ox = gauss(rng, 2.4, 0.6);
    let u_f = u(rng);
    let fnn = ov.n2_factor.unwrap_or(fn_s);
    let fc = ov.co2_factor.unwrap_or(fc_s);
    let p_n2 = 0.78 * fnn * g_rel * g_rel * retain;
    let p_ar = 0.0093 * g_rel * g_rel * retain * clamp(age / 4.5, 0.2, 2.0);
    let co2_inv = 60.0 * fc * g_rel * g_rel * retain; // bar if fully outgassed
    let m_w = body.water_fraction * body.mass_earth * crate::consts::M_E; // kg
    let p_ocean = m_w * body.gravity_ms2 / (body.area_km2 * 1e6) / 1e5 * retain; // bar of water column
    let inv = Inventory {
        s,
        age,
        co2_inv,
        p_ocean,
        v_out: clamp(inner.heat_flow_w_m2 / 0.087, 0.2, 5.0),
        tectonics: inner.plate_tectonics,
    };
    let bg = p_n2 + p_ar;
    let first = inv.solve(bg, 0.0);
    let mut life = false;
    let mut photo = false;
    let mut o2 = 0.0;
    let mut ch4 = 0.0;
    if first.state == WaterState::Liquid && first.t > 255.0 && first.t < 345.0 && age > 0.7 {
        life = u_life < 1.0 - math::exp(-(age - 0.4) / 0.6); // abiogenesis: e-fold 0.6 Gyr after 0.4 Gyr
        photo = life && u_photo < 1.0 - math::exp(-(age - 1.0).max(0.0) / 1.2); // oxygenic photosynthesis
    }
    if let Some(p) = ov.photosynthesis {
        photo = p && first.state == WaterState::Liquid;
        life = life || photo;
    }
    if photo {
        let t_ox = 1.0f64.max(u_ox); // Gyr until the oxidation event
        if age > t_ox {
            o2 = 0.21 * (1.0 - math::exp(-(age - t_ox) / 0.6)) * (0.5 + 0.9 * u_f);
        }
        if let Some(x) = ov.o2_bar {
            o2 = x;
        }
        ch4 = 1.7e-6;
    } else if life {
        ch4 = 1e-5; // anoxic biosphere: methane greenhouse
    }
    let mut fin = if o2 > 0.0 || ch4 > 0.0 { inv.solve(bg + o2, ch4) } else { first };
    // s03 7.2 fix: the biosphere cannot outlive its ocean, whatever kept it alive
    if fin.state != WaterState::Liquid {
        o2 = 0.0;
        photo = false;
        life = false;
        ch4 = 0.0;
        fin = first;
    }
    let gases = [
        (Gas::N2, p_n2),
        (Gas::O2, o2),
        (Gas::Ar, p_ar),
        (Gas::CO2, fin.pco2),
        (Gas::H2O, fin.pv),
        (Gas::CH4, ch4),
    ];
    let total: f64 = gases.iter().map(|g| g.1).sum();
    let partial_bar: GasMap = gases.iter().filter(|g| g.1 > 0.0).copied().collect();
    let fractions: GasMap = if total > 0.0 {
        gases.iter().filter(|g| g.1 > 0.0).map(|&(k, v)| (k, v / total)).collect()
    } else {
        GasMap::new()
    };
    let teq = 278.6 * powf(s * (1.0 - fin.alb), 0.25);
    Atmosphere {
        pressure_bar: total,
        partial_bar,
        fractions,
        albedo: fin.alb,
        optical_depth: fin.tau,
        t_equilibrium_k: teq,
        t_surface_k: fin.t,
        greenhouse_k: fin.t - teq,
        t_boil_k: boiling_k(total),
        water_state: fin.state,
        surface_water_km3: if fin.p_ocean > 0.0 { m_w / 1e12 * retain } else { 0.0 },
        life,
        photosynthesis: photo,
        land_plants: photo && o2 >= 0.03,
        atmosphere_retention: retain,
    }
}
