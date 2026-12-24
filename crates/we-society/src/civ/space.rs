//! s04b C.3.4 space branch: the target provider. The cosmos crate is not a dependency of this crate
//! (request: a TargetProvider over we-cosmos sibling planets and the star map), so the default provider
//! is a \[NEW\] synthetic neighbourhood drawn from the planet seed: a few bodies in the home system and a
//! dozen nearby systems, each with a habitable window and an ocean flag.

use std::fmt::Debug;

use super::chronicle::SpaceTarget;
use super::CivWorld;
use crate::{stream, DOM_SPACE};

/// Why a target provider could not list the targets of a world.
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
#[error("space targets: {0}")]
pub struct TargetError(pub String);

/// The colonisation targets of a world (fetched once per Civ, C.3.4 "targets() is fetched once").
pub trait TargetProvider: Send + Sync + Debug {
    fn targets(&self, world: &CivWorld) -> Result<Vec<SpaceTarget>, TargetError>;
}

/// \[NEW\] Synthetic targets. Counts and distances are invented \[unverified\]: 1-3 same-system bodies at
/// 1e-5..5e-4 ly (0.6-30 AU), 4-15 systems at 4-60 ly (stellar density near the Sun is ~0.004 ly^-3:
/// ~12 systems within 9 ly, Henry T. et al. 2018 AJ 155:265 \[unverified\]; we keep only the suitable few).
/// Windows: born = minds_from - u x 2 Gyr, dies = minds_from + 0.2..5.2 Gyr; 5% host natives.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SyntheticTargets;

/// Same-system bodies, at most.
pub const SAME_MAX: u64 = 3;
/// Other systems, at most.
pub const SYSTEMS_MAX: u64 = 15;
/// Share of targets with minds of their own. [unverified]
pub const NATIVES_P: f64 = 0.05;

impl TargetProvider for SyntheticTargets {
    fn targets(&self, w: &CivWorld) -> Result<Vec<SpaceTarget>, TargetError> {
        let st = stream(w.seed, DOM_SPACE).sub(w.planet);
        let base = w.minds_from.unwrap_or(0.0);
        let n_same = 1 + st.u64("same") % SAME_MAX;
        let n_far = 4 + st.u64("far") % (SYSTEMS_MAX - 3);
        let mut out = Vec::with_capacity((n_same + n_far) as usize);
        for i in 0..(n_same + n_far) {
            let s = st.sub(("t", i));
            let same = i < n_same;
            let ly = if same { 1e-5 * we_core::math::powf(50.0, s.unit("d")) } else { 4.0 + 56.0 * s.unit("d") * s.unit("d2").sqrt() };
            let born = base - 2.0e9 * s.unit("born");
            let dies = base + 0.2e9 + 5.0e9 * s.unit("life");
            let o = s.unit("ocean");
            let ocean = if o < 0.3 { None } else { Some(o < 0.65) };
            out.push(SpaceTarget {
                key: s.u64("key") | 1,
                system: if same { w.planet } else { s.u64("sys") },
                ly,
                same,
                born,
                dies,
                ocean,
                natives: s.unit("minds") < NATIVES_P,
            });
        }
        // Nearest first: the launch pool takes the first fitting ones.
        out.sort_by(|a, b| a.ly.total_cmp(&b.ly).then(a.key.cmp(&b.key)));
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::civ::{Civ, CivMode};

    fn world() -> CivWorld {
        crate::civ::tests::earth(Some(1_000_000.0))
    }

    #[test]
    fn synthetic_targets_are_deterministic_and_sane() {
        let w = world();
        let a = SyntheticTargets.targets(&w).unwrap();
        assert_eq!(a, SyntheticTargets.targets(&w).unwrap());
        assert!(a.len() >= 5 && a.len() as u64 <= SAME_MAX + SYSTEMS_MAX);
        assert!(a.iter().any(|t| t.same) && a.iter().any(|t| !t.same));
        assert!(a.windows(2).all(|p| p[0].ly <= p[1].ly));
        assert!(a.iter().all(|t| t.ly > 0.0 && t.born < t.dies && (t.same == (t.system == w.planet))));
        let mut keys: Vec<u64> = a.iter().map(|t| t.key).collect();
        keys.sort_unstable();
        keys.dedup();
        assert_eq!(keys.len(), a.len());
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
            let prof = w.profile(0);
            let base = Civ::new(CivMode::Chronicle { gifts: vec![], doom: false, targets: vec![] }, w.clone()).chronicle(0).unwrap();
            let mut h = base.legacy();
            h.last = tree::closure(tree::reach_mask(prof.tags, prof.ban));
            h.ever = h.last;
            h.carry = true;
            h.pop = 0.9;
            h.stab = 0.9;
            h.stores = (1.0, 1.0, 1.0);
            let inp = SimInput { stream: stream(seed, crate::DOM_CIV).sub((w.planet, 1u32)), profile: &prof, span: 2.0e6, heritage: Some(&h), gifts: &[], targets: &t, start: 3.0e6, doom: false };
            let ch = simulate(&inp);
            assert_eq!(ch, simulate(&inp), "deterministic");
            for col in &ch.colonies {
                let tg = t.iter().find(|x| x.key == col.to).expect("a colony goes to a provided target");
                assert_eq!(tg.system, col.system);
                assert!(col.start <= col.limit + 1e-6 && tg.born <= 3.0e6 + col.start);
            }
            total += ch.colonies.len();
            // Without targets the space branch never runs.
            let none = simulate(&SimInput { targets: &[], ..SimInput { stream: inp.stream, profile: &prof, span: 2.0e6, heritage: Some(&h), gifts: &[], targets: &t, start: 3.0e6, doom: false } });
            assert!(none.colonies.is_empty());
        }
        assert!(total > 0, "a spacefaring civilisation founds colonies somewhere in eight worlds");
    }
}
