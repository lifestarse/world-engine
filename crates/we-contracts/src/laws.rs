//! The place where physical laws read their numbers \[NEW\].
//!
//! Every coefficient and threshold that is not a property of a material stands in one table,
//! [`Num::ordinary`], with its range, unit, source and mark. The range in which a fit was measured and the
//! geometry of a test or of a section are no numbers of a world: they stand beside the formula. A world may carry a [`LawSet`] that names other values; this build reads
//! only the ordinary set, so every entry of a set is refused with a reason ([`LawSet::refusals`]). A law
//! takes its numbers through [`Laws`]: a missing material property is a named gap, never a default.
//!
//! Not in the prelude: import `we_contracts::laws` by name.

use crate::keys::{MaterialKey, PropKey};
use crate::space::Materials;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

scale!(
    /// How well the source of a number was checked.
    LawMark {
        /// Two readers saw the value in the source.
        ReadTwice => "read_twice",
        /// Calculated from values that two readers saw; not printed in the source.
        Derived => "derived",
        /// One reader, a textbook value from memory, or a modelling choice of this engine.
        Unverified => "unverified",
    });

scale!(
    /// The numbers of the laws. PD = platform depth in mm, EPA = angle of the rim in degrees, m = mass of
    /// the flake in g.
    Num {
        /// Mass of one hand as a share of body mass; the striking mass is the tool plus the hand.
        HandShare => "hand_share",
        /// Flake mass: cbrt(m) = m0 + depth * PD + rim * EPA + both * PD * EPA.
        FlakeM0 => "flake_m0",
        FlakeMDepth => "flake_m_depth",
        FlakeMRim => "flake_m_rim",
        FlakeMBoth => "flake_m_both",
        /// Flake length in mm: exp(k) * PD^depth * EPA^rim.
        FlakeLenK => "flake_len_k",
        FlakeLenDepth => "flake_len_depth",
        FlakeLenRim => "flake_len_rim",
        /// Flake width in mm, same form.
        FlakeWidK => "flake_wid_k",
        FlakeWidDepth => "flake_wid_depth",
        FlakeWidRim => "flake_wid_rim",
        /// Flake thickness in mm, same form.
        FlakeThickK => "flake_thick_k",
        FlakeThickDepth => "flake_thick_depth",
        FlakeThickRim => "flake_thick_rim",
        /// Force that detaches a glass flake, N: k * m^p.
        FlakeForceK => "flake_force_k",
        FlakeForceP => "flake_force_p",
        /// Crack opening: the energy of a detachment is its force times this length.
        CrackOpenM => "crack_open_m",
        /// Energy above the need of the detachment at which the platform is crushed.
        CrushExcessJ => "crush_excess_j",
        /// Density of the glass on which the flake mass was measured.
        GlassRho => "glass_rho",
        /// From this share of the core on, a piece is no flake: the core comes apart.
        FlakeCoreShare => "flake_core_share",
        /// A clean flake is at least this many grains thick; a thinner one crumbles.
        GrainsPerPiece => "grains_per_piece",
        /// Point-load splitting: tensile stress = this * F / D^2.
        PointLoad => "point_load",
        /// Poisson ratio of stone, for the stiffness of a contact.
        PoissonStone => "poisson_stone",
        /// Tip width of a fresh edge as a share of the grain size.
        TipPerGrain => "tip_per_grain",
        /// Edge angle of a fresh flake.
        FreshEdgeDeg => "fresh_edge_deg",
        /// Friction on the faces of a blade in wood.
        FaceFriction => "face_friction",
    });

/// One number of a law: value, known range (lo = hi = value where none is known), unit, mark, source.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct LawNumber {
    pub value: f64,
    pub lo: f64,
    pub hi: f64,
    pub unit: &'static str,
    pub mark: LawMark,
    pub src: &'static str,
}

/// A number with a known range.
const fn within(value: f64, lo: f64, hi: f64, unit: &'static str, mark: LawMark, src: &'static str) -> LawNumber {
    LawNumber { value, lo, hi, unit, mark, src }
}

/// A number whose range is not known.
const fn only(value: f64, unit: &'static str, mark: LawMark, src: &'static str) -> LawNumber {
    within(value, value, value, unit, mark, src)
}

