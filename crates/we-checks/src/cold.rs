//! The cold kernel (p6 3.15 `cold_state`): closed-form body cooling with a finite shivering reserve.
//! Owned here; we-body's thermal model builds on these constants (ARCHITECTURE.md 12 #7).

use crate::body_ref::{bsa_m2, Body};
use crate::error::{finite, non_negative, CheckError};
use serde::{Deserialize, Serialize};
use we_core::error::{InvalidInput, InvalidReason};
use we_core::math;

/// Specific heat of the body, J/kg/K.
pub const BODY_HEAT_J_KG_K: f64 = 3470.0;
/// 1 met = 58.2 W/m^2 (ASHRAE Handbook Fundamentals, ch. 9).
pub const BASAL_W_M2: f64 = 58.2;
/// Highest metabolic multiple (full shivering).
pub const MAX_METABOLIC_FACTOR: f64 = 3.5;
/// Resting metabolism plus what can be kept up indefinitely.
pub const SUSTAINED_FACTOR: f64 = 1.3;
/// About 4 h of full shivering for a fit adult, J/m^2.
pub const SHIVER_RESERVE_J_M2: f64 = 1.84e6;
/// Shivering fails below this core temperature, C.
pub const SHIVER_MIN_C: f64 = 32.0;
/// Tissue insulation, m^2 K/W.
pub const TISSUE_R: f64 = 0.09;
/// One clo, m^2 K/W.
pub const CLO_R: f64 = 0.155;
/// Skin-to-water heat transfer, W/m^2/K. // [unverified]
pub const WATER_H: f64 = 230.0;
/// Share of clothing insulation kept under water. // [unverified]
pub const WATER_CLO_FACTOR: f64 = 0.1;
/// Share of clothing insulation kept when wet.
pub const WET_CLO_FACTOR: f64 = 0.3;
/// Normal core temperature, C.
pub const NORMAL_CORE_C: f64 = 37.0;
/// \[NEW\] The chemistry of a cooled body goes so many times slower for ten degrees less in its core (van 't Hoff's rule:
/// two to three for the chemistry of life). Two, the slow end of it, is 6.7 % a degree; under therapeutic cooling 7 to 10 %
/// a degree are measured (Polderman 2009, Crit Care Med 37:S186) \[A\].
pub const Q10: f64 = 2.0;
/// \[NEW\] The cooling of a slowed body has no closed form: it is worked out in steps of this share of its time constant.
const COOLING_STEP: f64 = 1.0 / 256.0;
/// \[NEW\] Halvings of such a step in which a bound is found.
const BOUND_HALVINGS: u32 = 50;
/// \[NEW\] p6 7.14: hours of warm rest that refill the shivering reserve from empty. // [unverified]
pub const RESERVE_REFILL_H: f64 = 8.0;

/// Pressure at which the exchange laws of a body in air were measured, hPa (standard atmosphere). A place gives its
/// own pressure as a share of it, `pressure_rel`.
pub const P_REF_HPA: f64 = 1013.25;

/// Convection of a body in air, W/m2K: max(3.1, 8.3 wind^0.6 p_rel^0.6). Forced convection goes with the Reynolds
/// number, so with the air density to the same power as the wind (laws/library.json heat.forced_convection); the
/// floor of still air does not follow the pressure.
pub fn convection_w_m2k(wind_m_s: f64, pressure_rel: f64) -> f64 {
    (8.3 * math::powf(wind_m_s, 0.6) * math::powf(pressure_rel, 0.6)).max(3.1)
}

/// \[NEW\] What a body has against the cold of its own, for a m^2 of its skin. The default is that of a grown human.
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Shell {
    /// Heat of rest on the scale of `BASAL_W_M2`.
    pub basal_w_m2: f64,
    /// Resistance of its flesh and fat with the skin shut, m^2 K/W.
    pub tissue_r: f64,
    /// Heat it can shiver before it is worn out, J/m^2.
    pub shiver_j_m2: f64,
    /// Its fur, clo.
    pub coat_clo: f64,
}

impl Default for Shell {
    fn default() -> Shell {
        Shell { basal_w_m2: BASAL_W_M2, tissue_r: TISSUE_R, shiver_j_m2: SHIVER_RESERVE_J_M2, coat_clo: 0.0 }
    }
}

