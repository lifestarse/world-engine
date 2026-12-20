//! \[NEW\] (p1 8.2, 8.4, 8.5) The host star of a planetary system: a lazily evaluated
//! [`StarState`] at any cosmic time, stage changes, insolation, equilibrium temperature, the
//! continuously habitable zone, XUV activity and a keyed flare process.

use super::consts::*;
use super::cosmology::t_now;
use super::stellar::{schedule_model, star_state_with, HabitableZone, Model, Stage, StarParams, StarState};
use crate::domains;
use crate::error::{in_range, non_negative, positive, AstroError, AstroResult};
use crate::util::pow10;
use serde::{Deserialize, Serialize};
use we_core::math;
use we_core::rng::Stream;
use we_core::time::CosmicTime;

/// A star attached to a planetary system: initial mass, metallicity and birth time.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HostStar {
    pub mass_initial_msun: f64,
    /// Cosmic birth time, yr.
    pub birth_yr: f64,
    pub params: StarParams,
}

/// A change of evolutionary stage of the host star.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StageChange {
    pub from: Stage,
    pub to: Stage,
    pub t_yr: f64,
}

/// Change signals between two evaluations of the host star (for climate and biosphere).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum HostSignal {
    StageChanged(StageChange),
    /// Luminosity changed by more than 0.1 %.
    InsolationChanged { t_yr: f64, from_lsun: f64, to_lsun: f64 },
    /// Habitable-zone edges moved by more than 0.1 %.
    HabitableZoneShift { t_yr: f64, inner_au: f64, outer_au: f64 },
}

/// One stellar flare.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Flare {
    pub t_yr: f64,
    pub energy_erg: f64,
    /// Bolometric fluence at the planet, J/m^2.
    pub fluence_j_m2: f64,
}

/// Flares of an interval and whether the bucket cap cut the list.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FlareBatch {
    pub flares: Vec<Flare>,
    pub complete: bool,
}

/// Saturated XUV-to-bolometric ratio 10^-3.13 (Jackson et al. 2012). \[unverified\]
pub const XUV_SATURATED_RATIO: f64 = 7.413_102_413_009_175e-4;
/// Flare buckets visited per query.
pub const MAX_FLARE_BUCKETS: u64 = 200_000;

/// Highest flare energy decade drawn as its own layer (10^40 erg and up is one open layer). [NEW]
pub const FLARE_TOP_DECADE: i32 = 40;

/// Decade layers [lo, hi] covering energies >= e_min.
fn flare_decades(e_min: f64) -> (i32, i32) {
    let lo = f64::floor(math::log10(e_min)) as i32;
    (lo, lo.max(FLARE_TOP_DECADE))
}

impl HostStar {
    pub fn new(mass_initial_msun: f64, birth_yr: f64, params: StarParams) -> AstroResult<HostStar> {
        positive("mass_initial_msun", mass_initial_msun)?;
        non_negative("birth_yr", birth_yr)?;
        Ok(HostStar { mass_initial_msun, birth_yr, params: StarParams { birth_yr: Some(birth_yr), ..params } })
    }

    /// A Sun-like host: mass uniform in [lo, hi] from a keyed draw, given age at T_NOW
    /// (DECISIONS.md 13: default epoch ~4.6 Gyr host-star age).
    pub fn draw(stream: Stream, mass_lo: f64, mass_hi: f64, age_today_yr: f64, params: StarParams) -> AstroResult<HostStar> {
        let lo = positive("mass_lo", mass_lo)?;
        let hi = positive("mass_hi", mass_hi)?;
        let age = non_negative("age_today_yr", age_today_yr)?;
        let m = stream.domain(domains::STARS_HOST).range_f64("mass", lo.min(hi), lo.max(hi));
        HostStar::new(m, (t_now() - age).max(EARLIEST_BIRTH_YR), params)
    }

    /// The Sun: 1 Msun, 4.57 Gyr old today.
    pub fn sun() -> HostStar {
        HostStar {
            mass_initial_msun: 1.0,
            birth_yr: t_now() - 4.57e9,
            params: StarParams { birth_yr: Some(t_now() - 4.57e9), ..StarParams::default() },
        }
    }

