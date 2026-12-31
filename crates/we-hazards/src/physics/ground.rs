//! Ground hazards (s10 3.8): slopes that let go of their soil and of their snow, plus the small one-uniform helpers of the
//! daily stepper. A slope is many hollows, some held better than others; the weakest go first, and what has gone down does
//! not go again until it has gathered anew.

use we_core::math::{cos, exp, ln, norm_cdf, sin, sqrt, tan, to_rad};

/// \[A\] Soil on a steep hillside: depth, m, weight, kg/m3, inner friction, degrees, and the free room in it for water.
pub const HILL_SOIL_M: f64 = 1.0;
pub const HILL_SOIL_KG_M3: f64 = 1800.0;
pub const HILL_FRICTION_DEG: f64 = 33.0;
pub const HILL_ROOM: f64 = 0.25;
/// \[A\] Hollows gather the water of the slope above them: this many times what falls on them.
pub const HILL_GATHERS: f64 = 4.0;
/// \[A\] What roots and clay add to the friction, Pa: that of the middle hollow, and the spread of its logarithm.
pub const HILL_COHESION: (f64, f64) = (6000.0, 0.5);
/// \[A\] Hours after which a third of the rain is still in the soil of a slope.
pub const HILL_DRAINS_H: f64 = 36.0;
/// \[A\] Years a hollow needs to gather its soil again: half a millimetre of rock turns to soil in a year.
pub const HILL_REGROWS_Y: f64 = 2000.0;
/// \[A\] Hollows of the hillsides over a settlement, and the paths its avalanches take.
pub const HOLLOWS: f64 = 500.0;
pub const SNOW_PATHS: f64 = 20.0;
/// \[A\] Friction of snow on snow, degrees; the bond of new snow to the old, Pa, and the spread of its logarithm; rain that
/// leaves a third of that bond, mm.
pub const SNOW_FRICTION_DEG: f64 = 25.0;
pub const SNOW_BOND: (f64, f64) = (250.0, 0.4);
pub const SNOW_BOND_SOAKS_MM: f64 = 10.0;
/// Snow that fills the roughness of the ground, mm of water: below it nothing slides.
pub const SNOW_SMOOTHS_MM: f64 = 50.0;
/// Steeper than this snow does not stay lying, degrees.
pub const SNOW_STAYS_DEG: f64 = 55.0;
/// Share of people buried by a slide who die (about 30 % survive after 35 min unrescued, Brugger et al.
/// 2001) [unverified].
pub const BURIAL_DEATH: f64 = 0.7;

/// Share of patches with a bond below `needed`, when their bonds spread around the middle one as a bell curve of the logarithm.
fn give_way(needed: f64, (middle, spread): (f64, f64)) -> f64 {
    if needed > 0.0 {
        norm_cdf(ln(needed / middle) / spread)
    } else {
        0.0
    }
}

/// Water still in the soil of a slope, mm, from the hourly water that fell on it (newest last).
pub fn soil_water_mm<'a>(hourly: impl DoubleEndedIterator<Item = &'a f64>) -> f64 {
    let keeps = exp(-1.0 / HILL_DRAINS_H);
    hourly.fold(0.0, |held, mm| held * keeps + mm.max(0.0))
}

/// The most water the soil of a slope held in the years its hollows remember, mm, where `precip_mm` falls in a year.
/// \[A\] Counted on the weather of the made worlds: over 60 years 1.3 times the root of the yearly fall.
pub fn wettest_mm(precip_mm: f64) -> f64 {
    1.5 * sqrt(precip_mm.max(0.0))
}

/// Share of the hollows of a slope that `water_mm` in the soil brings down: the weight of the soil along the slope against
/// its friction, which the water lifts, and the hold of roots and clay (infinite slope, Mohr and Coulomb).
pub fn slope_fails(water_mm: f64, up_deg: f64, g: f64) -> f64 {
    let a = to_rad(up_deg.clamp(0.0, 89.0));
    let soaked_m = (HILL_GATHERS * water_mm.max(0.0) / 1000.0 / HILL_ROOM).min(HILL_SOIL_M);
    let weight = HILL_SOIL_KG_M3 * HILL_SOIL_M * g;
    let pulls = weight * sin(a) * cos(a);
    let presses = (weight - 1000.0 * soaked_m * g) * cos(a) * cos(a);
    give_way(
        pulls - presses * tan(to_rad(HILL_FRICTION_DEG)),
        HILL_COHESION,
    )
}

