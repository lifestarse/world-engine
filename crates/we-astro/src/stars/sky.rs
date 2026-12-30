//! What an observer on a planet can see of the sky at a cosmic time (p1 3.7): individual nearby
//! stars with stable identity, the internal sky report, and the observer-safe perception that
//! carries no model-internal values (perception hygiene: no kinds, stages, eras or raw ids).

use super::config::{Observer, VerticalModel};
use super::consts::{H_BURNING_LIMIT, M_MAX};
use super::cosmology::{cmb_peak_wavelength_m, cmb_temperature, h_lambda_per_yr};
use super::double::pairing;
use super::eras::Era;
use super::events::{EventKind, EventQuery};
use super::galaxy::Galaxy;
use super::population::{
    absolute_v, exponential_disk_volume, scale_height, slab_volume, surface_fraction,
    visibility_radius, Imf, COLLISION_STAR_MV,
};
use super::radiation::PlanetShield;
use super::stellar::{star_state_with, SpectralClass, Stage, StarParams, StarState};
use crate::domains;
use crate::error::{in_range, number, positive, AstroError, AstroResult};
use crate::util::{pow10, round_sig};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use we_core::math;
use we_core::rng::Stream;

pub const NAKED_EYE_LIMIT: f64 = 6.0;
pub const TELESCOPE_LIMIT: f64 = 26.0;
const BAND_SB_NOW: f64 = 21.0;
const BAND_EYE_LIMIT: f64 = 25.0;
const GALAXIES_NOW: f64 = 2e12;
const SHELL_PC: f64 = 5.0;
/// Largest radius of `local_stars`, pc.
pub const MAX_LOCAL_PC: f64 = 100.0;
const NEIGHBOUR_MIN_LIGHT: f64 = 0.1;
const NEBULA_MIN_SFR: f64 = 1e-3;
/// Smallest scale height of the population (B8 envelope), pc.
const H_MIN: f64 = 60.0;

/// \[NEW\] A binary companion of a local star (p1 8.8).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Companion {
    pub mass_initial_msun: f64,
    pub separation_au: f64,
    pub apparent_mag: Option<f64>,
    pub state: StarState,
}

/// One nearby object with a stable identity.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LocalStar {
    /// "{shell}:{k}" (frozen neighbourhood) or "{epoch}:{shell}:{k}" (with turnover).
    pub id: String,
    pub distance_pc: f64,
    pub lon_deg: f64,
    pub lat_deg: f64,
    pub birth_yr: f64,
    pub apparent_mag: Option<f64>,
    pub state: StarState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub companion: Option<Companion>,
}

/// A nearby bright object in the internal report.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BrightStar {
    pub id: String,
    pub apparent_mag: f64,
    pub distance_pc: f64,
    pub stage: Stage,
    pub teff_k: f64,
    pub lon_deg: f64,
    pub lat_deg: f64,
}

/// A transient still visible now.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VisibleTransient {
    pub id: String,
    pub kind: EventKind,
    pub apparent_mag_now: f64,
    pub days_since: f64,
    pub lon_deg: f64,
    pub lat_deg: f64,
    pub distance_pc: f64,
}

/// Qualitative signs of the sky.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SkySigns {
    pub stars_visible: bool,
    pub blue_stars_visible: bool,
    pub galaxy_band_visible: bool,
    pub other_galaxies_naked_eye: bool,
    pub distant_galaxies_by_telescope: bool,
    pub background_glow_detectable: bool,
    pub star_forming_nebulae_visible: bool,
}

/// Colour name of a temperature.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StarColor {
    BlueWhite,
    White,
    YellowWhite,
    Orange,
    Red,
    None,
}

pub fn color_name(teff: Option<f64>) -> StarColor {
    match teff {
        None => StarColor::None,
        Some(t) if t >= 9000.0 => StarColor::BlueWhite,
        Some(t) if t >= 6500.0 => StarColor::White,
        Some(t) if t >= 5200.0 => StarColor::YellowWhite,
        Some(t) if t >= 4200.0 => StarColor::Orange,
        Some(_) => StarColor::Red,
    }
}

