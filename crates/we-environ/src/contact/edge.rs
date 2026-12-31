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
//! An edge loses its tip only by crushing: under the force F per metre it is at least F / (hardness of the blade) wide,
//! and that width meets the target, so force and tip are solved together. A blade no harder than its target does not go
//! in. No wear per metre of cut was found, so a long job does not blunt an edge here; the contact law reports that gap
//! as `edge.wear`.
//!
//! Water. The numbers of the table are dry ones, those of wood hold at 12 % moisture. Wood from fibre saturation on has
//! the green column of the wood table; any other strength of a wet thing is a gap, `<property>_wet`, never the dry one.
//!
//! A law names every number that it lacks, not only the first one.
//!
//! All sizes are taken as checked (`Record` of the things).

use super::{known, Gaps};
use crate::fire::fuel::WOOD_FSP_PCT;
use crate::materials::{bar_bend_n, mid, table, wood_reg, WoodReg};
use we_contracts::laws::{Laws, Missing, Num};
use we_contracts::matter::{Edge, Thing};
use we_core::math;

/// Ground pressed by the ball of the Janka test, m2: 11.28 mm wide, half embedded = 1 cm2.
const JANKA_AREA_M2: f64 = 1e-4;
/// Table values of wood_reg for strength are in kPa.
const PA_PER_KPA: f64 = 1000.0;

/// Whether the thing is wood: its row has a cell for g, the specific gravity of the wood formulas, be it a number or
/// a named gap. The name is not read.
pub fn is_wood(t: &Thing, laws: &Laws) -> bool {
    laws.lists(&t.matter.mat, "g")
}

/// What the wood formulas ask of a wood: specific gravity and hardwood flag.
fn wood(t: &Thing, laws: &Laws) -> Result<(f64, bool), Gaps> {
    let mut gaps = Gaps::new();
    let g = known(laws.prop(&t.matter.mat, "g"), &mut gaps);
    let hardwood = known(laws.prop(&t.matter.mat, "hardwood"), &mut gaps);
    g.zip(hardwood).map(|(g, hardwood)| (g, hardwood >= 0.5)).ok_or(gaps)
}

/// Water at or above fibre saturation: the green column of the wood table, else the 12 % column.
fn is_wet(t: &Thing) -> bool {
    t.water_kg_per_kg >= WOOD_FSP_PCT / 100.0
}

/// Green to dry ratio of a property of wood.
fn green_share(key: WoodReg, g: f64, hardwood: bool) -> f64 {
    wood_reg(key, g, hardwood, true) / wood_reg(key, g, hardwood, false)
}

/// Strength of a wood along the grain, of which the table has the value at 12 % moisture: from fibre saturation on it
/// falls by the green to dry ratio of the wood table.
fn grain_pa(t: &Thing, laws: &Laws, key: &str, reg: WoodReg) -> Result<f64, Gaps> {
    let mut gaps = Gaps::new();
    let dry_pa = known(laws.prop(&t.matter.mat, key), &mut gaps);
    let share = if is_wet(t) { known(wood(t, laws), &mut gaps).map(|(g, hardwood)| green_share(reg, g, hardwood)) } else { Some(1.0) };
    dry_pa.zip(share).map(|(pa, share)| pa * share).ok_or(gaps)
}

/// A number of the row that water changes. The table value holds for a dry thing, for wood below fibre saturation.
/// With more water the law asks for `<key>_wet`, so a row without it is a named gap.
/// The cell `wet_share` of limestone is not read: it does not say which strength was measured.
pub fn strength(t: &Thing, laws: &Laws, key: &str) -> Result<f64, Missing> {
    let mat = &t.matter.mat;
    let wet = if is_wood(t, laws) { is_wet(t) } else { t.water_kg_per_kg > 0.0 };
    if wet {
        laws.prop(mat, &format!("{key}_wet"))
    } else {
        laws.prop(mat, key)
    }
}

