//! \[NEW\] Water under the ground: rain that the land lets in feeds springs and wells, and a drought dries them.
//!
//! What sinks in stands as a hill of water between two streams and runs out to them; the finer the grains, the slower. So the
//! streams run on when it does not rain, and the water in a well falls the deeper the higher it stood over the stream.

use crate::records::SoilTexture;
use we_core::math::{self, clamp};

/// Half way between two streams, m.
const HALF_WAY_M: f64 = 1500.0;
/// Days of a Julian year.
const YEAR_DAYS: f64 = 365.25;
/// Frozen ground lets hardly any water in, C, and what it still lets in.
const FROZEN: (f64, f64) = (-4.0, 0.1);
/// \[A\] The least that a well has to be sunk for clean water, and the deepest that hands dig, m.
const LEAST_WELL_M: f64 = 2.0;
pub const DEEPEST_DUG_M: f64 = 60.0;
/// \[A\] Those who dig go on under the water they find by so much, m.
const DUG_BELOW_M: f64 = 2.5;

/// \[A\] How the ground takes water: part of what runs off the land that sinks in, how much of it can pass, m2 a day, and the days in
/// which the springs fall e times without rain (Healy 2010; base flow of 0.2 to 0.8 of a river).
fn lets(ground: SoilTexture) -> (f64, f64, f64) {
    match ground {
        SoilTexture::Sand => (0.80, 400.0, 250.0),
        SoilTexture::Loam => (0.55, 60.0, 150.0),
        SoilTexture::Clay => (0.25, 8.0, 90.0),
        SoilTexture::Rock => (0.20, 10.0, 60.0),
        SoilTexture::Peat => (0.30, 15.0, 60.0),
        SoilTexture::Ice => (0.0, 1.0, 30.0),
    }
}

/// The water under a cell.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct GroundWater {
    /// Rain that sinks to it in a Julian year, mm; as much feeds the springs.
    pub sinks_mm: f64,
    /// Depth of the water under the ground half way up a slope in a usual year, m.
    pub depth_m: f64,
    /// How high it stands over the stream there, m.
    pub stands_m: f64,
    /// Days without rain in which the springs fall e times.
    pub lasts_days: f64,
}

impl GroundWater {
    /// `runoff_mm` is what the sun and the plants leave of the rain, `hills_m` how high the land stands over its streams.
    pub fn of(runoff_mm: f64, ground: SoilTexture, hills_m: f64, t_mean_c: f64) -> GroundWater {
        let (part, passes, lasts_days) = lets(ground);
        let open = if t_mean_c < FROZEN.0 { FROZEN.1 } else { 1.0 };
        let up = 0.5 * hills_m.max(0.0);
        // The hill of water that lets just so much pass; it cannot stand over the ground, what is too much runs off.
        let falls = runoff_mm.max(0.0) * part * open;
        let hill = |mm: f64| mm / 1000.0 / YEAR_DAYS * HALF_WAY_M * HALF_WAY_M / (2.0 * passes);
        let room = (up - LEAST_WELL_M).max(0.5);
        let sinks_mm = falls.min(falls * room / hill(falls).max(1.0e-9));
        let stands_m = hill(sinks_mm);
        GroundWater {
            sinks_mm,
            depth_m: (up - stands_m).max(LEAST_WELL_M),
            stands_m,
            lasts_days,
        }
    }
    /// Part of its usual flow that a spring has after `days` with `rain` times the usual rain.
    pub fn spring_after(&self, days: f64, rain: f64) -> f64 {
        let left = math::exp(-days.max(0.0) / self.lasts_days);
        left + (1.0 - left) * rain.max(0.0)
    }
    /// Is there water in a well when the springs run with such a part of their flow; the hill of water falls with them. It was dug
    /// in the dry months of a usual year, when they had `least` of it ([`GroundWater::in_the_dry`]).
    pub fn well_has_water(&self, flow: f64, least: f64) -> bool {
        self.sinks_mm > 0.0
            && self.depth_m <= DEEPEST_DUG_M
            && self.stands_m * (least - flow.max(0.0)) < DUG_BELOW_M
    }
    /// The part of the streams that still runs at the end of the driest months of a usual year; `share` is the part of the rain in
    /// each.
    pub fn in_the_dry(&self, share: &[f64; 12]) -> f64 {
        let day = YEAR_DAYS / 12.0;
        let mut flow = 1.0;
        let mut least = f64::INFINITY;
        // The second year begins as the first one ended.
        for m in 0..24 {
            let left = math::exp(-day / self.lasts_days);
            flow = left * flow + (1.0 - left) * 12.0 * share[m % 12];
            if m >= 12 {
                least = least.min(flow);
            }
        }
        clamp(least, 0.0, 1.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_drought_dries_springs_and_wells_and_rain_fills_them() {
        let g = GroundWater::of(300.0, SoilTexture::Loam, 60.0, 10.0);
        assert!(g.sinks_mm > 0.0 && g.sinks_mm < 300.0);
        assert!(g.depth_m >= LEAST_WELL_M && g.stands_m > 0.0);
        assert!((g.spring_after(1000.0, 1.0) - 1.0).abs() < 1e-12);
        let (short, long) = (g.spring_after(30.0, 0.0), g.spring_after(400.0, 0.0));
        assert!(long < short && short < 1.0);
        assert!(g.well_has_water(0.8, 0.8) && !g.well_has_water(long, 0.8));
        // Nothing sinks in where nothing falls.
        assert!(!GroundWater::of(0.0, SoilTexture::Sand, 60.0, 25.0).well_has_water(1.0, 1.0));
    }

    #[test]
    fn sand_keeps_a_stream_running_longer_than_rock() {
        let mut dry = [0.0; 12];
        dry[..6].fill(1.0 / 6.0);
        let of = |s| GroundWater::of(300.0, s, 60.0, 10.0).in_the_dry(&dry);
        assert!(of(SoilTexture::Sand) > of(SoilTexture::Rock));
        let even = GroundWater::of(300.0, SoilTexture::Rock, 60.0, 10.0);
        assert!((even.in_the_dry(&[1.0 / 12.0; 12]) - 1.0).abs() < 1e-9);
    }
}
