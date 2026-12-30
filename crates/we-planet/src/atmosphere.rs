//! Atmosphere, water state and life (s03 3.6; Python `sim/planet/atmosphere.py`).

use crate::dawn::{self, Dawn, Scene, Step};
use crate::overrides::PlanetOverrides;
use crate::records::*;
use crate::stellar::decay_factor;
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
    1.013
        * math::exp(clamp(
            3138.0 * (1.0 / 194.7 - 1.0 / t_k.max(60.0)),
            -60.0,
            12.0,
        ))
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
pub fn radiative(
    t: f64,
    s: f64,
    p_bg: f64,
    pco2: f64,
    wet: bool,
    p_ocean: f64,
    ch4: f64,
) -> Radiative {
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
        0.30 + 0.32 * ice
            + if t > 330.0 {
                0.2f64.min((t - 330.0) / 300.0)
            } else {
                0.0
            }
    } else {
        0.15 + 0.55 * 1.0f64.min(p / 30.0) // thick dry air is bright
    };
    let teq = 278.6 * powf(s * (1.0 - alb), 0.25);
    Radiative {
        t: teq * powf(1.0 + 0.75 * tau, 0.25),
        tau,
        albedo: alb,
        p_total: p,
        p_vapour: pv,
    }
}

/// How finely the climate is sought: the step of the scan, K, and the halvings after it.
pub type Fine = (f64, u32);
/// The snapshot.
pub const EXACT: Fine = (5.0, 28);
/// \[NEW\] The ages before it, to a tenth of a kelvin.
pub const ROUGH: Fine = (20.0, 8);