impl Shell {
    /// Heat of rest and of what can be kept up beside it, W/m^2.
    pub fn steady_w_m2(&self) -> f64 {
        SUSTAINED_FACTOR * self.basal_w_m2
    }
    /// The most that shivering adds to it, W/m^2.
    pub fn shiver_w_m2(&self) -> f64 {
        (MAX_METABOLIC_FACTOR - SUSTAINED_FACTOR) * self.basal_w_m2
    }
}

/// One cold exposure.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ColdExposure {
    pub air_c: f64,
    #[serde(default)]
    pub wind_m_s: f64,
    #[serde(default)]
    pub clo: f64,
    pub hours: f64,
    #[serde(default)]
    pub wet: bool,
    #[serde(default)]
    pub in_water: bool,
    /// Overrides the body's endurance (0..1); None = body endurance (saves pass the current capacity).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub endurance: Option<f64>,
    #[serde(default = "default_core")]
    pub start_c: f64,
    /// Shivering reserve 0..1 at the start.
    #[serde(default = "one")]
    pub reserve: f64,
    /// Multiplies the dry heat loss: r_eff = r / heat_loss.
    #[serde(default = "one")]
    pub heat_loss: f64,
    /// Air pressure of the place over `P_REF_HPA`; 1 = the reference. Counts in air only.
    #[serde(default = "one")]
    pub pressure_rel: f64,
    /// \[NEW\] The body's own means against the cold.
    #[serde(default)]
    pub shell: Shell,
}

fn default_core() -> f64 {
    NORMAL_CORE_C
}
fn one() -> f64 {
    1.0
}

impl ColdExposure {
    /// A fresh exposure in air.
    pub fn air(air_c: f64, wind_m_s: f64, clo: f64, hours: f64) -> ColdExposure {
        ColdExposure {
            air_c,
            wind_m_s,
            clo,
            hours,
            wet: false,
            in_water: false,
            endurance: None,
            start_c: NORMAL_CORE_C,
            reserve: 1.0,
            heat_loss: 1.0,
            pressure_rel: 1.0,
            shell: Shell::default(),
        }
    }
    /// The same exposure in air of another pressure (share of `P_REF_HPA`).
    #[must_use]
    pub fn with_pressure(mut self, p_rel: f64) -> ColdExposure {
        self.pressure_rel = p_rel;
        self
    }
    /// A fresh immersion.
    pub fn water(water_c: f64, clo: f64, hours: f64) -> ColdExposure {
        ColdExposure { in_water: true, ..ColdExposure::air(water_c, 0.0, clo, hours) }
    }
    /// The next step starting from a state.
    #[must_use]
    pub fn from_state(mut self, s: &ColdState) -> ColdExposure {
        self.start_c = s.core_c;
        self.reserve = s.reserve;
        self
    }
    pub fn validate(&self) -> Result<(), CheckError> {
        finite(self.air_c, "air_c")?;
        non_negative(self.wind_m_s, "wind_m_s")?;
        non_negative(self.clo, "clo")?;
        non_negative(self.hours, "hours")?;
        non_negative(self.pressure_rel, "pressure_rel")?;
        finite(self.start_c, "start_c")?;
        crate::error::in_range(self.reserve, 0.0, 1.0, "reserve")?;
        if !(finite(self.heat_loss, "heat_loss")? > 0.0) {
            return Err(InvalidInput::new("heat_loss", InvalidReason::Other("must be > 0")).into());
        }
        if let Some(e) = self.endurance {
            finite(e, "endurance")?;
        }
        non_negative(self.shell.basal_w_m2, "shell.basal_w_m2")?;
        non_negative(self.shell.tissue_r, "shell.tissue_r")?;
        non_negative(self.shell.shiver_j_m2, "shell.shiver_j_m2")?;
        non_negative(self.shell.coat_clo, "shell.coat_clo")?;
        Ok(())
    }
}

/// Result of a cold exposure.
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ColdState {
    pub core_c: f64,
    /// Initial heat loss not covered by metabolism and shivering, W (rounded to 2 decimals).
    pub deficit_w: f64,
    /// Shivering energy left, 0..1.
    pub reserve: f64,
}

