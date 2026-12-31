//! What fills evenly and is spent in bursts: strain in a locked fault, melt under a vent.

use we_core::math::powf;

/// Share the small bursts have in the spending: N(>s) goes as s^-2/3. In magnitudes it is the slope b = 1 of
/// Gutenberg and Richter, and eruptions follow the same.
pub const BURST_SLOPE: f64 = 2.0 / 3.0;

/// A store that takes in `fills` a year and gives all of it out again in bursts of up to `most`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bursts {
    pub fills: f64,
    pub most: f64,
}

impl Bursts {
    fn works(&self) -> bool {
        self.fills > 0.0 && self.most > 0.0
    }
    /// Bursts a year larger than `x`, in the long mean: as many as spend what comes in.
    pub fn rate_above(&self, x: f64) -> f64 {
        if !self.works() || !(x > 0.0) || x >= self.most {
            return 0.0;
        }
        let b = BURST_SLOPE;
        self.fills * (1.0 - b) / b * (powf(x, -b) - powf(self.most, -b)) / powf(self.most, 1.0 - b)
    }
    /// What the bursts larger than `x` spend a year.
    pub fn spent_above(&self, x: f64) -> f64 {
        if !self.works() || x >= self.most {
            return 0.0;
        }
        self.fills * (1.0 - powf(x.max(0.0) / self.most, 1.0 - BURST_SLOPE))
    }
    /// The size of one burst larger than `least` from a uniform.
    pub fn size(&self, least: f64, u: f64) -> f64 {
        let b = BURST_SLOPE;
        let (small, big) = (powf(least, -b), powf(self.most, -b));
        powf(small - u * (small - big), -1.0 / b).clamp(least, self.most)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_comes_in_goes_out() {
        let s = Bursts {
            fills: 3.0,
            most: 1000.0,
        };
        // Sum of rate x size over fine bands is what is spent above the least of them.
        let (mut sum, mut x) = (0.0, 0.01);
        while x < s.most {
            let y = (x * 1.001f64).min(s.most);
            sum += (s.rate_above(x) - s.rate_above(y)) * 0.5 * (x + y);
            x = y;
            if y >= s.most {
                break;
            }
        }
        assert!((sum / s.spent_above(0.01) - 1.0).abs() < 1e-3, "{sum}");
        assert!((s.spent_above(0.0) - 3.0).abs() < 1e-12);
        assert_eq!((s.size(1.0, 0.0), s.rate_above(1000.0)), (1.0, 0.0));
        assert!((s.size(1.0, 1.0) - 1000.0).abs() < 1e-6);
    }
}