/// Full service record of the sky (internal; not for agents).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SkyReport {
    pub t_yr: f64,
    pub era: Era,
    pub limit_mag: f64,
    pub naked_eye_stars: u64,
    pub telescope_stars: f64,
    pub naked_eye_by_class: BTreeMap<SpectralClass, f64>,
    pub blue_fraction: f64,
    pub red_fraction: f64,
    pub mean_star_teff_k: Option<f64>,
    pub mean_star_color: StarColor,
    pub galaxy_light_relative_to_now: f64,
    pub galaxy_band_mag_arcsec2: Option<f64>,
    pub galaxy_band_visible: bool,
    pub neighbour_galaxies_naked_eye: f64,
    pub galaxies_by_telescope: f64,
    pub cmb_temperature_k: f64,
    pub cmb_peak_wavelength_m: Option<f64>,
    pub cmb_detectable: bool,
    pub star_formation_msun_yr: f64,
    pub brightest_nearby: Vec<BrightStar>,
    pub transients_now: Vec<VisibleTransient>,
    pub signs: SkySigns,
}

/// A nearby bright object as an observer sees it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SeenStar {
    /// Opaque id (keyed hash; stable for the world, not reversible).
    pub id: String,
    pub apparent_mag: f64,
    pub distance_pc: f64,
    pub color: StarColor,
    pub lon_deg: f64,
    pub lat_deg: f64,
}

/// A transient as an observer sees it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SeenTransient {
    pub id: String,
    pub apparent_mag_now: f64,
    pub days_since: f64,
    pub lon_deg: f64,
    pub lat_deg: f64,
}

/// What an observer can see and measure, rounded, without model internals.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NightSkyPerception {
    pub limit_mag: f64,
    pub naked_eye_stars: u64,
    pub telescope_stars: f64,
    pub naked_eye_by_class: BTreeMap<SpectralClass, u64>,
    pub blue_fraction: f64,
    pub red_fraction: f64,
    pub mean_star_color: StarColor,
    pub galaxy_band_visible: bool,
    pub galaxy_band_mag_arcsec2: Option<f64>,
    pub neighbour_galaxies_naked_eye: f64,
    pub galaxies_by_telescope: f64,
    pub cmb_detectable: bool,
    pub cmb_temperature_k: Option<f64>,
    pub brightest_nearby: Vec<SeenStar>,
    pub transients_now: Vec<SeenTransient>,
    pub signs: SkySigns,
}

/// \[NEW\] (p1 8.11) instrument of a sky perception.
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Instrument {
    NakedEye,
    Telescope { limit_mag: f64 },
}

/// \[NEW\] (p1 8.11) viewing conditions: weather, daylight and light pollution as plain numbers.
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct SkyView {
    pub instrument: Instrument,
    /// 0 clear .. 1 overcast.
    pub cloud_cover: f64,
    /// Sun altitude, degrees (night below -18).
    pub sun_altitude_deg: f64,
    /// Brightening of the sky background by artificial light, magnitudes (0 = pristine).
    pub light_pollution_mag: f64,
}

impl Default for SkyView {
    fn default() -> SkyView {
        SkyView {
            instrument: Instrument::NakedEye,
            cloud_cover: 0.0,
            sun_altitude_deg: -30.0,
            light_pollution_mag: 0.0,
        }
    }
}

fn round_to(x: f64, d: u32) -> f64 {
    math::round_to(x, d)
}

impl Galaxy {
    fn star_params(&self, birth: f64) -> StarParams {
        let c = &self.pop.cfg;
        StarParams {
            birth_yr: Some(birth),
            z: c.metallicity,
            proton_lifetime_yr: c.proton_lifetime_yr,
            hz_model: c.hz_model,
            metallicity_scaling: false,
            stage_blend_frac: None,
        }
    }