/// \[NEW\] The share of its heat of rest a body still makes at this core. Not over 1: what heat does is not this law's.
pub fn slowed(core_c: f64) -> f64 {
    math::powf(Q10, (core_c - NORMAL_CORE_C).min(0.0) / 10.0)
}

/// \[NEW\] What a cooled core goes by, for a m^2 of skin. The one law of it, for the kernel and for the body.
#[derive(Copy, Clone, Debug)]
pub struct Cooling {
    pub air_c: f64,
    /// Heat of rest and what is kept up beside it, at 37 C: a colder body makes less of it (`slowed`).
    pub rest_w_m2: f64,
    /// Heat that does not follow the core: shivering, W/m^2.
    pub more_w_m2: f64,
    /// Resistance from the core to the air, m^2 K/W.
    pub r: f64,
    /// Time constant, s.
    pub tau_s: f64,
}

/// \[NEW\] Where `Cooling::run` came to.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Cooled {
    pub core_c: f64,
    /// Seconds until the bound, or all of them.
    pub used_s: f64,
    /// Seconds of whole heat of rest made in them.
    pub rest_s: f64,
}

impl Cooling {
    /// Where the core would come to if the body went on making the heat it makes at this core.
    pub fn target_c(&self, core_c: f64) -> f64 {
        self.air_c + (self.rest_w_m2 * slowed(core_c) + self.more_w_m2) * self.r
    }

    /// One Runge-Kutta step: the core and the seconds of whole rest.
    fn step(&self, core: f64, dt: f64) -> (f64, f64) {
        let f = |t: f64| (self.target_c(t) - t) / self.tau_s;
        let k1 = f(core);
        let b = core + k1 * dt / 2.0;
        let k2 = f(b);
        let c = core + k2 * dt / 2.0;
        let k3 = f(c);
        let d = core + k3 * dt;
        let k4 = f(d);
        let rest = slowed(core) + 2.0 * (slowed(b) + slowed(c)) + slowed(d);
        (core + (k1 + 2.0 * (k2 + k3) + k4) * dt / 6.0, rest * dt / 6.0)
    }

    /// The core after so many seconds, or when it comes to `stop`.
    pub fn run(&self, core_c: f64, stop: Option<f64>, seconds: f64) -> Cooled {
        if !(self.tau_s > 0.0) {
            let core_c = self.target_c(core_c);
            return Cooled { core_c, used_s: seconds, rest_s: seconds * slowed(core_c) };
        }
        let n = math::ceil(seconds / (self.tau_s * COOLING_STEP)).max(1.0);
        let dt = seconds / n;
        let (mut core, mut rest_s) = (core_c, 0.0);
        for i in 0..n as u64 {
            let (next, rest) = self.step(core, dt);
            let past = |t: f64| stop.filter(|s| (core < *s && *s <= t) || (t <= *s && *s < core));
            if let Some(s) = past(next) {
                let (mut lo, mut hi) = (0.0, dt);
                for _ in 0..BOUND_HALVINGS {
                    let mid = 0.5 * (lo + hi);
                    if past(self.step(core, mid).0).is_some() {
                        hi = mid;
                    } else {
                        lo = mid;
                    }
                }
                rest_s += self.step(core, hi).1;
                return Cooled { core_c: s, used_s: i as f64 * dt + hi, rest_s };
            }
            core = next;
            rest_s += rest;
        }
        Cooled { core_c: core, used_s: seconds, rest_s }
    }
}

