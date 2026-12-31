//! \[NEW\] The lands of a planet and who lives on which. Water parts the land, and a kind of the land springs up on one of its
//! pieces: where some of the bodies of its mother were cut off. From there it gets over to the others by chance, those that fly
//! and those whose seed flies the soonest, and on each of them it dies out by chance sooner than on all, so at rest it holds the
//! part 1 - e/c of them (Levins 1969). The tree does not know the map: it keeps [`LANDS`] lands, and a planet with fewer has
//! several of them on each (`we_contracts::animals::lands_of`).

use super::tree::Ground;
use we_contracts::animals::{ALL_LANDS, LANDS};
use we_core::math;
use we_core::rng::{Domain, SeqRng, Stream};

/// Who gets over to which land.
pub const LIFE_LANDS_DOMAIN: Domain = Domain("cosmos.life.lands");

/// \[A\] The part of the epochs in which a kind that holds all other lands gets over to one more on its feet, when a bridge
/// rises or a tree drifts over: a few times in the 60 million years since the lands of the Earth parted.
const WALKS_OVER: f64 = 0.06;
/// \[A\] How much oftener a flyer does it, and what flies or drifts of the seed of a plant.
pub(super) const FLIES_OVER: f64 = 10.0;
/// \[A\] How often in an epoch a kind that has other lands dies out on one.
const DIES_OUT: f64 = 0.05;

/// The dice of an epoch, for the moving bodies or for the plants.
pub(super) fn dice(g: &Ground, epoch: i64, who: u32) -> SeqRng {
    Stream::root(g.seed)
        .domain(LIFE_LANDS_DOMAIN)
        .sub((g.lot, epoch, who))
        .seq()
}

/// The land where a daughter of a kind is cut off.
pub(super) fn cut_off(r: &mut SeqRng, lands: u8) -> u8 {
    let there: Vec<u8> = (0..LANDS as u8).filter(|i| lands >> i & 1 == 1).collect();
    r.pick(&there).map_or(ALL_LANDS, |i| 1 << i)
}

/// The lands of a kind an epoch later. `often`: how much oftener than on its feet it gets over water.
pub(super) fn spread(r: &mut SeqRng, lands: u8, often: f64) -> u8 {
    let near = f64::from(lands.count_ones()) / LANDS as f64;
    let comes = 1.0 - math::exp(-WALKS_OVER * often * near);
    let mut out = lands;
    for i in 0..LANDS {
        let here = 1 << i;
        let u = r.unit();
        if lands & here == 0 {
            out |= if u < comes { here } else { 0 };
        } else if u < DIES_OUT && out != here {
            out &= !here;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::super::species::tests::earthlike;
    use super::*;

    /// Nobody loses his last land, and who flies holds more of them than who walks.
    #[test]
    fn a_flyer_holds_more_lands_than_a_walker() {
        let g = Ground::of(&earthlike(3, 1)).unwrap();
        let held = |often: f64| {
            let mut n = 0;
            for kind in 0..200 {
                let mut r = dice(&g, 0, kind);
                let mut lands = cut_off(&mut r, ALL_LANDS);
                assert_eq!(lands.count_ones(), 1);
                for _ in 0..15 {
                    lands = spread(&mut r, lands, often);
                    assert_ne!(lands, 0);
                }
                n += lands.count_ones();
            }
            n
        };
        assert!(held(FLIES_OVER) > 2 * held(1.0));
    }
}