    /// Individual stars and remnants within `radius_pc` (<= 100) of the observer, nearest first.
    /// Each object has a fixed birth, mass and position in its neighbourhood epoch.
    pub fn local_stars(
        &self,
        root: Stream,
        t_yr: f64,
        radius_pc: f64,
        obs: &Observer,
    ) -> AstroResult<Vec<LocalStar>> {
        let t = positive("t_yr", t_yr)?;
        let radius = in_range("radius_pc", radius_pc, f64::MIN_POSITIVE, MAX_LOCAL_PC)?;
        obs.xyz()?;
        let cfg = &self.pop.cfg;
        let sf = surface_fraction(obs.galactocentric_pc, cfg.disk_scale_length_pc);
        let per = Imf::number(H_BURNING_LIMIT, M_MAX);
        // B8: per-mass vertical density via thinning of an h = 60 pc envelope (Python: fixed 300 pc).
        let per_mass_heights = cfg.vertical_model == VerticalModel::Exponential;
        let h_env = if per_mass_heights { H_MIN } else { 300.0 };
        let base_density = self.pop.formed_total * per * sf / (2.0 * h_env);
        // p1 8.12 smooth fade [NEW]: epoch set e lives over [e P, (e + 2) P) with weight
        // sin^2(pi x), x = (t - e P) / 2P. The two live sets' weights sum to 1 (sin^2 + cos^2), so
        // the density is constant, and each star is present while its keyed threshold is below
        // its set's weight: one contiguous stay per star, arriving and leaving gradually. The
        // spec's ~5 Myr physical drift time (20 pc/Myr over 100 pc) is folded into this slower
        // re-key period (default 2.5e8 yr, one galactic orbit) to keep the sky stable on
        // story time scales.
        let epochs: Vec<(Option<i64>, f64)> = match cfg.neighbourhood_epoch_yr {
            None => vec![(None, 1.0)],
            Some(period) => {
                let e = (t / period).floor() as i64;
                let weight = |set: i64| {
                    let x = ((t - set as f64 * period) / (2.0 * period)).clamp(0.0, 1.0);
                    let s = math::sin(math::PI * x);
                    s * s
                };
                vec![(Some(e - 1), weight(e - 1)), (Some(e), weight(e))]
            }
        };
        let count_dom = root.domain(domains::STARS_LOCAL_COUNT);
        let star_dom = root.domain(domains::STARS_LOCAL_STAR);
        let shells = (radius / SHELL_PC).ceil() as i64;
        let mut out = Vec::new();
        for (epoch, share) in epochs {
            // Each set is generated at full density and thinned by its fade weight with a
            // per-star keyed threshold (u(10)), so membership changes smoothly in t.
            let density = base_density;
            for s in 0..shells {
                let r0 = s as f64 * SHELL_PC;
                let r1 = r0 + SHELL_PC;
                let volume = 4.0 / 3.0 * math::PI * (r1 * r1 * r1 - r0 * r0 * r0);
                let count =
                    (density * volume + count_dom.sub((epoch, s)).unit_at(0)).floor() as i64;
                for k in 0..count {
                    let st = star_dom.sub((epoch, s, k));
                    let u = |i: u64| st.unit_at(i);
                    let r = math::cbrt(r0 * r0 * r0 + u(0) * (r1 * r1 * r1 - r0 * r0 * r0));
                    if r > radius {
                        continue;
                    }
                    if epoch.is_some() && u(10) >= share {
                        continue;
                    }
                    let birth = self.pop.sample_birth(u(1));
                    if birth > t {
                        continue;
                    }
                    let mass = Imf::sample(u(2), H_BURNING_LIMIT);
                    if u(5) >= self.pop.local_factor(mass) {
                        continue;
                    }
                    if per_mass_heights && u(6) >= H_MIN / scale_height(mass) {
                        continue;
                    }
                    let state = star_state_with(mass, t - birth, &self.star_params(birth))?;
                    let apparent = apparent_of(&state, r);
                    let pair =
                        pairing(mass, [u(7), u(8), u(9), u(11)]).filter(|_| cfg.binary_companions);
                    let companion = match pair {
                        Some(p) => {
                            let state =
                                star_state_with(p.mass_msun, t - birth, &self.star_params(birth))?;
                            Some(Companion {
                                mass_initial_msun: p.mass_msun,
                                separation_au: p.separation_au,
                                apparent_mag: apparent_of(&state, r),
                                state,
                            })
                        }
                        None => None,
                    };
                    let id = match epoch {
                        None => format!("{s}:{k}"),
                        Some(e) => format!("{e}:{s}:{k}"),
                    };
                    out.push(LocalStar {
                        id,
                        distance_pc: r,
                        lon_deg: 360.0 * u(3),
                        lat_deg: math::to_deg(math::asin(2.0 * u(4) - 1.0)),
                        birth_yr: birth,
                        apparent_mag: apparent,
                        state,
                        companion,
                    });
                }
            }
        }
        out.sort_by(|a, b| {
            a.distance_pc
                .total_cmp(&b.distance_pc)
                .then_with(|| a.id.cmp(&b.id))
        });
        Ok(out)
    }

    fn galaxies_by_telescope(&self, t: f64) -> f64 {
        if t <= self.t_now {
            let now = self.pop.formed_before(self.t_now);
            return if now > 0.0 {
                GALAXIES_NOW * (self.pop.formed_before(t) / now).min(1.0)
            } else {
                0.0
            };
        }
        let x = 3.0 * h_lambda_per_yr() * (t - self.t_now);
        if x > 40.0 {
            return 0.0;
        }
        let n = GALAXIES_NOW * math::exp(-x);
        if n >= 1.0 {
            n
        } else {
            0.0
        }
    }