    /// State at cosmic time t (error before birth).
    pub fn state_at(&self, t_yr: f64) -> AstroResult<StarState> {
        let t = non_negative("t_yr", t_yr)?;
        if t < self.birth_yr {
            return Err(AstroError::BadParam("host star not yet born"));
        }
        star_state_with(self.mass_initial_msun, t - self.birth_yr, &self.params)
    }

    /// State at a double-double cosmic time (age computed without cancellation).
    pub fn state_at_cosmic(&self, t: CosmicTime) -> AstroResult<StarState> {
        let age = t.minus(CosmicTime::from_years(self.birth_yr));
        if age < 0.0 {
            return Err(AstroError::BadParam("host star not yet born"));
        }
        star_state_with(self.mass_initial_msun, age, &self.params)
    }

    /// Age at t.
    pub fn age_at(&self, t_yr: f64) -> f64 {
        t_yr - self.birth_yr
    }

    /// Stage boundaries crossed in [t0, t1).
    pub fn stage_changes_between(&self, t0: f64, t1: f64) -> AstroResult<Vec<StageChange>> {
        if self.mass_initial_msun < H_BURNING_LIMIT {
            // A substellar host never fuses hydrogen: its only stage change is proton-decay
            // dispersal, at cosmic time PROTON_GONE_EFOLDS * tau (as star_state reports it).
            let mut out = Vec::new();
            if let Some(tau) = self.params.proton_lifetime_yr {
                let t = (PROTON_GONE_EFOLDS * tau).max(self.birth_yr);
                if t >= t0 && t < t1 {
                    let from = star_state_with(self.mass_initial_msun, 0.0, &self.params)?.stage;
                    let to = star_state_with(self.mass_initial_msun, (t - self.birth_yr) * (1.0 + 1e-9) + 1.0, &self.params)?.stage;
                    if from != to {
                        out.push(StageChange { from, to, t_yr: t });
                    }
                }
            }
            return Ok(out);
        }
        let sched = schedule_model(self.mass_initial_msun, Model::from_params(&self.params));
        let mut out = Vec::new();
        let mut boundaries: Vec<(f64, Stage)> = sched.windows(2).map(|w| (w[1].age_start, w[1].stage)).collect();
        if let Some(last) = sched.last() {
            // The death: the remnant stage is whatever star_state says just after.
            let after = star_state_with(self.mass_initial_msun, last.age_end, &self.params)?;
            boundaries.push((last.age_end, after.stage));
        }
        let mut prev = sched.first().map_or(Stage::PreMainSequence, |s| s.stage);
        for (age, stage) in boundaries {
            let t = self.birth_yr + age;
            if t >= t0 && t < t1 {
                out.push(StageChange { from: prev, to: stage, t_yr: t });
            }
            prev = stage;
        }
        Ok(out)
    }

    /// Bolometric flux at distance a: L L_sun / (4 pi (a AU)^2), W/m^2.
    pub fn insolation_w_m2(&self, t_yr: f64, a_au: f64) -> AstroResult<f64> {
        let a = positive("a_au", a_au)?;
        Ok(insolation_w_m2(self.state_at(t_yr)?.luminosity_lsun, a))
    }

    /// Equilibrium temperature (L L_sun (1 - A) / (16 pi sigma (a AU)^2))^(1/4), K.
    pub fn equilibrium_temperature_k(&self, t_yr: f64, a_au: f64, albedo: f64) -> AstroResult<f64> {
        let a = positive("a_au", a_au)?;
        let alb = in_range("albedo", albedo, 0.0, 1.0)?;
        Ok(equilibrium_temperature_k(self.state_at(t_yr)?.luminosity_lsun, a, alb))
    }

