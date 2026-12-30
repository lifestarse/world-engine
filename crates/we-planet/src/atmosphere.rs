//! Atmosphere, water state and life (s03 3.6; Python `sim/planet/atmosphere.py`).

use crate::carbon::{self, Carbon, Ground, Laid, Settled};
use crate::dawn::{self, Dawn, Scene, Step};
use crate::overrides::PlanetOverrides;
use crate::records::*;
use crate::stellar::{carries_carbon, crust_made, Glow};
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

/// Mean heat of the ground at which ice begins to whiten a planet with a sea, and at which it covers it whole, K.
const ICE: (f64, f64) = (272.0, 247.0);

/// Output of the grey radiative balance at a trial temperature.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Radiative {
    pub t: f64,
    pub tau: f64,
    pub albedo: f64,
    pub p_total: f64,
    pub p_vapour: f64,
}

/// Air, ice and clouds over the ground at a trial temperature `t`; the heat is left open.
fn veil(t: f64, p_bg: f64, pco2: f64, wet: bool, p_ocean: f64, ch4: f64) -> Radiative {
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
        let ice = clamp((ICE.0 - t) / (ICE.0 - ICE.1), 0.0, 1.0);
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
    Radiative {
        t: 0.0,
        tau,
        albedo: alb,
        p_total: p,
        p_vapour: pv,
    }
}

/// Heat of a black ground at the light of the Earth, K.
const BLACK_K: f64 = 278.6;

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
    let r = veil(t, p_bg, pco2, wet, p_ocean, ch4);
    let teq = BLACK_K * powf(s * (1.0 - r.albedo), 0.25);
    Radiative {
        t: teq * powf(1.0 + 0.75 * r.tau, 0.25),
        ..r
    }
}

/// Does the ground at `t` get warmer: the sign of [`radiative`] less `t`, without its roots.
fn warms(t: f64, s: f64, p_bg: f64, pco2: f64, wet: bool, p_ocean: f64, ch4: f64) -> bool {
    let r = veil(t, p_bg, pco2, wet, p_ocean, ch4);
    let rel = t / BLACK_K;
    s * (1.0 - r.albedo) * (1.0 + 0.75 * r.tau) > rel * rel * rel * rel
}

/// How finely the climate is sought: the step of the scan, K, and the halvings after it.
pub type Fine = (f64, u32);
/// The snapshot.
pub const EXACT: Fine = (5.0, 28);
/// \[NEW\] The ages before it, to a tenth of a kelvin.
pub const ROUGH: Fine = (20.0, 8);

/// Warmest heat at which water boils under any weight, K.
const BOILS_MOST: f64 = 647.0;

