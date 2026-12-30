//! \[NEW\] The two suns of a pair over the weather: where each stands, and what share of the light it gives.

use crate::light::SunLight;
use crate::sky::{self, Sun};
use crate::system::PlanetSystem;
use serde::{Deserialize, Serialize};
use we_core::math::{self, PI, TAU};

/// The sky of a planet with two suns, asked in weather hours.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PairSky {
    pub sys: PlanetSystem,
    /// Sky time of weather hour 0, s.
    pub offset_s: f64,
    /// Direction in which the suns cross the sky, 1 or -1.
    pub spin: f64,
}

/// One sun over a place.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct SunOver {
    pub elev_deg: f64,
    pub decl_rad: f64,
    /// Its own time of day, 0.5 = its noon.
    pub phase: f64,
    /// Its light over that of all light in the middle of the orbit.
    pub share: f64,
    pub flux_ratio: f64,
}

impl PairSky {
    /// The sky of a system with two stars; None for one.
    pub fn of(sys: &PlanetSystem, offset_s: f64, spin: f64) -> Option<Box<PairSky>> {
        let sys = sys.companion.as_ref().map(|_| sys.clone())?;
        Some(Box::new(PairSky {
            sys,
            offset_s,
            spin,
        }))
    }

    /// Both suns over a place at a weather hour, the first star first.
    pub fn over(&self, lat_deg: f64, lon_deg: f64, t_h: f64) -> Vec<SunOver> {
        let t = t_h * 3600.0 + self.offset_s;
        let (lat, lon) = (math::to_rad(lat_deg), math::to_rad(lon_deg));
        let r = sky::sun_vector(&self.sys, t).r;
        let middle_w_m2 = self.sys.star.luminosity_w / (4.0 * PI * r * r);
        let over = |s: Sun| {
            let h = sky::horizontal(&self.sys, s.at.xyz(), lat, lon, t);
            let flux = s.flux_w_m2();
            SunOver {
                elev_deg: h.altitude_deg,
                decl_rad: math::to_rad(h.declination_deg),
                phase: 0.5 + self.spin * h.hour_angle_deg / 360.0,
                share: flux / middle_w_m2,
                flux_ratio: flux / crate::consts::SOLAR_CONSTANT_W_M2,
            }
        };
        let (first, second) = sky::suns(&self.sys, t);
        std::iter::once(first).chain(second).map(over).collect()
    }

    /// Elevation of the first star and the light of the second.
    pub fn light(&self, lat_deg: f64, lon_deg: f64, t_h: f64) -> (f64, Option<SunLight>) {
        let suns = self.over(lat_deg, lon_deg, t_h);
        let second = suns.get(1).map(|s| SunLight {
            elev_deg: s.elev_deg,
            flux_ratio: s.flux_ratio,
            obscured: 0.0,
        });
        (suns[0].elev_deg, second)
    }

    /// The course of a day under both suns: the `swing` of each, at the time of day it has there, by its share of the light.
    pub fn day_course(
        &self,
        lat_deg: f64,
        lon_deg: f64,
        t_h: f64,
        swing: impl Fn(&SunOver) -> f64,
    ) -> f64 {
        self.over(lat_deg, lon_deg, t_h)
            .iter()
            .map(|s| s.share * swing(s) * math::cos(TAU * (s.phase - 0.625)))
            .sum()
    }

    /// What a far second sun changes in the mean warmth of a place, K. Its season is its own, for it moves slowly among the stars; and
    /// it gives more light when it comes near (T goes with the fourth root of the light). `season` is the warmth of the season by the sine of the
    /// solar longitude, `now` the warmth of the season the light in the middle has made. A near pair circles too fast for the mean.
    pub fn far_warmth_k(
        &self,
        t_h: f64,
        mean_k: f64,
        now: f64,
        season: impl Fn(f64) -> f64,
    ) -> f64 {
        let Some(c) = self.sys.companion.as_ref().filter(|c| !c.near) else {
            return 0.0;
        };
        let second = self.over(0.0, 0.0, t_h)[1];
        let tilt = math::sin(self.sys.planet.obliquity_rad);
        let height = if tilt > 0.0 {
            (math::sin(second.decl_rad) / tilt).clamp(-1.0, 1.0)
        } else {
            0.0
        };
        second.share * (season(height) - now) + 0.25 * mean_k * (second.share - c.light_share)
    }
}
