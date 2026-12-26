//! Edges, bending and dents: laws 4 to 6 of contact \[NEW\].
//!
//! Cutting. At depth d every metre of the edge meets the force A + B d:
//! - A = cut_j_m2 + hardness * tip width: the new surface, and the ground crushed under the tip;
//! - B = 2 p (tan(angle / 2) + friction): the opened wood presses with p on both faces of the blade.
//!
//! A push goes as deep as its force reaches, a blow as deep as its energy pays for the same force. No measured
//! number for wedging across the grain was found. Taking p as the compression strength across the grain is a
//! modelling step \[unverified\] at the low end (planing spruce took 37 to 64 N/mm at 1 mm depth, more than this
//! law gives), so the depths are upper bounds.
//!
//! An edge loses its tip only by crushing. No wear per metre of cut was found, so a long job does not blunt an
//! edge here; the contact law reports that gap as `edge.wear`.
//!
//! All sizes are taken as checked (`Record` of the things).

use crate::fire::fuel::WOOD_FSP_PCT;
use crate::materials::{bar_bend_n, wood_reg, WoodReg};
use we_contracts::laws::{Laws, Missing, Num};
use we_contracts::matter::{Edge, Thing};
use we_core::math;

/// Ground pressed by the ball of the Janka test, m2: 11.28 mm wide, half embedded = 1 cm2.
const JANKA_AREA_M2: f64 = 1e-4;
/// Table values of wood_reg for strength are in kPa.
const PA_PER_KPA: f64 = 1000.0;

/// Specific gravity and hardwood flag; None = a number is missing, so the wood formulas do not apply.
fn wood(t: &Thing, laws: &Laws) -> Option<(f64, bool)> {
    let mat = &t.matter.mat;
    Some((laws.prop(mat, "g").ok()?, laws.prop(mat, "hardwood").ok()? >= 0.5))
}

/// Whether the wood formulas apply: the row has the numbers g and hardwood. The name is not read.
pub fn is_wood(t: &Thing, laws: &Laws) -> bool {
    wood(t, laws).is_some()
}

/// Water at or above fibre saturation: the green column of the wood table, else the 12 % column.
fn is_wet(t: &Thing) -> bool {
    t.water_kg_per_kg >= WOOD_FSP_PCT / 100.0
}

/// Pressure that leaves a dent, Pa: for wood the side hardness, otherwise hard_pa of the row.
pub fn hardness_pa(t: &Thing, laws: &Laws) -> Result<f64, Missing> {
    match wood(t, laws) {
        Some((g, hardwood)) => Ok(wood_reg(WoodReg::Hardness, g, hardwood, is_wet(t)) / JANKA_AREA_M2),
        None => laws.prop(&t.matter.mat, "hard_pa"),
    }
}

/// Elastic modulus, Pa: for wood along the grain at 12 % moisture (moe), otherwise e_pa.
pub fn elastic_pa(t: &Thing, laws: &Laws) -> Result<f64, Missing> {
    laws.prop(&t.matter.mat, if is_wood(t, laws) { "moe" } else { "e_pa" })
}

/// What an edge did.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Cut {
    pub depth_m: f64,
    /// Force at that depth, N.
    pub force_n: f64,
    /// Width of the tip afterwards, m; never less than before.
    pub tip_m: f64,
    /// The target is cut through.
    pub through: bool,
    /// The opening became as thick as the blade: how much deeper it goes is not known.
    pub beyond_blade: bool,
}

/// Force per metre of edge at depth d: a + b d.
struct Resistance {
    a: f64,
    b: f64,
    len_m: f64,
}

fn resistance(edge: &Edge, b: &Thing, laws: &Laws) -> Result<Resistance, Missing> {
    let mat = &b.matter.mat;
    let surface = laws.prop(mat, "cut_j_m2")?;
    let face_pa = match wood(b, laws) {
        Some((g, hardwood)) => wood_reg(WoodReg::CompPerp, g, hardwood, is_wet(b)) * PA_PER_KPA,
        None => laws.prop(mat, "comp_perp")?,
    };
    Ok(Resistance {
        a: surface + hardness_pa(b, laws)? * edge.tip_m,
        b: 2.0 * face_pa * (half_angle_tan(edge) + laws.num(Num::FaceFriction)),
        len_m: edge.len_m.min(b.matter.form.w_m),
    })
}