/// Pressure that leaves a dent, Pa: for wood the side hardness, otherwise hard_pa of the row.
pub fn hardness_pa(t: &Thing, laws: &Laws) -> Result<f64, Gaps> {
    if !is_wood(t, laws) {
        return Ok(strength(t, laws, "hard_pa")?);
    }
    let (g, hardwood) = wood(t, laws)?;
    Ok(wood_reg(WoodReg::Hardness, g, hardwood, is_wet(t)) / JANKA_AREA_M2)
}

/// Pressure of the opened target on a face of the blade, Pa: its compression strength across the grain.
fn face_pa(t: &Thing, laws: &Laws) -> Result<f64, Gaps> {
    if !is_wood(t, laws) {
        return Ok(strength(t, laws, "comp_perp")?);
    }
    let (g, hardwood) = wood(t, laws)?;
    Ok(wood_reg(WoodReg::CompPerp, g, hardwood, is_wet(t)) * PA_PER_KPA)
}

/// Elastic modulus, Pa: for wood along the grain (moe, from fibre saturation on times the green to dry ratio),
/// otherwise e_pa.
pub fn elastic_pa(t: &Thing, laws: &Laws) -> Result<f64, Gaps> {
    if is_wood(t, laws) {
        grain_pa(t, laws, "moe", WoodReg::Moe)
    } else {
        Ok(strength(t, laws, "e_pa")?)
    }
}

/// The stuff of the edges in the weapon table.
const USUAL_EDGE: &str = "iron";

/// \[NEW\] How much deeper an edge of this stuff and this work bites than a usual one of iron, as `Weapon::sharpened` takes
/// it. A tip is at least as wide as the force over the hardness of the blade (see above), and penetration goes with the
/// fourth root of the pressure under it. A stuff whose hardness nobody measured counts as the usual one, and so does a
/// brittle one (`tens_split`): how wide its edge chips in a blow is not known.
pub fn bite(mat: &str, work: f64) -> f64 {
    let brittle = |m: &str| mid(table(), m, "tens_split").is_some();
    let hard = |m: &str| mid(table(), m, "hard_pa").filter(|_| !brittle(m));
    let ratio = hard(mat).zip(hard(USUAL_EDGE)).map_or(1.0, |(a, b)| a / b);
    math::powf(ratio, 0.25) * work
}

/// What an edge did.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Cut {
    pub depth_m: f64,
    /// Force at that depth, N.
    pub force_n: f64,
    /// Width of the tip afterwards, m; never less than before.
    pub tip_m: f64,
    /// The edge went through the thickness of the target, over its own length only: whether that parts the target or
    /// leaves a slit is for the contact law, which knows the width.
    pub through: bool,
    /// The opening became as thick as the blade: how much deeper it goes is not known.
    pub beyond_blade: bool,
}

/// Force per metre of edge at depth d: a + b d while the tip holds, deeper than `holds_m` grow (surface + b d).
/// A crushed tip is F / blade_pa wide, so F = surface + target_pa F / blade_pa + b d, which gives
/// grow = 1 / (1 - target_pa / blade_pa). The two lines meet at `holds_m`; the higher one is the force.
struct Resistance {
    a: f64,
    b: f64,
    len_m: f64,
    surface: f64,
    grow: f64,
    /// Depth from which on the tip is crushed; 0 = at once.
    holds_m: f64,
    blade_pa: f64,
}

impl Resistance {
    fn per_m(&self, depth_m: f64) -> f64 {
        (self.a + self.b * depth_m).max(self.grow * (self.surface + self.b * depth_m))
    }
    /// Zero or less = the force does not open the target.
    fn depth_by_force(&self, force_n: f64) -> f64 {
        let f = force_n / self.len_m;
        ((f - self.a) / self.b).min((f / self.grow - self.surface) / self.b)
    }
    fn depth_by_energy(&self, energy_j: f64) -> f64 {
        // The way on which a force that starts at `from` and rises by `slope` does the work `e`.
        let way = |from: f64, slope: f64, e: f64| (math::sqrt(from * from + 2.0 * slope * e) - from) / slope;
        let e = energy_j / self.len_m;
        let holds_e = (self.a + self.b * self.holds_m / 2.0) * self.holds_m;
        if e <= holds_e {
            way(self.a, self.b, e)
        } else {
            self.holds_m + way(self.per_m(self.holds_m), self.grow * self.b, e - holds_e)
        }
    }
}

