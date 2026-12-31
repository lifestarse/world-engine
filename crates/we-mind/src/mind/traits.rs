//! Personality traits (s07 3.1).
//!
//! Five factors (Costa & McCrae, NEO-PI-R) of the nature of a person (`mind::nature`), reported as T-scores: 50 is the mean
//! of man, 10 the spread of one kind. Seven derived traits load on the factors plus an own part that keeps the spread.
//! Loading magnitudes are [OWNER]. The scores are read off the nature, never stored.

use crate::det::{det_unit, D_TRAITS};
use crate::mind::nature::Nature;
use serde::{Deserialize, Serialize};
use we_core::id::{PersonId, WorldSeed};
use we_core::math;

/// Big Five factor.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Factor {
    O,
    C,
    E,
    A,
    N,
}

impl Factor {
    pub const ALL: [Factor; 5] = [Factor::O, Factor::C, Factor::E, Factor::A, Factor::N];
    pub(crate) fn tag(self) -> &'static str {
        match self {
            Factor::O => "o",
            Factor::C => "c",
            Factor::E => "e",
            Factor::A => "a",
            Factor::N => "n",
        }
    }
}

/// Derived trait.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Trait {
    Bravery,
    Panic,
    Loyalty,
    Obedience,
    Honor,
    Conformity,
    Talk,
}

impl Trait {
    pub const ALL: [Trait; 7] = [
        Trait::Bravery,
        Trait::Panic,
        Trait::Loyalty,
        Trait::Obedience,
        Trait::Honor,
        Trait::Conformity,
        Trait::Talk,
    ];
    fn tag(self) -> &'static str {
        match self {
            Trait::Bravery => "bravery",
            Trait::Panic => "panic",
            Trait::Loyalty => "loyalty",
            Trait::Obedience => "obedience",
            Trait::Honor => "honor",
            Trait::Conformity => "conformity",
            Trait::Talk => "talk",
        }
    }
    /// LOADINGS [OWNER] (s07 3.1 table). Facets: N1 anxiety -> panic; A4 compliance + C3 dutifulness ->
    /// obedience, honor, loyalty; E "talkative" (Goldberg 1992) -> talk; low O6 values -> conformity.
    pub fn loadings(self) -> &'static [(Factor, f64)] {
        match self {
            Trait::Bravery => &[(Factor::N, -0.5), (Factor::E, 0.3)],
            Trait::Panic => &[(Factor::N, 0.7)],
            Trait::Loyalty => &[(Factor::A, 0.4), (Factor::C, 0.4)],
            Trait::Obedience => &[(Factor::A, 0.5), (Factor::C, 0.4)],
            Trait::Honor => &[(Factor::C, 0.5), (Factor::A, 0.3)],
            Trait::Conformity => &[(Factor::A, 0.3), (Factor::C, 0.3), (Factor::O, -0.4)],
            Trait::Talk => &[(Factor::E, 0.7)],
        }
    }
}

/// High or low tail of a notable trait.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Side {
    High,
    Low,
}

/// T-scores 0..=100 (mean 50, sd 10). Derived, not stored.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Traits {
    pub big5: [u8; 5],
    pub t: [u8; 7],
}

impl Default for Traits {
    /// The average person: every score 50.
    fn default() -> Self {
        Traits {
            big5: [50; 5],
            t: [50; 7],
        }
    }
}

/// |z| >= NOTICE_Z = 1.0 (about 16 % in each tail) makes a trait notable.
pub const NOTICE_Z: f64 = 1.0;

/// T(z) = clamp(round(50 + 10 z), 0, 100).
pub fn t_score(z: f64) -> u8 {
    math::round_half_even(50.0 + 10.0 * z).clamp(0.0, 100.0) as u8
}

impl Traits {
    pub fn factor(&self, f: Factor) -> u8 {
        self.big5[f as usize]
    }
    pub fn get(&self, t: Trait) -> u8 {
        self.t[t as usize]
    }
    /// With one trait overridden (tests, authored characters).
    pub fn with(mut self, t: Trait, v: u8) -> Traits {
        self.t[t as usize] = v.min(100);
        self
    }
    /// z = (T - 50) / 10.
    pub fn z(&self, t: Trait) -> f64 {
        (f64::from(self.get(t)) - 50.0) / 10.0
    }
    /// share = Phi(z): the fraction of the population below.
    pub fn share(&self, t: Trait) -> f64 {
        math::norm_cdf(self.z(t))
    }
}

/// z of an optional trait sheet (missing sheet = the average person, z 0).
pub fn z_of(traits: Option<&Traits>, t: Trait) -> f64 {
    traits.map_or(0.0, |x| x.z(t))
}

impl Nature {
    /// The traits of a person as he is now (s07 3.1): the factors of his nature, and of each trait an own part.
    pub fn traits(&self, seed: WorldSeed, pid: PersonId) -> Traits {
        let zf = Factor::ALL.map(|f| self.factor(f));
        let mut t = [50u8; 7];
        for tr in Trait::ALL {
            let own = math::norm_inv(det_unit(seed, D_TRAITS, (pid, "own", tr.tag())));
            let load = tr.loadings();
            let ss: f64 = load.iter().map(|(_, w)| w * w).sum();
            let z: f64 = load.iter().map(|(f, w)| w * zf[*f as usize]).sum::<f64>()
                + (1.0 - ss).max(0.0).sqrt() * own;
            t[tr as usize] = t_score(z);
        }
        Traits {
            big5: zf.map(t_score),
            t,
        }
    }
}

/// Notable traits (|z| >= 1), in trait order.
pub fn notable_traits(t: &Traits) -> Vec<(Trait, Side)> {
    Trait::ALL
        .iter()
        .filter_map(|&tr| {
            let z = t.z(tr);
            if z >= NOTICE_Z {
                Some((tr, Side::High))
            } else if z <= -NOTICE_Z {
                Some((tr, Side::Low))
            } else {
                None
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn traits_of(seed: WorldSeed, pid: PersonId) -> Traits {
        Nature::born(seed, pid, None, 0, [None; 2]).traits(seed, pid)
    }

    #[test]
    fn deterministic_and_bounded() {
        let a = traits_of(WorldSeed(1), PersonId(5));
        assert_eq!(a, traits_of(WorldSeed(1), PersonId(5)));
        assert_ne!(a, traits_of(WorldSeed(2), PersonId(5)));
        assert!(a.big5.iter().chain(a.t.iter()).all(|v| *v <= 100));
    }

    #[test]
    fn loadings_keep_sd() {
        for t in Trait::ALL {
            let ss: f64 = t.loadings().iter().map(|(_, w)| w * w).sum();
            assert!(ss <= 1.0);
        }
    }

    #[test]
    fn population_mean_panic() {
        let n = 400u64;
        let sum: u64 = (0..n)
            .map(|i| u64::from(traits_of(WorldSeed(3), PersonId(i)).get(Trait::Panic)))
            .sum();
        let mean = sum as f64 / n as f64;
        assert!((46.0..=54.0).contains(&mean), "mean {mean}");
    }

    #[test]
    fn share_values() {
        let t = Traits::default();
        assert!((t.share(Trait::Talk) - 0.5).abs() < 1e-9);
        assert!(t.with(Trait::Talk, 70).share(Trait::Talk) > 0.97);
        assert!(notable_traits(&t).is_empty());
        assert_eq!(
            notable_traits(&t.with(Trait::Panic, 70).with(Trait::Honor, 30)),
            vec![(Trait::Panic, Side::High), (Trait::Honor, Side::Low)]
        );
        assert_eq!(z_of(None, Trait::Panic), 0.0);
    }
}
