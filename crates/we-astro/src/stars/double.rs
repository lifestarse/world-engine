//! \[NEW\] Stars in pairs: one rule for the stars of the night sky and for those with planets.

use super::host::HostStar;
use crate::domains;
use crate::error::AstroResult;
use crate::util::pow10;
use serde::{Deserialize, Serialize};
use we_core::math;
use we_core::rng::Stream;

/// Raghavan et al. 2010 / Winters et al. 2019 companion fractions by primary mass. \[unverified\]
fn binary_fraction(m: f64) -> f64 {
    if m < 0.5 {
        0.27
    } else if m < 1.5 {
        0.5
    } else {
        0.7
    }
}

/// Pairs that circle faster than this have been rounded by their tides, days (Raghavan et al. 2010).
const ROUNDED_D: f64 = 12.0;
/// \[A\] The widest ellipse of a pair; below it all are alike common.
const WIDEST_E: f64 = 0.8;
/// \[A\] The least room around one star, AU for a star like the Sun, in which rock still gathers: with less the disk lies
/// around both.
const LEAST_ROOM_AU: f64 = 0.9;

/// The second star of a pair and its orbit.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Pairing {
    pub mass_msun: f64,
    pub separation_au: f64,
    pub e: f64,
}

/// Whether a star of this mass has a companion, and which: from four numbers in 0..1.
pub fn pairing(mass: f64, [has, ratio, period, shape]: [f64; 4]) -> Option<Pairing> {
    if has >= binary_fraction(mass) {
        return None;
    }
    let m2 = (0.1 + 0.9 * ratio) * mass;
    // log10 P(days) ~ N(5.03, 2.28) (Raghavan et al. 2010).
    let log_p = 5.03 + 2.28 * math::norm_inv(period.clamp(1e-9, 1.0 - 1e-9));
    let p_yr = pow10(log_p) / 365.25;
    Some(Pairing {
        mass_msun: m2,
        separation_au: math::cbrt((mass + m2) * p_yr * p_yr),
        e: if log_p < math::log10(ROUNDED_D) {
            0.0
        } else {
            WIDEST_E * shape
        },
    })
}

/// The companion of a star with planets.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Partner {
    pub host: HostStar,
    pub separation_au: f64,
    pub e: f64,
    /// The planets circle both stars; otherwise only the first.
    pub near: bool,
    /// Its light at the epoch of the system, Lsun.
    pub luminosity_lsun: f64,
}

impl Partner {
    /// The companion of a star, born with it out of the same gas; None for a single one.
    pub fn draw(stream: Stream, first: &HostStar, epoch_yr: f64) -> AstroResult<Option<Partner>> {
        let s = stream.domain(domains::STARS_PARTNER);
        let m1 = first.mass_initial_msun;
        let Some(p) = pairing(m1, [0, 1, 2, 3].map(|i| s.unit_at(i))) else {
            return Ok(None);
        };
        let host = HostStar::new(p.mass_msun, first.birth_yr, first.params.clone())?;
        let luminosity_lsun = host.state_at(epoch_yr)?.luminosity_lsun;
        let mut out = Partner {
            host,
            separation_au: p.separation_au,
            e: p.e,
            near: false,
            luminosity_lsun,
        };
        // Light goes with about the fourth power of the mass, distances of equal warmth with the second.
        out.near = out.room(m1).1 < LEAST_ROOM_AU * m1 * m1;
        Ok(Some(out))
    }

    /// Where orbits last, AU, from and to: around both stars or around the first (Holman & Wiegert 1999).
    pub fn room(&self, first_msun: f64) -> (f64, f64) {
        let (e, m) = (self.e, self.host.mass_initial_msun);
        let mu = m / (m + first_msun);
        if self.near {
            let k = 1.60 + 5.10 * e - 2.22 * e * e + 4.12 * mu - 4.27 * e * mu - 5.09 * mu * mu
                + 4.61 * e * e * mu * mu;
            (k * self.separation_au, f64::INFINITY)
        } else {
            let k = 0.464 - 0.380 * mu - 0.631 * e + 0.586 * mu * e + 0.150 * e * e
                - 0.198 * mu * e * e;
            (0.0, k.max(0.0) * self.separation_au)
        }
    }

    /// Mass the planets circle besides that of the first star, Msun.
    pub fn pulls(&self) -> f64 {
        if self.near {
            self.host.mass_initial_msun
        } else {
            0.0
        }
    }

    /// What it adds, from its light `own`, to the star that a planet at `a_au` sees at the distance of its orbit.
    pub fn adds(&self, a_au: f64, own: f64) -> f64 {
        if self.near {
            own
        } else {
            let d = a_au / self.separation_au;
            own * d * d / math::sqrt(1.0 - self.e * self.e)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use we_core::id::WorldSeed;

    #[test]
    fn half_of_the_suns_have_a_companion_and_leave_room() {
        let (sun, n) = (HostStar::sun(), 2000u64);
        let mut pairs = 0;
        for i in 0..n {
            let s = Stream::root(WorldSeed(i));
            let Some(p) = Partner::draw(s, &sun, sun.birth_yr + 4.57e9).unwrap() else {
                continue;
            };
            pairs += 1;
            let (from, to) = p.room(1.0);
            assert!(from < to && p.luminosity_lsun <= 1.1);
            assert!(if p.near {
                from > p.separation_au
            } else {
                to < 0.5 * p.separation_au
            });
        }
        assert!((900..1100).contains(&pairs), "{pairs}");
    }
}