/// None = the blade is no harder than the target: its tip is crushed before the target opens.
fn resistance(a: &Thing, edge: &Edge, b: &Thing, laws: &Laws) -> Result<Option<Resistance>, Gaps> {
    let mut gaps = Gaps::new();
    let surface = known(strength(b, laws, "cut_j_m2"), &mut gaps);
    let face_pa = known(face_pa(b, laws), &mut gaps);
    let target_pa = known(hardness_pa(b, laws), &mut gaps);
    let blade_pa = known(hardness_pa(a, laws), &mut gaps);
    let (Some(surface), Some(face_pa), Some(target_pa), Some(blade_pa)) = (surface, face_pa, target_pa, blade_pa) else {
        return Err(gaps);
    };
    if blade_pa <= target_pa {
        return Ok(None);
    }
    let rise = 2.0 * face_pa * (half_angle_tan(edge) + laws.num(Num::FaceFriction));
    Ok(Some(Resistance {
        a: surface + target_pa * edge.tip_m,
        b: rise,
        len_m: edge.len_m.min(b.matter.form.w_m),
        surface,
        grow: blade_pa / (blade_pa - target_pa),
        holds_m: (((blade_pa - target_pa) * edge.tip_m - surface) / rise).max(0.0),
        blade_pa,
    }))
}

fn half_angle_tan(edge: &Edge) -> f64 {
    math::tan(math::to_rad(edge.angle_deg / 2.0))
}

/// The cut that would go `free_m` deep in an endless target with an endless blade.
fn cut_to(a: &Thing, edge: &Edge, b: &Thing, r: &Resistance, free_m: f64) -> Option<Cut> {
    if !(free_m > 0.0) {
        return None;
    }
    let blade_m = a.matter.form.t_m / (2.0 * half_angle_tan(edge));
    let target_m = b.matter.form.t_m;
    let depth_m = free_m.min(blade_m).min(target_m);
    let force_n = r.per_m(depth_m) * r.len_m;
    Some(Cut {
        depth_m,
        force_n,
        tip_m: edge.tip_m.max(force_n / (r.blade_pa * r.len_m)),
        through: depth_m >= target_m,
        beyond_blade: free_m > blade_m && blade_m < target_m,
    })
}

/// The edge of `a` pressed into `b`; None = the force does not open it, or the blade is no harder than `b`.
pub fn cut_by_force(a: &Thing, edge: &Edge, b: &Thing, force_n: f64, laws: &Laws) -> Result<Option<Cut>, Gaps> {
    Ok(resistance(a, edge, b, laws)?.and_then(|r| cut_to(a, edge, b, &r, r.depth_by_force(force_n))))
}

/// The edge of `a` driven into `b` until the energy is spent: energy / length = A d + B d^2 / 2
/// while the tip holds. None as in `cut_by_force`.
pub fn cut_by_energy(a: &Thing, edge: &Edge, b: &Thing, energy_j: f64, laws: &Laws) -> Result<Option<Cut>, Gaps> {
    Ok(resistance(a, edge, b, laws)?.and_then(|r| cut_to(a, edge, b, &r, r.depth_by_energy(energy_j))))
}

/// Depth of the dent of a round tip of radius r_m, m: F / (2 pi R H).
pub fn dent_m(force_n: f64, r_m: f64, hard_pa: f64) -> f64 {
    force_n / (math::TAU * r_m * hard_pa)
}

