//! The nature of one person: the mean of his kind, the genes of his parents, the chance of his growth, and what he has
//! lived through since. The mean is read off the body of the kind in the tree of life (`MindCard`); nothing here is a table
//! of men: a man is the kind the scores are counted from.

use crate::det::{det_unit, D_TRAITS};
use crate::mind::traits::Factor;
use serde::{Deserialize, Serialize};
use we_contracts::world::{MindCard, SpeciesProfile};
use we_core::id::{PersonId, WorldSeed};
use we_core::math;
use we_core::time::STD_YEAR_MIN;

/// Maturity and length of the life of a man, years: what the scores are counted from.
const MAN_GROWN_Y: f64 = 18.0;
const MAN_LIFE_Y: f64 = 70.0;
/// Half of the spread of a nature comes with the genes, the other half with the chance of its growth (twin studies: 40-50 %).
const GENES: f64 = 0.5;
/// \[A\] How far a kind may lie from man, and a life from what was born, in spreads of one kind.
const KIND_MAX: f64 = 2.0;
const LIVED_MAX: f64 = 1.5;
/// \[A\] What the greatest pain or joy there is changes in a nature that still grows, in spreads.
const LIVED_STEP: f64 = 0.02;

/// How one person was born and what became of him.
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Nature {
    /// What the body of his kind gives its minds.
    #[serde(default)]
    pub card: MindCard,
    /// The minute he was born in.
    pub born_m: i64,
    /// Years at which his kind is grown, and that it lasts.
    pub grown_y: f64,
    pub life_y: f64,
    /// What he hands on, in the order of `Factor`, hundredths of a spread. A kind whose young have one parent each has none:
    /// all of it are alike in it.
    pub genes: [i16; 5],
    /// What the chance of his growth added.
    pub chance: [i16; 5],
    /// What his life has made of him since, spreads.
    #[serde(default)]
    pub lived: [f64; 5],
}

fn hundredths(z: f64) -> i16 {
    math::round_half_even(z * 100.0).clamp(-500.0, 500.0) as i16
}

impl Nature {
    /// The nature of `pid`, of a kind (None = man), with the genes of the parents who are known. A child has the mean of the
    /// two and a new mix; of an unknown parent it has a draw from the whole kind, so the spread of a kind stays as it is from
    /// one generation to the next.
    pub fn born(
        seed: WorldSeed,
        pid: PersonId,
        kind: Option<&SpeciesProfile>,
        born_m: i64,
        parents: [Option<&Nature>; 2],
    ) -> Nature {
        let card = kind.map_or_else(MindCard::default, |k| k.mind);
        let draw =
            |what: &str, f: Factor| math::norm_inv(det_unit(seed, D_TRAITS, (pid, what, f.tag())));
        let known: Vec<&Nature> = parents.into_iter().flatten().collect();
        // Half of the spread of a kind lies between the children of the same two.
        let own = math::sqrt(1.0 - 0.25 * known.len() as f64);
        let gene = |f: Factor| {
            let sum: f64 = (known.iter())
                .map(|p| f64::from(p.genes[f as usize]) / 200.0)
                .sum();
            hundredths(sum + own * draw("genes", f))
        };
        Nature {
            card,
            born_m,
            grown_y: kind.map_or(MAN_GROWN_Y, |k| k.maturity_y),
            life_y: kind.map_or(MAN_LIFE_Y, |k| k.lifespan_y),
            genes: if card.mixes {
                Factor::ALL.map(gene)
            } else {
                [0; 5]
            },
            chance: Factor::ALL.map(|f| hundredths(draw("chance", f))),
            lived: [0.0; 5],
        }
    }

    pub fn age_y(&self, now: i64) -> f64 {
        (now - self.born_m).max(0) as f64 / STD_YEAR_MIN as f64
    }

    /// \[A\] Where the mean of the kind lies from that of man, in spreads. A great brain is curious; who lasts long can wait for
    /// what is worth it; who lives among many seeks others and gives way to them; a hunter fears little and yields little, for
    /// nobody hunts him and his food does not give itself up.
    fn of_kind(&self, f: Factor) -> f64 {
        let man = MindCard::default();
        let brain = math::ln(self.card.quotient / man.quotient);
        let many = math::ln(self.card.herd / man.herd);
        let hunts = self.card.hunts - man.hunts;
        let x = match f {
            Factor::O => 0.8 * brain,
            Factor::C => 0.5 * math::ln(self.life_y / MAN_LIFE_Y),
            Factor::E => 0.35 * many,
            Factor::A => 0.35 * many - 0.8 * hunts,
            Factor::N => -1.2 * hunts,
        };
        x.clamp(-KIND_MAX, KIND_MAX)
    }

