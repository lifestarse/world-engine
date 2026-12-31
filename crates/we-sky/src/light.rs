//! Sky illuminance in lux (p6 3.17, from sim/physics_link/sky_light.py): sun, moons and starlight under
//! cloud and fog passed as plain numbers. Feeds the light modifier of checks and the engine-wide day
//! predicate.
//!
//! [NEW]: eclipses dim the sun and moons; a moon's albedo scales its light relative to Earth's Moon.

use crate::astro;
use crate::consts::{DEFAULT_MOON_ALBEDO, SOLAR_CONSTANT_W_M2};
use crate::error::{fin, invalid, within, SkyResult};
use crate::sky::{self, LightState, Sun};
use crate::system::PlanetSystem;
use serde::{Deserialize, Serialize};
use we_core::math;

/// Clear-sky horizontal illuminance by solar altitude (degrees, lux): Brown 1952 Natural illumination
/// charts (US Navy BuShips Rep. 374-1); Bond & Henderson 1963; summary Schlyter, "Radiometry and
/// photometry in astronomy". log10-linear interpolation; zero below -18 degrees.
pub const SUN_TABLE: [(f64, f64); 11] = [
    (-18.0, 7.0e-4),
    (-12.0, 8.0e-3),
    (-6.0, 3.4),
    (0.0, 400.0),
    (5.0, 4.6e3),
    (10.0, 1.2e4),
    (20.0, 3.1e4),
    (30.0, 5.0e4),
    (45.0, 7.8e4),
    (60.0, 9.8e4),
    (90.0, 1.16e5),
];
/// Moonless clear sky including airglow, lux (Schlyter; range 0.001-0.002). [unverified]
pub const STARLIGHT_LUX: f64 = 1.0e-3;
/// Full Moon at the zenith, lux (Krisciunas & Schaefer 1991 PASP 103:1033).
pub const FULL_MOON_ZENITH_LUX: f64 = 0.25;
/// V-band extinction, mag per airmass (Krisciunas & Schaefer 1991).
pub const EXTINCTION_MAG: f64 = 0.172;
/// Earth's Moon radius, km (reference size of moon light).
pub const EARTH_MOON_RADIUS_KM: f64 = 1737.4;
/// Earth's Moon mean distance, km.
pub const EARTH_MOON_DISTANCE_KM: f64 = 384_400.0;
/// Clear-sky shortwave on a horizontal surface: 910 sin h - 30 W/m^2 (Kasten & Czeplak 1980, Solar
/// Energy 24:177).
pub const SHORTWAVE_CLEAR_W_M2: f64 = 910.0;
pub const SHORTWAVE_LOSS_W_M2: f64 = 30.0;
/// Light at or above which vision takes no light penalty (p6 3.9 light_modifier == 0): "is it day".
pub const DAY_LUX: f64 = 100.0;

/// Sun illuminance under a clear sky, lux (no starlight). Zero below -18 degrees; times `flux_ratio`.
pub fn sun_lux_clear(elev_deg: f64, flux_ratio: f64) -> SkyResult<f64> {
    let h = fin(elev_deg, "elev_deg")?;
    let k = fin(flux_ratio, "flux_ratio")?;
    if h < SUN_TABLE[0].0 {
        return Ok(0.0);
    }
    if h >= SUN_TABLE[SUN_TABLE.len() - 1].0 {
        return Ok(SUN_TABLE[SUN_TABLE.len() - 1].1 * k);
    }
    for w in SUN_TABLE.windows(2) {
        let ((a, la), (b, lb)) = (w[0], w[1]);
        if a <= h && h <= b {
            let u = (h - a) / (b - a);
            let lg = math::log10(la) + u * (math::log10(lb) - math::log10(la));
            return Ok(math::powf(10.0, lg) * k);
        }
    }
    Ok(0.0)
}

