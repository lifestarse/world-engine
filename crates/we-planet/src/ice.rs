//! \[NEW\] Ice on land: snow that falls against what the warm months melt. One count for the map of a planet and for its cold ages.

use crate::grid::Grid;
use we_core::math::{self, clamp};

/// Days of a Julian year, over which rain and snow are counted.
const YEAR_DAYS: f64 = 365.25;
/// \[A\] Snow and ice that one degree over the frost melts in a day, mm of water (Hock 2003: 3 to 8).
const MELTS_MM: f64 = 5.0;
/// \[A\] How far the days of a month spread around its mean, K, as the bend of the curve below.
const DAYS_SPREAD: f64 = 2.6;
/// \[A\] Half of what falls is snow at such a heat of the month, C, and how sharply it turns.
const HALF_SNOW: (f64, f64) = (1.0, 1.5);
/// \[A\] Of the ice that a cell has to spare such a part flows on to its neighbours.
const FLOWS_ON: f64 = 0.5;

/// What lies on the ground of a planet over a year.
#[derive(Copy, Clone, Debug)]
pub struct Year<'a> {
    /// Means of the months, C.
    pub months_c: &'a [[f64; 12]],
    /// Part of the rain of the year in each month.
    pub share: &'a [[f64; 12]],
    /// mm in a Julian year.
    pub precip_mm: &'a [f64],
    pub sea: &'a [bool],
}

/// How much colder than the map a planet is.
#[derive(Copy, Clone, Debug, Default)]
pub struct Colder {
    /// Of the mean of the planet, K; near the poles it is twice as much, at the equator half.
    pub mean_k: f64,
    /// Of the summers alone, by the light, K.
    pub summer_k: f64,
}

/// Snow that falls and what the warmth could melt of it in a Julian year, mm of water.
pub fn snow_and_melt(months_c: &[f64; 12], share: &[f64; 12], precip_mm: f64) -> (f64, f64) {
    let (mut snow, mut melt) = (0.0, 0.0);
    for (t, part) in months_c.iter().zip(share) {
        snow += precip_mm * part
            / (1.0 + math::exp(clamp((t - HALF_SNOW.0) / HALF_SNOW.1, -40.0, 40.0)));
        // Warm days of a cold month melt too.
        let x = t / DAYS_SPREAD;
        let over = if x > 30.0 {
            *t
        } else {
            DAYS_SPREAD * math::ln_1p(math::exp(x.max(-40.0)))
        };
        melt += MELTS_MM * YEAR_DAYS / 12.0 * over;
    }
    (snow, melt)
}

/// Where ice lies on the land: where more snow falls than melts, and where the ice of the neighbours flows faster than it melts.
pub fn land_ice(g: &Grid, year: &Year<'_>, colder: Colder) -> Vec<bool> {
    let gains: Vec<f64> = (0..g.n)
        .map(|i| {
            if year.sea[i] {
                return 0.0;
            }
            let s = math::sin(math::to_rad(g.lat[i]));
            let by = colder.mean_k * (0.5 + 1.5 * s * s);
            let months = &year.months_c[i];
            let mean = months.iter().sum::<f64>() / 12.0;
            let cooler = months.map(|t| t - by - if t > mean { colder.summer_k } else { 0.0 });
            // Colder air brings less snow.
            let falls = year.precip_mm[i] * math::exp(-0.03 * by);
            let (snow, melt) = snow_and_melt(&cooler, &year.share[i], falls);
            snow - melt
        })
        .collect();
    (0..g.n)
        .map(|i| {
            if year.sea[i] {
                return false;
            }
            let near: f64 = g.nbr[i].iter().map(|&j| gains[j as usize].max(0.0)).sum();
            gains[i] > 0.0 || gains[i] + FLOWS_ON * near > 0.0
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snow_lies_only_where_the_summer_does_not_take_it() {
        let even = [1.0 / 12.0; 12];
        let year = |mean: f64, swing: f64| -> [f64; 12] {
            std::array::from_fn(|m| mean + swing * crate::climate::month_phase(m))
        };
        let gains = |t: [f64; 12], mm: f64| {
            let (snow, melt) = snow_and_melt(&t, &even, mm);
            snow - melt
        };
        // The heart of a great sheet, a cold country with a warm summer, a wet and cool one, a warm one.
        assert!(gains(year(-30.0, 15.0), 50.0) > 0.0);
        assert!(gains(year(-10.0, 25.0), 300.0) < 0.0);
        assert!(gains(year(-4.0, 5.0), 2500.0) > 0.0);
        assert!(gains(year(10.0, 8.0), 2500.0) < 0.0);
        let (snow, melt) = snow_and_melt(&year(20.0, 5.0), &even, 1000.0);
        assert!(snow < 1.0 && melt > 10_000.0);
    }
}
