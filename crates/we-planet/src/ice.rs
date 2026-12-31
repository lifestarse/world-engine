//! \[NEW\] Ice on land: snow that falls against what the warm months melt. One count for the map of a planet and for its cold ages.

use crate::grid::Grid;
use crate::relief::Key;
use std::cmp::Reverse;
use std::collections::BinaryHeap;
use we_core::math::{self, clamp};

/// Days of a Julian year, over which rain and snow are counted.
const YEAR_DAYS: f64 = 365.25;
/// \[A\] Snow and ice that one degree over the frost melts in a day, mm of water (Hock 2003: 3 to 8).
const MELTS_MM: f64 = 5.0;
/// \[A\] How far the days of a month spread around its mean, K, as the bend of the curve below.
const DAYS_SPREAD: f64 = 2.6;
/// \[A\] Half of what falls is snow at such a heat of the month, C, and how sharply it turns.
const HALF_SNOW: (f64, f64) = (1.0, 1.5);
/// \[A\] Part of what a sheet gathers that it melts at its edges on the land; the rest breaks off into the sea.
const FLOWS_ON: f64 = 0.7;
/// \[A\] Mean height of a cell of ice over its old ground, m for the root of its way to the edge in m, on the Earth.
const STANDS: f64 = 1.8;
/// \[A\] Part of the snow that is missing for each kelvin of cold.
const LESS_SNOW: f64 = 0.03;
/// \[A\] Where the bare land is warmer than this at the height of summer, C, the edge of a sheet melts faster than it flows.
const WARMEST_C: f64 = 5.0;
/// Rounds in which a sheet grows; it stops when it stays the same.
const GROWS: usize = 12;

/// What lies on the ground of a planet over a year.
#[derive(Copy, Clone, Debug)]
pub struct Year<'a> {
    /// Means of the months, C.
    pub months_c: &'a [[f64; 12]],
    /// The height of summer, C.
    pub warmest_c: &'a [f64],
    /// Part of the rain of the year in each month.
    pub share: &'a [[f64; 12]],
    /// mm in a Julian year.
    pub precip_mm: &'a [f64],
    pub sea: &'a [bool],
    pub radius_km: f64,
    pub gravity_ms2: f64,
    pub lapse_k_per_km: f64,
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

/// Steps from each cell with ice to the nearest one without it; 0 where there is none.
fn from_edge(g: &Grid, ice: &[bool]) -> Vec<u32> {
    let mut steps: Vec<u32> = ice.iter().map(|&x| if x { u32::MAX } else { 0 }).collect();
    let mut at: Vec<usize> = (0..g.n).filter(|&i| !ice[i]).collect();
    let mut k = 0;
    while k < at.len() {
        let i = at[k];
        k += 1;
        for &j in &g.nbr[i] {
            let j = j as usize;
            if steps[j] == u32::MAX {
                steps[j] = steps[i] + 1;
                at.push(j);
            }
        }
    }
    steps
}

/// Lets each sheet flow out over the land around it, first where least melts, until its edges melt all that its heart gathers.
fn spread(g: &Grid, gain: &[f64], sea: &[bool]) -> Vec<bool> {
    let mut ice: Vec<bool> = gain.iter().map(|&x| x > 0.0).collect();
    let mut seen = ice.iter().map(|&x| !x).collect::<Vec<bool>>();
    for start in 0..g.n {
        if seen[start] {
            continue;
        }
        let mut sheet = vec![start];
        seen[start] = true;
        let mut has = 0.0;
        let mut edge = BinaryHeap::new();
        let mut k = 0;
        while k < sheet.len() {
            let i = sheet[k];
            k += 1;
            has += gain[i] * g.frac[i];
            for &j in &g.nbr[i] {
                let j = j as usize;
                if ice[j] && !seen[j] {
                    seen[j] = true;
                    sheet.push(j);
                } else if !ice[j] && !sea[j] {
                    edge.push((Key(gain[j]), Reverse(j)));
                }
            }
        }
        has *= FLOWS_ON;
        while let Some((Key(melts), Reverse(i))) = edge.pop() {
            if ice[i] {
                continue;
            }
            has += melts * g.frac[i];
            if has < 0.0 {
                break;
            }
            ice[i] = true;
            for &j in &g.nbr[i] {
                let j = j as usize;
                if !ice[j] && !sea[j] {
                    edge.push((Key(gain[j]), Reverse(j)));
                }
            }
        }
    }
    ice
}

/// Where ice lies on the land: where more snow falls than melts, and where the ice of the neighbours flows faster than it melts.
/// A sheet grows up into colder air until it holds itself.
pub fn land_ice(g: &Grid, year: &Year<'_>, colder: Colder) -> Vec<bool> {
    let step_m = g.edge * year.radius_km * 1000.0;
    let gains = |i: usize, own_m: f64| {
        let s = math::sin(math::to_rad(g.lat[i]));
        let spread_k = colder.mean_k * (0.5 + 1.5 * s * s);
        let by = spread_k + year.lapse_k_per_km * own_m / 1000.0;
        let months = &year.months_c[i];
        let mean = months.iter().sum::<f64>() / 12.0;
        if year.warmest_c[i] - spread_k - colder.summer_k >= WARMEST_C {
            return f64::NEG_INFINITY;
        }
        let cooler = months.map(|t| t - by - if t > mean { colder.summer_k } else { 0.0 });
        // Colder air brings less snow.
        let falls = year.precip_mm[i] * math::exp(-LESS_SNOW * by);
        let (snow, melt) = snow_and_melt(&cooler, &year.share[i], falls);
        snow - melt
    };
    let mut ice = vec![false; g.n];
    for _ in 0..GROWS {
        let steps = from_edge(g, &ice);
        let gain: Vec<f64> = (0..g.n)
            .map(|i| {
                if year.sea[i] {
                    return 0.0;
                }
                // Ice stands as steep as it can bear by its own weight, and the ground sinks under it.
                let in_m = (f64::from(steps[i]) - 0.5).max(0.0) * step_m;
                gains(i, STANDS * math::sqrt(in_m * 9.81 / year.gravity_ms2))
            })
            .collect();
        let next = spread(g, &gain, year.sea);
        let same = next == ice;
        ice = next;
        if same {
            break;
        }
    }
    ice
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