/// Moon illuminance, lux. `phase_angle_deg`: star-moon-observer angle (0 = full). Phase law Allen 1973
/// (as in K&S 1991), extinction k = 0.172 mag/airmass, airmass Kasten & Young 1989.
pub fn moon_lux(elev_deg: f64, phase_angle_deg: f64, scale: f64) -> SkyResult<f64> {
    let h = fin(elev_deg, "elev_deg")?;
    let a = fin(phase_angle_deg, "phase_angle_deg")?.abs().min(180.0);
    let scale = fin(scale, "scale")?;
    if h <= 0.0 {
        return Ok(0.0);
    }
    let phase = math::powf(10.0, -0.4 * (0.026 * a + 4.0e-9 * math::powi(a, 4)));
    let ext = math::powf(10.0, -0.4 * EXTINCTION_MAG * (astro::airmass(h) - 1.0));
    Ok(FULL_MOON_ZENITH_LUX * phase * math::sin(math::to_rad(h)) * ext * scale)
}

/// Share of light under clouds (Kasten & Czeplak 1980): 1 - 0.75 c^3.4; fog counts as full cover.
pub fn cloud_factor(cloud: f64, fog: bool) -> SkyResult<f64> {
    let c = if fog {
        1.0
    } else {
        fin(cloud, "cloud")?.clamp(0.0, 1.0)
    };
    Ok(1.0 - 0.75 * math::powf(c, 3.4))
}

/// Shortwave flux on a horizontal surface, W/m^2: max(0, 910 sin h - 30) flux_ratio cloud_factor.
pub fn shortwave_w_m2(sun_elev_deg: f64, cloud: f64, fog: bool, flux_ratio: f64) -> SkyResult<f64> {
    let h = fin(sun_elev_deg, "sun_elev_deg")?;
    let k = fin(flux_ratio, "flux_ratio")?;
    if k < 0.0 {
        return Err(invalid("flux_ratio", "negative"));
    }
    let cf = cloud_factor(cloud, fog)?;
    if h <= 0.0 {
        return Ok(0.0);
    }
    let clear = SHORTWAVE_CLEAR_W_M2 * math::sin(math::to_rad(h)) - SHORTWAVE_LOSS_W_M2;
    Ok(clear.max(0.0) * k * cf)
}

/// \[NEW\] Whether a sun of this flux at the planet, W/m^2, is bright enough to make day when it stands overhead.
pub fn makes_day(flux_w_m2: f64) -> bool {
    flux_w_m2 / SOLAR_CONSTANT_W_M2 * SUN_TABLE[SUN_TABLE.len() - 1].1 >= DAY_LUX
}

/// \[NEW\] The second sun of a pair as a light source.
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SunLight {
    pub elev_deg: f64,
    /// Its flux at the planet over the solar constant.
    pub flux_ratio: f64,
    /// Share of its disk hidden by moons and by the first star; an hour of weather does not ask for it.
    pub obscured: f64,
}

/// \[NEW\] Elevation of the sun that makes the day, degrees: the higher of the two when the second is bright enough.
pub fn day_elevation_deg(first_deg: f64, second: Option<SunLight>) -> f64 {
    match second.filter(|s| makes_day(s.flux_ratio * SOLAR_CONSTANT_W_M2)) {
        Some(s) => first_deg.max(s.elev_deg),
        None => first_deg,
    }
}

/// One moon as a light source.
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MoonLight {
    pub index: usize,
    pub illumination: f64,
    pub phase_angle_deg: f64,
    pub elev_deg: f64,
    /// (R/d)^2 relative to Earth's Moon, times flux_ratio and albedo/0.12.
    pub scale: f64,
    /// Planet-shadow factor (lunar eclipse), 1 = none. [NEW]
    pub shadow: f64,
}