    fn transients_now(
        &self,
        root: Stream,
        t: f64,
        obs: &Observer,
        planet: &PlanetShield,
    ) -> AstroResult<Vec<VisibleTransient>> {
        let start = (t - 3.0).max(0.0);
        if start >= t {
            return Ok(Vec::new());
        }
        let mut found = Vec::new();
        for kind in EventKind::ALL {
            let m = kind.meta();
            if m.mv >= 90.0 {
                continue;
            }
            let reach = visibility_radius(m.mv - 6.0 * m.scatter, NAKED_EYE_LIMIT, 0.001);
            if reach > 0.0 {
                let q = EventQuery {
                    max_distance_pc: Some(reach),
                    kinds: Some(vec![kind]),
                    limit: 2000,
                    observer: obs.clone(),
                    planet: planet.clone(),
                };
                found.extend(self.events_between(root, start, t, &q)?.events);
            }
        }
        found.sort_by(|a, b| a.t_yr.total_cmp(&b.t_yr).then_with(|| a.id.cmp(&b.id)));
        let mut out = Vec::new();
        for e in found {
            let days = (t - e.t_yr) * 365.25;
            if let Some(app) = e.apparent_mag {
                let now = app + e.fade_mag_per_day * days;
                if now <= NAKED_EYE_LIMIT {
                    out.push(VisibleTransient {
                        id: e.id.0.clone(),
                        kind: e.kind,
                        apparent_mag_now: now,
                        days_since: days,
                        lon_deg: e.lon_deg,
                        lat_deg: e.lat_deg,
                        distance_pc: e.distance_pc,
                    });
                }
            }
        }
        Ok(out)
    }