fn half_angle_tan(edge: &Edge) -> f64 {
    math::tan(math::to_rad(edge.angle_deg / 2.0))
}

/// The cut that would go `free_m` deep in an endless target with an endless blade.
fn cut_to(a: &Thing, edge: &Edge, b: &Thing, r: &Resistance, free_m: f64, laws: &Laws) -> Result<Option<Cut>, Missing> {
    if !(free_m > 0.0) {
        return Ok(None);
    }
    let blade_m = a.matter.form.t_m / (2.0 * half_angle_tan(edge));
    let target_m = b.matter.form.t_m;
    let depth_m = free_m.min(blade_m).min(target_m);
    let force_n = (r.a + r.b * depth_m) * r.len_m;
    Ok(Some(Cut {
        depth_m,
        force_n,
        tip_m: edge.tip_m.max(force_n / (hardness_pa(a, laws)? * r.len_m)),
        through: depth_m >= target_m,
        beyond_blade: free_m > blade_m && blade_m < target_m,
    }))
}

/// The edge of `a` pressed into `b`; None = the force does not open it.
pub fn cut_by_force(a: &Thing, edge: &Edge, b: &Thing, force_n: f64, laws: &Laws) -> Result<Option<Cut>, Missing> {
    let r = resistance(edge, b, laws)?;
    cut_to(a, edge, b, &r, (force_n / r.len_m - r.a) / r.b, laws)
}

/// The edge of `a` driven into `b` until the energy is spent: energy / length = A d + B d^2 / 2.
pub fn cut_by_energy(a: &Thing, edge: &Edge, b: &Thing, energy_j: f64, laws: &Laws) -> Result<Option<Cut>, Missing> {
    let r = resistance(edge, b, laws)?;
    let free_m = (math::sqrt(r.a * r.a + 2.0 * r.b * energy_j / r.len_m) - r.a) / r.b;
    cut_to(a, edge, b, &r, free_m, laws)
}

/// Depth of the dent of a round tip of radius r_m, m: F / (2 pi R H).
pub fn dent_m(force_n: f64, r_m: f64, hard_pa: f64) -> f64 {
    force_n / (math::TAU * r_m * hard_pa)
}