/// Cooling of a body (p6 3.15), whose heat of rest goes with its core (`Cooling`). Steps compose when core and reserve
/// are carried over. With
/// `rewarming` (\[NEW\], fixes p6 7.14) a core below 37 C whose heat production exceeds its loss relaxes
/// toward min(37, equilibrium), and the reserve refills linearly over RESERVE_REFILL_H.
/// Golden: age 30, 5 C water, 0 clo, 1 h -> core 33.5347, deficit 240.9 W, reserve .74949
/// (33.7509 before the heat of rest followed the core).
pub fn cold_state(body: &Body, e: &ColdExposure, rewarming: bool) -> Result<ColdState, CheckError> {
    e.validate()?;
    body.validate()?;
    let area = bsa_m2(body);
    if !(area > 0.0) || !area.is_finite() {
        return Err(InvalidInput::new("body surface area", InvalidReason::Other("must be > 0")).into());
    }
    let h = if e.in_water { WATER_H } else { convection_w_m2k(e.wind_m_s, e.pressure_rel) + 4.7 };
    let clo = (e.clo + e.shell.coat_clo)
        * if e.in_water {
            WATER_CLO_FACTOR
        } else if e.wet {
            WET_CLO_FACTOR
        } else {
            1.0
        };
    let r = (e.shell.tissue_r + CLO_R * clo + 1.0 / h) / e.heat_loss;
    let tau = body.mass_kg * BODY_HEAT_J_KG_K * r / area;
    let endur = math::clamp(e.endurance.unwrap_or(body.endurance), 0.0, 1.0);
    let steady = e.shell.steady_w_m2();
    let shiver = e.shell.shiver_w_m2() * endur;
    let full = e.shell.shiver_j_m2 * endur;
    let mut energy = e.reserve * full;
    let mut t = e.hours * 3600.0;
    let mut core = e.start_c;
    let rest = |core: f64| steady * slowed(core);
    let cooling = |more_w_m2: f64| Cooling { air_c: e.air_c, rest_w_m2: steady, more_w_m2, r, tau_s: tau };
    let deficit = (area * ((core - e.air_c) / r - rest(core) - shiver)).max(0.0);
    if (core - e.air_c) / r > rest(core) && t > 0.0 {
        if energy > 0.0 && shiver > 0.0 && core > SHIVER_MIN_C {
            let need = (core - e.air_c) / r - rest(core);
            if need <= shiver {
                // Shivering covers the loss until the reserve runs out; the core holds.
                let hold = energy / need;
                let used = t.min(hold);
                energy = if t >= hold { 0.0 } else { energy - need * t };
                t -= used;
            } else {
                let to_empty = energy / shiver;
                let c = cooling(shiver).run(core, Some(SHIVER_MIN_C), t.min(to_empty));
                core = c.core_c;
                energy = if c.used_s == to_empty { 0.0 } else { energy - shiver * c.used_s };
                t -= c.used_s;
            }
        }
        if t > 0.0 {
            core = cooling(0.0).run(core, None, t).core_c;
        }
    } else if rewarming && t > 0.0 {
        if core < NORMAL_CORE_C && cooling(0.0).target_c(core) > core {
            core = cooling(0.0).run(core, Some(NORMAL_CORE_C), t).core_c;
        }
        if full > 0.0 {
            energy = (energy + full * t / (RESERVE_REFILL_H * 3600.0)).min(full);
        }
    }
    Ok(ColdState {
        core_c: core,
        deficit_w: math::round_to(deficit, 2),
        reserve: if full > 0.0 { energy / full } else { 0.0 },
    })
}

/// North American wind chill index (valid at or below 10 C and above 4.8 km/h; else the air temperature).
/// (-10, 30) -> -19.5; (-20, 20) -> -30.5; (15, 30) -> 15.
pub fn wind_chill_c(air_c: f64, wind_km_h: f64) -> f64 {
    if air_c > 10.0 || wind_km_h <= 4.8 {
        return air_c;
    }
    let v = math::powf(wind_km_h, 0.16);
    13.12 + 0.6215 * air_c - 11.37 * v + 0.3965 * air_c * v
}

#[cfg(test)]
mod tests {
    use super::*;

    fn man() -> Body {
        Body::reference(30.0).unwrap()
    }
    fn core(b: &Body, e: &ColdExposure) -> f64 {
        cold_state(b, e, false).unwrap().core_c
    }

    #[test]
    fn golden() {
        let s = cold_state(&man(), &ColdExposure::water(5.0, 0.0, 1.0), false).unwrap();
        assert!((s.core_c - 33.5347).abs() < 5e-5, "{}", s.core_c);
        assert!((s.deficit_w - 240.9).abs() < 0.05, "{}", s.deficit_w);
        assert!((s.reserve - 0.74949).abs() < 5e-6, "{}", s.reserve);
    }