    /// Full sky report at cosmic time t (internal: includes era, SFR, relative light).
    pub fn sky_report(
        &self,
        root: Stream,
        t_yr: f64,
        obs: &Observer,
        planet: &PlanetShield,
        limit_mag: f64,
        nearby_pc: f64,
    ) -> AstroResult<SkyReport> {
        let t = positive("t_yr", t_yr)?;
        let limit = number("limit_mag", limit_mag)?;
        let nearby = number("nearby_radius_pc", nearby_pc)?;
        obs.xyz()?;
        let cfg = &self.pop.cfg;
        let sf = surface_fraction(obs.galactocentric_pc, cfg.disk_scale_length_pc);
        let radii = self.pop.radii(limit);
        let radii_tel = self.pop.radii(TELESCOPE_LIMIT);
        let volume = |d: f64, h: f64| match cfg.vertical_model {
            VerticalModel::Slab => slab_volume(d, h) / (2.0 * h),
            VerticalModel::Exponential => exponential_disk_volume(d, h),
        };
        let (mut eye, mut tel, mut v_light, mut blue, mut red, mut seen_t) =
            (0.0, 0.0, 0.0, 0.0, 0.0, 0.0);
        let mut by_class: BTreeMap<SpectralClass, f64> = BTreeMap::new();
        for (i, e) in self.pop.entries.iter().enumerate() {
            if t <= e.age_lo {
                continue;
            }
            let n = e.per_msun * self.pop.formed_between(t - e.age_hi, t - e.age_lo);
            if n <= 0.0 {
                continue;
            }
            v_light += n * pow10(-0.4 * e.mv);
            let column = n * sf * self.pop.local_factor(e.m);
            tel += column * volume(radii_tel[i], e.h);
            let seen = column * volume(radii[i], e.h);
            if seen > 0.0 {
                eye += seen;
                *by_class.entry(e.class).or_insert(0.0) += seen;
                seen_t += seen * e.teff;
                if e.teff >= 9000.0 {
                    blue += seen;
                } else if e.teff < 4200.0 {
                    red += seen;
                }
            }
        }
        let lit = self.pop.collision_lit_stars(t);
        if lit > 0.0 {
            let r = visibility_radius(COLLISION_STAR_MV, TELESCOPE_LIMIT, 0.001);
            tel += lit * sf * volume(r, 300.0);
            v_light += lit * pow10(-0.4 * COLLISION_STAR_MV);
        }
        let relative = if self.pop.present_v > 0.0 {
            v_light / self.pop.present_v
        } else {
            0.0
        };
        let band_sb = if relative > 0.0 {
            Some(BAND_SB_NOW - 2.5 * math::log10(relative))
        } else {
            None
        };
        let band = band_sb.is_some_and(|b| b <= BAND_EYE_LIMIT);
        let mean_teff = if eye >= 1.0 { Some(seen_t / eye) } else { None };
        let neighbours = if t < cfg.neighbour_merger_yr && relative >= NEIGHBOUR_MIN_LIGHT {
            cfg.neighbours_naked_eye
        } else {
            0.0
        };
        let galaxies = self.galaxies_by_telescope(t);
        let wavelength = cmb_peak_wavelength_m(t)?;
        let cmb_ok = wavelength.is_some_and(|w| w < 300.0);
        let near = if nearby > 0.0 {
            self.local_stars(root, t, nearby.min(MAX_LOCAL_PC), obs)?
        } else {
            Vec::new()
        };
        let mut bright: Vec<&LocalStar> = near
            .iter()
            .filter(|s| s.apparent_mag.is_some_and(|m| m <= TELESCOPE_LIMIT))
            .collect();
        bright.sort_by(|a, b| {
            a.apparent_mag
                .unwrap_or(99.0)
                .total_cmp(&b.apparent_mag.unwrap_or(99.0))
                .then_with(|| a.id.cmp(&b.id))
        });
        bright.truncate(5);
        let transients = self.transients_now(root, t, obs, planet)?;
        let sfr = self.pop.sfr(t);
        Ok(SkyReport {
            t_yr: t,
            era: self.era_at(t)?.era,
            limit_mag: limit,
            naked_eye_stars: math::round_half_even(eye).max(0.0) as u64,
            telescope_stars: tel,
            naked_eye_by_class: by_class
                .into_iter()
                .map(|(k, v)| (k, round_to(v, 3)))
                .collect(),
            blue_fraction: if eye > 0.0 { blue / eye } else { 0.0 },
            red_fraction: if eye > 0.0 { red / eye } else { 0.0 },
            mean_star_teff_k: mean_teff,
            mean_star_color: color_name(mean_teff),
            galaxy_light_relative_to_now: relative,
            galaxy_band_mag_arcsec2: band_sb,
            galaxy_band_visible: band,
            neighbour_galaxies_naked_eye: neighbours,
            galaxies_by_telescope: galaxies,
            cmb_temperature_k: cmb_temperature(t)?,
            cmb_peak_wavelength_m: wavelength,
            cmb_detectable: cmb_ok,
            star_formation_msun_yr: sfr,
            brightest_nearby: bright
                .into_iter()
                .map(|s| BrightStar {
                    id: s.id.clone(),
                    apparent_mag: s.apparent_mag.unwrap_or(99.0),
                    distance_pc: s.distance_pc,
                    stage: s.state.stage,
                    teff_k: s.state.teff_k,
                    lon_deg: s.lon_deg,
                    lat_deg: s.lat_deg,
                })
                .collect(),
            transients_now: transients,
            signs: SkySigns {
                stars_visible: eye >= 1.0,
                blue_stars_visible: blue >= 1.0,
                galaxy_band_visible: band,
                other_galaxies_naked_eye: neighbours > 0.0,
                distant_galaxies_by_telescope: galaxies > 0.0,
                background_glow_detectable: cmb_ok,
                star_forming_nebulae_visible: sfr >= NEBULA_MIN_SFR,
            },
        })
    }

    /// Opaque 12-hex id of an internal id: a keyed hash under the world stream (p1 8.10).
    pub fn opaque_id(&self, root: Stream, internal: &str) -> String {
        let v = root.domain(domains::STARS_SKY_ID).sub(internal).u64_at(0) >> 16;
        format!("{v:012x}")
    }

    /// What an observer can perceive: `sky_report` with model internals removed and numbers rounded.
    pub fn night_sky(
        &self,
        root: Stream,
        t_yr: f64,
        obs: &Observer,
        planet: &PlanetShield,
        limit_mag: f64,
        nearby_pc: f64,
    ) -> AstroResult<NightSkyPerception> {
        let r = self.sky_report(root, t_yr, obs, planet, limit_mag, nearby_pc)?;
        Ok(self.perception_of(root, &r))
    }