/// Fit of the 150 controlled glass flakes; every size of a flake comes from it.
const GLASS_FLAKES: &str = "own least squares on 150 glass flakes, Lin et al. 2022, PLoS ONE 17(1) e0262920, S1 File; EPA 55 to 85 deg, PD 1.5 to 16 mm, angle of blow 20 deg";
const GLASS_FORCE: &str = "own log-log fit to the 35 points of Li et al. 2022, J. Archaeol. Method Theory, Fig. 5 (0.8 to 51 g); range over the other glass fits: 323 m^0.632 on the Levallois cores of Lin et al. 2025, 424 m^0.562 = the law of Dibble and Rezek 2009 as coded there (Zenodo 14776263), 519 m^0.504 to 705 m^0.417 on the hemispheres of Bustos-Perez and McPherron 2026";

impl Num {
    /// The value of an ordinary world.
    pub fn ordinary(self) -> LawNumber {
        use LawMark::{Derived, ReadTwice, Unverified};
        match self {
            Num::HandShare => within(0.0057, 0.0050, 0.0065, "1", Derived, "between women 0.50 % and men 0.65 % of body mass, Plagenhoef, Evans, Abdelnour, Anatomical Data for Analyzing Human Motion; convention hammer + hand of Nonaka, Bril, Rein 2010"),
            Num::FlakeM0 => only(-0.9555, "g^(1/3)", Derived, GLASS_FLAKES),
            Num::FlakeMDepth => only(-0.0326, "g^(1/3)/mm", Derived, GLASS_FLAKES),
            Num::FlakeMRim => only(0.01973, "g^(1/3)/deg", Derived, GLASS_FLAKES),
            Num::FlakeMBoth => only(0.00423, "g^(1/3)/(mm deg)", Derived, GLASS_FLAKES),
            Num::FlakeLenK => only(-11.142, "ln mm", Derived, GLASS_FLAKES),
            Num::FlakeLenDepth => only(0.874, "1", Derived, GLASS_FLAKES),
            Num::FlakeLenRim => only(3.233, "1", Derived, GLASS_FLAKES),
            Num::FlakeWidK => only(-1.463, "ln mm", Derived, GLASS_FLAKES),
            Num::FlakeWidDepth => only(0.623, "1", Derived, GLASS_FLAKES),
            Num::FlakeWidRim => only(0.830, "1", Derived, GLASS_FLAKES),
            Num::FlakeThickK => only(-0.820, "ln mm", Derived, GLASS_FLAKES),
            Num::FlakeThickDepth => only(0.922, "1", Derived, GLASS_FLAKES),
            Num::FlakeThickRim => only(0.067, "1", Derived, GLASS_FLAKES),
            Num::FlakeForceK => within(472.0, 323.0, 705.0, "N at 1 g", Derived, GLASS_FORCE),
            Num::FlakeForceP => within(0.526, 0.417, 0.632, "1", Derived, GLASS_FORCE),
            Num::CrackOpenM => within(0.00076, 0.00076, 0.0013, "m", Unverified, "4.4 J of experts on flint (Nonaka, Bril, Rein 2010, Table 7) / (1.73 * 472 * 41^0.526 N); the 41 g of that flake stand only in the plan of this work; upper end without the flint multiplier 1.73"),
            Num::CrushExcessJ => within(6.7, 3.6, 6.7, "J", Unverified, "Nonaka, Bril, Rein 2010: odds of platform crushing x1.24 per J, 19 % of expert flakes at 4.4 J and 61 % of novice flakes at 10.1 J, so even odds lie 3.6 to 6.7 J above 4.4 J; the odds had one reader"),
            Num::GlassRho => only(2500.0, "kg/m3", Unverified, "textbook value of soda-lime glass, not read"),
            Num::FlakeCoreShare => only(0.5, "1", Unverified, "[NEW] choice of this engine: a piece of half the core or more is a split, not a flake"),
            Num::GrainsPerPiece => only(30.0, "1", Unverified, "[NEW] choice of this engine: a crack runs smoothly only through a piece much thicker than a grain"),
            Num::PointLoad => within(0.9, 0.89, 1.78, "1", ReadTwice, "Zhang et al. 2026, Particuology 118, Eq (2), quoting Hiramatsu and Oka 1966; range from Pejchal et al. 2017, J Mech Phys Solids 99, Eq (1)"),
            Num::PoissonStone => within(0.2, 0.11, 0.25, "1", Derived, "rounded middle of flint 0.11 to 0.14 (Aliyu et al. 2019, Table 2) and of the means of basalt, granite, quartzite, limestone and sandstone 0.15 to 0.25 (Amadei, CVEN 5768 Notes 5, Table 2)"),
            Num::TipPerGrain => only(0.5, "1", Unverified, "[NEW] choice of this engine; no measured edge radius of a fresh flint flake was found"),
            Num::FreshEdgeDeg => only(33.0, "deg", ReadTwice, "mean edge angle of 50 chert flakes, Key, Fisch, Eren 2018, Early stage blunting, Table 2"),
            Num::FaceFriction => within(0.3, 0.2, 0.4, "1", ReadTwice, "wood on stone, clean and dry, static, Engineering Toolbox, Friction coefficients"),
        }
    }
}