    #[test]
    fn invariants() {
        // p6 6.19
        let m = man();
        let mut reach = None;
        for i in 1..=300 {
            let h = f64::from(i) * 0.01;
            if core(&m, &ColdExposure::water(5.0, 0.0, h)) <= 35.0 {
                reach = Some(h);
                break;
            }
        }
        let h = reach.expect("reaches 35");
        assert!(h > 0.3 && h < 3.0, "{h}");
        assert!(core(&m, &ColdExposure::water(0.0, 0.0, 1.0)) < core(&m, &ColdExposure::water(5.0, 0.0, 1.0)));
        let baby = Body::reference(0.5).unwrap();
        assert!(core(&baby, &ColdExposure::water(10.0, 0.0, 0.5)) < core(&m, &ColdExposure::water(10.0, 0.0, 0.5)));
        assert_eq!(core(&m, &ColdExposure::air(22.0, 0.0, 1.0, 8.0)), 37.0);
        assert_eq!(core(&m, &ColdExposure::air(22.0, 0.0, 1.0, 168.0)), 37.0);
        let dry = ColdExposure::air(0.0, 3.0, 1.0, 12.0);
        let wet = ColdExposure { wet: true, ..dry.clone() };
        assert!(core(&m, &wet) < core(&m, &dry));
        let mut last = core(&m, &ColdExposure::air(10.0, 2.0, 0.5, 12.0));
        for t in (-40..10).rev() {
            let c = core(&m, &ColdExposure::air(f64::from(t), 2.0, 0.5, 12.0));
            assert!(c <= last && last - c < 6.0, "{t}");
            last = c;
        }
        assert!(core(&m, &ColdExposure::air(-21.0, 0.0, 0.0, 24.0)) < 28.0);
        assert!(core(&m, &ColdExposure::air(-20.0, 0.0, 0.0, 72.0)) < 24.0);
        assert!(core(&m, &ColdExposure::air(-40.0, 0.0, 1.0, 72.0)) < 30.0);
        assert_eq!(core(&m, &ColdExposure::air(5.0, 0.0, 1.0, 4.0)), 37.0);
        assert!(core(&m, &ColdExposure::air(-10.0, 0.0, 0.5, 48.0)) < 33.0);
        // step composition 7 h + 23 h == 30 h
        let whole = cold_state(&m, &ColdExposure::air(-10.0, 0.0, 0.5, 30.0), false).unwrap();
        let first = cold_state(&m, &ColdExposure::air(-10.0, 0.0, 0.5, 7.0), false).unwrap();
        let second = cold_state(&m, &ColdExposure::air(-10.0, 0.0, 0.5, 23.0).from_state(&first), false).unwrap();
        assert!((whole.core_c - second.core_c).abs() < 1e-6);
        assert!((whole.reserve - second.reserve).abs() < 1e-6);
    }

    /// A cooled body makes less heat: worn out in the frost it goes on cooling and does not come to rest at some 26 C. Who
    /// is well and a degree too cold still shivers himself warm.
    #[test]
    fn a_cooled_body_makes_less_heat() {
        assert_eq!((slowed(37.0), slowed(39.0), slowed(27.0)), (1.0, 1.0, 0.5));
        let s = Shell::default();
        let most = |c: f64| s.steady_w_m2() * slowed(c) + s.shiver_w_m2();
        assert!(most(36.0) > 0.97 * most(37.0), "{}", most(36.0) / most(37.0));
        let m = man();
        let worn = ColdExposure { reserve: 0.0, start_c: 32.0, ..ColdExposure::air(-10.0, 4.0, 2.0, 72.0) };
        assert!(core(&m, &worn) < 15.0, "{}", core(&m, &worn));
        // the seconds of rest it counts are the heat it made
        let c = Cooling { air_c: -10.0, rest_w_m2: 75.0, more_w_m2: 0.0, r: 0.4, tau_s: 50_000.0 };
        let d = c.run(32.0, None, 7200.0);
        let stored = (d.core_c - 32.0) * c.tau_s / c.r;
        let half = c.run(32.0, None, 3600.0);
        let lost = (32.0 + 4.0 * half.core_c + d.core_c + 6.0 * 10.0) / 6.0 / c.r * 7200.0;
        assert!((75.0 * d.rest_s - lost - stored).abs() < 1e-4 * lost, "{} {lost} {stored}", d.rest_s);
        let at = c.run(32.0, Some(30.0), 1e6);
        assert_eq!(at.core_c, 30.0);
        assert!((c.run(32.0, None, at.used_s).core_c - 30.0).abs() < 1e-6);
    }