    fn perception_of(&self, root: Stream, r: &SkyReport) -> NightSkyPerception {
        NightSkyPerception {
            limit_mag: r.limit_mag,
            naked_eye_stars: r.naked_eye_stars,
            telescope_stars: round_sig(r.telescope_stars, 2),
            naked_eye_by_class: r
                .naked_eye_by_class
                .iter()
                .filter(|(_, &v)| v >= 0.5)
                .map(|(&k, &v)| (k, math::round_half_even(v) as u64))
                .collect(),
            blue_fraction: round_to(r.blue_fraction, 2),
            red_fraction: round_to(r.red_fraction, 2),
            mean_star_color: r.mean_star_color,
            galaxy_band_visible: r.galaxy_band_visible,
            galaxy_band_mag_arcsec2: if r.galaxy_band_visible {
                r.galaxy_band_mag_arcsec2.map(|b| round_to(b, 1))
            } else {
                None
            },
            neighbour_galaxies_naked_eye: r.neighbour_galaxies_naked_eye,
            galaxies_by_telescope: round_sig(r.galaxies_by_telescope, 1),
            cmb_detectable: r.cmb_detectable,
            cmb_temperature_k: if r.cmb_detectable {
                Some(round_sig(r.cmb_temperature_k, 2))
            } else {
                None
            },
            brightest_nearby: r
                .brightest_nearby
                .iter()
                .map(|s| SeenStar {
                    id: self.opaque_id(root, &s.id),
                    apparent_mag: round_to(s.apparent_mag, 1),
                    distance_pc: round_to(s.distance_pc, 1),
                    color: color_name(Some(s.teff_k).filter(|t| *t > 0.0)),
                    lon_deg: round_to(s.lon_deg, 1),
                    lat_deg: round_to(s.lat_deg, 1),
                })
                .collect(),
            transients_now: r
                .transients_now
                .iter()
                .map(|e| SeenTransient {
                    id: self.opaque_id(root, &e.id),
                    apparent_mag_now: round_to(e.apparent_mag_now, 1),
                    days_since: round_to(e.days_since, 1),
                    lon_deg: round_to(e.lon_deg, 1),
                    lat_deg: round_to(e.lat_deg, 1),
                })
                .collect(),
            signs: r.signs.clone(),
        }
    }

    /// \[NEW\] (p1 8.11) what an agent perceives given its instrument and the viewing conditions.
    /// Daylight, twilight and light pollution lower the limiting magnitude; clouds hide a share of
    /// the sky (counts scale with 1 - cover; an overcast sky shows nothing).
    pub fn perceive_sky(
        &self,
        root: Stream,
        t_yr: f64,
        obs: &Observer,
        planet: &PlanetShield,
        view: &SkyView,
    ) -> AstroResult<NightSkyPerception> {
        let cover = in_range("cloud_cover", view.cloud_cover, 0.0, 1.0)?;
        let sun = in_range("sun_altitude_deg", view.sun_altitude_deg, -90.0, 90.0)?;
        let pollution = in_range("light_pollution_mag", view.light_pollution_mag, 0.0, 30.0)?;
        let base = match view.instrument {
            Instrument::NakedEye => NAKED_EYE_LIMIT,
            Instrument::Telescope { limit_mag } => number("limit_mag", limit_mag)?,
        };
        // Twilight: linear loss of 10 mag from astronomical twilight (-18) to sunrise; day: -4.
        let twilight = if sun >= 0.0 {
            f64::INFINITY
        } else if sun > -18.0 {
            (sun + 18.0) / 18.0 * 10.0
        } else {
            0.0
        };
        let limit = if twilight.is_infinite() {
            -4.0
        } else {
            (base - pollution - twilight).max(-4.0)
        };
        let mut r = self.sky_report(root, t_yr, obs, planet, limit, 15.0)?;
        let clear = if cover >= 0.95 { 0.0 } else { 1.0 - cover };
        r.naked_eye_stars = math::round_half_even(r.naked_eye_stars as f64 * clear) as u64;
        r.telescope_stars *= clear;
        for v in r.naked_eye_by_class.values_mut() {
            *v *= clear;
        }
        let band_background = BAND_EYE_LIMIT
            - pollution
            - if twilight.is_infinite() {
                30.0
            } else {
                twilight
            };
        r.galaxy_band_visible = clear > 0.0
            && r.galaxy_band_mag_arcsec2
                .is_some_and(|b| b <= band_background);
        r.signs.galaxy_band_visible = r.galaxy_band_visible;
        r.signs.stars_visible = r.naked_eye_stars >= 1;
        if clear == 0.0 {
            r.brightest_nearby.clear();
            r.transients_now.clear();
            r.neighbour_galaxies_naked_eye = 0.0;
            r.signs.other_galaxies_naked_eye = false;
            r.signs.blue_stars_visible = false;
            r.signs.star_forming_nebulae_visible = false;
        } else {
            r.brightest_nearby.retain(|s| s.apparent_mag <= limit);
            r.transients_now.retain(|e| e.apparent_mag_now <= limit);
        }
        if !matches!(view.instrument, Instrument::Telescope { .. }) {
            r.galaxies_by_telescope = 0.0;
            r.cmb_detectable = false;
            r.signs.distant_galaxies_by_telescope = false;
            r.signs.background_glow_detectable = false;
        }
        Ok(self.perception_of(root, &r))
    }
}