    /// Continuously habitable zone over [t0, t1]: the intersection of the conservative zones at
    /// every stage boundary and at `samples` evenly spaced times. None if empty or dark.
    pub fn continuously_habitable_zone(&self, t0: f64, t1: f64, samples: usize) -> AstroResult<Option<(f64, f64)>> {
        let t0 = non_negative("t0", t0)?.max(self.birth_yr);
        let t1 = non_negative("t1", t1)?;
        if t1 < t0 {
            return Err(AstroError::BadParam("t1 < t0"));
        }
        let n = samples.max(2);
        let mut times: Vec<f64> = (0..n).map(|i| t0 + (t1 - t0) * i as f64 / (n - 1) as f64).collect();
        for c in self.stage_changes_between(t0, t1)? {
            times.push(c.t_yr);
            times.push(super::super::util::next_down_positive(c.t_yr).max(t0));
        }
        times.sort_by(f64::total_cmp);
        let (mut inner, mut outer) = (0.0_f64, f64::INFINITY);
        for t in times {
            match self.state_at(t)?.habitable_zone {
                None => return Ok(None),
                Some(HabitableZone { inner_au, outer_au, .. }) => {
                    inner = inner.max(inner_au);
                    outer = outer.min(outer_au);
                }
            }
        }
        Ok(if inner < outer { Some((inner, outer)) } else { None })
    }

    /// XUV luminosity, Lsun: L_X/L_bol = 10^-3.13 while saturated (age < 1e8 m^-1 yr), then
    /// falling as (age / t_sat)^-1.5 (Jackson et al. 2012-style). \[unverified\]
    pub fn xuv_luminosity_lsun(&self, t_yr: f64) -> AstroResult<f64> {
        let s = self.state_at(t_yr)?;
        Ok(s.luminosity_lsun * self.xuv_ratio(s.age_yr))
    }

    fn xuv_ratio(&self, age: f64) -> f64 {
        let t_sat = 1e8 / self.mass_initial_msun;
        if age < t_sat {
            XUV_SATURATED_RATIO
        } else {
            XUV_SATURATED_RATIO * math::powf(age / t_sat, -1.5)
        }
    }

    /// Mean rate of flares with energy above 1e32 erg, per year: by spectral class, scaled with
    /// activity (the XUV ratio over its saturated value). \[NEW\] \[unverified\] M 50, K 5, G 0.5, else 0.05 /yr
    /// when saturated; cumulative energy spectrum N(>E) ~ E^-0.8.
    pub fn flare_rate_per_yr(&self, t_yr: f64) -> AstroResult<f64> {
        use super::stellar::SpectralClass as C;
        let s = self.state_at(t_yr)?;
        if !s.shining_by_fusion {
            return Ok(0.0);
        }
        let base = match s.spectral_class {
            Some(C::M) => 50.0,
            Some(C::K) => 5.0,
            Some(C::G) => 0.5,
            _ => 0.05,
        };
        Ok(base * self.xuv_ratio(s.age_yr) / XUV_SATURATED_RATIO)
    }