    #[test]
    fn rewarming_new() {
        let m = man();
        let cold = cold_state(&m, &ColdExposure::water(5.0, 0.0, 1.0), true).unwrap();
        // Python behaviour: a cold core in warm air stays put
        let still = cold_state(&m, &ColdExposure::air(25.0, 0.0, 1.0, 2.0).from_state(&cold), false).unwrap();
        assert_eq!(still.core_c, cold.core_c);
        // improved: it rewarms and the reserve refills, never above 37
        let warm = cold_state(&m, &ColdExposure::air(25.0, 0.0, 1.0, 2.0).from_state(&cold), true).unwrap();
        assert!(warm.core_c > cold.core_c && warm.core_c <= 37.0);
        assert!(warm.reserve > cold.reserve);
        let long = cold_state(&m, &ColdExposure::air(25.0, 0.0, 1.0, 100.0).from_state(&cold), true).unwrap();
        assert!(long.core_c <= 37.0 && (long.reserve - 1.0).abs() < 1e-12);
    }

    #[test]
    fn thin_air_chills_less_in_the_wind_only() {
        let m = man();
        let at = |wind: f64, p_rel: f64| core(&m, &ColdExposure::air(-20.0, wind, 0.5, 6.0).with_pressure(p_rel));
        assert_eq!(at(8.0, 1.0), core(&m, &ColdExposure::air(-20.0, 8.0, 0.5, 6.0)), "1 is the reference");
        assert!(
            at(8.0, 0.3) > at(8.0, 1.0) && at(8.0, 1.0) > at(8.0, 3.0),
            "{} {} {}",
            at(8.0, 0.3),
            at(8.0, 1.0),
            at(8.0, 3.0)
        );
        assert_eq!(at(0.0, 0.3), at(0.0, 3.0), "still air");
        // a wind in air of half the density cools like half the wind
        assert!((convection_w_m2k(8.0, 0.5) - convection_w_m2k(4.0, 1.0)).abs() < 1e-12);
        let w = ColdExposure::water(5.0, 0.0, 1.0);
        assert_eq!(core(&m, &w.clone().with_pressure(0.3)), core(&m, &w), "water does not follow the air");
        // an exposure written before the pressure was known reads as the reference
        let old: ColdExposure =
            serde_json::from_str(r#"{"air_c":-20.0,"wind_m_s":8.0,"clo":0.5,"hours":6.0}"#).unwrap();
        assert_eq!(old.pressure_rel, 1.0);
    }

    #[test]
    fn validation() {
        let m = man();
        assert!(cold_state(&m, &ColdExposure::air(f64::NAN, 0.0, 0.0, 1.0), true).is_err());
        assert!(cold_state(&m, &ColdExposure::air(0.0, -1.0, 0.0, 1.0), true).is_err());
        assert!(cold_state(&m, &ColdExposure { reserve: 2.0, ..ColdExposure::air(0.0, 0.0, 0.0, 1.0) }, true).is_err());
        assert!(cold_state(&m, &ColdExposure::air(0.0, 0.0, 0.0, 1.0).with_pressure(-0.1), true).is_err());
        assert!(
            cold_state(&m, &ColdExposure { heat_loss: 0.0, ..ColdExposure::air(0.0, 0.0, 0.0, 1.0) }, true).is_err()
        );
    }

    #[test]
    fn wind_chill() {
        assert!((wind_chill_c(-10.0, 30.0) + 19.5).abs() < 0.05);
        assert!((wind_chill_c(-20.0, 20.0) + 30.5).abs() < 0.05);
        assert_eq!(wind_chill_c(15.0, 30.0), 15.0);
    }
}