/// The sky above one place as light sources.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SkyView {
    pub sun_elev_deg: f64,
    pub sun_light: Option<LightState>,
    /// Star flux at the planet / 1361 W/m^2 (Kopp & Lean 2011).
    pub flux_ratio: f64,
    /// Share of the star's disk hidden by moons and by the other star. [NEW]
    pub sun_obscured: f64,
    pub moons: Vec<MoonLight>,
    /// [NEW] The second sun of a pair; the numbers above are then those of the first, `sun_light` that of both.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub second_sun: Option<SunLight>,
    /// [NEW] The same moons in the light of the second sun.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub moons_by_second: Vec<MoonLight>,
    /// [NEW] Light of the aurora, lux ([`crate::aurora`]).
    #[serde(default, skip_serializing_if = "no_light")]
    pub aurora_lux: f64,
}

fn no_light(lux: &f64) -> bool {
    *lux == 0.0
}

/// Star flux at the planet at sky time `t` over `SOLAR_CONSTANT_W_M2`: that of the first star of a pair.
pub fn flux_ratio_at(sys: &PlanetSystem, t: f64) -> f64 {
    sky::suns(sys, t).0.flux_w_m2() / SOLAR_CONSTANT_W_M2
}

/// The sky from the ephemeris (p6 3.17 sky_at).
pub fn sky_view(sys: &PlanetSystem, lat_deg: f64, lon_deg: f64, t: f64) -> SkyResult<SkyView> {
    let (sun, second) = sky::suns_at(sys, lat_deg, lon_deg, t)?;
    let (one, two) = sky::suns(sys, t);
    let up = sky::moons_at(sys, lat_deg, lon_deg, t)?;
    let (moons, sun_obscured) = lit_moons(sys, &up, &one, two.as_ref(), (lat_deg, lon_deg), t)?;
    let mut view = SkyView {
        sun_elev_deg: sun.altitude_deg,
        sun_light: Some(sun.light),
        flux_ratio: one.flux_w_m2() / SOLAR_CONSTANT_W_M2,
        sun_obscured,
        moons,
        second_sun: None,
        moons_by_second: Vec::new(),
        aurora_lux: crate::aurora::lux(sys, lat_deg, lon_deg, t),
    };
    if let (Some(s), Some(two)) = (second, two) {
        let (moons, obscured) = lit_moons(sys, &up, &two, Some(&one), (lat_deg, lon_deg), t)?;
        view.moons_by_second = moons;
        view.second_sun = Some(SunLight {
            elev_deg: s.altitude_deg,
            flux_ratio: two.flux_w_m2() / SOLAR_CONSTANT_W_M2,
            obscured,
        });
        if makes_day(two.flux_w_m2()) {
            view.sun_light = Some(sun.light.min(s.light));
        }
    }
    Ok(view)
}

/// The moons of a sky in the light of one sun, and the share of its disk that is hidden.
fn lit_moons(
    sys: &PlanetSystem,
    up: &[sky::MoonInSky],
    sun: &Sun,
    other: Option<&Sun>,
    (lat_deg, lon_deg): (f64, f64),
    t: f64,
) -> SkyResult<(Vec<MoonLight>, f64)> {
    let ecl = sky::eclipse_of(sys, sun, other, lat_deg, lon_deg, t)?;
    let flux_ratio = sun.flux_w_m2() / SOLAR_CONSTANT_W_M2;
    let mut moons = Vec::new();
    for m in up {
        let src = sys.moon(m.phase.moon_index)?;
        let radius_km = src.radius_m / 1000.0;
        let size = math::powi(radius_km / m.phase.distance_km, 2)
            / math::powi(EARTH_MOON_RADIUS_KM / EARTH_MOON_DISTANCE_KM, 2);
        let shadow = ecl
            .lunar
            .iter()
            .find(|(i, _)| *i == src.index)
            .map_or(1.0, |(_, f)| *f);
        let (illumination, elongation) = sky::moon_lit(sun, &sky::moon_vector(sys, src, t));
        moons.push(MoonLight {
            index: src.index,
            illumination,
            phase_angle_deg: 180.0 - math::to_deg(elongation),
            elev_deg: m.altitude_deg,
            scale: size * flux_ratio * src.albedo / DEFAULT_MOON_ALBEDO,
            shadow,
        });
    }
    Ok((moons, ecl.sun_obscured))
}

