//! Atmosphere, water state and life (s03 3.6; Python `sim/planet/atmosphere.py`).

use crate::carbon::{self, Carbon, Ground, Laid, Settled};
use crate::dawn::{self, Dawn, Scene, Step};
use crate::overrides::PlanetOverrides;
use crate::records::*;
use crate::stellar::{carries_carbon, crust_made, field_ut, open_sky, Glow};
use we_core::math::{self, clamp, powf};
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

/// Pressure of carbon dioxide over its own frost, bar.
fn over_frost(t_k: f64) -> f64 {
    1.013
        * math::exp(clamp(
            3138.0 * (1.0 / 194.7 - 1.0 / t_k.max(60.0)),
            -60.0,
            12.0,
        ))
}

/// \[A\] The poles are colder than the mean of the ground by so much where there is no air, K; air carries heat to them, and
/// so much of it halves that, bar. The Earth: 31 K, Mars: 62 K.
const POLES_COLDER: (f64, f64) = (62.0, 0.9);

/// \[NEW\] Of `free` bar of carbon dioxide what stays gas under `p_other` bar of other air: frost falls where the ground is
/// coldest, and the less air is left the colder the poles get, so thin air falls out down to what stands over the frost of
/// its poles (Leighton & Murray 1966).
pub fn unfrozen_co2(free: f64, t_k: f64, p_other: f64) -> f64 {
    let mut gas = free;
    for _ in 0..12 {
        let pole = t_k - POLES_COLDER.0 / (1.0 + (p_other + gas) / POLES_COLDER.1);
        let next = over_frost(pole);
        if next >= gas {
            break;
        }
        gas = next;
    }
    gas
}

/// Mean heat of the ground at which ice begins to whiten a planet with a sea, and at which it covers it whole, K.
const ICE: (f64, f64) = (272.0, 247.0);

/// \[A\] Little water freezes out at the poles and leaves the rest of the ground bare: so much of it, bar, whitens half.
const ICE_WHITENS: f64 = 3.0;

/// \[A\] Ground without water: dark rock where there is no air, and how much brighter the dust makes it that wind grinds and rusts
/// (the Moon 0.12, Mars 0.25); half of that comes with so much air, bar.
const BARE_GROUND: (f64, f64, f64) = (0.12, 0.13, 0.002);
/// \[A\] Thin air keeps no heat from day to night and from belt to belt. What is hot shines more than what is cold saves, so the mean
/// stands lower than the light has it, by such a part at most, half of it at so much air, bar.
const UNEVEN: (f64, f64) = (0.04, 0.05);