/// The heat between two at which the ground stops to warm.
fn rest_between(warms: &mut impl FnMut(f64) -> bool, from: f64, to: f64, halvings: u32) -> f64 {
    let (mut lo, mut hi) = (from, to);
    for _ in 0..halvings {
        let mid = 0.5 * (lo + hi);
        if warms(mid) {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    0.5 * (lo + hi)
}

/// All heats from 30 K to that no water bears at which the ground comes to rest, ascending; `warms` tells whether it gets
/// warmer at a heat.
fn rests(mut warms: impl FnMut(f64) -> bool, (step, halvings): Fine) -> Vec<f64> {
    let mut out = Vec::new();
    let mut from = 30.0;
    let mut warmed = warms(from);
    while from < BOILS_MOST {
        let to = from + step;
        let now = warms(to);
        if warmed && !now {
            out.push(rest_between(&mut warms, from, to, halvings));
        }
        (from, warmed) = (to, now);
    }
    out
}

/// The hottest of them on 30..1800 K, sought from above.
fn hottest_rest(mut warms: impl FnMut(f64) -> bool, (step, halvings): Fine) -> Option<f64> {
    let mut to = 30.0 + math::floor(1770.0 / step) * step;
    let mut cools = !warms(to);
    while to > 30.0 {
        let from = to - step;
        let warmed = warms(from);
        if warmed && cools {
            return Some(rest_between(&mut warms, from, to, halvings));
        }
        (to, cools) = (from, !warmed);
    }
    None
}

/// One climate solution.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Solution {
    pub t: f64,
    pub pco2: f64,
    /// Carbon in the air, the sea and the frost, bar.
    pub free: f64,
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

/// Carbon dioxide of the air of the Earth before its smoke, bar, and how weathering follows it.
const EARTH_CO2: f64 = 2.8e-4;
const BY_CO2: f64 = 0.3;

/// Light at which a sea boils away, the Earth = 1 (Kopparapu et al. 2013).
pub const BOILS_AT: f64 = 1.107;

/// Inputs of the climate solve that do not change between solves.
#[derive(Copy, Clone, Debug)]
pub struct Inventory {
    pub s: f64,
    pub age: f64,
    /// The carbon of that time ([`carbon::count`]).
    pub laid: Laid,
    pub p_ocean: f64,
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

    /// Carbon that weathering leaves in air and sea [ATTR: Walker, Hays & Kasting 1981; beta 0.3, 13.7 K e-fold]: the
    /// ground gives, the rock takes, and it can take no more than there is fresh rock.
    fn wet_free(&self, t: f64) -> f64 {
        let l = &self.laid;
        if l.given <= 0.0 {
            return l.least;
        }
        let left = l.given / l.weathers(self.land, self.weathers(t), t).max(1.0e-9);
        let p = EARTH_CO2 * powf(left, 1.0 / BY_CO2);
        // More than there ever is needs no reckoning.
        if p >= l.most {
            return l.most;
        }
        clamp(l.holds(p), l.least, l.most)
    }

    /// Pressure of carbon dioxide over a sea; what the cold does not let stay gas is frost.
    pub fn wet_co2(&self, t: f64) -> f64 {
        self.laid.pressure(self.wet_free(t)).min(co2_cap(t))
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

    /// \[NEW\] A planet half white cannot stay so: ice makes cold and cold makes ice. Under ice nothing weathers and the
    /// carbon heaps up until the ice breaks; then it is hot and the rock takes the carbon back until the ice comes again
    /// (Menou 2015, Haqq-Misra et al. 2016). Heat and carbon in air and sea of the part of this round that lasts longer.
    fn freeze_and_thaw(&self, p_bg: f64, ch4: f64) -> (f64, f64) {
        const HOTTER_K: f64 = 4.0;
        let l = &self.laid;
        let warmed = |t: f64, p: f64| warms(t, self.s, p_bg, p, true, self.p_ocean, ch4);
        // The carbon under which a heat holds.
        let holding = |t: f64| {
            let (mut lo, mut hi) = (math::ln(1.0e-9), math::ln(1.0e3));
            for _ in 0..24 {
                let mid = 0.5 * (lo + hi);
                if warmed(t, math::exp(mid)) {
                    hi = mid;
                } else {
                    lo = mid;
                }
            }
            l.holds(math::exp(0.5 * (lo + hi)))
        };
        let (freezes, breaks) = (holding(ICE.0), holding(ICE.1));
        if breaks < l.most && l.given > 0.0 {
            // Time with ice and time without, in the measure of what the Earth gives.
            let iced = (breaks - freezes) / l.given;
            let (mut open, mut t, mut at) = (0.0, ICE.0, freezes);
            let mut halves = Vec::new();
            while at < breaks && open < iced {
                let next = holding(t + HOTTER_K).min(breaks);
                let mid = t + 0.5 * HOTTER_K;
                let takes = l.weathers(self.land, self.weathers(mid), mid)
                    * powf(l.pressure(0.5 * (at + next)) / EARTH_CO2, BY_CO2);
                open += (next - at).max(0.0) / (takes.min(l.binds) - l.given).max(1.0e-3 * l.given);
                halves.push((open, mid, 0.5 * (at + next)));
                (t, at) = (t + HOTTER_K, next);
            }
            if open >= iced {
                // Most of it passes at the end of the round, shortly before the ice.
                let half = halves.iter().find(|h| h.0 >= 0.5 * iced);
                let (_, t, free) = half.copied().unwrap_or((0.0, ICE.0, freezes));
                return (t, free);
            }
        }
        // Under the ice: as far as the carbon has come, half way on the mean.
        let cold = |free: f64| {
            let p = l.pressure(free);
            rest_between(&mut |t| warmed(t, p.min(co2_cap(t))), 30.0, ICE.1, 20)
        };
        let half = 0.5 * (freezes + breaks);
        let t = cold(half.min(l.most));
        if half >= l.most || l.pressure(half) > co2_cap(t) {
            // The carbon does not suffice, or it falls as frost: this ice does not break.
            return (cold(l.most), l.most);
        }
        (t, half)
    }

    /// Solve the surface climate for a background pressure and methane.
    pub fn solve(&self, p_bg: f64, ch4: f64, fine: Fine) -> Solution {
        let s = self.s;
        let p_ocean = self.p_ocean;
        let mut state = WaterState::None;
        if p_ocean > 0.05 && s < BOILS_AT {
            // an ocean can condense
            let f = |t: f64| warms(t, s, p_bg, self.wet_co2(t), true, p_ocean, ch4);
            let usable: Vec<f64> = rests(f, fine)
                .into_iter()
                .filter(|&r| r < boiling_k(p_bg + self.wet_co2(r) + p_ocean.min(0.8 * es_bar(r))))
                .collect();
            if let Some(&root) = usable
                .iter()
                .min_by(|a, b| (*a - 288.0).abs().total_cmp(&(*b - 288.0).abs()))
            {
                // Does the heat come back by itself while the carbon stands? Weathering is far slower than ice.
                let pc = self.wet_co2(root);
                let nudged = radiative(root + 0.5, s, p_bg, pc, true, p_ocean, ch4).t;
                let (t, free) = if nudged < root + 0.5 {
                    (root, self.wet_free(root))
                } else {
                    self.freeze_and_thaw(p_bg, ch4)
                };
                let pc = self.laid.pressure(free).min(co2_cap(t));
                let r = radiative(t, s, p_bg, pc, true, p_ocean, ch4);
                if !(r.p_total < 0.00612 && t > 273.15) {
                    state = if t > ICE.1 {
                        WaterState::Liquid
                    } else {
                        WaterState::Frozen
                    };
                    return Solution {
                        t,
                        pco2: pc,
                        free,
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
        // Nothing weathers without a sea, and hot rock gives its lime back: sought from the hottest down.
        let all = self.laid.most + self.laid.crust;
        let mut free = all;
        let mut t = 300.0;
        for _ in 0..12 {
            let f = |tt: f64| {
                let pc = free.min(co2_cap(tt));
                warms(tt, s, p_bg + remnant, pc, false, 0.0, ch4)
            };
            t = hottest_rest(f, fine).unwrap_or_else(|| {
                // Dry air hardly asks how warm the ground is: hotter than any heat that was tried.
                let pc = free.min(co2_cap(300.0));
                radiative(300.0, s, p_bg + remnant, pc, false, 0.0, ch4).t
            });
            let sat = es_bar(t);
            let burnt = carbon::lime_burns(t).max(self.laid.most).min(all);
            if remnant <= sat && free - burnt <= 1.0e-4 * all {
                break;
            }
            remnant = remnant.min(sat); // excess vapour condenses and is lost
            free = burnt;
        }
        let pc = free.min(co2_cap(t));
        remnant = remnant.min(es_bar(t));
        let r = radiative(t, s, p_bg + remnant, pc, false, 0.0, ch4);
        if state == WaterState::Steam && t < boiling_k(r.p_total) {
            state = WaterState::None; // traces of vapour, no boiling ocean
        }
        Solution {
            t,
            pco2: pc,
            free,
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
    let glow = Glow::of(star, ov.rad_factor);
    let per_glow = inner.heat_flow_w_m2 / glow.at(age).max(f64::MIN_POSITIVE);
    let heat = |t: f64| per_glow * glow.at(t);
    let core_r = inner.core_radius_fraction;
    let useful = dawn::usable_light(star.teff_k);
    let light_at = |t: f64| body.flux_earth * light(t) / light(age);
    let land_at = |t: f64| {
        let depth_m = water * retained(t) * 1.0e5 / (1000.0 * body.gravity_ms2);
        crate::relief::land_above(depth_m, body.gravity_g, inner.plate_tectonics)
    };
    // The planet at an age, Gyr, with its carbon and with a cover on its land or without; the snapshot is one of them.
    let with = |t: f64, laid: Laid, covered: bool| {
        let s = light_at(t);
        Inventory {
            s,
            age: t,
            laid,
            p_ocean: water * retained(t), // bar of water column
            land: land_at(t),
            cover: if covered {
                let v_out = clamp(heat(t) / 0.087, 0.2, 5.0);
                dawn::fed_and_lit(v_out, inner.plate_tectonics, s * useful)
            } else {
                0.0
            },
        }
    };
    let ground = |t: f64| {
        let made = crust_made(body, heat(t), inner.plate_tectonics);
        Ground {
            heat: heat(t) / 0.087,
            made,
            gives: carries_carbon(body, core_r),
            plates: inner.plate_tectonics,
            land: land_at(t),
            gravity: g_rel,
            loss,
            water_bar: water * retained(t),
            mild: light_at(t) < BOILS_AT,
        }
    };
    let settled = |sol: &Solution| Settled {
        free: sol.free,
        air: sol.pco2,
        sea: sol.p_ocean > 0.0,
    };
    let all_carbon = carbon::EARTH_BAR * fc * g_rel * g_rel;
    // The count through all ages, by what grows and from when the land is covered.
    let count = |past: &[carbon::Stage], growth: &dyn Fn(f64) -> f64, cover_from: f64| {
        carbon::count(past, age, all_carbon, &ground, growth, &|t, laid| {
            let air = nitrogen(t) + argon(t);
            let inv = with(t, laid, t >= cover_from);
            settled(&inv.solve_covered(air, 0.0, ROUGH).0)
        })
    };
    let mut stages = count(&[], &|_| 0.0, f64::INFINITY);
    let lifeless = stages.clone();
    let then = |t: f64, covered: bool| {
        let i = lifeless.partition_point(|x| x.t < t - 1.0e-9);
        with(t, lifeless[i.min(lifeless.len() - 1)].laid, covered)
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
            carbon_bar: inv.laid.most + inv.laid.crust,
        }
    };
    let mut dawn = if ov.photosynthesis == Some(true) && first.state == WaterState::Liquid {
        Dawn::of_earth(age, ov.o2_bar.unwrap_or(0.0))
    } else {
        dawn::tell(luck, age, ov.photosynthesis != Some(false), &scene)
    };
    let covered = dawn.at(Step::LandCover).is_some();
    let mut fin = if dawn.o2_bar > 0.0 || dawn.ch4_bar > 0.0 {
        // Counted again with what life buries.
        let since = |x: Step| dawn.at(x).unwrap_or(f64::INFINITY);
        let (split, cover) = (since(Step::WaterSplit), since(Step::LandCover));
        let whole = dawn::EARTH_GROWTH_KG * body.area_km2 / 5.101e8;
        let on_land = dawn.land_growth_kg_yr / whole;
        let in_sea = dawn.growth_kg_yr / whole - on_land;
        let growth = |t: f64| {
            f64::from(u8::from(t >= split)) * in_sea + f64::from(u8::from(t >= cover)) * on_land
        };
        if split.is_finite() {
            // Before life lets out oxygen nothing is another.
            let same = lifeless.partition_point(|x| x.t < split);
            stages = count(&lifeless[..(same + 1).min(lifeless.len())], &growth, cover);
        }
        with(age, stages[stages.len() - 1].laid, covered)
            .solve_covered(bg + dawn.o2_bar, dawn.ch4_bar, EXACT)
            .0
    } else {
        first
    };
    // s03 7.2 fix: life under the sky cannot outlive its ocean, whatever kept it alive
    if first.state == WaterState::Liquid && fin.state != WaterState::Liquid {
        dawn = Dawn::default();
        fin = first;
        stages = lifeless;
    }
    let living = carbon::living_bar(
        dawn.land_growth_kg_yr,
        dawn.growth_kg_yr - dawn.land_growth_kg_yr,
        body.area_km2,
        body.gravity_ms2,
    );
    let carbon: Carbon = stages[stages.len() - 1].close(settled(&fin), living);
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
        carbon,
        atmosphere_retention: retain,
    }
}
