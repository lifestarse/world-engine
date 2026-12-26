//! Laws 2a to 2c of the contact: what piece a blow takes off at a rim, and what that costs \[NEW\].
//!
//! The size of a flake follows from the depth of the blow behind the rim (PD) and the angle of the rim
//! (EPA), not from the strength of the blow: more energy never gives a bigger piece. The stone changes the
//! force only, not the shape (Dogandzic et al. 2020, read in Li et al. 2022). All coefficients come through
//! [`Laws`]; the ranges in which the flakes were measured stand here, beside the fits. Outside them the answer
//! is a named gap, and so is the force on a wet stone. Every number that is missing is named, not only the first.
//!
//! What is weak here:
//! - The tables of Dibble and Rezek 2009 could not be opened (named gap). The fits are our own, derived from
//!   the open data of 150 glass flakes (Lin et al. 2022) and from the points of a figure (Li et al. 2022).
//!   A single flake scatters around them: sd of ln 0.39 for mass, 0.27 for length.
//! - The forces measured for one mass of flake differ by 1.5 to 3 times between the works.
//! - Mass, length, width and thickness are four separate fits. For a blow under about 3 mm at a steep rim
//!   they disagree: the mass is up to twice what a box of those sizes holds.

use super::edge::strength;
use super::{known, name, Gaps};
use we_contracts::laws::{Laws, Missing, Num};
use we_contracts::matter::{Edge, Form, Thing};
use we_core::math;

/// Angles of the rim in the 150 flakes, degrees; their angle of blow is 20 degrees in every row.
const RIM_DEG: std::ops::RangeInclusive<f64> = 55.0..=85.0;
/// Depths of the blow behind the rim in the same flakes, mm.
const DEPTH_MM: std::ops::RangeInclusive<f64> = 1.5..=16.0;
/// Masses of the glass flakes with a measured force, g: from 0.2 (Bustos-Perez and McPherron 2026) over
/// 0.8 to 51 (Li et al. 2022) to 67 (Lin et al. 2025).
const FORCE_G: std::ops::RangeInclusive<f64> = 0.2..=67.0;

/// A piece at the rim and what it takes to detach it.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct FlakeNeed {
    /// Mass of the piece; always less than half of the core.
    pub kg: f64,
    /// Never larger than the core in any extent.
    pub form: Form,
    pub need_n: f64,
    pub need_j: f64,
    /// The piece is only a few grains thick: it crumbles and there is no clean flake.
    pub coarse: bool,
}

/// The piece that a blow `depth_m` behind a rim of `rim_deg` takes off `core`. `Ok(None)` = the piece would
/// be half of the core or more: this law does not hold there, splitting decides. The rim runs along the longest
/// extent of the core, so a blow as deep as the middle one lands beside the struck face \[NEW\].
pub fn flake(core: &Thing, rim_deg: f64, depth_m: f64, laws: &Laws) -> Result<Option<FlakeNeed>, Gaps> {
    let depth_mm = depth_m * 1000.0;
    let mut gaps = Gaps::new();
    if !RIM_DEG.contains(&rim_deg) {
        name(&mut gaps, "flake.rim_range");
    }
    if !DEPTH_MM.contains(&depth_mm) {
        name(&mut gaps, "flake.depth_range");
    }
    if depth_m >= core.matter.form.w_m {
        name(&mut gaps, "flake.depth_beyond_core");
    }
    let holds = gaps.is_empty();
    let mat = &core.matter.mat;
    let rho = known(laws.prop(mat, "rho_solid"), &mut gaps);
    let force = known(strength(core, laws, "flake_force"), &mut gaps);
    let grain_m = known(laws.prop(mat, "grain_m"), &mut gaps);
    let (Some(rho), true) = (rho, holds) else {
        return Err(gaps);
    };
    let size_m = |k: Num, depth: Num, rim: Num| math::exp(laws.num(k)) * math::powf(depth_mm, laws.num(depth)) * math::powf(rim_deg, laws.num(rim)) / 1000.0;
    let free = Form::sorted(
        size_m(Num::FlakeLenK, Num::FlakeLenDepth, Num::FlakeLenRim),
        size_m(Num::FlakeWidK, Num::FlakeWidDepth, Num::FlakeWidRim),
        size_m(Num::FlakeThickK, Num::FlakeThickDepth, Num::FlakeThickRim),
        false,
    );
    let whole = core.matter.form;
    let form = Form { l_m: free.l_m.min(whole.l_m), w_m: free.w_m.min(whole.w_m), t_m: free.t_m.min(whole.t_m), round: false };
    let kept = (form.l_m / free.l_m) * (form.w_m / free.w_m) * (form.t_m / free.t_m);

    let cbrt_g = laws.num(Num::FlakeM0) + laws.num(Num::FlakeMDepth) * depth_mm + laws.num(Num::FlakeMRim) * rim_deg + laws.num(Num::FlakeMBoth) * depth_mm * rim_deg;
    // Mass of the same piece in glass, g: the force was measured against it.
    let glass_g = math::powi(cbrt_g, 3) * kept;
    let kg = glass_g / 1000.0 * rho / laws.num(Num::GlassRho);
    if kg >= laws.num(Num::FlakeCoreShare) * core.kg {
        return Ok(None);
    }
    if !FORCE_G.contains(&glass_g) {
        name(&mut gaps, "flake.force_range");
    }
    let (Some(force), Some(grain_m), true) = (force, grain_m, gaps.is_empty()) else {
        return Err(gaps);
    };
    let need_n = laws.num(Num::FlakeForceK) * math::powf(glass_g, laws.num(Num::FlakeForceP)) * force;
    let coarse = form.t_m < laws.num(Num::GrainsPerPiece) * grain_m;
    Ok(Some(FlakeNeed { kg, form, need_n, need_j: need_n * laws.num(Num::CrackOpenM), coarse }))
}