/// Share of the snow paths of a slope that let go: `new_mm` of snow and rain fallen on the old snow pulls down the slope
/// against its friction and its bond, which rain dissolves. `lies_mm` is all the snow, mm of water.
pub fn snow_fails(new_mm: f64, rain_mm: f64, lies_mm: f64, up_deg: f64, g: f64) -> f64 {
    if !(lies_mm >= SNOW_SMOOTHS_MM) || up_deg > SNOW_STAYS_DEG {
        return 0.0;
    }
    let a = to_rad(up_deg.max(0.0));
    // The new layer is part of what lies.
    let load = (new_mm.max(0.0) + rain_mm.max(0.0)).min(lies_mm) * g * cos(a);
    let needed = load * (sin(a) - cos(a) * tan(to_rad(SNOW_FRICTION_DEG)));
    let (bond, spread) = SNOW_BOND;
    give_way(
        needed,
        (bond * exp(-rain_mm.max(0.0) / SNOW_BOND_SOAKS_MM), spread),
    )
}

/// What goes down now, as a share of all patches: those the load brings down less those that are down already. `down` is
/// told of it.
pub fn goes_down(fails: f64, down: &mut f64) -> f64 {
    let more = (fails - *down).max(0.0);
    *down += more;
    more
}

/// Poisson deviate by inverse CDF from one uniform (s10 3.3), capped at k = 1000.
pub fn poisson_from_u(u: f64, mean: f64) -> u32 {
    if !(mean > 0.0) {
        return 0;
    }
    let mut k = 0u32;
    let mut p = exp(-mean);
    let mut acc = p;
    while u > acc && k < 1000 {
        k += 1;
        p *= mean / f64::from(k);
        acc += p;
    }
    k
}
/// Weighted pick from one uniform: first index with u total <= running sum; else the last.
pub fn pick_by_weight(weights: &[f64], u: f64) -> Option<usize> {
    if weights.is_empty() {
        return None;
    }
    let total: f64 = weights.iter().sum();
    let mut acc = 0.0;
    for (i, w) in weights.iter().enumerate() {
        acc += w;
        if u * total <= acc {
            return Some(i);
        }
    }
    Some(weights.len() - 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_slope_holds_until_it_is_soaked() {
        let g = 9.81;
        assert_eq!(
            slope_fails(1e4, 10.0, g),
            0.0,
            "friction alone holds a gentle slope"
        );
        assert!(slope_fails(0.0, 35.0, g) < 1e-3);
        let share = [10.0, 30.0, 60.0].map(|mm| slope_fails(mm, 35.0, g));
        assert!(share[0] < share[1] && share[1] < share[2], "{share:?}");
        assert!((0.1..0.6).contains(&share[2]), "{share:?}");
        // More than full does not go in.
        assert_eq!(slope_fails(250.0, 35.0, g), slope_fails(900.0, 35.0, g));
        assert!(slope_fails(100.0, 25.0, g) < share[2]);
    }

    #[test]
    fn what_went_down_does_not_go_again() {
        let mut down = 0.0;
        assert_eq!(goes_down(0.2, &mut down), 0.2);
        assert_eq!(goes_down(0.2, &mut down), 0.0);
        assert!((goes_down(0.3, &mut down) - 0.1).abs() < 1e-12);
        assert_eq!(down, 0.3);
    }

    #[test]
    fn soil_lets_its_water_go() {
        assert_eq!(soil_water_mm([].iter()), 0.0);
        let mut rain = vec![0.0; 72];
        rain[0] = 100.0;
        let old = soil_water_mm(rain.iter());
        rain.reverse();
        assert!(
            (soil_water_mm(rain.iter()) - 100.0).abs() < 1e-9 && old < 20.0,
            "{old}"
        );
    }

    #[test]
    fn snow_goes_under_its_own_load() {
        let g = 9.81;
        let at = |new: f64, rain: f64, up: f64| snow_fails(new, rain, 300.0, up, g);
        assert_eq!(at(120.0, 0.0, 20.0), 0.0);
        assert_eq!(at(120.0, 0.0, 60.0), 0.0);
        assert!(at(20.0, 0.0, 38.0) < 1e-3);
        assert!(at(120.0, 0.0, 38.0) > 0.2);
        assert!(
            at(20.0, 20.0, 38.0) > at(40.0, 0.0, 38.0),
            "rain takes the bond away"
        );
        assert_eq!(
            snow_fails(40.0, 0.0, 40.0, 38.0, g),
            0.0,
            "stones still hold it"
        );
    }

    #[test]
    fn poisson_and_pick() {
        assert_eq!(poisson_from_u(0.5, 0.0), 0);
        assert_eq!(poisson_from_u(0.0, 3.0), 0);
        assert!(poisson_from_u(0.999, 3.0) >= 5);
        assert_eq!(pick_by_weight(&[1.0, 1.0], 0.2), Some(0));
        assert_eq!(pick_by_weight(&[1.0, 1.0], 0.9), Some(1));
        assert_eq!(pick_by_weight(&[], 0.9), None);
    }
}