/// Part of the heat by the light that is left on the mean of an uneven ground.
fn evened(p_bar: f64) -> f64 {
    let x = p_bar / UNEVEN.1;
    1.0 - UNEVEN.0 / (1.0 + x * x)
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

/// Air, ice and clouds over the ground at a trial temperature `t`; the heat is left open.
fn veil(t: f64, p_bg: f64, pco2: f64, wet: bool, p_ocean: f64, ch4: f64) -> Radiative {
    let (pv, th2o) = if wet {
        let pv = p_ocean.min(0.8 * es_bar(t));
        (pv, 0.56 * powf(es_bar(t).min(220.0) / es_bar(288.0), 0.55))
    } else {
        (0.0, 0.0)
    };
    let p = p_bg + pco2 + pv;
    // The lines of the gas widen as other air knocks at it, so what they hold back goes by the root of the pressure.
    let tco2 = 0.2 * math::ln(1.0 + pco2 / 1e-4 * math::sqrt(p)) + 0.5 * pco2;
    let tau = (tco2 + th2o + 80.0 * ch4) * 0.05f64.max(if p > 0.0 { powf(p, 0.2) } else { 0.05 });
    let alb = if wet {
        let ice =
            clamp((ICE.0 - t) / (ICE.0 - ICE.1), 0.0, 1.0) * p_ocean / (p_ocean + ICE_WHITENS);
        // ice-albedo + steam clouds
        0.30 + 0.32 * ice
            + if t > 330.0 {
                0.2f64.min((t - 330.0) / 300.0)
            } else {
                0.0
            }
    } else {
        let (rock, dust, half) = BARE_GROUND;
        rock + dust * p / (p + half) + 0.45 * 1.0f64.min(p / 30.0) // thick dry air is bright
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
        t: teq * powf(1.0 + 0.75 * r.tau, 0.25) * evened(r.p_total),
        ..r
    }
}

/// Does the ground at `t` get warmer: the sign of [`radiative`] less `t`, without its roots.
fn warms(t: f64, s: f64, p_bg: f64, pco2: f64, wet: bool, p_ocean: f64, ch4: f64) -> bool {
    let r = veil(t, p_bg, pco2, wet, p_ocean, ch4);
    let rel = t / BLACK_K / evened(r.p_total);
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
pub(crate) const EARTH_CO2: f64 = 2.8e-4;
const BY_CO2: f64 = 0.3;

/// Light over which no pole is ever cold enough for frost of carbon dioxide, the Earth = 1.
const FROST_MAY_STAY: f64 = 0.8;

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

    /// Pressure of carbon dioxide over a sea under `p_bg` bar of other air; what the cold does not let stay gas is frost.
    fn wet_co2(&self, t: f64, p_bg: f64) -> f64 {
        unfrozen_co2(self.laid.pressure(self.wet_free(t)), t, p_bg)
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
            rest_between(
                &mut |t| warmed(t, unfrozen_co2(p, t, p_bg)),
                30.0,
                ICE.1,
                20,
            )
        };
        let half = 0.5 * (freezes + breaks);
        let t = cold(half.min(l.most));
        if half >= l.most || unfrozen_co2(l.pressure(half), t, p_bg) < l.pressure(half) {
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
            let f = |t: f64| warms(t, s, p_bg, self.wet_co2(t, p_bg), true, p_ocean, ch4);
            let usable: Vec<f64> = rests(f, fine)
                .into_iter()
                .filter(|&r| {
                    r < boiling_k(p_bg + self.wet_co2(r, p_bg) + p_ocean.min(0.8 * es_bar(r)))
                })
                .collect();
            if let Some(&root) = usable
                .iter()
                .min_by(|a, b| (*a - 288.0).abs().total_cmp(&(*b - 288.0).abs()))
            {
                // Does the heat come back by itself while the carbon stands? Weathering is far slower than ice.
                let pc = self.wet_co2(root, p_bg);
                let nudged = radiative(root + 0.5, s, p_bg, pc, true, p_ocean, ch4).t;
                let (t, free) = if nudged < root + 0.5 {
                    (root, self.wet_free(root))
                } else {
                    self.freeze_and_thaw(p_bg, ch4)
                };
                let pc = unfrozen_co2(self.laid.pressure(free), t, p_bg);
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
                let pc = unfrozen_co2(free, tt, p_bg + remnant);
                warms(tt, s, p_bg + remnant, pc, false, 0.0, ch4)
            };
            // The tilt of a planet wanders, and once in a while its poles get so cold that the air falls out there. Where the
            // ground is then cold enough to keep the frost, it does not rise again.
            let fallen = if s < FROST_MAY_STAY {
                let coldest = rests(f, fine).into_iter().next();
                coldest.filter(|&tt| unfrozen_co2(free, tt, p_bg + remnant) < free)
            } else {
                None
            };
            t = fallen.or_else(|| hottest_rest(f, fine)).unwrap_or_else(|| {
                // Dry air hardly asks how warm the ground is: hotter than any heat that was tried.
                let pc = unfrozen_co2(free, 300.0, p_bg + remnant);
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
        let pc = unfrozen_co2(free, t, p_bg + remnant);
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

/// \[A\] The hard light of a young star blows off so much air at the light and the pull of the Earth, bar/Gyr; where the wind of
/// the star reaches all of the air it takes twice as much again, and a field leaves it only the caps of the poles. By the sixth
/// power of the speed of escape it comes to some 0.8 bar for Mars over its life (Jakosky et al. 2018) and next to nothing for the
/// Earth. What is blown off goes by the light and not by how much air there is, so thin air is lost whole. And water that goes
/// with each bar of air, bar.
const BLOWN_GYR: f64 = 0.026;
const WATER_BLOWN: f64 = 8.0;
const BY_WIND: f64 = 2.0;
/// Part of the sky of the Earth that lies open to the wind.
const EARTH_OPEN: f64 = 0.1;
/// A star like the Sun shines hard for so long, Gyr, and then ever less by such a power of its age (Ribas et al. 2005).
const HARD_GYR: f64 = 0.1;
const HARD_FADES: f64 = 1.23;

/// Hard light of a star of this age, Gyr, against that when it was young.
fn hard_light(t: f64) -> f64 {
    powf((t / HARD_GYR).max(1.0), -HARD_FADES)
}

/// Small stars stay restless for long: their hard light against that of the Sun at the same light.
fn restless(mass_sun: f64) -> f64 {
    if mass_sun < 0.6 {
        powf(0.6 / mass_sun, 2.0)
    } else {
        1.0
    }
}

/// \[NEW\] The wind of a star at a planet with such a light, against that at the Earth today: it is driven by what makes the hard light.
pub fn star_wind(flux_earth: f64, mass_sun: f64, age_gyr: f64) -> f64 {
    flux_earth * restless(mass_sun) * hard_light(age_gyr) / hard_light(EARTH_GYR)
}
const EARTH_GYR: f64 = 4.57;

/// The sum of [`hard_light`] up to an age, Gyr.
fn hard_light_till(t: f64) -> f64 {
    let p = HARD_FADES - 1.0;
    t.min(HARD_GYR) + HARD_GYR / p * (1.0 - powf((t / HARD_GYR).max(1.0), -p))
}

/// \[NEW\] What the star has blown off at each age: it goes as its hard light, and by how much of the sky the field leaves open.
struct Blown {
    /// Ends of the steps, Gyr, what was gone by then, bar, and what goes in the step for each unit of [`hard_light`].
    steps: Vec<(f64, f64, f64)>,
}

impl Blown {
    /// `gyr` is what goes at the light of a young star with the field of the Earth, bar/Gyr, `open` the part of the sky that lies
    /// open at an age. The steps are short in youth.
    fn count(gyr: f64, age: f64, open: &dyn Fn(f64) -> f64) -> Blown {
        const STEPS: u32 = 16;
        let mut steps: Vec<(f64, f64, f64)> = Vec::new();
        let (mut from, mut gone) = (0.0, 0.0);
        for k in 1..=STEPS {
            let till = age * math::powi(f64::from(k) / f64::from(STEPS), 3);
            let bare = (open(0.5 * (from + till)) - EARTH_OPEN).max(0.0) / (1.0 - EARTH_OPEN);
            let rate = gyr * (1.0 + BY_WIND * bare);
            gone += rate * (hard_light_till(till) - hard_light_till(from));
            steps.push((till, gone, rate));
            from = till;
        }
        Blown { steps }
    }
    fn step(&self, t: f64) -> (f64, f64, f64) {
        let i = self.steps.partition_point(|s| s.0 < t);
        self.steps[i.min(self.steps.len() - 1)]
    }
    /// All that was gone by an age, bar.
    fn till(&self, t: f64) -> f64 {
        let (end, gone, rate) = self.step(t);
        (gone - rate * (hard_light_till(end) - hard_light_till(t))).max(0.0)
    }
    /// What goes at an age, bar/Gyr.
    fn at(&self, t: f64) -> f64 {
        self.step(t).2 * hard_light(t)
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
    let xuv = restless(star.mass_sun);
    let glow = Glow::of(star, ov.rad_factor);
    let per_glow = inner.heat_flow_w_m2 / glow.at(age).max(f64::MIN_POSITIVE);
    let heat = |t: f64| per_glow * glow.at(t);
    let core_r = inner.core_radius_fraction;
    let blown = Blown::count(
        BLOWN_GYR * body.flux_earth * xuv / powf(v_rel.max(0.05), 6.0),
        age,
        &|t| {
            let field = field_ut(body, core_r, inner.plate_tectonics, heat(t));
            open_sky(field, star_wind(body.flux_earth, star.mass_sun, t))
        },
    );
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
    // Nitrogen and argon that are still there, and the water, against what there was.
    let retained = |t: f64| {
        let bar = blown.till(t);
        math::exp(-bar / (0.78 * fnn * g_rel * g_rel).max(1.0e-9))
    };
    let sea = |t: f64| (water - WATER_BLOWN * blown.till(t)).max(0.0);
    let argon = |t: f64| 0.0093 * g_rel * g_rel * retained(t) * clamp(t / 4.5, 0.2, 2.0);
    let nitrogen = |t: f64| 0.78 * fnn * g_rel * g_rel * retained(t);
    // The star brightens as in `we_astro::stars::stage_light`; the ground cools as its elements decay.
    let light = |t: f64| 1.0 / (1.0 + 0.4 * (1.0 - t / star.main_sequence_gyr / 0.457));
    let useful = dawn::usable_light(star.teff_k);
    let light_at = |t: f64| body.flux_earth * light(t) / light(age);
    let land_at = |t: f64| {
        let depth_m = sea(t) * 1.0e5 / (1000.0 * body.gravity_ms2);
        crate::relief::land_above(depth_m, body.gravity_g, inner.plate_tectonics)
    };
    // The planet at an age, Gyr, with its carbon and with a cover on its land or without; the snapshot is one of them.
    let with = |t: f64, laid: Laid, covered: bool| {
        let s = light_at(t);
        Inventory {
            s,
            age: t,
            laid,
            p_ocean: sea(t), // bar of water column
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
            blown_gyr: blown.at(t),
            other_bar: nitrogen(t) + argon(t),
            water_bar: sea(t),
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
        // Where the light boils a sea away, nothing of it is left to lie under ice, also on ground that is cold by itself.
        let water = if inv.s < BOILS_AT { inv.p_ocean } else { 0.0 };
        let (sea, floor) =
            dawn::where_liquid(sol.state, sol.t, water, body.gravity_ms2, heat(t), icy);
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
        dawn::tell(
            luck,
            age,
            ov.photosynthesis != Some(false),
            ov.neighbour_life_gyr,
            &scene,
        )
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
            body.water_fraction * body.mass_earth * crate::consts::M_E / 1e12 * sea(age) / water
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