    /// Flares in [t0, t1) above `min_energy_erg`, seen at distance a_au. Counter-keyed per
    /// one-year bucket, so intervals add up exactly and queries are order independent.
    pub fn flares_between(&self, stream: Stream, t0: f64, t1: f64, min_energy_erg: f64, a_au: f64) -> AstroResult<FlareBatch> {
        let t0 = non_negative("t0", t0)?;
        let t1 = non_negative("t1", t1)?;
        let e_min = positive("min_energy_erg", min_energy_erg)?;
        let a = positive("a_au", a_au)?;
        if t1 <= t0 {
            return Ok(FlareBatch { flares: Vec::new(), complete: true });
        }
        let dom = stream.domain(domains::STARS_FLARE);
        let b0 = t0.floor() as i64;
        let b1 = t1.ceil() as i64;
        let mut flares = Vec::new();
        let mut complete = true;
        for (visited, b) in (b0..b1).enumerate() {
            if visited as u64 >= MAX_FLARE_BUCKETS {
                complete = false;
                break;
            }
            let mid = (b as f64 + 0.5).max(self.birth_yr);
            let rate_1e32 = self.flare_rate_per_yr(mid).unwrap_or(0.0);
            if rate_1e32 <= 0.0 {
                continue;
            }
            // [NEW] Energy decades are drawn as independent layers keyed by (bucket, decade),
            // never by the threshold, so a higher-threshold query returns exactly the subset of
            // a lower-threshold one (review fix). N(>E) = R32 (E / 1e32)^-0.8 (p1 flare FFD).
            let n_above = |e: f64| rate_1e32 * math::powf(e / 1e32, -0.8);
            let (lo, hi) = flare_decades(e_min);
            for k in lo..=hi {
                let ea = pow10(k as f64);
                let top = k == hi;
                let eb = pow10(k as f64 + 1.0);
                let rate = if top { n_above(ea) } else { (n_above(ea) - n_above(eb)).max(0.0) };
                if rate <= 0.0 {
                    continue;
                }
                let mut seq = dom.sub((b, k)).seq();
                let n = seq.poisson(rate);
                for _ in 0..n {
                    let t = b as f64 + seq.unit();
                    let u = seq.unit_open();
                    let e = if top {
                        ea * math::powf(u, -1.0 / 0.8)
                    } else {
                        let (pa, pb) = (math::powf(ea, -0.8), math::powf(eb, -0.8));
                        math::powf(pa - u * (pa - pb), -1.0 / 0.8).clamp(ea, eb)
                    };
                    if e >= e_min && t >= t0 && t < t1 {
                        let r = a * AU;
                        flares.push(Flare { t_yr: t, energy_erg: e, fluence_j_m2: e * ERG / (4.0 * math::PI * r * r) });
                    }
                }
            }
        }
        flares.sort_by(|x, y| x.t_yr.total_cmp(&y.t_yr).then(x.energy_erg.total_cmp(&y.energy_erg)));
        Ok(FlareBatch { flares, complete })
    }

    /// Signals between the state at t0 and at t1 (stage changes inside, and luminosity or
    /// habitable-zone moves above 0.1 %).
    pub fn signals_between(&self, t0: f64, t1: f64) -> AstroResult<Vec<HostSignal>> {
        let mut out: Vec<HostSignal> = self.stage_changes_between(t0, t1)?.into_iter().map(HostSignal::StageChanged).collect();
        let a = self.state_at(t0.max(self.birth_yr))?;
        let b = self.state_at(t1.max(self.birth_yr))?;
        let rel = |x: f64, y: f64| if x == 0.0 { y != 0.0 } else { ((y - x) / x).abs() > 1e-3 };
        if rel(a.luminosity_lsun, b.luminosity_lsun) {
            out.push(HostSignal::InsolationChanged { t_yr: t1, from_lsun: a.luminosity_lsun, to_lsun: b.luminosity_lsun });
        }
        match (&a.habitable_zone, &b.habitable_zone) {
            (Some(x), Some(y)) if rel(x.inner_au, y.inner_au) || rel(x.outer_au, y.outer_au) => {
                out.push(HostSignal::HabitableZoneShift { t_yr: t1, inner_au: y.inner_au, outer_au: y.outer_au });
            }
            (Some(_), None) => out.push(HostSignal::HabitableZoneShift { t_yr: t1, inner_au: 0.0, outer_au: 0.0 }),
            _ => {}
        }
        Ok(out)
    }
}

/// L L_sun / (4 pi (a AU)^2), W/m^2.
pub fn insolation_w_m2(lum_lsun: f64, a_au: f64) -> f64 {
    let r = a_au * AU;
    lum_lsun * L_SUN / (4.0 * math::PI * r * r)
}

/// (L L_sun (1 - A) / (16 pi sigma (a AU)^2))^(1/4), K.
pub fn equilibrium_temperature_k(lum_lsun: f64, a_au: f64, albedo: f64) -> f64 {
    let r = a_au * AU;
    math::powf(lum_lsun * L_SUN * (1.0 - albedo) / (16.0 * math::PI * SIGMA_SB * r * r), 0.25)
}

/// Solar constant-like 10^x helper re-exported for callers that need L from magnitudes.
pub fn luminosity_from_bolometric_mag(m_bol: f64) -> f64 {
    pow10(-0.4 * (m_bol - 4.74))
}

#[cfg(test)]
mod tests {
    use super::*;
    use we_core::id::WorldSeed;

