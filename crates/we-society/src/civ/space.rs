//! s04b C.3.4 space branch: the port the colonisation targets come through. The cosmos crate is not a
//! dependency of this crate, so the provider lives above both: we-world implements it over the
//! we-cosmos address tree (sibling planets and neighbouring stars). There is no default provider:
//! a chronicle with the space branch on and no provider is an error, never an invented sky.

use std::fmt::Debug;
use std::sync::Arc;

use super::chronicle::SpaceTarget;
use super::CivWorld;

/// Why a target provider could not list the targets of a world.
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
#[error("space targets: {0}")]
pub struct TargetError(pub String);

/// The colonisation targets of a world (C.3.4). `SocietyEngine` fetches them once per world and caches
/// them, so every `Civ` of one world (with other gifts, say) shares the same list: `targets` must
/// depend on the world alone.
pub trait TargetProvider: Send + Sync + Debug {
    /// Every candidate planet, nearest first.
    fn targets(&self, world: &CivWorld) -> Result<Vec<SpaceTarget>, TargetError>;
    /// Does the target have minds of its own in an absolute year. Asked at the arrival year.
    fn minds(&self, world: &CivWorld, target: &SpaceTarget, abs_year: f64) -> bool;
}

/// The space branch of one civilisation: its targets and who answers for their minds.
#[derive(Clone, Debug)]
pub struct SpaceBranch {
    pub targets: Arc<Vec<SpaceTarget>>,
    pub provider: Arc<dyn TargetProvider>,
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::civ::ages::Ages;
    use crate::civ::tests::civ_of;
    use crate::civ::CivMode;
    use crate::geo::fixtures::even_land;
    use crate::{stream, DOM_CIV};

    /// A made-up neighbourhood for the tests of this crate: 1-3 bodies of the home system and 4-15
    /// systems at 4-60 ly; every twentieth target has minds of its own.
    #[derive(Clone, Copy, Debug, Default)]
    pub(crate) struct SyntheticTargets;

    impl TargetProvider for SyntheticTargets {
        fn targets(&self, w: &CivWorld) -> Result<Vec<SpaceTarget>, TargetError> {
            let st = stream(w.seed, DOM_CIV).sub(("synthetic-targets", w.planet));
            let base = w.minds_from.unwrap_or(0.0);
            let n_same = 1 + st.u64("same") % 3;
            let n_far = 4 + st.u64("far") % 12;
            let mut out = Vec::new();
            for i in 0..(n_same + n_far) {
                let s = st.sub(("t", i));
                let same = i < n_same;
                let ly = if same {
                    1e-5 * we_core::math::powf(50.0, s.unit("d"))
                } else {
                    4.0 + 56.0 * s.unit("d") * s.unit("d2").sqrt()
                };
                let o = s.unit("ocean");
                let n = i as i64;
                out.push(SpaceTarget {
                    key: s.u64("key") | 1,
                    path: if same {
                        [0, 0, 0, 0, n + 1]
                    } else {
                        [0, 0, 0, n, 0]
                    },
                    system: if same { 0 } else { i },
                    ly,
                    same,
                    born: base - 2.0e9 * s.unit("born"),
                    dies: base + 0.2e9 + 5.0e9 * s.unit("life"),
                    minds_from: None,
                    ocean: if o < 0.3 { None } else { Some(o < 0.65) },
                });
            }
            out.sort_by(|a, b| a.ly.total_cmp(&b.ly).then(a.key.cmp(&b.key)));
            Ok(out)
        }
        fn minds(&self, _: &CivWorld, t: &SpaceTarget, _: f64) -> bool {
            t.key % 40 == 1
        }
    }

    fn world() -> CivWorld {
        crate::civ::tests::earth(Some(1_000_000.0))
    }

    #[test]
    fn colonies_go_only_to_targets() {
        use crate::civ::chronicle::{simulate, SimInput};
        use crate::civ::tree;
        // A civilisation that already knows everything it can (a spacefaring heritage) launches.
        let mut total = 0usize;
        for seed in 0..8u64 {
            let mut w = world();
            w.seed = seed;
            let t = SyntheticTargets.targets(&w).unwrap();
            let prof = w.profile();
            let base = civ_of(
                CivMode::Chronicle {
                    gifts: vec![],
                    doom: false,
                    space: None,
                },
                w.clone(),
            )
            .chronicle(0)
            .unwrap();
            let mut h = base.legacy();
            h.last = tree::closure(tree::reach_mask(prof.tags, prof.ban));
            h.ever = h.last;
            h.carry = true;
            h.pop = 0.9;
            h.stab = 0.9;
            h.stores = (1.0, 1.0, 1.0);
            let start = 3.0e6;
            let run = |targets: &[SpaceTarget], minds: &dyn Fn(&SpaceTarget, f64) -> bool| {
                simulate(&SimInput {
                    stream: stream(seed, DOM_CIV).sub((w.planet, 1u32)),
                    profile: &prof,
                    span: 2.0e6,
                    heritage: Some(&h),
                    gifts: &[],
                    targets,
                    minds,
                    start,
                    doom: false,
                    land: &even_land(),
                    ages: &Ages::default(),
                })
            };
            let asked = std::cell::RefCell::new(Vec::new());
            let ask = |x: &SpaceTarget, y: f64| {
                asked.borrow_mut().push((x.key, y));
                SyntheticTargets.minds(&w, x, y)
            };
            let ch = run(&t, &ask);
            assert_eq!(
                ch,
                run(&t, &|x, y| SyntheticTargets.minds(&w, x, y)),
                "deterministic"
            );
            for col in &ch.colonies {
                let tg = t
                    .iter()
                    .find(|x| x.key == col.to)
                    .expect("a colony goes to a provided target");
                assert_eq!(tg.system, col.system);
                assert!(col.start <= col.limit + 1e-6 && tg.born <= start + col.start);
                // The minds of a target are asked for the year of the arrival (C.3.4).
                assert!(
                    asked.borrow().contains(&(col.to, start + col.start)),
                    "{col:?}"
                );
            }
            total += ch.colonies.len();
            // A sky full of natives: every arrival is an encounter.
            let full = run(&t, &|_, _| true);
            assert!(
                full.colonies.iter().all(|c| c.natives)
                    && full.encounters as usize >= full.colonies.len()
            );
            assert_eq!(run(&t, &|_, _| false).encounters, 0);
            // Without targets the space branch never runs.
            assert!(run(&[], &|_, _| false).colonies.is_empty());
        }
        assert!(
            total > 0,
            "a spacefaring civilisation founds colonies somewhere in eight worlds"
        );
    }
}
