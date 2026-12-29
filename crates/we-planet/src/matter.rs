//! \[NEW\] What a planet is made of: iron, rock and water out of the matter its star was born from.
//!
//! The star and the disk around it are the same gas. Of that gas iron, magnesium and silicon freeze out near the star with
//! the oxygen they bind; the oxygen that is left makes water. So a planet has no core, mantle or sea that its star does
//! not pay for, and it cannot weigh more than the rock of the disk. Shares marked \[A\] are rounded and \[unverified\].

use crate::consts::{M_E, M_SUN};
use crate::records::{Composition, Oxide};
use serde::{Deserialize, Serialize};
use we_core::math::powf;

/// Mass shares of the elements of the star that make planets.
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StarMatter {
    pub h: f64,
    pub c: f64,
    pub n: f64,
    pub o: f64,
    pub mg: f64,
    pub si: f64,
    pub fe: f64,
}

/// The surface of the Sun. [unverified]
const SUN: StarMatter = StarMatter {
    h: 0.7381,
    c: 0.00236,
    n: 0.00069,
    o: 0.00573,
    mg: 0.00071,
    si: 0.00067,
    fe: 0.00129,
};
/// \[A\] Gas of the disk for each mass of the star, as in `we_astro::orbits::formation`, which this crate cannot see.
const DISK_GAS: f64 = 0.02;
/// \[A\] The largest part of the rock of a disk that planets gather.
pub const GATHERED: f64 = 0.5;
/// \[A\] Part of the iron that rusts into the mantle.
const RUSTED: f64 = 0.15;
/// \[A\] Part of the carbon that holds oxygen as carbon monoxide.
const CARBON_BURNT: f64 = 0.5;
/// Mass of an oxide for each mass of its metal, and of the oxygen in it.
const SIO2: (f64, f64) = (2.139, 1.139);
const MGO: (f64, f64) = (1.658, 0.658);
const FEO: (f64, f64) = (1.286, 0.286);
/// Oxygen of carbon monoxide for each mass of carbon; water for each mass of oxygen.
const CO_OXYGEN: f64 = 1.332;
const WATER_OF_OXYGEN: f64 = 1.126;
/// \[A\] Alumina, lime and the rest of the mantle for each mass of silica, and the oxygen in them.
const AL2O3: (f64, f64) = (0.100, 0.047);
const CAO: (f64, f64) = (0.078, 0.022);
const OTHER: f64 = 0.022;

/// Shares of the gas that freeze out, by what they become.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Solids {
    pub core: f64,
    pub silica: f64,
    pub magnesia: f64,
    pub rust: f64,
    pub water: f64,
}

impl StarMatter {
    /// The Sun's mixture with its heavy elements made more or less by one [Fe/H]: all that is known when only that is given.
    pub fn of_feh(feh: f64) -> StarMatter {
        let k = powf(10.0, feh);
        StarMatter {
            h: SUN.h,
            c: SUN.c * k,
            n: SUN.n * k,
            o: SUN.o * k,
            mg: SUN.mg * k,
            si: SUN.si * k,
            fe: SUN.fe * k,
        }
    }

    pub fn is_sane(&self) -> bool {
        let all = [self.h, self.c, self.n, self.o, self.mg, self.si, self.fe];
        all.iter().all(|x| x.is_finite() && *x >= 0.0)
            && all.iter().sum::<f64>() <= 1.0
            && self.h > 0.0
            && self.fe > 0.0
            && self.si > 0.0
    }

    pub fn solids(&self) -> Solids {
        let silica = self.si * SIO2.0;
        let bound = self.si * SIO2.1
            + self.mg * MGO.1
            + self.fe * RUSTED * FEO.1
            + silica * (AL2O3.1 + CAO.1)
            + self.c * CARBON_BURNT * CO_OXYGEN;
        Solids {
            // The core is 85 % iron; nickel and light elements, 15 %, go with the iron that did not rust.
            core: self.fe * (1.0 - RUSTED) / 0.85,
            silica,
            magnesia: self.mg * MGO.0,
            rust: self.fe * RUSTED * FEO.0,
            water: (self.o - bound).max(0.0) * WATER_OF_OXYGEN,
        }
    }
}

impl Solids {
    pub fn mantle(&self) -> f64 {
        self.silica * (1.0 + AL2O3.0 + CAO.0 + OTHER) + self.magnesia + self.rust
    }
    /// Iron core and mantle, without water.
    pub fn rock(&self) -> f64 {
        self.core + self.mantle()
    }
    pub fn core_share(&self) -> f64 {
        self.core / self.rock()
    }
    /// Water there is for each mass of rock, against that of the Sun's disk.
    pub fn wetness(&self) -> f64 {
        let sun = SUN.solids();
        (self.water / self.rock()) / (sun.water / sun.rock())
    }
    /// Rock of the disk of a star, Earth masses.
    pub fn disk_rock_earth(&self, star_mass_sun: f64) -> f64 {
        DISK_GAS * star_mass_sun * self.rock() * M_SUN / M_E
    }
    /// The mantle by oxides; `magnesia` is the difference of this planet from its star.
    pub fn mantle_oxides(&self, magnesia: f64) -> Composition {
        Composition::normalize(&[
            (Oxide::SiO2, self.silica),
            (Oxide::MgO, self.magnesia * magnesia),
            (Oxide::FeO, self.rust),
            (Oxide::Al2O3, self.silica * AL2O3.0),
            (Oxide::CaO, self.silica * CAO.0),
            (Oxide::Other, self.silica * OTHER),
        ])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_disk_of_the_sun_makes_an_earth() {
        let s = StarMatter::of_feh(0.0).solids();
        assert!((s.core_share() - 0.30).abs() < 0.03, "{}", s.core_share());
        assert!((s.wetness() - 1.0).abs() < 1e-12);
        assert!(s.disk_rock_earth(1.0) > 4.0);
    }
}