    /// One factor now, in spreads from the mean of man.
    pub fn factor(&self, f: Factor) -> f64 {
        let i = f as usize;
        self.of_kind(f)
            + (math::sqrt(GENES) * f64::from(self.genes[i])
                + math::sqrt(1.0 - GENES) * f64::from(self.chance[i]))
                / 100.0
            + self.lived[i]
    }

    /// How fast he learns, over a man of the mean: his kind, and how curious he is \[A\].
    pub fn learns(&self) -> f64 {
        let own = (self.factor(Factor::O) - self.of_kind(Factor::O)).clamp(-3.0, 3.0);
        self.card.learns * math::exp(0.15 * own)
    }

    /// \[A\] What a moment leaves in him: pain and strain make him wary, joy among others makes him seek them and trust them. A
    /// child takes all of it, a grown one the less the older he is. What goes one way goes on ever more slowly.
    pub fn live(&mut self, now: i64, pleasure: i32, stress: i32, with_others: bool) {
        let grown = self.age_y(now) / self.grown_y;
        let soft = 1.0 / grown.max(1.0);
        let step = |x: &mut f64, by: f64| {
            let by = by * soft * LIVED_STEP;
            *x += by * (1.0 - x.abs() * f64::from(*x * by > 0.0) / LIVED_MAX).max(0.0);
        };
        let joy = f64::from(pleasure.clamp(-1000, 1000)) / 1000.0;
        let strain = f64::from(stress.clamp(-1000, 1000)) / 1000.0;
        step(&mut self.lived[Factor::N as usize], strain - joy);
        if with_others {
            step(&mut self.lived[Factor::E as usize], joy);
            step(&mut self.lived[Factor::A as usize], joy);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn man(pid: u64, parents: [Option<&Nature>; 2]) -> Nature {
        Nature::born(WorldSeed(3), PersonId(pid), None, 0, parents)
    }

    /// Children are like their parents by half, and the spread of a kind does not shrink with the generations.
    #[test]
    fn children_take_after_their_parents() {
        let n = 2000u64;
        let (mut both, mut mid2, mut child2) = (0.0, 0.0, 0.0);
        for i in 0..n {
            let (a, b) = (man(3 * i, [None; 2]), man(3 * i + 1, [None; 2]));
            let c = man(3 * i + 2, [Some(&a), Some(&b)]);
            let mid = (a.factor(Factor::N) + b.factor(Factor::N)) / 2.0;
            both += mid * c.factor(Factor::N);
            mid2 += mid * mid;
            child2 += c.factor(Factor::N) * c.factor(Factor::N);
        }
        assert!((both / mid2 - GENES).abs() < 0.08, "{}", both / mid2);
        assert!((child2 / n as f64 - 1.0).abs() < 0.1);
    }

    #[test]
    fn a_kind_of_hunters_who_live_alone_is_not_a_herd_of_grazers() {
        let of = |herd: f64, hunts: f64| Nature {
            card: MindCard {
                herd,
                hunts,
                ..MindCard::default()
            },
            ..man(1, [None; 2])
        };
        let (cat, cow) = (of(2.0, 1.0), of(400.0, 0.0));
        for f in [Factor::E, Factor::A, Factor::N] {
            assert!(cat.factor(f) < cow.factor(f), "{f:?}");
        }
        assert_eq!(man(1, [None; 2]).of_kind(Factor::O), 0.0);
    }

    /// A hard childhood makes a wary man; the same month does less to a grown one.
    #[test]
    fn a_life_leaves_its_mark() {
        let year = STD_YEAR_MIN;
        let after = |from: i64| {
            let mut x = man(1, [None; 2]);
            // A month: over years both would come near to the most a life can change.
            for d in 0..30 {
                x.live(from * year + d * 1440, -200, 200, false);
            }
            x.lived[Factor::N as usize]
        };
        let (young, old) = (after(8), after(50));
        assert!(young > 2.0 * old && old > 0.0, "{young} {old}");
        let mut x = man(1, [None; 2]);
        for m in 0..100_000 {
            x.live(m, -1000, 1000, false);
        }
        assert!(x.lived[Factor::N as usize] <= LIVED_MAX);
    }
}