/// The sky without an ephemeris: sun elevation only (e.g. from weather), no moons (p6 sky_of_weather).
/// `flux_ratio`: flux of the star at the planet over the solar constant.
pub fn sky_of_sun_elevation(sun_elev_deg: f64, flux_ratio: f64) -> SkyResult<SkyView> {
    let flux_ratio = within(flux_ratio, 0.0, f64::MAX, "flux_ratio")?;
    Ok(SkyView {
        sun_elev_deg: fin(sun_elev_deg, "sun_elevation_deg")?,
        sun_light: None,
        flux_ratio,
        sun_obscured: 0.0,
        moons: Vec::new(),
        second_sun: None,
        moons_by_second: Vec::new(),
        aurora_lux: 0.0,
    })
}

/// Outdoor illuminance, lux: (suns + moons + aurora + starlight) times the cloud factor.
pub fn lux_outdoor(view: &SkyView, cloud: f64, fog: bool) -> SkyResult<f64> {
    let of_sun = |elev_deg: f64, flux_ratio: f64, obscured: f64| -> SkyResult<f64> {
        Ok(sun_lux_clear(elev_deg, flux_ratio)? * (1.0 - obscured.clamp(0.0, 1.0)))
    };
    let mut sun = of_sun(view.sun_elev_deg, view.flux_ratio, view.sun_obscured)?;
    if let Some(s) = view.second_sun {
        sun += of_sun(s.elev_deg, s.flux_ratio, s.obscured)?;
    }
    let mut moon = 0.0;
    for m in view.moons.iter().chain(&view.moons_by_second) {
        moon += moon_lux(m.elev_deg, m.phase_angle_deg, m.scale)? * m.shadow;
    }
    Ok((sun + moon + view.aurora_lux + STARLIGHT_LUX) * cloud_factor(cloud, fog)?)
}

/// Light like day: no light penalty for vision (lux >= 100).
pub fn is_day(lux: f64) -> SkyResult<bool> {
    Ok(fin(lux, "lux")? >= DAY_LUX)
}

/// The one engine-wide day predicate.
pub fn day_at(view: &SkyView, cloud: f64, fog: bool) -> SkyResult<bool> {
    is_day(lux_outdoor(view, cloud, fog)?)
}

