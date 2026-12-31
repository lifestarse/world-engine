//! \[NEW\] Lights of the night around the poles of the field of a planet: the wind of its star comes in where it tears the lines of the
//! field open, and the high air there glows. A weak field or a strong wind brings them nearer to the equator, and a gust of
//! the star does for some nights. Without a field the whole night glows a little.

use crate::system::PlanetSystem;
use serde::{Deserialize, Serialize};
use we_core::math;

/// What makes them.
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Glow {
    /// How far the field holds the usual wind of the star off, radii of the planet; the Earth 10, at most 1 without a field.
    pub holds_off: f64,
    /// The usual wind of the star against that at the Earth.
    pub wind: f64,
}

/// \[A\] Light of the ring on the ground in a usual night of the Earth and the brightest ever, lux (the brightest shine like a full
/// moon), and how wide the ring is, degrees.
const RING_LUX: f64 = 1.0e-3;
const MOST_LUX: f64 = 0.3;
const RING_DEG: f64 = 3.0;
/// \[A\] What of it is left where no field gathers it into a ring.
const SPREAD_OUT: f64 = 0.1;
/// \[A\] A gust of the wind lasts so long, s, and how often greater ones come: the strength is the usual one times this power of 1/u.
const GUST_S: f64 = 1.5 * 86_400.0;
const GUSTS: f64 = 0.6;
/// \[A\] The poles of the field lie at most so far from those of the planet, degrees.
const POLE_OFF_DEG: f64 = 15.0;

/// Light that they give to the ground under a clear sky, lux.
pub fn lux(sys: &PlanetSystem, lat_deg: f64, lon_deg: f64, t: f64) -> f64 {
    let Some(glow) = sys.spec.planet.aurora else {
        return 0.0;
    };
    // One gust goes over into the next.
    let at = t / GUST_S;
    let gust = |k: f64| math::powf(sys.seed.unit_open(("star_gust", k as i64)), -GUSTS);
    let part = at - at.floor();
    let usual = 1.6; // the middle of the gusts
    let gust = (gust(at.floor()) * (1.0 - part) + gust(at.floor() + 1.0) * part) / usual;
    let wind = glow.wind * gust;
    let strong = |x: f64| (RING_LUX * math::powf(x, 1.5)).min(MOST_LUX);
    if glow.holds_off <= 1.0 {
        return SPREAD_OUT * strong(wind);
    }
    let holds = (glow.holds_off * math::powf(gust, -1.0 / 6.0)).max(1.0);
    // The last line of the field that is not torn open comes down here.
    let ring_deg = math::to_deg(math::asin(math::sqrt(1.0 / holds)));
    let pole = (
        90.0 - POLE_OFF_DEG * sys.seed.unit("field_pole_off"),
        360.0 * sys.seed.unit("field_pole_lon"),
    );
    let (a, b) = (
        crate::astro::unit(lat_deg, lon_deg),
        crate::astro::unit(pole.0, pole.1),
    );
    let near: f64 = (0..3).map(|k| a[k] * b[k]).sum::<f64>().abs().min(1.0);
    // It is seen from far, for it stands a hundred km high.
    let off = (math::to_deg(math::acos(near)) - ring_deg) / RING_DEG;
    strong(wind) * math::exp(-off * off / 2.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::system::{build_system, earth_spec};
    use we_core::rng::Stream;

    fn mean(glow: Option<Glow>, lat: f64) -> f64 {
        let mut spec = earth_spec();
        spec.planet.aurora = glow;
        let sys = build_system(&spec, Stream::root(we_core::id::WorldSeed(7))).unwrap();
        (0..400)
            .map(|k| lux(&sys, lat, 10.0, f64::from(k) * 86_400.0))
            .sum::<f64>()
            / 400.0
    }

    #[test]
    fn they_stand_around_the_poles_and_a_weak_field_lets_them_down() {
        let earth = |holds_off| {
            Some(Glow {
                holds_off,
                wind: 1.0,
            })
        };
        assert_eq!(mean(None, 70.0), 0.0);
        assert!(mean(earth(10.0), 70.0) > 5.0 * mean(earth(10.0), 30.0));
        assert!(mean(earth(3.0), 45.0) > mean(earth(10.0), 45.0));
        // Without a field they are everywhere alike, and weak.
        let bare = mean(earth(1.0), 5.0);
        assert!(bare > 0.0 && (bare - mean(earth(1.0), 80.0)).abs() < 1e-12);
    }
}