/// The numbers of a world that differ from the ordinary ones. Empty = an ordinary world (no bytes).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LawSet {
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub numbers: BTreeMap<Num, f64>,
}

impl LawSet {
    pub fn is_ordinary(&self) -> bool {
        self.numbers.is_empty()
    }
    /// Why this build cannot run a world with this set, one line per entry; empty = it can.
    pub fn refusals(&self) -> Vec<String> {
        self.numbers.keys().map(|n| format!("numbers.{n}: not read by this build yet")).collect()
    }
}

/// A named gap: `material.property` for a number that the table does not have, `law.reason` where a law does not
/// hold.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("no number for {0}")]
pub struct Missing(pub String);

/// One gap as a list of gaps, so that a law which collects several can pass on a single one.
impl From<Missing> for Vec<String> {
    fn from(m: Missing) -> Vec<String> {
        vec![m.0]
    }
}

/// What a law reads: the numbers of the world and the material table.
#[derive(Copy, Clone)]
pub struct Laws<'a> {
    pub set: &'a LawSet,
    pub mats: &'a dyn Materials,
}

impl<'a> Laws<'a> {
    pub fn new(set: &'a LawSet, mats: &'a dyn Materials) -> Laws<'a> {
        Laws { set, mats }
    }
    /// The value of the set, else the ordinary one.
    pub fn num(&self, n: Num) -> f64 {
        self.set.numbers.get(&n).copied().unwrap_or_else(|| n.ordinary().value)
    }
    /// A material property: the middle of its range. An empty cell, an absent row and a malformed key are
    /// all `Missing`.
    pub fn prop(&self, mat: &MaterialKey, key: &str) -> Result<f64, Missing> {
        let missing = || Missing(format!("{mat}.{key}"));
        let prop = PropKey::new(key).map_err(|_| missing())?;
        let (lo, hi) = self.mats.prop(mat, &prop).bounds().ok_or_else(missing)?;
        Ok((lo + hi) / 2.0)
    }
    /// Whether the row has a cell for this property at all, be it a number or a gap: a gap has its reason as source.
    pub fn lists(&self, mat: &MaterialKey, key: &str) -> bool {
        PropKey::new(key).is_ok_and(|k| !self.mats.prop(mat, &k).is_none() || !self.mats.source(mat, &k).is_empty())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scales::SourceMark;
    use crate::space::{MaterialCell, MaterialTable, PropValue};
    use we_core::math::{exp, ln, powf};

    #[test]
    fn every_number_has_a_range_a_unit_and_a_source() {
        for &n in Num::ALL {
            let x = n.ordinary();
            assert!(x.lo.is_finite() && x.hi.is_finite() && x.lo <= x.value && x.value <= x.hi, "{n}: {x:?}");
            assert!(!x.unit.trim().is_empty() && !x.src.trim().is_empty(), "{n}: {x:?}");
        }
    }

    /// The table against other numbers of the same sources: a coefficient of the wrong size or sign fails here. The
    /// scatter of the flakes is wide, so the exact values are held by the hand values in `we_environ::contact::flake`.
    #[test]
    fn flake_numbers_agree_with_the_group_means_of_the_source() {
        let v = |n: Num| n.ordinary().value;
        // EPA; mean PD, L, W, T of the group; intercept and slope of cbrt(m) on PD at that EPA.
        for (epa, pd, l, w, t, m0, slope) in [(55.0, 9.14, 41.0, 30.1, 4.71, 0.194, 0.200), (65.0, 8.14, 71.7, 22.3, 3.89, 0.399, 0.222), (75.0, 5.47, 74.1, 26.0, 3.04, 0.363, 0.320)] {
            let cbrt_m = v(Num::FlakeM0) + v(Num::FlakeMDepth) * pd + v(Num::FlakeMRim) * epa + v(Num::FlakeMBoth) * pd * epa;
            assert!((cbrt_m - (m0 + slope * pd)).abs() < 0.249, "mass at {epa}: {cbrt_m}");
            for (k, d, r, mean) in [(Num::FlakeLenK, Num::FlakeLenDepth, Num::FlakeLenRim, l), (Num::FlakeWidK, Num::FlakeWidDepth, Num::FlakeWidRim, w), (Num::FlakeThickK, Num::FlakeThickDepth, Num::FlakeThickRim, t)] {
                let mm = exp(v(k)) * powf(pd, v(d)) * powf(epa, v(r));
                assert!(ln(mm / mean).abs() < 0.32, "{k} at {epa}: {mm} against {mean}");
            }
        }
        for (g, n) in [(10.0, 1548.0), (50.0, 3824.0)] {
            let f = v(Num::FlakeForceK) * powf(g, v(Num::FlakeForceP));
            assert!((f / n - 1.0).abs() < 0.084, "{g} g: {f} N against {n} N");
        }
    }

    /// k and p of the glass fits that the source names; the shipped fit lies among them.
    #[test]
    fn the_range_of_the_flake_force_spans_the_fits_it_names() {
        let (k, p) = (Num::FlakeForceK.ordinary(), Num::FlakeForceP.ordinary());
        for (fit_k, fit_p) in [(323.0, 0.632), (424.0, 0.562), (519.0, 0.504), (705.0, 0.417)] {
            assert!(k.lo <= fit_k && fit_k <= k.hi && p.lo <= fit_p && fit_p <= p.hi, "{fit_k} m^{fit_p}");
            assert!(k.src.contains(&format!("{fit_k} m^{fit_p}")), "{fit_k} m^{fit_p}: {}", k.src);
        }
    }

    #[test]
    fn the_ordinary_set_has_no_bytes_and_any_entry_is_refused() {
        let ordinary = LawSet::default();
        assert!(ordinary.is_ordinary() && ordinary.refusals().is_empty());
        assert_eq!(serde_json::to_string(&ordinary).unwrap(), "{}");
        assert_eq!(serde_json::from_str::<LawSet>("{}").unwrap(), ordinary);
        for &n in Num::ALL {
            // The ordinary value itself is an entry too: nothing is accepted by looking equal.
            let set = LawSet { numbers: [(n, n.ordinary().value)].into_iter().collect() };
            assert!(!set.is_ordinary());
            assert_eq!(set.refusals(), vec![format!("numbers.{}: not read by this build yet", n.key())]);
            assert_eq!(serde_json::from_str::<LawSet>(&serde_json::to_string(&set).unwrap()).unwrap(), set);
        }
    }

    #[test]
    fn unknown_keys_do_not_parse() {
        assert!(serde_json::from_str::<LawSet>(r#"{"numbers":{"point_load":1.2}}"#).is_ok());
        assert!(serde_json::from_str::<LawSet>(r#"{"numbers":{"magic":1.2}}"#).is_err());
        assert!(serde_json::from_str::<LawSet>(r#"{"terms":{}}"#).is_err());
    }

    #[test]
    fn a_law_reads_the_set_first_and_a_gap_is_never_a_number() {
        let flint = MaterialKey::new("flint").unwrap();
        let mut t = MaterialTable::default();
        let row = t.0.entry(flint.clone()).or_default();
        row.insert(PropKey::new("rho").unwrap(), MaterialCell { v: PropValue::Range(2400.0, 2700.0), marks: vec![SourceMark::Primary], src: "x".into() });
        row.insert(PropKey::new("grain_m").unwrap(), MaterialCell { v: PropValue::None, marks: vec![], src: "no number: x".into() });

        let ordinary = LawSet::default();
        let laws = Laws::new(&ordinary, &t);
        assert_eq!(laws.num(Num::PointLoad), 0.9);
        assert_eq!(laws.prop(&flint, "rho"), Ok(2550.0));
        assert_eq!(laws.prop(&flint, "grain_m"), Err(Missing("flint.grain_m".into())), "empty cell");
        assert_eq!(laws.prop(&flint, "hard_pa"), Err(Missing("flint.hard_pa".into())), "absent cell");
        assert_eq!(laws.prop(&flint, "Bad Key"), Err(Missing("flint.Bad Key".into())), "malformed key");
        assert!(laws.lists(&flint, "rho") && laws.lists(&flint, "grain_m"), "a gap with its reason is a cell too");
        assert!(!laws.lists(&flint, "hard_pa") && !laws.lists(&flint, "Bad Key"));
        let chalk = MaterialKey::new("chalk").unwrap();
        let gap = laws.prop(&chalk, "rho").unwrap_err();
        assert_eq!(gap.to_string(), "no number for chalk.rho", "absent row");

        let other = LawSet { numbers: [(Num::PointLoad, 1.2)].into_iter().collect() };
        let laws = Laws::new(&other, &t);
        assert_eq!(laws.num(Num::PointLoad), 1.2);
        assert_eq!(laws.num(Num::GlassRho), 2500.0);
    }
}