fn apparent_of(state: &StarState, r: f64) -> Option<f64> {
    if state.luminosity_lsun > 0.0 && state.teff_k > 0.0 {
        let mv = absolute_v(state.luminosity_lsun, state.teff_k);
        Some(mv + 5.0 * math::log10(r.max(1e-3) / 10.0) + 0.001 * r)
    } else {
        None
    }
}

/// Rejects a sky radius outside (0, 100] pc.
pub fn check_local_radius(radius_pc: f64) -> AstroResult<f64> {
    if radius_pc > 0.0 && radius_pc <= MAX_LOCAL_PC {
        Ok(radius_pc)
    } else {
        Err(AstroError::BadParam("radius_pc must be in (0, 100]"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stars::config::StarsConfig;
    use crate::stars::cosmology::t_now;
    use std::sync::Arc;
    use we_core::id::WorldSeed;

    fn g(cfg: StarsConfig) -> Arc<Galaxy> {
        Galaxy::new(cfg).unwrap()
    }
    fn root(s: u64) -> Stream {
        Stream::root(WorldSeed(s))
    }

    #[test]
    fn local_star_density_python_parity() {
        let gal = g(StarsConfig::python_parity());
        let mut total = 0.0;
        for s in 0..10 {
            let stars = gal
                .local_stars(root(s), t_now(), 10.0, &Observer::default())
                .unwrap();
            assert!(stars.len() > 10, "{}", stars.len());
            let alive = stars
                .iter()
                .filter(|x| {
                    x.state.luminosity_lsun > 0.0
                        && x.state.kind == super::super::stellar::ObjectKind::Star
                })
                .count();
            assert!(alive > 0);
            total += stars.len() as f64 / (4.0 / 3.0 * math::PI * 1000.0);
        }
        let mean = total / 10.0;
        assert!(mean > 0.08 && mean < 0.13, "{mean}");
        let s20 = gal
            .local_stars(root(0), t_now(), 20.0, &Observer::default())
            .unwrap();
        let d20 = s20.len() as f64 / (4.0 / 3.0 * math::PI * 8000.0);
        assert!(d20 > 0.03 && d20 < 0.3, "{d20}");
    }

    #[test]
    fn local_stars_keep_identity() {
        let gal = g(StarsConfig::python_parity());
        let now = gal
            .local_stars(root(1), t_now(), 10.0, &Observer::default())
            .unwrap();
        let later = gal
            .local_stars(root(1), t_now() + 1e9, 10.0, &Observer::default())
            .unwrap();
        assert!(later.len() >= now.len());
        for s in &now {
            let l = later
                .iter()
                .find(|x| x.id == s.id)
                .expect("same id persists");
            assert_eq!(l.birth_yr, s.birth_yr);
            assert_eq!(l.state.mass_initial_msun, s.state.mass_initial_msun);
        }
        // Default config: turnover epochs and binaries; stable within an epoch, deterministic.
        let d = g(StarsConfig::default());
        let a = d
            .local_stars(root(1), t_now(), 12.0, &Observer::default())
            .unwrap();
        let b = d
            .local_stars(root(1), t_now(), 12.0, &Observer::default())
            .unwrap();
        assert_eq!(a, b);
        assert!(a.iter().any(|s| s.companion.is_some()));
        let density = a.len() as f64 / (4.0 / 3.0 * math::PI * math::powi(12.0, 3));
        assert!(density > 0.05 && density < 0.2, "{density}");
        assert!(d
            .local_stars(root(1), t_now(), 0.0, &Observer::default())
            .is_err());
        assert!(d
            .local_stars(root(1), t_now(), 101.0, &Observer::default())
            .is_err());
    }

    #[test]
    fn neighbourhood_turnover_fades_smoothly() {
        let d = g(StarsConfig::default());
        let p = d.pop.cfg.neighbourhood_epoch_yr.unwrap();
        let boundary = (t_now() / p).ceil() * p;
        let ids = |t: f64| -> std::collections::BTreeSet<String> {
            d.local_stars(root(3), t, 10.0, &Observer::default())
                .unwrap()
                .into_iter()
                .map(|s| s.id)
                .collect()
        };
        let (a, b) = (ids(boundary - 1.0), ids(boundary + 1.0));
        let common = a.intersection(&b).count();
        assert!(
            common as f64 >= 0.99 * a.len().max(b.len()) as f64,
            "{} {} {common}",
            a.len(),
            b.len()
        );
        // Over a whole epoch about half the neighbourhood is replaced, gradually.
        let c = ids(boundary + 0.1 * p);
        let kept = a.intersection(&c).count() as f64 / a.len() as f64;
        assert!(kept > 0.75 && kept < 1.0, "{kept}");
        let e = ids(boundary + 2.0 * p);
        assert_eq!(a.intersection(&e).count(), 0, "a set lives two epochs");
    }

    #[test]
    fn sky_today_and_ageing() {
        let gal = g(StarsConfig::default());
        let obs = Observer::default();
        let p = PlanetShield::earth();
        let now = gal
            .night_sky(root(0), t_now(), &obs, &p, 6.0, 15.0)
            .unwrap();
        assert!(
            now.naked_eye_stars > 1500 && now.naked_eye_stars < 9000,
            "{}",
            now.naked_eye_stars
        );
        assert!(now.galaxy_band_visible);
        assert_eq!(now.galaxy_band_mag_arcsec2, Some(21.0));
        assert_eq!(now.neighbour_galaxies_naked_eye, 3.0);
        assert_eq!(now.galaxies_by_telescope, 2e12);
        assert!(now.cmb_detectable);
        let n2e11 = gal.night_sky(root(0), 2e11, &obs, &p, 6.0, 0.0).unwrap();
        let n3e12 = gal.night_sky(root(0), 3e12, &obs, &p, 6.0, 0.0).unwrap();
        assert!(
            now.naked_eye_stars > n2e11.naked_eye_stars
                && n2e11.naked_eye_stars > n3e12.naked_eye_stars
        );
        assert_eq!(n2e11.galaxies_by_telescope, 0.0);
        assert_eq!(n2e11.neighbour_galaxies_naked_eye, 0.0);
        let n16 = gal.night_sky(root(0), 1e16, &obs, &p, 6.0, 0.0).unwrap();
        assert_eq!(n16.naked_eye_stars, 0);
        assert!(!n16.galaxy_band_visible);
        let early = gal.night_sky(root(0), 5e7, &obs, &p, 6.0, 0.0).unwrap();
        assert_eq!(early.galaxies_by_telescope, 0.0);
        for &t in &[t_now(), 1e15, 1e60, 1e150] {
            let r = gal.sky_report(root(0), t, &obs, &p, 6.0, 0.0).unwrap();
            assert!(serde_json::to_string(&r).is_ok());
        }
    }

    #[test]
    fn python_parity_slab_sky() {
        let gal = g(StarsConfig::python_parity());
        let n = gal
            .night_sky(
                root(0),
                t_now(),
                &Observer::default(),
                &PlanetShield::earth(),
                6.0,
                0.0,
            )
            .unwrap();
        // Python reference (seed 0): 4036 naked-eye stars.
        assert!(
            (n.naked_eye_stars as f64 / 4036.0 - 1.0).abs() < 0.03,
            "{}",
            n.naked_eye_stars
        );
    }

    #[test]
    fn perception_hides_internals_and_respects_conditions() {
        let gal = g(StarsConfig::default());
        let obs = Observer::default();
        let p = PlanetShield::earth();
        let clear = gal
            .perceive_sky(root(3), t_now(), &obs, &p, &SkyView::default())
            .unwrap();
        let cloudy = gal
            .perceive_sky(
                root(3),
                t_now(),
                &obs,
                &p,
                &SkyView {
                    cloud_cover: 1.0,
                    ..SkyView::default()
                },
            )
            .unwrap();
        let day = gal
            .perceive_sky(
                root(3),
                t_now(),
                &obs,
                &p,
                &SkyView {
                    sun_altitude_deg: 30.0,
                    ..SkyView::default()
                },
            )
            .unwrap();
        let city = gal
            .perceive_sky(
                root(3),
                t_now(),
                &obs,
                &p,
                &SkyView {
                    light_pollution_mag: 3.0,
                    ..SkyView::default()
                },
            )
            .unwrap();
        assert!(clear.naked_eye_stars > city.naked_eye_stars && city.naked_eye_stars > 0);
        assert_eq!(cloudy.naked_eye_stars, 0);
        assert!(!cloudy.galaxy_band_visible);
        assert!(day.naked_eye_stars < 5);
        let text = serde_json::to_string(&clear).unwrap();
        assert!(
            !text.contains("supernova")
                && !text.contains("main_sequence")
                && !text.contains("stellar")
        );
        for s in &clear.brightest_nearby {
            assert_eq!(s.id.len(), 12);
        }
    }
}