/// All stable fixed points of `f(T) = T` on 30..1800 K, ascending.
pub fn roots(mut f: impl FnMut(f64) -> f64, (step, halvings): Fine) -> Vec<f64> {
    let mut out = Vec::new();
    let mut prev_t = 30.0;
    let mut prev = f(prev_t) - prev_t;
    let mut t = 30.0 + step;
    while t <= 1800.0 {
        let cur = f(t) - t;
        if prev > 0.0 && cur <= 0.0 {
            let (mut lo, mut hi) = (prev_t, t);
            for _ in 0..halvings {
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
        t += step;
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

/// Rock without a cover weathers at such a part of the speed it has under the plants of the Earth, whose roots hold water
/// and sour the ground (Berner & Kothavala 2001: a quarter).
const BARE: f64 = 0.25;

/// Inputs of the climate solve that do not change between solves.
#[derive(Copy, Clone, Debug)]
pub struct Inventory {
    pub s: f64,
    pub age: f64,
    pub co2_inv: f64,
    pub p_ocean: f64,
    pub v_out: f64,
    pub tectonics: bool,
    /// Land against all ground.
    pub land: f64,
    /// The cover of the land by what it lives on ([`dawn::fed_and_lit`]); 0 = bare.
    pub cover: f64,
}

impl Inventory {
    /// \[NEW\] Speed at which the rock of the land weathers for the life on it, the Earth of today = 1. The cover works
    /// as much as it grows, so in the cold it hardly works at all and cannot freeze the planet by itself.
    fn weathers(&self, t: f64) -> f64 {
        if self.cover <= 0.0 {
            return BARE;
        }
        BARE + (1.0 - BARE) * (self.cover * dawn::warm_and_wet(t, self.land)).min(1.5)
    }

    /// Carbonate-silicate thermostat [ATTR: Walker, Hays & Kasting 1981; beta 0.3, 13.7 K e-fold]: volcanoes give, the
    /// weathering of the land takes. Without plates no fresh rock comes up, and plants have nothing to speed.
    pub fn wet_co2(&self, t: f64) -> f64 {
        if self.tectonics {
            let left = self.v_out / self.weathers(t);
            let reg = 2.8e-4 * powf(left, 1.0 / 0.3) * math::exp(-(t - 288.0) / (0.3 * 13.7));
            self.co2_inv.min(reg).min(co2_cap(t))
        } else {
            (0.02 * self.co2_inv).min(co2_cap(t))
        }
    }

    /// \[NEW\] The climate under a cover, and the cover that holds. One that would freeze the sea it lives by dies back
    /// until the sea stays open; bare ground is the least of it.
    pub fn solve_covered(mut self, p_bg: f64, ch4: f64, fine: Fine) -> (Solution, Inventory) {
        let full = self.solve(p_bg, ch4, fine);
        if full.state == WaterState::Liquid || self.cover <= 0.0 {
            return (full, self);
        }
        let most = self.cover;
        self.cover = 0.0;
        let mut kept = (self.solve(p_bg, ch4, fine), self);
        if kept.0.state != WaterState::Liquid {
            return kept;
        }
        let (mut lo, mut hi) = (0.0, most);
        for _ in 0..8 {
            self.cover = 0.5 * (lo + hi);
            let sol = self.solve(p_bg, ch4, fine);
            if sol.state == WaterState::Liquid {
                lo = self.cover;
                kept = (sol, self);
            } else {
                hi = self.cover;
            }
        }
        kept
    }

    /// Solve the surface climate for a background pressure and methane.
    pub fn solve(&self, p_bg: f64, ch4: f64, fine: Fine) -> Solution {
        let s = self.s;
        let p_ocean = self.p_ocean;
        let mut state = WaterState::None;
        if p_ocean > 0.05 && s < 1.107 {
            // an ocean can condense
            let f = |t: f64| radiative(t, s, p_bg, self.wet_co2(t), true, p_ocean, ch4).t;
            let usable: Vec<f64> = roots(f, fine)
                .into_iter()
                .filter(|&r| r < boiling_k(p_bg + self.wet_co2(r) + p_ocean.min(0.8 * es_bar(r))))
                .collect();
            if let Some(&t) = usable
                .iter()
                .min_by(|a, b| (*a - 288.0).abs().total_cmp(&(*b - 288.0).abs()))
            {
                let pc = self.wet_co2(t);
                let r = radiative(t, s, p_bg, pc, true, p_ocean, ch4);
                if !(r.p_total < 0.00612 && t > 273.15) {
                    state = if t >= 240.0 {
                        WaterState::Liquid
                    } else {
                        WaterState::Frozen
                    };
                    return Solution {
                        t,
                        pco2: pc,
                        pv: r.p_vapour,
                        tau: r.tau,
                        alb: r.albedo,
                        p: r.p_total,
                        p_ocean,
                        state,
                    };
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
            let rs = roots(f, fine);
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
        Solution {
            t,
            pco2: pc,
            pv: remnant,
            tau: r.tau,
            alb: r.albedo,
            p: r.p_total,
            p_ocean: 0.0,
            state,
        }
    }
}

/// Atmosphere (stream "atmosphere"). Draw order: uniform(ln 0.3, ln 3) for N2, the same for CO2. \[NEW\] Life and all
/// that comes from it, oxygen and methane, are told by [`dawn::tell`] with its own stream.
pub fn make_atmosphere(
    rng: &mut SeqRng,
    luck: &mut SeqRng,
    star: &Star,
    body: &Body,
    inner: &Interior,
    ov: &PlanetOverrides,
) -> Atmosphere {
    let g_rel = body.gravity_ms2 / crate::consts::G_E; // the inventories are given at the reference gravity
    let age = star.age_gyr;
    let v_rel = body.escape_kms / 11.186;
    let xuv = if star.mass_sun < 0.6 {
        powf(0.6 / star.mass_sun, 2.0)
    } else {
        1.0
    }; // active M dwarfs
    let loss = 0.03 * sqrt(body.flux_earth) * xuv / powf(v_rel.max(0.05), 6.0)
        * if inner.dynamo { 1.0 } else { 3.0 }
        / 4.5;
    let fn_s = math::exp(rng.range_f64(math::ln(0.3), math::ln(3.0)));
    let fc_s = math::exp(rng.range_f64(math::ln(0.3), math::ln(3.0)));
    let fnn = ov.n2_factor.unwrap_or(fn_s);
    let fc = ov.co2_factor.unwrap_or(fc_s);
    let water = dawn::water_bar(
        body.water_fraction,
        body.mass_earth,
        body.gravity_ms2,
        body.area_km2,
    );
    let retained = |t: f64| math::exp(-loss * t);
    let argon = |t: f64| 0.0093 * g_rel * g_rel * retained(t) * clamp(t / 4.5, 0.2, 2.0);
    let nitrogen = |t: f64| 0.78 * fnn * g_rel * g_rel * retained(t);
    // The star brightens as in `we_astro::stars::stage_light`; the ground cools as its elements decay.
    let light = |t: f64| 1.0 / (1.0 + 0.4 * (1.0 - t / star.main_sequence_gyr / 0.457));
    let heat = |t: f64| inner.heat_flow_w_m2 * decay_factor(t) / decay_factor(age);
    let useful = dawn::usable_light(star.teff_k);
    // The planet at an age, Gyr, with a cover on its land or without; the snapshot is one of them.
    let then = |t: f64, covered: bool| {
        let s = body.flux_earth * light(t) / light(age);
        let p_ocean = water * retained(t); // bar of water column
        let depth_m = p_ocean * 1.0e5 / (1000.0 * body.gravity_ms2);
        let v_out = clamp(heat(t) / 0.087, 0.2, 5.0);
        Inventory {
            s,
            age: t,
            co2_inv: 60.0 * fc * g_rel * g_rel * retained(t), // bar if fully outgassed
            p_ocean,
            v_out,
            tectonics: inner.plate_tectonics,
            land: dawn::land_from_depth(depth_m, body.gravity_ms2),
            cover: if covered {
                dawn::fed_and_lit(v_out, inner.plate_tectonics, s * useful)
            } else {
                0.0
            },
        }
    };
    let (p_n2, p_ar, retain) = (nitrogen(age), argon(age), retained(age));
    let inv = then(age, false);
    let bg = p_n2 + p_ar;
    let first = inv.solve(bg, 0.0, EXACT);
    let scene = |t: f64, covered: bool| {
        // The last of them is the snapshot itself.
        let last = t >= age - 1.0e-9;
        let (sol, inv) = if last && !covered {
            (first, inv)
        } else {
            let fine = if last { EXACT } else { ROUGH };
            then(t, covered).solve_covered(nitrogen(t) + argon(t), 0.0, fine)
        };
        let icy = body.water_fraction > 0.05;
        let (sea, floor) = dawn::where_liquid(
            sol.state,
            sol.t,
            inv.p_ocean,
            body.gravity_ms2,
            heat(t),
            icy,
        );
        Scene {
            sea,
            t_k: sol.t,
            heat: heat(t) / 0.087,
            floor,
            light: inv.s * useful,
            land: inv.land,
            green: inv.cover * dawn::warm_and_wet(sol.t, inv.land),
            area: body.area_km2 / 5.101e8,
            tectonics: inner.plate_tectonics,
            carbon_bar: inv.co2_inv,
        }
    };
    let mut dawn = if ov.photosynthesis == Some(true) && first.state == WaterState::Liquid {
        Dawn::of_earth(age, ov.o2_bar.unwrap_or(0.0))
    } else {
        dawn::tell(luck, age, ov.photosynthesis != Some(false), &scene)
    };
    let covered = dawn.at(Step::LandCover).is_some();
    let mut fin = if dawn.o2_bar > 0.0 || dawn.ch4_bar > 0.0 {
        then(age, covered)
            .solve_covered(bg + dawn.o2_bar, dawn.ch4_bar, EXACT)
            .0
    } else {
        first
    };
    // s03 7.2 fix: life under the sky cannot outlive its ocean, whatever kept it alive
    if first.state == WaterState::Liquid && fin.state != WaterState::Liquid {
        dawn = Dawn::default();
        fin = first;
    }
    let (o2, ch4) = (dawn.o2_bar, dawn.ch4_bar);
    let photo = dawn.at(Step::WaterSplit).is_some();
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
        gases
            .iter()
            .filter(|g| g.1 > 0.0)
            .map(|&(k, v)| (k, v / total))
            .collect()
    } else {
        GasMap::new()
    };
    let teq = 278.6 * powf(inv.s * (1.0 - fin.alb), 0.25);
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
        surface_water_km3: if fin.p_ocean > 0.0 {
            body.water_fraction * body.mass_earth * crate::consts::M_E / 1e12 * retain
        } else {
            0.0
        },
        life: dawn.alive(),
        photosynthesis: photo,
        land_plants: photo && dawn.at(Step::LandCover).is_some(),
        dawn,
        atmosphere_retention: retain,
    }
}