/// Illuminance at a place and time from the ephemeris with cloud and fog as plain numbers.
pub fn illuminance_lux(
    sys: &PlanetSystem,
    lat_deg: f64,
    lon_deg: f64,
    t: f64,
    cloud: f64,
    fog: bool,
) -> SkyResult<f64> {
    lux_outdoor(&sky_view(sys, lat_deg, lon_deg, t)?, cloud, fog)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sun_table_nodes_and_interpolation() {
        assert_eq!(sun_lux_clear(-19.0, 1.0).unwrap(), 0.0);
        assert!((sun_lux_clear(0.0, 1.0).unwrap() - 400.0).abs() < 1e-9);
        assert!((sun_lux_clear(90.0, 1.0).unwrap() - 1.16e5).abs() < 1e-6);
        assert!((sun_lux_clear(-6.0, 1.0).unwrap() - 3.4).abs() < 1e-9);
        let mid = sun_lux_clear(2.5, 1.0).unwrap();
        assert!((mid - math::sqrt(400.0 * 4.6e3)).abs() < 1e-6, "{mid}");
        assert!((sun_lux_clear(30.0, 0.5).unwrap() - 2.5e4).abs() < 1e-6);
        assert!(sun_lux_clear(f64::NAN, 1.0).is_err());
    }

    #[test]
    fn the_star_is_brighter_at_periapsis() {
        let mut spec = crate::system::earth_spec();
        spec.planet.eccentricity = Some(0.3);
        let root = we_core::rng::Stream::root(we_core::id::WorldSeed(1));
        let sys = crate::system::build_system(&spec, root).unwrap();
        let flux: Vec<f64> = (0..400)
            .map(|k| flux_ratio_at(&sys, sys.orbit.period_s * f64::from(k) / 400.0))
            .collect();
        let (hi, lo) = (
            flux.iter().copied().fold(0.0, f64::max),
            flux.iter().copied().fold(f64::INFINITY, f64::min),
        );
        // ((1 + 0.3) / (1 - 0.3))^2
        assert!((hi / lo / 3.448_98 - 1.0).abs() < 0.005, "{hi} / {lo}");
        let t = 1.0e6;
        assert_eq!(
            sky_view(&sys, 45.0, 0.0, t).unwrap().flux_ratio,
            flux_ratio_at(&sys, t)
        );
    }

    #[test]
    fn moon_light() {
        let z = moon_lux(90.0, 0.0, 1.0).unwrap();
        assert!((z - 0.25).abs() < 1e-3, "{z}");
        assert_eq!(moon_lux(-1.0, 0.0, 1.0).unwrap(), 0.0);
        assert!(moon_lux(30.0, 90.0, 1.0).unwrap() < moon_lux(30.0, 0.0, 1.0).unwrap());
    }

    #[test]
    fn clouds_and_day() {
        assert_eq!(cloud_factor(0.0, false).unwrap(), 1.0);
        assert!((cloud_factor(1.0, false).unwrap() - 0.25).abs() < 1e-12);
        assert_eq!(
            cloud_factor(0.0, true).unwrap(),
            cloud_factor(1.0, false).unwrap()
        );
        assert_eq!(shortwave_w_m2(-1.0, 0.0, false, 1.0).unwrap(), 0.0);
        assert!((shortwave_w_m2(90.0, 0.0, false, 1.0).unwrap() - 880.0).abs() < 1e-9);
        assert!(shortwave_w_m2(30.0, 0.0, false, -1.0).is_err());
        let v = sky_of_sun_elevation(10.0, 1.0).unwrap();
        assert!(day_at(&v, 0.0, false).unwrap());
        let night = sky_of_sun_elevation(-30.0, 1.0).unwrap();
        let l = lux_outdoor(&night, 0.0, false).unwrap();
        assert!((l - STARLIGHT_LUX).abs() < 1e-12);
        assert!(!day_at(&night, 0.0, false).unwrap());
        // A star half as bright at the planet gives half the daylight.
        let sun = |flux: f64| {
            lux_outdoor(&sky_of_sun_elevation(30.0, flux).unwrap(), 0.0, false).unwrap()
                - STARLIGHT_LUX
        };
        assert!((sun(0.5) / sun(1.0) - 0.5).abs() < 1e-9);
        assert!(
            sky_of_sun_elevation(30.0, -1.0).is_err()
                && sky_of_sun_elevation(30.0, f64::NAN).is_err()
        );
        assert!(is_day(100.0).unwrap() && !is_day(99.9).unwrap());
    }

    #[test]
    fn light_never_falls_as_the_sun_climbs_and_cloud_and_fog_dim_it() {
        let lux = |e: f64, cloud: f64, fog: bool| {
            lux_outdoor(&sky_of_sun_elevation(e, 1.0).unwrap(), cloud, fog).unwrap()
        };
        let mut last = 0.0;
        for e in [-30.0, -18.0, -12.0, -6.0, -3.0, 0.0, 1.0, 10.0, 45.0, 90.0] {
            let l = lux(e, 0.0, false);
            assert!(l >= last, "{e}: {l} < {last}");
            last = l;
        }
        assert!(lux(45.0, 1.0, false) < 0.3 * lux(45.0, 0.0, false));
        assert_eq!(
            lux(45.0, 0.0, true),
            lux(45.0, 1.0, false),
            "fog counts as full cover"
        );
    }
}