    #[test]
    fn sun_numbers() {
        let s = HostStar::sun();
        let now = t_now();
        let q = s.insolation_w_m2(now, 1.0).unwrap();
        assert!(q > 1300.0 && q < 1400.0, "{q}");
        let te = s.equilibrium_temperature_k(now, 1.0, 0.3).unwrap();
        assert!(te > 250.0 && te < 260.0, "{te}");
        assert!(s.state_at(s.birth_yr - 1.0).is_err());
        let chz = s.continuously_habitable_zone(now - 4e9, now, 64).unwrap().unwrap();
        let hz = s.state_at(now).unwrap().habitable_zone.unwrap();
        assert!(chz.0 <= hz.inner_au + 1e-12 && chz.1 <= hz.outer_au);
        assert!(chz.0 < 1.0 && chz.1 > 1.0, "{chz:?}");
        let ch = s.stage_changes_between(now, now + 1e11).unwrap();
        assert_eq!(ch[0].from, Stage::MainSequence);
        assert_eq!(ch[0].to, Stage::Subgiant);
        assert_eq!(ch.last().unwrap().to, Stage::WhiteDwarf);
        let sig = s.signals_between(now, now + 1e9).unwrap();
        assert!(sig.iter().any(|x| matches!(x, HostSignal::InsolationChanged { .. })));
        assert!(s.xuv_luminosity_lsun(now).unwrap() < XUV_SATURATED_RATIO);
    }

    #[test]
    fn brown_dwarf_host_has_no_fusion_stages() {
        let bd = HostStar::new(0.05, 1e9, StarParams::default()).unwrap();
        assert!(bd.stage_changes_between(0.0, 1e15).unwrap().is_empty());
        assert!(!bd.signals_between(1e9, 1e14).unwrap().iter().any(|s| matches!(s, HostSignal::StageChanged(_))));
        // With proton decay the only change is the dispersal.
        let p = StarParams { proton_lifetime_yr: Some(1e35), ..StarParams::default() };
        let bd = HostStar::new(0.05, 1e9, p).unwrap();
        let ch = bd.stage_changes_between(0.0, 1e40).unwrap();
        assert_eq!(ch.len(), 1, "{ch:?}");
        assert_eq!(ch[0].from, Stage::BrownDwarf);
    }

    #[test]
    fn flares_are_additive_and_deterministic() {
        let st = Stream::root(WorldSeed(4));
        let m = HostStar::new(0.3, t_now() - 1e9, StarParams::default()).unwrap();
        let t0 = t_now();
        let all = m.flares_between(st, t0, t0 + 50.0, 1e31, 0.1).unwrap();
        let a = m.flares_between(st, t0, t0 + 20.5, 1e31, 0.1).unwrap();
        let b = m.flares_between(st, t0 + 20.5, t0 + 50.0, 1e31, 0.1).unwrap();
        assert!(!all.flares.is_empty());
        let mut joined = a.flares.clone();
        joined.extend(b.flares.clone());
        assert_eq!(joined, all.flares);
        assert!(all.flares.iter().all(|f| f.energy_erg >= 1e31));
        // Thresholds nest: the 1e32 query is exactly the >= 1e32 subset of the 1e31 query.
        let hi = m.flares_between(st, t0, t0 + 50.0, 1e32, 0.1).unwrap();
        let sub: Vec<_> = all.flares.iter().filter(|f| f.energy_erg >= 1e32).cloned().collect();
        assert!(!hi.flares.is_empty());
        assert_eq!(hi.flares, sub);
        // Expected count ratio follows the -0.8 slope (10^0.8 = 6.3).
        let ratio = all.flares.len() as f64 / hi.flares.len() as f64;
        assert!(ratio > 4.5 && ratio < 8.5, "{ratio}");
        let drawn = HostStar::draw(st, 0.85, 1.12, 4.6e9, StarParams::default()).unwrap();
        assert!(drawn.mass_initial_msun >= 0.85 && drawn.mass_initial_msun <= 1.12);
        assert_eq!(drawn, HostStar::draw(st, 0.85, 1.12, 4.6e9, StarParams::default()).unwrap());
    }
}