/// The edge of a piece that just came off `core`; `len_m` = length of the piece. The angle is the measured
/// mean of chert flakes. The tip of half a grain is our choice \[unverified\]: no measured radius of a fresh
/// edge was found.
pub fn fresh_edge(core: &Thing, len_m: f64, laws: &Laws) -> Result<Edge, Missing> {
    let tip_m = laws.num(Num::TipPerGrain) * laws.prop(&core.matter.mat, "grain_m")?;
    Ok(Edge { tip_m, angle_deg: laws.num(Num::FreshEdgeDeg), len_m })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::materials;
    use we_contracts::keys::{MaterialKey, PropKey};
    use we_contracts::laws::LawSet;
    use we_contracts::matter::Matter;
    use we_contracts::space::{MaterialTable, PropValue};
    use we_contracts::validate::Record;

    fn stone(mat: &str, kg: f64, l_m: f64, w_m: f64, t_m: f64) -> Thing {
        Thing { kg, water_kg_per_kg: 0.0, matter: Matter { mat: MaterialKey::new(mat).unwrap(), form: Form { l_m, w_m, t_m, round: false }, edge: None, rim_deg: Some(75.0) } }
    }

    /// Larger than every flake of the law.
    fn big(mat: &str) -> Thing {
        stone(mat, 50.0, 0.5, 0.4, 0.3)
    }

    fn strike_in(table: &MaterialTable, core: &Thing, rim_deg: f64, depth_mm: f64) -> Result<Option<FlakeNeed>, Gaps> {
        flake(core, rim_deg, depth_mm / 1000.0, &Laws::new(&LawSet::default(), table))
    }

    fn strike(core: &Thing, rim_deg: f64, depth_mm: f64) -> Result<Option<FlakeNeed>, Gaps> {
        strike_in(materials::table(), core, rim_deg, depth_mm)
    }

    fn piece(core: &Thing, rim_deg: f64, depth_mm: f64) -> FlakeNeed {
        strike(core, rim_deg, depth_mm).unwrap().unwrap()
    }

    /// Mass of a flint piece if it were glass, g.
    fn glass_g(f: &FlakeNeed) -> f64 {
        f.kg * 1000.0 * 2500.0 / materials::mid(materials::table(), "flint", "rho_solid").unwrap()
    }

    fn near(got: f64, want: f64) {
        assert!((got / want - 1.0).abs() < 0.025, "{got} against {want}");
    }

    /// The embedded table with another value in one cell of flint.
    fn flint_with(key: &str, v: PropValue) -> MaterialTable {
        let mut t = materials::table().clone();
        t.0.get_mut(&MaterialKey::new("flint").unwrap()).unwrap().get_mut(&PropKey::new(key).unwrap()).unwrap().v = v;
        t
    }

    #[test]
    fn flakes_have_the_sizes_and_needs_calculated_by_hand() {
        // EPA, PD; mass as glass g, L, W, T mm, force N, energy J.
        for (rim, pd, g, l, w, t, n, j) in [(75.0, 6.0, 11.1, 80.0, 25.0, 3.1, 2900.0, 2.20), (65.0, 13.0, 42.1, 99.0, 37.0, 6.2, 5840.0, 4.44)] {
            let f = piece(&big("flint"), rim, pd);
            near(glass_g(&f), g);
            near(f.form.l_m * 1000.0, l);
            near(f.form.w_m * 1000.0, w);
            near(f.form.t_m * 1000.0, t);
            near(f.need_n, n);
            near(f.need_j, j);
        }
        near(glass_g(&piece(&big("flint"), 55.0, 6.0)), 2.4);
    }

    #[test]
    fn a_deeper_blow_or_a_steeper_rim_gives_more_and_costs_more() {
        let core = big("flint");
        let grows = |a: FlakeNeed, b: FlakeNeed| assert!(b.kg > a.kg && b.form.l_m > a.form.l_m && b.need_n > a.need_n, "{a:?} then {b:?}");
        for rim in [55.0, 60.0, 65.0, 70.0, 75.0, 80.0] {
            for pd in [3.0, 4.0, 5.0, 6.0, 7.0, 8.0] {
                let here = piece(&core, rim, pd);
                grows(here, piece(&core, rim, pd + 1.0));
                grows(here, piece(&core, rim + 5.0, pd));
            }
        }
    }

    /// Three rows of the open table (Lin et al. 2022, S1 File), EPA 75. The mass of the first lies 2.16 sd
    /// above the fit, everything else within two.
    #[test]
    fn measured_glass_flakes_lie_within_the_scatter() {
        for (pd, l_mm, g, sds) in [(4.06, 81.35, 11.0, 2.2), (4.20, 77.17, 7.2, 2.0), (3.19, 43.10, 2.0, 2.0)] {
            let f = piece(&big("flint"), 75.0, pd);
            let (dm, dl) = (math::ln(g / glass_g(&f)) / 0.39, math::ln(l_mm / 1000.0 / f.form.l_m) / 0.27);
            assert!(dm.abs() < sds && dl.abs() < 2.0, "PD {pd}: mass {dm} sd, length {dl} sd");
        }
    }

    /// Experts, Nonaka, Bril, Rein 2010: PD 13.6 mm, EPA 68 deg, 4.4 +- 2.3 J brought.
    #[test]
    fn the_flake_of_an_expert_needs_the_energy_that_experts_bring() {
        let j = piece(&big("flint"), 68.0, 13.6).need_j;
        assert!((j - 4.4).abs() < 2.3, "{j} J");
    }

    #[test]
    fn a_piece_is_cut_to_the_core_and_costs_less() {
        let free = piece(&big("flint"), 75.0, 6.0);
        let small = piece(&stone("flint", 0.1, 0.05, 0.04, 0.02), 75.0, 6.0);
        assert_eq!(small.form, Form { l_m: 0.05, ..free.form });
        let flat = piece(&stone("flint", 0.1, 0.2, 0.15, 0.002), 75.0, 6.0);
        assert_eq!(flat.form, Form { t_m: 0.002, ..free.form });
        for (f, kept) in [(small, 0.05 / free.form.l_m), (flat, 0.002 / free.form.t_m)] {
            assert!(kept < 1.0 && (f.kg / free.kg / kept - 1.0).abs() < 1e-9, "{f:?}");
            assert!((f.need_n / free.need_n / math::powf(kept, 0.526) - 1.0).abs() < 1e-9, "{f:?}");
        }
    }

    #[test]
    fn half_of_the_core_is_not_a_flake() {
        let core = |kg| stone("flint", kg, 0.1, 0.03, 0.004);
        let free = piece(&big("flint"), 75.0, 6.0);
        assert_eq!(strike(&core(free.kg * 1.99), 75.0, 6.0), Ok(None));
        assert_eq!(strike(&core(free.kg * 2.01), 75.0, 6.0), Ok(Some(free)));
    }

    #[test]
    fn every_piece_fits_inside_its_core() {
        let (mut pieces, mut splits) = (0, 0);
        for l in [0.01, 0.02, 0.04, 0.08, 0.16, 0.32] {
            let core = stone("flint", 0.5 * 2560.0 * l * (0.7 * l) * (0.3 * l), l, 0.7 * l, 0.3 * l);
            for rim in [55.0, 65.0, 75.0, 85.0] {
                for pd in [1.5, 2.0, 6.0, 13.0, 16.0] {
                    match strike(&core, rim, pd) {
                        Ok(Some(f)) => {
                            pieces += 1;
                            let (p, c) = (f.form, core.matter.form);
                            assert!(f.kg > 0.0 && f.kg < core.kg / 2.0 && p.errors().is_empty(), "{f:?}");
                            assert!(p.l_m <= c.l_m && p.w_m <= c.w_m && p.t_m <= c.t_m, "{p:?} from {c:?}");
                        }
                        Ok(None) => splits += 1,
                        Err(e) => assert!(e == ["flake.force_range"] || e == ["flake.depth_beyond_core"], "{e:?}"),
                    }
                }
            }
        }
        assert!(pieces > 0 && splits > 0, "{pieces} pieces, {splits} splits");
    }

    #[test]
    fn outside_the_measured_range_the_answer_is_a_named_gap() {
        let core = big("flint");
        let gap = |rim, pd| strike(&core, rim, pd).unwrap_err();
        for rim in [54.9, 85.1, f64::NAN] {
            assert_eq!(gap(rim, 6.0), ["flake.rim_range"]);
        }
        for pd in [1.4, 16.1, f64::NAN] {
            assert_eq!(gap(75.0, pd), ["flake.depth_range"]);
        }
        // 0.08 g and 211 g: inside the range of the sizes, outside that of the forces.
        for (rim, pd) in [(55.0, 1.5), (85.0, 16.0)] {
            assert_eq!(gap(rim, pd), ["flake.force_range"]);
        }
        // The ends themselves belong to the range.
        assert!(strike(&core, 85.0, 1.5).is_ok() && strike(&core, 55.0, 16.0).is_ok());
        assert_eq!(strike(&big("sandstone"), 90.0, 20.0).unwrap_err(), ["flake.rim_range", "flake.depth_range", "sandstone.flake_force"], "all of them");
    }

    #[test]
    fn a_blow_beside_the_stone_takes_no_flake() {
        // A bar 12 mm wide: 11 mm behind its rim there is still stone, at 12 mm there is none.
        let bar = stone("flint", 0.5, 1.4, 0.012, 0.0116);
        assert!(strike(&bar, 75.0, 11.0).is_ok());
        for pd in [12.0, 16.0] {
            assert_eq!(strike(&bar, 75.0, pd).unwrap_err(), ["flake.depth_beyond_core"]);
        }
    }

    /// The grain decides, not the name: flint with the grain of sandstone crumbles.
    #[test]
    fn a_coarse_grain_gives_no_clean_flake() {
        let (lo, hi) = materials::bounds(materials::table(), "sandstone", "grain_m").unwrap();
        let sandy = flint_with("grain_m", PropValue::Range(lo, hi));
        let core = big("flint");
        for (rim, pd) in [(85.0, 1.5), (65.0, 2.0), (65.0, 6.0), (65.0, 13.0), (55.0, 16.0)] {
            assert!(strike_in(&sandy, &core, rim, pd).unwrap().unwrap().coarse, "sandstone grain at {pd} mm");
            assert!(!piece(&core, rim, pd).coarse, "flint at {pd} mm");
        }
    }

    #[test]
    fn a_missing_material_number_is_named() {
        assert_eq!(strike(&big("sandstone"), 65.0, 6.0).unwrap_err(), ["sandstone.flake_force"]);
        assert_eq!(strike(&big("hide"), 65.0, 6.0).unwrap_err(), ["hide.rho_solid", "hide.flake_force", "hide.grain_m"]);
        for key in ["rho_solid", "flake_force", "grain_m"] {
            assert_eq!(strike_in(&flint_with(key, PropValue::None), &big("flint"), 65.0, 6.0), Err(vec![format!("flint.{key}")]));
        }
    }

    /// Water changes the force only: the density of the solid and the grain stay what they are.
    #[test]
    fn the_force_at_the_rim_of_a_wet_stone_is_a_gap() {
        let mut core = big("flint");
        core.water_kg_per_kg = 0.01;
        assert_eq!(strike(&core, 65.0, 6.0).unwrap_err(), ["flint.flake_force_wet"]);
        let mut t = materials::table().clone();
        let row = t.0.get_mut(&MaterialKey::new("flint").unwrap()).unwrap();
        let cell = row[&PropKey::new("flake_force").unwrap()].clone();
        row.insert(PropKey::new("flake_force_wet").unwrap(), cell);
        assert_eq!(strike_in(&t, &core, 65.0, 6.0), strike(&big("flint"), 65.0, 6.0));
    }

    #[test]
    fn a_fresh_edge_is_half_a_grain_wide() {
        let set = LawSet::default();
        let core = big("flint");
        let edge = fresh_edge(&core, 0.08, &Laws::new(&set, materials::table())).unwrap();
        assert!((edge.tip_m - 12.75e-6).abs() < 1e-12 && edge.errors().is_empty(), "{edge:?}");
        assert_eq!((edge.angle_deg, edge.len_m), (33.0, 0.08));
        let gap = flint_with("grain_m", PropValue::None);
        assert_eq!(fresh_edge(&core, 0.08, &Laws::new(&set, &gap)), Err(Missing("flint.grain_m".into())));
    }
}