/// Force that breaks `b` in bending, N: at mid-span between two supports, or at the free end of a bar held at one
/// end (a quarter of it). The grain of wood runs along its length; from fibre saturation on, its strength falls by the
/// green to dry ratio of the wood table. How water weakens other materials has no number and is not counted.
pub fn break_n(b: &Thing, span_m: f64, one_end: bool, laws: &Laws) -> Result<f64, Missing> {
    let mat = &b.matter.mat;
    let form = &b.matter.form;
    let mut mor_pa = laws.prop(mat, "mor")?;
    if is_wet(b) {
        // A row with g is some wood: without the hardwood flag its wet strength is a gap, not the dry one.
        if let Ok(g) = laws.prop(mat, "g") {
            let hardwood = laws.prop(mat, "hardwood")? >= 0.5;
            mor_pa *= wood_reg(WoodReg::Mor, g, hardwood, true) / wood_reg(WoodReg::Mor, g, hardwood, false);
        }
    }
    // A round section d resists as a rectangle 3 pi d / 16 wide and d high: both have the modulus pi d^3 / 32.
    let width_m = if form.round { 3.0 * math::PI * form.t_m / 16.0 } else { form.w_m };
    let mid_span = bar_bend_n(mor_pa, width_m, form.t_m, span_m).ok_or_else(|| Missing(format!("{mat}: bending with this section and span")))?;
    Ok(if one_end { mid_span / 4.0 } else { mid_span })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::materials::table;
    use we_contracts::keys::{MaterialKey, PropKey};
    use we_contracts::laws::LawSet;
    use we_contracts::matter::{Form, Matter};
    use we_contracts::space::MaterialTable;

    const KEEN: Edge = Edge { tip_m: 12.5e-6, angle_deg: 33.0, len_m: 0.05 };
    const DULL: Edge = Edge { tip_m: 190e-6, ..KEEN };
    const PUSH_N: f64 = 402.0;
    const BLOW_J: f64 = 8.3;

    fn thing(mat: &str, l_m: f64, w_m: f64, t_m: f64) -> Thing {
        Thing { kg: 1.0, water_kg_per_kg: 0.0, matter: Matter { mat: MaterialKey::new(mat).unwrap(), form: Form { l_m, w_m, t_m, round: false }, edge: None, rim_deg: None } }
    }
    fn blade(mat: &str) -> Thing {
        thing(mat, 0.06, 0.05, 0.01)
    }
    fn block(mat: &str) -> Thing {
        thing(mat, 1.0, 0.3, 0.3)
    }
    fn wet(mut t: Thing) -> Thing {
        t.water_kg_per_kg = 0.6;
        t
    }
    fn round(mut t: Thing) -> Thing {
        t.matter.form.round = true;
        t
    }
    /// Runs a check with the ordinary numbers and the embedded table.
    fn ordinary<R>(f: impl FnOnce(&Laws) -> R) -> R {
        f(&Laws::new(&LawSet::default(), table()))
    }
    fn near(x: f64, want: f64, share: f64) {
        assert!((x / want - 1.0).abs() < share, "{x} against {want}");
    }
    fn pushed(edge: &Edge, b: &Thing, force_n: f64, laws: &Laws) -> Option<Cut> {
        cut_by_force(&blade("flint"), edge, b, force_n, laws).unwrap()
    }
    fn struck(edge: &Edge, b: &Thing, energy_j: f64, laws: &Laws) -> Cut {
        cut_by_energy(&blade("flint"), edge, b, energy_j, laws).unwrap().unwrap()
    }

    #[test]
    fn a_push_on_dry_pine_agrees_with_the_hand_values() {
        ordinary(|laws| {
            let pine = block("wood_pine_red");
            near(hardness_pa(&pine, laws).unwrap(), 26.5e6, 0.005);
            near(elastic_pa(&pine, laws).unwrap(), 11.2e9, 1e-9);
            near(elastic_pa(&block("granite"), laws).unwrap(), 29e9, 1e-9);
            let r = resistance(&KEEN, &pine, laws).unwrap();
            near(r.a, 1168.0, 0.002);
            near(r.b, 5.82e6, 0.002);
            let cut = pushed(&KEEN, &pine, PUSH_N, laws).unwrap();
            near(cut.depth_m, 1.18e-3, 0.005);
            near(cut.force_n, PUSH_N, 1e-9);
            assert!(!cut.through && !cut.beyond_blade);
            assert_eq!(pushed(&KEEN, &pine, 0.99 * r.a * r.len_m, laws), None);
            assert!(pushed(&KEEN, &pine, 1.01 * r.a * r.len_m, laws).is_some());
        });
    }

    #[test]
    fn a_push_and_a_blow_obey_the_same_law() {
        ordinary(|laws| {
            let pine = block("wood_pine_red");
            for energy_j in [0.2, BLOW_J] {
                let blow = struck(&KEEN, &pine, energy_j, laws);
                near(pushed(&KEEN, &pine, blow.force_n, laws).unwrap().depth_m, blow.depth_m, 1e-9);
                // The work of slowly rising pushes down to the depth of the blow.
                let r = resistance(&KEEN, &pine, laws).unwrap();
                let start = r.a * r.len_m;
                let (mut work, mut last) = (0.0, (start, 0.0));
                for i in 1..=100_u32 {
                    let f = start + (blow.force_n - start) * f64::from(i) / 100.0;
                    let d = pushed(&KEEN, &pine, f, laws).unwrap().depth_m;
                    work += (f + last.0) / 2.0 * (d - last.1);
                    last = (f, d);
                }
                near(work, energy_j, 1e-6);
            }
        });
    }

    #[test]
    fn more_energy_goes_deeper_but_less_than_in_proportion() {
        ordinary(|laws| {
            let pine = block("wood_pine_red");
            let one = struck(&KEEN, &pine, BLOW_J, laws);
            let two = struck(&KEEN, &pine, 2.0 * BLOW_J, laws);
            assert!(one.depth_m < two.depth_m && two.depth_m < 2.0 * one.depth_m, "{one:?} {two:?}");
            assert!(one.depth_m < 0.008 && !one.through && !one.beyond_blade, "{one:?}");
            assert_eq!(cut_by_energy(&blade("flint"), &KEEN, &pine, 0.0, laws), Ok(None));
        });
    }

    #[test]
    fn a_dull_edge_goes_less_deep() {
        ordinary(|laws| {
            let pine = block("wood_pine_red");
            let (keen, dull) = (pushed(&KEEN, &pine, PUSH_N, laws).unwrap(), pushed(&DULL, &pine, PUSH_N, laws).unwrap());
            assert!(dull.depth_m < 0.5 * keen.depth_m, "{dull:?} {keen:?}");
            assert!(struck(&DULL, &pine, BLOW_J, laws).depth_m < struck(&KEEN, &pine, BLOW_J, laws).depth_m);
        });
    }

    #[test]
    fn a_wider_angle_goes_less_deep_and_wet_wood_opens_more() {
        ordinary(|laws| {
            let pine = block("wood_pine_red");
            let keen = pushed(&KEEN, &pine, PUSH_N, laws).unwrap();
            assert!(pushed(&Edge { angle_deg: 80.0, ..KEEN }, &pine, PUSH_N, laws).unwrap().depth_m < keen.depth_m);
            assert!(pushed(&KEEN, &wet(pine), PUSH_N, laws).unwrap().depth_m > keen.depth_m);
        });
    }

    #[test]
    fn the_depth_ends_at_the_target_or_at_the_blade() {
        ordinary(|laws| {
            // 1 mm of wood; the opening there is 0.6 mm, the blade 10 mm.
            let thin = thing("wood_pine_red", 1.0, 0.3, 0.001);
            let cut = pushed(&KEEN, &thin, PUSH_N, laws).unwrap();
            assert!(cut.through && !cut.beyond_blade && cut.depth_m == 0.001, "{cut:?}");
            assert!(cut.force_n < PUSH_N, "the force at that depth, not the push: {cut:?}");

            let mut flake = blade("flint");
            flake.matter.form.t_m = 0.0005;
            let cut = cut_by_force(&flake, &KEEN, &block("wood_pine_red"), PUSH_N, laws).unwrap().unwrap();
            assert!(cut.beyond_blade && !cut.through, "{cut:?}");
            near(cut.depth_m, 0.844e-3, 0.002);

            // Only the part of the edge that lies on the target works.
            let narrow = thing("wood_pine_red", 1.0, 0.025, 0.025);
            near(resistance(&KEEN, &narrow, laws).unwrap().len_m, 0.025, 1e-12);
            assert!(pushed(&KEEN, &narrow, 200.0, laws).unwrap().depth_m > pushed(&KEEN, &block("wood_pine_red"), 200.0, laws).unwrap().depth_m);
        });
    }

    #[test]
    fn the_tip_never_gets_better() {
        ordinary(|laws| {
            let pine = block("wood_pine_red");
            assert_eq!(struck(&KEEN, &pine, BLOW_J, laws).tip_m, KEEN.tip_m, "flint holds");
            let soft = cut_by_energy(&blade("limestone"), &KEEN, &pine, BLOW_J, laws).unwrap().unwrap();
            near(soft.tip_m, soft.force_n / (2.3e9 * 0.05), 1e-9);
            assert!(soft.tip_m > KEEN.tip_m, "{soft:?}");
            for tip_m in [1e-7, 1e-6, 1e-5, 1e-4, 1e-3] {
                for energy_j in [0.01, 1.0, 100.0] {
                    assert!(struck(&Edge { tip_m, ..KEEN }, &pine, energy_j, laws).tip_m >= tip_m);
                }
            }
        });
    }

    #[test]
    fn a_missing_number_is_named() {
        ordinary(|laws| {
            let gap = |mat: &str| cut_by_force(&blade("flint"), &KEEN, &block(mat), PUSH_N, laws).unwrap_err().0;
            assert_eq!(gap("hide"), "hide.cut_j_m2");
            assert_eq!(gap("wood_oak_white"), "wood_oak_white.cut_j_m2");
            assert_eq!(cut_by_energy(&blade("hide"), &KEEN, &block("wood_pine_red"), BLOW_J, laws), Err(Missing("hide.hard_pa".into())));
            assert_eq!(break_n(&block("hide"), 0.5, false, laws), Err(Missing("hide.mor".into())));
            // A log of no named species breaks dry; how much weaker it is wet depends on what wood it is.
            assert!(break_n(&block("log"), 0.5, false, laws).is_ok());
            assert_eq!(break_n(&wet(block("log")), 0.5, false, laws), Err(Missing("log.hardwood".into())));
        });
        // The work of cutting alone is not enough: the pressure on the faces is a gap of its own.
        let mut t = MaterialTable::default();
        let cell = table().0[&MaterialKey::new("wood_pine_red").unwrap()][&PropKey::new("cut_j_m2").unwrap()].clone();
        t.0.entry(MaterialKey::new("wood_like").unwrap()).or_default().insert(PropKey::new("cut_j_m2").unwrap(), cell);
        let set = LawSet::default();
        let laws = Laws::new(&set, &t);
        assert!(!is_wood(&block("wood_like"), &laws), "a name is not a number");
        assert_eq!(cut_by_force(&blade("flint"), &KEEN, &block("wood_like"), PUSH_N, &laws), Err(Missing("wood_like.comp_perp".into())));
    }

    #[test]
    fn wood_under_a_strange_name_behaves_the_same() {
        let mut t = table().clone();
        let row = t.0[&MaterialKey::new("wood_pine_red").unwrap()].clone();
        t.0.insert(MaterialKey::new("qwerty").unwrap(), row);
        let set = LawSet::default();
        let laws = Laws::new(&set, &t);
        let (known, strange) = (block("wood_pine_red"), block("qwerty"));
        assert!(is_wood(&strange, &laws) && !is_wood(&block("flint"), &laws));
        assert_eq!(hardness_pa(&strange, &laws), hardness_pa(&known, &laws));
        assert_eq!(elastic_pa(&strange, &laws), elastic_pa(&known, &laws));
        assert_eq!(struck(&KEEN, &strange, BLOW_J, &laws), struck(&KEEN, &known, BLOW_J, &laws));
        assert_eq!(break_n(&wet(strange), 0.5, false, &laws), break_n(&wet(known), 0.5, false, &laws));
    }

    #[test]
    fn bars_break_as_beam_theory_says() {
        ordinary(|laws| {
            // Pine, 76 MPa. Stick 20 mm: M = 76e6 pi 0.02^3 / 32 = 59.69 N m, F = 4 M / 0.5 m.
            let stick = round(thing("wood_pine_red", 1.0, 0.02, 0.02));
            let f = break_n(&stick, 0.5, false, laws).unwrap();
            near(f, 477.5, 0.001);
            near(break_n(&stick, 0.5, true, laws).unwrap(), f / 4.0, 1e-12);
            // Square 20 mm: 2 * 76e6 * 0.02^3 / (3 * 0.5); board 30 x 10 mm on its flat side over 0.4 m.
            near(break_n(&thing("wood_pine_red", 1.0, 0.02, 0.02), 0.5, false, laws).unwrap(), 810.67, 1e-4);
            near(break_n(&thing("wood_pine_red", 1.0, 0.03, 0.01), 0.4, false, laws).unwrap(), 380.0, 1e-9);
            // Wet: 109700 * 0.46^1.02 / (168700 * 0.46) = 0.640.
            near(break_n(&wet(stick), 0.5, false, laws).unwrap() / f, 0.640, 0.001);
        });
    }

    #[test]
    fn a_dent_grows_with_force_and_falls_with_hardness() {
        near(dent_m(1000.0, 0.03, 26.5e6), 2.002e-4, 0.001);
        assert!(dent_m(2000.0, 0.03, 26.5e6) > dent_m(1000.0, 0.03, 26.5e6));
        assert!(dent_m(1000.0, 0.03, 10e9) < dent_m(1000.0, 0.03, 26.5e6));
        ordinary(|laws| {
            let pine = block("wood_pine_red");
            assert!(hardness_pa(&wet(pine.clone()), laws).unwrap() < hardness_pa(&pine, laws).unwrap());
        });
    }
}