/// Force that breaks `b` in bending, N: at mid-span between two supports, or at the free end of a bar held at one
/// end (a quarter of it). The grain of wood runs along its length; from fibre saturation on, its strength falls by the
/// green to dry ratio of the wood table.
pub fn break_n(b: &Thing, span_m: f64, one_end: bool, laws: &Laws) -> Result<f64, Gaps> {
    let form = &b.matter.form;
    let mor_pa = if is_wood(b, laws) { grain_pa(b, laws, "mor", WoodReg::Mor)? } else { strength(b, laws, "mor")? };
    // A round section d resists as a rectangle 3 pi d / 16 wide and d high: both have the modulus pi d^3 / 32.
    let width_m = if form.round { 3.0 * math::PI * form.t_m / 16.0 } else { form.w_m };
    let mid_span = bar_bend_n(mor_pa, width_m, form.t_m, span_m).ok_or_else(|| Missing("snap.section".into()))?;
    Ok(if one_end { mid_span / 4.0 } else { mid_span })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contact::contact;
    use we_contracts::keys::{MaterialKey, PropKey};
    use we_contracts::laws::LawSet;
    use we_contracts::matter::{Drive, Form, Limit, Matter};

    const KEEN: Edge = Edge { tip_m: 12.5e-6, angle_deg: 33.0, len_m: 0.05 };
    const DULL: Edge = Edge { tip_m: 190e-6, ..KEEN };
    #[test]
    fn an_edge_bites_by_its_stuff_and_its_work() {
        assert!((bite("iron", 1.0) - 1.0).abs() < 1e-12 && bite("iron", 0.8) < 1.0);
        assert!(bite("copper", 1.0) < 1.0 && bite("bronze", 1.0) > 1.0 && bite("steel", 1.0) > bite("bronze", 1.0));
        assert_eq!((bite("cloth", 1.0), bite("flint", 1.0)), (1.0, 1.0));
    }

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
    fn gaps<T>(names: &[&str]) -> Result<T, Gaps> {
        Err(names.iter().map(|&x| x.to_owned()).collect())
    }
    fn pushed(edge: &Edge, b: &Thing, force_n: f64, laws: &Laws) -> Option<Cut> {
        cut_by_force(&blade("flint"), edge, b, force_n, laws).unwrap()
    }
    fn struck(edge: &Edge, b: &Thing, energy_j: f64, laws: &Laws) -> Cut {
        cut_by_energy(&blade("flint"), edge, b, energy_j, laws).unwrap().unwrap()
    }

    fn flint_against(edge: &Edge, b: &Thing, laws: &Laws) -> Resistance {
        resistance(&blade("flint"), edge, b, laws).unwrap().unwrap()
    }

    #[test]
    fn a_push_on_dry_pine_agrees_with_the_hand_values() {
        ordinary(|laws| {
            let pine = block("wood_pine_red");
            near(hardness_pa(&pine, laws).unwrap(), 26.5e6, 0.005);
            near(elastic_pa(&pine, laws).unwrap(), 11.2e9, 1e-9);
            near(elastic_pa(&block("granite"), laws).unwrap(), 29e9, 1e-9);
            let r = flint_against(&KEEN, &pine, laws);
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
                let r = flint_against(&KEEN, &pine, laws);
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
        // Test table: the work of cutting green pine, which the shipped table lacks, is that of dry pine.
        let mut t = table().clone();
        let row = t.0.get_mut(&MaterialKey::new("wood_pine_red").unwrap()).unwrap();
        let cell = row[&PropKey::new("cut_j_m2").unwrap()].clone();
        row.insert(PropKey::new("cut_j_m2_wet").unwrap(), cell);
        let set = LawSet::default();
        let laws = Laws::new(&set, &t);
        let pine = block("wood_pine_red");
        let keen = pushed(&KEEN, &pine, PUSH_N, &laws).unwrap();
        assert!(pushed(&Edge { angle_deg: 80.0, ..KEEN }, &pine, PUSH_N, &laws).unwrap().depth_m < keen.depth_m);
        assert!(pushed(&KEEN, &wet(pine), PUSH_N, &laws).unwrap().depth_m > keen.depth_m);
    }

    #[test]
    fn a_wet_strength_without_a_number_is_a_gap_and_not_the_dry_one() {
        ordinary(|laws| {
            // Dry, this limestone snaps; with any water the law cannot tell.
            let bend = Drive::Bend { force_n: 1e7, span_m: 0.5, one_end: false };
            let mut stone = block("limestone");
            assert_eq!(contact(&blade("flint"), &stone, &bend, laws).first, Some(Limit::Snap));
            stone.water_kg_per_kg = 0.001;
            let out = contact(&blade("flint"), &stone, &bend, laws);
            assert_eq!((out.first, &out.b.thing, out.pieces.len()), (None, &stone, 0));
            assert_eq!(out.not_known, ["limestone.mor_wet"]);
            assert_eq!(hardness_pa(&stone, laws), gaps(&["limestone.hard_pa_wet"]));
            // Its wet stiffness was measured: 39.5 GPa * 31.1 / 33.2.
            near(elastic_pa(&stone, laws).unwrap(), 37.0e9, 1e-3);

            // The work of cutting was measured on air-dry wood: it holds below fibre saturation only.
            let press = Drive::Press { force_n: PUSH_N, with_edge: true };
            let mut knife = blade("flint");
            knife.matter.edge = Some(KEEN);
            let mut pine = block("wood_pine_red");
            pine.water_kg_per_kg = 0.12;
            assert_eq!(contact(&knife, &pine, &press, laws).first, Some(Limit::Cut));
            let out = contact(&knife, &wet(pine.clone()), &press, laws);
            assert_eq!((out.first, out.b.cut_m), (None, 0.0));
            assert_eq!(out.not_known, ["wood_pine_red.cut_j_m2_wet"]);
            // Stiffness has a green column: 16100 * 0.46^0.76 / (20300 * 0.46^0.83) = 0.837.
            near(elastic_pa(&wet(pine.clone()), laws).unwrap() / elastic_pa(&pine, laws).unwrap(), 0.837, 0.001);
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
            near(flint_against(&KEEN, &narrow, laws).len_m, 0.025, 1e-12);
            assert!(pushed(&KEEN, &narrow, 200.0, laws).unwrap().depth_m > pushed(&KEEN, &block("wood_pine_red"), 200.0, laws).unwrap().depth_m);
        });
    }

    #[test]
    fn a_blade_no_harder_than_its_target_does_not_go_in() {
        ordinary(|laws| {
            let pine = block("wood_pine_red");
            for soft in [blade("wood_pine_red"), wet(blade("wood_pine_red"))] {
                assert_eq!(cut_by_force(&soft, &KEEN, &pine, 100.0 * PUSH_N, laws), Ok(None));
                assert_eq!(cut_by_energy(&soft, &KEEN, &pine, 100.0 * BLOW_J, laws), Ok(None));
            }
            let mut stake = blade("wood_pine_red");
            stake.matter.edge = Some(KEEN);
            let out = contact(&stake, &pine, &Drive::Press { force_n: PUSH_N, with_edge: true }, laws);
            assert_eq!((out.first, out.b.cut_m, out.not_known), (None, 0.0, vec!["edge.wear".to_owned()]));
        });
    }

    #[test]
    fn a_crushed_tip_meets_the_target_with_its_new_width() {
        ordinary(|laws| {
            let pine = block("wood_pine_red");
            // Oak, 69.3 MPa: crushed at once. 8040 N/m = 1.62 (837 + 5.82e6 d), tip 8040 / 69.3e6.
            let oak = cut_by_force(&blade("wood_oak_white"), &KEEN, &pine, PUSH_N, laws).unwrap().unwrap();
            near(oak.depth_m, 0.71e-3, 0.01);
            near(oak.tip_m, 1.16e-4, 0.01);
            assert!(oak.depth_m < 0.7 * pushed(&KEEN, &pine, PUSH_N, laws).unwrap().depth_m, "{oak:?}");

            // Limestone holds for the first 4.7 mm: the light blow ends before, the hard one after.
            for mat in ["wood_oak_white", "limestone"] {
                let a = blade(mat);
                let r = resistance(&a, &KEEN, &pine, laws).unwrap().unwrap();
                for energy_j in [0.2, BLOW_J] {
                    let blow = cut_by_energy(&a, &KEEN, &pine, energy_j, laws).unwrap().unwrap();
                    // An edge that had this tip from the start meets the same force at this depth.
                    let worn = flint_against(&Edge { tip_m: blow.tip_m, ..KEEN }, &pine, laws);
                    near(worn.per_m(blow.depth_m) * worn.len_m, blow.force_n, 1e-9);
                    // The work of slowly rising pushes down to the depth of the blow.
                    let start = r.per_m(0.0) * r.len_m;
                    let (mut work, mut last) = (0.0, (start, 0.0));
                    for i in 1..=100_u32 {
                        let f = start + (blow.force_n - start) * f64::from(i) / 100.0;
                        let d = cut_by_force(&a, &KEEN, &pine, f, laws).unwrap().unwrap().depth_m;
                        work += (f + last.0) / 2.0 * (d - last.1);
                        last = (f, d);
                    }
                    near(last.1, blow.depth_m, 1e-9);
                    near(work, energy_j, 1e-5);
                }
            }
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
            let cut = |b: &Thing| cut_by_force(&blade("flint"), &KEEN, b, PUSH_N, laws);
            assert_eq!(cut(&block("hide")), gaps(&["hide.cut_j_m2", "hide.comp_perp", "hide.hard_pa"]), "all of them, not the first");
            assert_eq!(cut(&block("wood_oak_white")), gaps(&["wood_oak_white.cut_j_m2"]));
            assert_eq!(cut_by_energy(&blade("hide"), &KEEN, &block("wood_pine_red"), BLOW_J, laws), gaps(&["hide.hard_pa"]));
            assert_eq!(break_n(&block("hide"), 0.5, false, laws), gaps(&["hide.mor"]));
            assert!(break_n(&block("adobe"), 0.5, false, laws).is_ok());
            assert_eq!(break_n(&wet(block("adobe")), 0.5, false, laws), gaps(&["adobe.mor_wet"]));
            assert_eq!(break_n(&block("adobe"), f64::INFINITY, false, laws), gaps(&["snap.section"]));
            // A log of no named species breaks dry; how much weaker it is wet depends on what wood it is.
            assert!(break_n(&block("log"), 0.5, false, laws).is_ok());
            assert_eq!(break_n(&wet(block("log")), 0.5, false, laws), gaps(&["log.hardwood"]));
            // It is wood all the same: its hardness asks for the kind of wood, not for the number of a stone.
            for mat in ["log", "wood"] {
                assert_eq!(hardness_pa(&block(mat), laws), Err(vec![format!("{mat}.hardwood")]));
                assert!(elastic_pa(&block(mat), laws).is_ok(), "{mat}");
            }
            // The work of cutting Scots pine was measured on air-dry wood; what else a cut into it needs is not known.
            let mut scots = block("wood_pine_scots");
            scots.water_kg_per_kg = 0.12;
            assert_eq!(cut(&scots), gaps(&["wood_pine_scots.g", "wood_pine_scots.hardwood"]));
            assert_eq!(break_n(&wet(scots), 0.5, false, laws), gaps(&["wood_pine_scots.mor", "wood_pine_scots.g", "wood_pine_scots.hardwood"]));
        });
        // The work of cutting alone is not enough: the pressure on the faces is a gap of its own.
        let mut t = table().clone();
        let cell = table().0[&MaterialKey::new("wood_pine_red").unwrap()][&PropKey::new("cut_j_m2").unwrap()].clone();
        t.0.entry(MaterialKey::new("wood_like").unwrap()).or_default().insert(PropKey::new("cut_j_m2").unwrap(), cell);
        let set = LawSet::default();
        let laws = Laws::new(&set, &t);
        assert!(!is_wood(&block("wood_like"), &laws), "a name is not a number");
        assert_eq!(cut_by_force(&blade("flint"), &KEEN, &block("wood_like"), PUSH_N, &laws), gaps(&["wood_like.comp_perp", "wood_like.hard_pa"]));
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
            // Flint, small beams of 37.9 to 49.24 MPa: 2 * 43.57e6 * 0.02 * 0.01^2 / (3 * 0.15).
            near(break_n(&thing("flint", 0.2, 0.02, 0.01), 0.15, false, laws).unwrap(), 387.3, 1e-3);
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
