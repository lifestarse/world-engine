//! The contact law: strike energy, peak force, and which limit gives first \[NEW\].
//!
//! A blow brings E = m v^2 / 2. Its force is the lower of two: the elastic one (Hertz) and the one at which the softer
//! side is crushed. Hertz alone is only an upper bound for stone. Of the limits that this force reaches, the one with
//! the lowest force gives, and the others are not reached any more. A flake also takes energy: where the blow brings
//! its force but not its energy, no piece comes off, and the higher limits are still not reached. No joule is spent
//! twice: the dent that the softer side keeps is paid first, and the flake gets what is left of the blow.
//!
//! Limits of this law:
//! - the struck thing is taken as held fast; a loose one moves away and takes less;
//! - the radius of a contact is half the least extent of a thing \[NEW\], and one Poisson ratio (stone) serves all;
//! - a press leaves a dent at any force: the elastic part that springs back is not subtracted;
//! - where a split or a flake gives, the softer side keeps the dent of that force, unless it is the side that came apart:
//!   the pressed spot of that one goes with the break, and no dent is told for it. Where that is the core, its crushing
//!   is not charged beside the need of the flake: that need rests on the whole energy of measured blows;
//! - a blow or press with the edge first only cuts; whether it also splits the target or breaks the blade is not judged;
//! - an edge shorter than the target is wide does not part it: the slit is told by its depth, its length is a gap;
//! - the angle of a rim after a flake is not known: the core keeps the old one, and the gap is named. An edge that
//!   the core had is no longer told, and that gap is named too;
//! - the flake law is one of stone: a blow at the rim of wood is a blow like any other;
//! - the bare hand is not a thing here; it comes with the movements, in the next branch.
//!
//! The things and the drive are taken as checked (`ContactTry`).

use super::edge::{break_n, cut_by_energy, cut_by_force, dent_m, elastic_pa, hardness_pa, is_wood, strength, Cut};
use super::flake::{flake, fresh_edge, FlakeNeed};
use super::{known, name, Gaps};
use we_contracts::laws::{Laws, Missing, Num};
use we_contracts::matter::{After, ContactOut, Drive, Edge, Form, Limit, Matter, Thing};
use we_core::math::{cbrt, powf, sqrt, PI};

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum Side {
    A,
    B,
}

/// A limit that a blow can reach. A press reaches the splits only.
enum Gives {
    /// The edge of the piece; None = it crumbles.
    Flake(FlakeNeed, Option<Edge>),
    Split(Side),
}

/// Energy of a blow, J (law 1): the wet tool and the hand that holds it, E = m v^2 / 2.
pub fn strike_energy_j(tool: &Thing, body_kg: f64, speed_m_s: f64, laws: &Laws) -> f64 {
    let kg = tool.kg * (1.0 + tool.water_kg_per_kg) + laws.num(Num::HandShare) * body_kg;
    kg * speed_m_s * speed_m_s / 2.0
}

/// What happens when `a` meets `b`. Where a limit that applies lacks a number, nothing is changed, `first` is None
/// and the number is named in `not_known`: the next limit is never taken for the first.
///
/// `peak_n` of a blow is the force it reaches against a contact that holds, that of a press the force it was given;
/// where a split or a flake gave, the force rose no higher than that limit.
pub fn contact(a: &Thing, b: &Thing, d: &Drive, laws: &Laws) -> ContactOut {
    let whole = |t: &Thing| After { thing: t.clone(), dent_m: 0.0, cut_m: 0.0 };
    let mut out = ContactOut { first: None, energy_j: None, peak_n: None, a: whole(a), b: whole(b), pieces: Vec::new(), fines_kg: 0.0, not_known: Vec::new() };
    match *d {
        Drive::Blow { speed_m_s, body_kg, rim_m, with_edge } => {
            let energy_j = strike_energy_j(a, body_kg, speed_m_s, laws);
            out.energy_j = Some(energy_j);
            if with_edge {
                cut(&mut out, a, |edge| cut_by_energy(a, edge, b, energy_j, laws), laws);
            } else {
                blow(&mut out, a, b, energy_j, rim_m, laws);
            }
        }
        Drive::Press { force_n, with_edge } => {
            out.peak_n = Some(force_n);
            if with_edge {
                cut(&mut out, a, |edge| cut_by_force(a, edge, b, force_n, laws), laws);
            } else {
                press(&mut out, a, b, force_n, laws);
            }
        }
        Drive::Bend { force_n, span_m, one_end } => {
            out.peak_n = Some(force_n);
            bend(&mut out, b, force_n, span_m, one_end, laws);
        }
    }
    out
}

/// Radius of a thing where it is touched: half its least extent.
fn radius_m(t: &Thing) -> f64 {
    t.matter.form.t_m / 2.0
}

/// Radius of the contact of two round bodies: 1/R = 1/Ra + 1/Rb.
fn contact_radius_m(a: &Thing, b: &Thing) -> f64 {
    1.0 / (1.0 / radius_m(a) + 1.0 / radius_m(b))
}

/// Stiffness of the pair: 1/E* = sum of (1 - nu^2) / E.
fn pair_elastic_pa(a: &Thing, b: &Thing, laws: &Laws, gaps: &mut Gaps) -> Option<f64> {
    let (ea, eb) = (known(elastic_pa(a, laws), gaps), known(elastic_pa(b, laws), gaps));
    let nu = laws.num(Num::PoissonStone);
    Some(1.0 / ((1.0 - nu * nu) * (1.0 / ea? + 1.0 / eb?)))
}

/// The side that is dented, with its hardness; of two equal ones the struck one.
fn softer(a: &Thing, b: &Thing, laws: &Laws, gaps: &mut Gaps) -> Option<(Side, f64)> {
    let (ha, hb) = (known(hardness_pa(a, laws), gaps), known(hardness_pa(b, laws), gaps));
    let (ha, hb) = (ha?, hb?);
    Some(if ha < hb { (Side::A, ha) } else { (Side::B, hb) })
}

/// Largest force of an elastic blow (Hertz): F = (5 E / 2)^(3/5) k^(2/5), k = 4/3 E* sqrt(R).
fn elastic_n(energy_j: f64, r_m: f64, pair_pa: f64) -> f64 {
    let k = 4.0 / 3.0 * pair_pa * sqrt(r_m);
    powf(2.5 * energy_j, 0.6) * powf(k, 0.4)
}

/// Largest force of a blow that is spent on a round dent of constant hardness: F = 2 sqrt(pi R H E).
fn crushing_n(energy_j: f64, r_m: f64, hard_pa: f64) -> f64 {
    2.0 * sqrt(PI * r_m * hard_pa * energy_j)
}

/// Force that splits a lump between two points: F = sigma D^2 / 0.9, D = its least extent.
fn split_n(t: &Thing, laws: &Laws) -> Result<f64, Missing> {
    let d = t.matter.form.t_m;
    Ok(strength(t, laws, "tens_split")? * d * d / laws.num(Num::PointLoad))
}

/// The split limit of each side that is not wood, with its force; the struck thing comes first.
fn splits(a: &Thing, b: &Thing, laws: &Laws, gaps: &mut Gaps) -> Vec<(f64, Side)> {
    let mut limits = Vec::new();
    for (side, t) in [(Side::B, b), (Side::A, a)] {
        if !is_wood(t, laws) {
            if let Some(n) = known(split_n(t, laws), gaps) {
                limits.push((n, side));
            }
        }
    }
    limits
}

/// A press without the edge: the side with the lowest split limit that the force reaches comes apart. The force rose up
/// to that limit, or to its full size if it reaches none, and the softer side is dented by it.
fn press(out: &mut ContactOut, a: &Thing, b: &Thing, force_n: f64, laws: &Laws) {
    let mut gaps = Vec::new();
    let soft = softer(a, b, laws, &mut gaps);
    let limits = splits(a, b, laws, &mut gaps);
    let (Some((soft_side, hard_pa)), true) = (soft, gaps.is_empty()) else {
        out.not_known = gaps;
        return;
    };
    let (reached_n, apart) = match limits.into_iter().filter(|(n, _)| *n <= force_n).min_by(|x, y| x.0.total_cmp(&y.0)) {
        Some((n, side)) => {
            split(out, side, laws);
            (n, Some(side))
        }
        None => (force_n, None),
    };
    if apart != Some(soft_side) {
        dent(out, soft_side, a, b, reached_n, hard_pa);
    }
}

/// A blow without the edge.
fn blow(out: &mut ContactOut, a: &Thing, b: &Thing, energy_j: f64, rim_m: Option<f64>, laws: &Laws) {
    let mut gaps = Vec::new();
    let r_m = contact_radius_m(a, b);
    let pair = pair_elastic_pa(a, b, laws, &mut gaps);
    let soft = softer(a, b, laws, &mut gaps);
    out.peak_n = pair.zip(soft).map(|(pair_pa, (_, hard_pa))| elastic_n(energy_j, r_m, pair_pa).min(crushing_n(energy_j, r_m, hard_pa)));

    // Every limit that applies, with its force. On a tie the flake comes first, then the struck thing.
    let mut limits: Vec<(f64, Gives)> = Vec::new();
    if let Some(depth_m) = rim_m.filter(|_| !is_wood(b, laws)) {
        match b.matter.rim_deg {
            None => name(&mut gaps, "b.rim_deg"),
            Some(rim_deg) => match known(flake(b, rim_deg, depth_m, laws), &mut gaps) {
                Some(Some(need)) => {
                    let edge = if need.coarse { None } else { known(fresh_edge(b, need.form.l_m, laws), &mut gaps) };
                    limits.push((need.need_n, Gives::Flake(need, edge)));
                }
                // The rim law does not hold for so large a piece; the split law is the one that applies.
                Some(None) => name(&mut out.not_known, "flake.half_of_core"),
                None => {}
            },
        }
    }
    limits.extend(splits(a, b, laws, &mut gaps).into_iter().map(|(n, side)| (n, Gives::Split(side))));
    for gap in &gaps {
        name(&mut out.not_known, gap);
    }
    let (Some(peak), Some(pair_pa), Some((soft_side, hard_pa)), true) = (out.peak_n, pair, soft, gaps.is_empty()) else {
        return;
    };

    // The dent that the softer side keeps up to this force, as its work: None if that side came apart, or if the contact
    // was elastic and springs back.
    let kept_dent_j = |n: f64, apart: Option<Side>| if apart == Some(soft_side) { None } else { dent_work_j(n, r_m, hard_pa, pair_pa) };
    // What is left for the flake at its force, once that dent is paid.
    let left_j = |n: f64| energy_j - kept_dent_j(n, Some(Side::B)).unwrap_or(0.0);
    let (reached_n, apart) = match limits.into_iter().filter(|(n, _)| *n <= peak).min_by(|x, y| x.0.total_cmp(&y.0)) {
        Some((n, Gives::Flake(need, edge))) if left_j(n) >= need.need_j => {
            detach(out, b, &need, edge, left_j(n), laws);
            (n, Some(Side::B))
        }
        Some((n, Gives::Split(side))) => {
            split(out, side, laws);
            (n, Some(side))
        }
        // Nothing comes off: no limit is reached, or the energy for the flake is short.
        _ => (peak, None),
    };
    if kept_dent_j(reached_n, apart).is_some() {
        dent(out, soft_side, a, b, reached_n, hard_pa);
    }
}

/// Work of the dent in the softer side when a blow reaches this force: half of force times depth. None = that side is
/// not crushed: the same work would bring no higher force to an elastic contact.
fn dent_work_j(force_n: f64, r_m: f64, hard_pa: f64, pair_pa: f64) -> Option<f64> {
    let work_j = force_n * dent_m(force_n, r_m, hard_pa) / 2.0;
    (elastic_n(work_j, r_m, pair_pa) > force_n).then_some(work_j)
}

/// The piece leaves the rim of `b`: whole, or as grains when the stone is coarse or the blow too hard. More energy
/// never makes it bigger. `left_j` = energy of the blow without what the dent of the other side took.
fn detach(out: &mut ContactOut, b: &Thing, need: &FlakeNeed, edge: Option<Edge>, left_j: f64, laws: &Laws) {
    let limit = if need.coarse {
        Limit::Crumble
    } else if left_j > need.need_j + laws.num(Num::CrushExcessJ) {
        Limit::Crush
    } else {
        Limit::Flake
    };
    out.first = Some(limit);
    match edge {
        Some(edge) if limit == Limit::Flake => {
            let matter = Matter { mat: b.matter.mat.clone(), form: need.form, edge: Some(edge), rim_deg: None };
            out.pieces.push(Thing { kg: need.kg, water_kg_per_kg: b.water_kg_per_kg, matter });
        }
        _ => out.fines_kg = need.kg,
    }
    // The core loses mass and shrinks evenly, so that its density stays \[NEW\].
    let core = &mut out.b.thing;
    core.kg = b.kg - need.kg;
    let shrink = cbrt(core.kg / b.kg);
    let form = b.matter.form;
    core.matter.form = Form { l_m: form.l_m * shrink, w_m: form.w_m * shrink, t_m: form.t_m * shrink, round: form.round };
    name(&mut out.not_known, &format!("{limit}.rim_deg"));
    // What the blow left of an edge of the core is not known.
    if core.matter.edge.take().is_some() {
        name(&mut out.not_known, &format!("{limit}.edge"));
    }
}

/// The lump of a side comes apart into halves.
fn split(out: &mut ContactOut, side: Side, laws: &Laws) {
    out.first = Some(Limit::Split);
    part(out, side, 0.5, Limit::Split, laws);
}

/// Parts the thing of a side across its longest extent: this share of it leaves as a piece. Which part keeps an edge
/// that it had, and the angle of the new rims, are not known.
fn part(out: &mut ContactOut, side: Side, share: f64, limit: Limit, laws: &Laws) {
    let slot = match side {
        Side::A => &mut out.a,
        Side::B => &mut out.b,
    };
    let whole = slot.thing.clone();
    let form = whole.matter.form;
    let one = |kg: f64, l_m: f64| {
        // A stick stays round across its length; a split lump does not.
        let round = form.round && limit != Limit::Split && l_m >= form.w_m;
        let matter = Matter { mat: whole.matter.mat.clone(), form: Form::sorted(l_m, form.w_m, form.t_m, round), edge: None, rim_deg: None };
        Thing { kg, water_kg_per_kg: whole.water_kg_per_kg, matter }
    };
    let (off_kg, off_m) = (whole.kg * share, form.l_m * share);
    slot.thing = one(whole.kg - off_kg, form.l_m - off_m);
    out.pieces.push(one(off_kg, off_m));
    if !is_wood(&whole, laws) {
        name(&mut out.not_known, &format!("{limit}.rim_deg"));
    }
    if whole.matter.edge.is_some() {
        name(&mut out.not_known, &format!("{limit}.edge"));
    }
}

/// The softer side takes a dent; it is what gave first only if nothing came apart. Beyond half of the thinner thing the
/// round tip is sunk or the dented thing gone through: the depth stops there and the gap is named.
fn dent(out: &mut ContactOut, side: Side, a: &Thing, b: &Thing, force_n: f64, hard_pa: f64) {
    let half_m = radius_m(a).min(radius_m(b));
    let depth_m = dent_m(force_n, contact_radius_m(a, b), hard_pa);
    if depth_m > half_m {
        name(&mut out.not_known, "dent.deeper_than_half");
    }
    out.first = out.first.or(Some(Limit::Dent));
    let slot = match side {
        Side::A => &mut out.a,
        Side::B => &mut out.b,
    };
    slot.dent_m = depth_m.min(half_m);
}

/// The edge of `a` lands on `b`, driven by `drive`.
fn cut(out: &mut ContactOut, a: &Thing, drive: impl FnOnce(&Edge) -> Result<Option<Cut>, Gaps>, laws: &Laws) {
    let Some(edge) = &a.matter.edge else {
        return name(&mut out.not_known, "a.edge");
    };
    match known(drive(edge), &mut out.not_known) {
        None => {}
        // It does not enter; what that does to the edge has no number.
        Some(None) => name(&mut out.not_known, "edge.wear"),
        Some(Some(c)) => enter(out, &c, laws),
    }
}

/// The edge went in. A cut through is as deep as the thing was thick; it parts the thing only when the edge spans its
/// width. A shorter edge leaves a slit in a whole thing, and that the slit is shorter is named.
fn enter(out: &mut ContactOut, c: &Cut, laws: &Laws) {
    out.first = Some(Limit::Cut);
    out.peak_n = Some(c.force_n);
    out.b.cut_m = c.depth_m;
    if let Some(edge) = &mut out.a.thing.matter.edge {
        edge.tip_m = c.tip_m;
    }
    name(&mut out.not_known, "edge.wear");
    if c.beyond_blade {
        name(&mut out.not_known, "cut.deeper_than_blade");
    }
    if c.through {
        let width_m = out.b.thing.matter.form.w_m;
        if out.a.thing.matter.edge.is_some_and(|edge| edge.len_m >= width_m) {
            part(out, Side::B, 0.5, Limit::Cut, laws);
        } else {
            name(&mut out.not_known, "cut.shorter_than_target");
        }
    }
}

/// `b` is bent: at mid-span it breaks into halves, held at one end the free length comes off.
fn bend(out: &mut ContactOut, b: &Thing, force_n: f64, span_m: f64, one_end: bool, laws: &Laws) {
    let l_m = b.matter.form.l_m;
    let share = if one_end { span_m / l_m } else { 0.5 };
    if b.kg * share >= b.kg || l_m * share >= l_m {
        // The whole length is free: there is no held end to break from.
        return name(&mut out.not_known, "snap.nothing_held");
    }
    if known(break_n(b, span_m, one_end, laws), &mut out.not_known).is_some_and(|need_n| force_n >= need_n) {
        out.first = Some(Limit::Snap);
        part(out, Side::B, share, Limit::Snap, laws);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::materials::table;
    use we_contracts::keys::{MaterialKey, PropKey};
    use we_contracts::laws::LawSet;
    use we_contracts::space::{MaterialTable, PropValue};
    use we_contracts::validate::Record;

    /// Speed of a hard one-handed strike of a grown person, m/s.
    const HARD: f64 = 4.022;

    fn key(mat: &str) -> MaterialKey {
        MaterialKey::new(mat).unwrap()
    }
    fn thing(mat: &str, kg: f64, l_m: f64, w_m: f64, t_m: f64) -> Thing {
        Thing { kg, water_kg_per_kg: 0.0, matter: Matter { mat: key(mat), form: Form { l_m, w_m, t_m, round: false }, edge: None, rim_deg: None } }
    }
    /// A ball of this diameter.
    fn cobble(mat: &str, rho: f64, d_m: f64) -> Thing {
        let mut t = thing(mat, rho * PI / 6.0 * d_m * d_m * d_m, d_m, d_m, d_m);
        t.matter.form.round = true;
        t
    }
    fn hammer() -> Thing {
        thing("flint", 0.6, 0.076, 0.076, 0.076)
    }
    fn core() -> Thing {
        let mut t = thing("flint", 2.0, 0.14, 0.10, 0.08);
        t.matter.rim_deg = Some(75.0);
        t
    }
    fn blade() -> Thing {
        let mut t = thing("flint", 0.05, 0.06, 0.05, 0.01);
        t.matter.edge = Some(Edge { tip_m: 12.5e-6, angle_deg: 33.0, len_m: 0.05 });
        t
    }
    fn beam() -> Thing {
        thing("wood_pine_red", 5.0, 1.0, 0.1, 0.1)
    }
    fn stick() -> Thing {
        let mut t = thing("wood_pine_red", 0.06, 0.4, 0.02, 0.02);
        t.matter.form.round = true;
        t
    }
    fn strike(speed_m_s: f64, rim_m: Option<f64>) -> Drive {
        Drive::Blow { speed_m_s, body_kg: 75.0, rim_m, with_edge: false }
    }

    /// Meets under a table; whatever happens, the answer is a valid record and no mass is lost or made.
    fn meet_in(t: &MaterialTable, a: &Thing, b: &Thing, d: &Drive) -> ContactOut {
        let out = contact(a, b, d, &Laws::new(&LawSet::default(), t));
        assert!(out.errors().is_empty(), "{:?} in {out:?}", out.errors());
        balanced(a, b, &out);
        out
    }
    fn balanced(a: &Thing, b: &Thing, out: &ContactOut) {
        let after = out.a.thing.kg + out.b.thing.kg + out.pieces.iter().map(|p| p.kg).sum::<f64>() + out.fines_kg;
        assert!((after - a.kg - b.kg).abs() < 1e-12, "{after} kg after, {} before", a.kg + b.kg);
    }
    fn meet(a: &Thing, b: &Thing, d: &Drive) -> ContactOut {
        meet_in(table(), a, b, d)
    }
    /// The embedded table with another value in one existing cell.
    fn table_with(mat: &str, prop: &str, v: PropValue) -> MaterialTable {
        let mut t = table().clone();
        t.0.get_mut(&key(mat)).unwrap().get_mut(&PropKey::new(prop).unwrap()).unwrap().v = v;
        t
    }
    fn untouched(a: &Thing, b: &Thing, out: &ContactOut) {
        assert_eq!(out.first, None, "{out:?}");
        for (was, is) in [(a, &out.a), (b, &out.b)] {
            assert_eq!((was, 0.0, 0.0), (&is.thing, is.dent_m, is.cut_m));
        }
        assert!(out.pieces.is_empty() && out.fines_kg == 0.0, "{out:?}");
    }
    fn near(x: f64, want: f64, share: f64) {
        assert!((x / want - 1.0).abs() < share, "{x} against {want}");
    }

    #[test]
    fn a_hard_strike_lies_in_the_measured_band() {
        let set = LawSet::default();
        let laws = Laws::new(&set, table());
        let e = strike_energy_j(&hammer(), 75.0, HARD, &laws);
        assert!((4.4..=10.1).contains(&e), "{e} J");
        near(e, 8.31, 0.001);
        let mut wet = hammer();
        wet.water_kg_per_kg = 0.5;
        near(strike_energy_j(&wet, 75.0, HARD, &laws) - e, 0.3 * HARD * HARD / 2.0, 1e-9);
    }

    /// 0.6 kg at 4 m/s, R 40 mm, E* 35 GPa: 43 kN by hand, and the work done up to that force is the energy.
    #[test]
    fn the_elastic_force_agrees_with_an_independent_calculation() {
        let (energy, r, pair) = (0.6 * 16.0 / 2.0, 0.04, 35e9);
        let f = elastic_n(energy, r, pair);
        near(f, 43.2e3, 0.002);
        let k = 4.0 / 3.0 * pair * sqrt(r);
        let depth = powf(f / k, 2.0 / 3.0);
        let steps = 10_000_u32;
        let dx = depth / f64::from(steps);
        let work: f64 = (0..steps).map(|i| k * powf((f64::from(i) + 0.5) * dx, 1.5) * dx).sum();
        near(work, energy, 1e-6);
    }

    #[test]
    fn wood_is_crushed_before_the_elastic_force_is_reached() {
        let (a, b) = (hammer(), beam());
        let out = meet(&a, &b, &strike(HARD, None));
        let set = LawSet::default();
        let laws = Laws::new(&set, table());
        let r = contact_radius_m(&a, &b);
        near(r, 0.038 * 0.05 / 0.088, 1e-9);
        let energy = out.energy_j.unwrap();
        let elastic = elastic_n(energy, r, pair_elastic_pa(&a, &b, &laws, &mut Vec::new()).unwrap());
        let peak = out.peak_n.unwrap();
        assert!(peak < elastic, "{peak} N against {elastic} N");
        assert_eq!((out.first, out.a.dent_m), (Some(Limit::Dent), 0.0));
        // The force rises evenly with the depth of the dent: the work is half of the product.
        near(peak * out.b.dent_m / 2.0, energy, 1e-9);
        assert!(out.not_known.is_empty(), "{:?}", out.not_known);

        // The wood is the hammer: it still takes the dent.
        let turned = meet(&b, &a, &strike(HARD, None));
        assert!(turned.a.dent_m > 0.0 && turned.b.dent_m == 0.0, "{turned:?}");
    }

    #[test]
    fn a_small_cobble_splits_and_a_large_one_does_not() {
        let small = cobble("limestone", 2250.0, 0.06);
        let out = meet(&hammer(), &small, &strike(HARD, None));
        assert_eq!((out.first, out.pieces.len()), (Some(Limit::Split), 1));
        assert_eq!((out.b.thing.kg, out.pieces[0].kg), (small.kg / 2.0, small.kg / 2.0));
        assert_eq!(out.b.thing.matter.form, Form { l_m: 0.06, w_m: 0.06, t_m: 0.03, round: false });
        assert_eq!(out.b.thing, out.pieces[0]);
        assert_eq!(out.not_known, ["split.rim_deg"]);
        assert_eq!(out.a.thing, hammer());

        let large = cobble("limestone", 2250.0, 0.10);
        let out = meet(&hammer(), &large, &strike(HARD, None));
        untouched(&hammer(), &large, &out);
        assert!(out.not_known.is_empty(), "{:?}", out.not_known);
    }

    #[test]
    fn a_soft_hammer_splits_before_a_flint_one() {
        let target = thing("flint", 8.0, 0.2, 0.15, 0.15);
        let soft = cobble("limestone", 2250.0, 0.06);
        let out = meet(&soft, &target, &strike(HARD, None));
        assert_eq!((out.first, &out.b.thing), (Some(Limit::Split), &target));
        assert_eq!(out.a.thing.kg, soft.kg / 2.0);
        let hard = cobble("flint", 2560.0, 0.06);
        untouched(&hard, &target, &meet(&hard, &target, &strike(HARD, None)));
    }

    #[test]
    fn the_flake_gives_first_and_more_energy_never_makes_it_bigger() {
        // This hammer splits at a far higher force than the rim of the core.
        let a = cobble("limestone", 2250.0, 0.075);
        let rim = Some(0.006);
        untouched(&a, &core(), &meet(&a, &core(), &strike(1.0, rim)));

        let out = meet(&a, &core(), &strike(HARD, rim));
        assert_eq!((out.first, out.pieces.len(), out.fines_kg), (Some(Limit::Flake), 1, 0.0));
        let piece = &out.pieces[0];
        assert!(piece.kg > 0.0 && piece.kg < core().kg / 2.0);
        assert!(piece.matter.edge.is_some_and(|e| e.len_m == piece.matter.form.l_m && e.tip_m > 0.0));
        let (was, is) = (core().matter.form, out.b.thing.matter.form);
        assert!(is.l_m < was.l_m && is.w_m < was.w_m && is.t_m < was.t_m);
        near(is.l_m * is.w_m * is.t_m / (was.l_m * was.w_m * was.t_m), out.b.thing.kg / core().kg, 1e-12);
        assert_eq!(out.not_known, ["flake.rim_deg"]);
        // Up to the force of the flake the contact of the two stones is elastic: no dent.
        assert_eq!((out.a.dent_m, out.b.dent_m), (0.0, 0.0));

        for speed in [6.0, 9.0] {
            let hard = meet(&a, &core(), &strike(speed, rim));
            assert_eq!((hard.first, hard.pieces.len()), (Some(Limit::Crush), 0), "{speed} m/s");
            assert_eq!(hard.fines_kg, piece.kg, "{speed} m/s");
        }

        // The same blow away from the rim takes no flake.
        let away = meet(&hammer(), &core(), &strike(HARD, None));
        untouched(&hammer(), &core(), &away);
        assert!(away.not_known.is_empty(), "{:?}", away.not_known);
    }

    #[test]
    fn a_rim_without_an_angle_is_a_gap_and_not_a_blow_away_from_the_rim() {
        let small = cobble("limestone", 2250.0, 0.06);
        let half = meet(&hammer(), &small, &strike(HARD, None)).b.thing;
        for b in [half, small] {
            let out = meet(&hammer(), &b, &strike(HARD, Some(0.002)));
            untouched(&hammer(), &b, &out);
            assert_eq!(out.not_known, ["b.rim_deg"]);
        }
    }

    #[test]
    fn the_rim_of_wood_is_dented_like_the_rest_of_it() {
        let mut b = beam();
        for rim_deg in [None, Some(75.0)] {
            b.matter.rim_deg = rim_deg;
            let out = meet(&hammer(), &b, &strike(HARD, Some(0.006)));
            assert_eq!(out, meet(&hammer(), &b, &strike(HARD, None)), "{rim_deg:?}");
            assert_eq!((out.first, out.not_known.len()), (Some(Limit::Dent), 0), "{rim_deg:?}");
        }
    }

    #[test]
    fn an_edge_of_the_core_is_not_told_after_its_rim_gave() {
        let mut b = core();
        b.matter.edge = Some(Edge { tip_m: 1e-4, angle_deg: 60.0, len_m: 0.14 });
        for (speed, limit) in [(3.0, Limit::Flake), (9.0, Limit::Crush)] {
            let out = meet(&hammer(), &b, &strike(speed, Some(0.006)));
            assert_eq!((out.first, out.b.thing.matter.edge), (Some(limit), None), "{speed} m/s");
            assert_eq!(out.not_known, [format!("{limit}.rim_deg"), format!("{limit}.edge")], "{speed} m/s");
        }
    }

    /// A log of no named species is wood without the hardwood flag: struck or cut it asks for that flag alone and not
    /// for the numbers of a stone, and a broken one has no rim.
    #[test]
    fn a_log_of_unknown_kind_is_still_wood() {
        let log = |t: Thing| Thing { matter: Matter { mat: key("log"), ..t.matter.clone() }, ..t };
        let out = meet(&hammer(), &log(beam()), &strike(HARD, None));
        untouched(&hammer(), &log(beam()), &out);
        assert_eq!(out.not_known, ["log.hardwood"]);
        let out = meet(&blade(), &log(beam()), &Drive::Press { force_n: 402.0, with_edge: true });
        assert_eq!(out.not_known, ["log.cut_j_m2", "log.hardwood"]);
        let out = meet(&hammer(), &log(stick()), &Drive::Bend { force_n: 2000.0, span_m: 0.3, one_end: false });
        assert_eq!((out.first, out.not_known.len()), (Some(Limit::Snap), 0));
    }

    /// The flake of this flat core needs 5.6 kN and 4.3 J, its split 19.4 kN: blows of 2 to 2.85 m/s bring the force
    /// of the split before the energy of the flake.
    #[test]
    fn a_blow_too_weak_for_the_flake_does_not_split_the_core_instead() {
        let mut b = thing("flint", 0.768, 0.15, 0.10, 0.02);
        b.matter.rim_deg = Some(75.0);
        let set = LawSet::default();
        let split = split_n(&b, &Laws::new(&set, table())).unwrap();
        let (mut phases, mut short) = (Vec::new(), 0);
        for step in 10..=120_u32 {
            let speed = f64::from(step) / 20.0;
            let out = meet(&hammer(), &b, &strike(speed, Some(0.010)));
            if out.first.is_none() {
                untouched(&hammer(), &b, &out);
                assert!(out.not_known.is_empty(), "{speed} m/s: too weak, not unknown: {:?}", out.not_known);
                short += u32::from(out.peak_n.unwrap() > split);
            }
            if phases.last() != Some(&out.first) {
                phases.push(out.first);
            }
        }
        assert_eq!(phases, [None, Some(Limit::Flake), Some(Limit::Crush)]);
        assert!(short > 0, "no blow had the force of the split without the energy of the flake");
        // Away from the rim there is no flake, and a blow of that window does split the core.
        assert_eq!(meet(&hammer(), &b, &strike(2.5, None)).first, Some(Limit::Split));
    }

    fn wooden_hammer() -> Thing {
        let mut a = thing("wood_pine_red", 0.4, 0.076, 0.076, 0.076);
        a.matter.form.round = true;
        a
    }

    /// The flake takes 2.9 kN and 2.2 J, the dent of the wood at that force 1.3 J more. At 2.5 m/s the wood brings
    /// 4.1 kN and 2.6 J: force enough, energy for the flake alone, but not for both.
    #[test]
    fn a_wooden_hammer_is_dented_until_the_flake_comes_off() {
        let a = wooden_hammer();
        let at = |speed| meet(&a, &core(), &strike(speed, Some(0.006)));
        let mut last_m = 0.0;
        for speed in [1.0, 2.0, 2.5] {
            let out = at(speed);
            assert_eq!((out.first, &out.b.thing, out.pieces.len()), (Some(Limit::Dent), &core(), 0), "{speed} m/s");
            assert!(out.a.dent_m > last_m && out.b.dent_m == 0.0, "{speed} m/s: {out:?}");
            last_m = out.a.dent_m;
        }
        // The force rises to that of the flake and no higher, so from there on every blow leaves the same dent:
        // 2933 N / (2 pi * 19.49 mm * 26.5 MPa).
        // The rim is crushed from 2.2 + 1.3 + 6.7 J on: at 4.9 m/s the blow brings 9.9 J, 7.7 J above the bare flake.
        for (speed, first) in [(3.0, Limit::Flake), (4.9, Limit::Flake), (6.0, Limit::Crush)] {
            let out = at(speed);
            assert_eq!((out.first, &out.a.thing, out.b.dent_m), (Some(first), &a, 0.0), "{speed} m/s");
            near(out.a.dent_m, 9.04e-4, 0.01);
        }
    }

    #[test]
    fn a_flake_and_the_dent_of_the_hammer_never_cost_more_than_the_blow_brings() {
        let set = LawSet::default();
        let laws = Laws::new(&set, table());
        for (rim_deg, depth_m) in [(75.0, 0.006), (65.0, 0.013)] {
            let mut b = core();
            b.matter.rim_deg = Some(rim_deg);
            let need = flake(&b, rim_deg, depth_m, &laws).unwrap().unwrap();
            let mut phases = Vec::new();
            for step in 10..=70_u32 {
                let speed = f64::from(step) / 10.0;
                let out = meet(&wooden_hammer(), &b, &strike(speed, Some(depth_m)));
                let energy = out.energy_j.unwrap();
                if out.first == Some(Limit::Dent) {
                    near(out.peak_n.unwrap() * out.a.dent_m / 2.0, energy, 1e-9);
                } else {
                    let dent_j = need.need_n * out.a.dent_m / 2.0;
                    assert!(dent_j > 0.0 && need.need_j + dent_j <= energy, "{speed} m/s: {} J and {dent_j} J of {energy} J", need.need_j);
                }
                if phases.last() != Some(&out.first) {
                    phases.push(out.first);
                }
            }
            assert_eq!(phases, [Some(Limit::Dent), Some(Limit::Flake), Some(Limit::Crush)], "rim {rim_deg}, depth {depth_m}");
        }
    }

    /// 1 GPa hard and 50 GPa stiff at 2 cm: the two forces are equal at 0.52 J and 11.4 kN. Below it is elastic, above crushed.
    #[test]
    fn a_dent_begins_where_crushing_needs_less_force_than_the_elastic_contact() {
        let (r, hard, pair) = (0.02, 1e9, 50e9);
        let mut seen = Vec::new();
        for step in 1..=60_u32 {
            let energy = f64::from(step) / 10.0;
            let (elastic, crushing) = (elastic_n(energy, r, pair), crushing_n(energy, r, hard));
            let crushed = dent_work_j(elastic.min(crushing), r, hard, pair).is_some();
            assert_eq!(crushed, crushing < elastic, "{energy} J: {crushing} N against {elastic} N");
            if seen.last() != Some(&crushed) {
                seen.push(crushed);
            }
        }
        assert_eq!(seen, [false, true]);
    }

    #[test]
    fn a_coarse_stone_crumbles_at_the_rim() {
        let t = table_with("flint", "grain_m", PropValue::Num(0.0005));
        let out = meet_in(&t, &hammer(), &core(), &strike(HARD, Some(0.006)));
        assert_eq!((out.first, out.pieces.len()), (Some(Limit::Crumble), 0));
        assert!(out.fines_kg > 0.0);
    }

    #[test]
    fn a_piece_of_half_the_core_is_left_to_the_split_law() {
        let mut chip = thing("flint", 0.012, 0.05, 0.04, 0.005);
        chip.matter.rim_deg = Some(75.0);
        let out = meet(&hammer(), &chip, &strike(HARD, Some(0.006)));
        assert_eq!(out.first, Some(Limit::Split));
        assert_eq!(out.not_known, ["flake.half_of_core", "split.rim_deg"]);
        // Too weak for the split: known to change nothing, although the name of the other law is there.
        let weak = meet(&hammer(), &chip, &strike(0.01, Some(0.006)));
        untouched(&hammer(), &chip, &weak);
        assert_eq!(weak.not_known, ["flake.half_of_core"]);
    }

    #[test]
    fn a_missing_number_changes_nothing_and_is_named() {
        // The rim of limestone lacks its number; that this cobble would split must not be told instead.
        let mut b = cobble("limestone", 2250.0, 0.06);
        b.matter.rim_deg = Some(75.0);
        let out = meet(&hammer(), &b, &strike(HARD, Some(0.002)));
        untouched(&hammer(), &b, &out);
        assert_eq!(out.not_known, ["limestone.flake_force"]);
        assert!(out.peak_n.is_some());

        for prop in ["tens_split", "hard_pa", "e_pa"] {
            let t = table_with("limestone", prop, PropValue::None);
            let b = cobble("limestone", 2250.0, 0.06);
            let out = meet_in(&t, &hammer(), &b, &strike(HARD, None));
            untouched(&hammer(), &b, &out);
            assert_eq!(out.not_known, [format!("limestone.{prop}")]);
            assert_eq!(out.peak_n.is_some(), prop == "tens_split");
        }

        let hide = thing("hide", 3.0, 1.0, 0.8, 0.004);
        let out = meet(&hammer(), &hide, &strike(HARD, None));
        untouched(&hammer(), &hide, &out);
        assert_eq!(out.not_known, ["hide.e_pa", "hide.hard_pa", "hide.tens_split"]);
        let out = meet(&hammer(), &hide, &Drive::Press { force_n: 100.0, with_edge: false });
        untouched(&hammer(), &hide, &out);
        assert_eq!(out.not_known, ["hide.hard_pa", "hide.tens_split"]);
        let out = meet(&blade(), &hide, &Drive::Press { force_n: 100.0, with_edge: true });
        untouched(&blade(), &hide, &out);
        assert_eq!(out.not_known, ["hide.cut_j_m2", "hide.comp_perp", "hide.hard_pa"]);

        // The dent of this cobble is known, but not whether it splits before.
        let t = table_with("limestone", "tens_split", PropValue::None);
        let b = cobble("limestone", 2250.0, 0.05);
        let out = meet_in(&t, &hammer(), &b, &Drive::Press { force_n: 1000.0, with_edge: false });
        untouched(&hammer(), &b, &out);
        assert_eq!(out.not_known, ["limestone.tens_split"]);
    }

    /// The dry cobble splits (`a_small_cobble_splits_and_a_large_one_does_not`); how strong it is wet has no number.
    #[test]
    fn a_wet_stone_is_not_split_by_its_dry_strength() {
        let mut b = cobble("limestone", 2250.0, 0.06);
        assert_eq!(meet(&hammer(), &b, &strike(HARD, None)).first, Some(Limit::Split));
        b.water_kg_per_kg = 0.1;
        let out = meet(&hammer(), &b, &strike(HARD, None));
        untouched(&hammer(), &b, &out);
        assert_eq!(out.not_known, ["limestone.hard_pa_wet", "limestone.tens_split_wet"]);
        let out = meet(&hammer(), &b, &Drive::Press { force_n: 1e5, with_edge: false });
        untouched(&hammer(), &b, &out);
        assert_eq!(out.not_known, ["limestone.hard_pa_wet", "limestone.tens_split_wet"]);
    }

    /// Two rows change places: each name now behaves as the other did.
    #[test]
    fn numbers_decide_and_names_do_not() {
        let mut swapped = table().clone();
        let (f, l) = (swapped.0.remove(&key("flint")).unwrap(), swapped.0.remove(&key("limestone")).unwrap());
        swapped.0.insert(key("flint"), l);
        swapped.0.insert(key("limestone"), f);
        let target = |mat| cobble(mat, 2400.0, 0.06);
        let d = strike(HARD, None);
        for (mat, other) in [("flint", "limestone"), ("limestone", "flint")] {
            let was = meet(&target("granite"), &target(mat), &d);
            let is = meet_in(&swapped, &target("granite"), &target(other), &d);
            assert_eq!((was.first, was.peak_n, was.b.dent_m), (is.first, is.peak_n, is.b.dent_m), "{mat}");
        }
    }

    #[test]
    fn a_press_dents_the_softer_side_up_to_half_of_it() {
        let press = |force_n| Drive::Press { force_n, with_edge: false };
        let light = meet(&hammer(), &beam(), &press(500.0));
        let heavy = meet(&hammer(), &beam(), &press(1000.0));
        assert_eq!((light.first, light.energy_j, light.peak_n), (Some(Limit::Dent), None, Some(500.0)));
        near(heavy.b.dent_m, 2.0 * light.b.dent_m, 1e-9);
        assert!(light.b.dent_m > 0.0 && light.a.dent_m == 0.0 && light.not_known.is_empty());
        // Half of the hammer is sunk from 137 kN on; from 280 kN on the hammer itself splits.
        let deep = meet(&hammer(), &beam(), &press(2e5));
        assert_eq!((deep.first, deep.b.dent_m, deep.not_known), (Some(Limit::Dent), 0.038, vec!["dent.deeper_than_half".to_owned()]));
        let split = meet(&hammer(), &beam(), &press(1e6));
        assert_eq!((split.first, split.b.dent_m, &split.b.thing), (Some(Limit::Split), 0.038, &beam()));
        assert_eq!((split.a.thing.kg, split.a.dent_m), (hammer().kg / 2.0, 0.0));
        assert_eq!(split.not_known, ["split.rim_deg", "dent.deeper_than_half"]);
    }

    /// The cobble of 5 cm splits at 16.39 kN: by then it is 16.39 kN / (2 pi * 16.67 mm * 26.5 MPa) = 5.9 mm deep in
    /// the wood, and more force does not take that dent away.
    #[test]
    fn a_stone_that_splits_leaves_its_dent_in_the_wood() {
        let press = |force_n| Drive::Press { force_n, with_edge: false };
        let a = cobble("limestone", 2250.0, 0.05);
        let below = meet(&a, &beam(), &press(16.3e3));
        assert_eq!((below.first, below.a.dent_m), (Some(Limit::Dent), 0.0));
        for force_n in [16.5e3, 1e5] {
            let out = meet(&a, &beam(), &press(force_n));
            assert_eq!((out.first, out.a.thing.kg, &out.b.thing), (Some(Limit::Split), a.kg / 2.0, &beam()), "{force_n} N");
            assert!(out.b.dent_m > below.b.dent_m, "{force_n} N: {} m after {} m", out.b.dent_m, below.b.dent_m);
            near(out.b.dent_m, 5.906e-3, 0.002);
            assert_eq!((out.a.dent_m, out.not_known), (0.0, vec!["split.rim_deg".to_owned()]), "{force_n} N");
        }

        // The wood is on top: it still takes the dent.
        let turned = meet(&beam(), &a, &press(1e5));
        assert_eq!((turned.first, &turned.a.thing, turned.b.dent_m), (Some(Limit::Split), &beam(), 0.0));
        near(turned.a.dent_m, 5.906e-3, 0.002);
    }

    /// Limestone of 5 cm: 5.9e6 Pa * 0.05^2 / 0.9 = 16.4 kN; the flint hammer holds 280 kN.
    #[test]
    fn a_press_splits_a_cobble_from_its_split_limit_on() {
        let press = |force_n| Drive::Press { force_n, with_edge: false };
        let b = cobble("limestone", 2250.0, 0.05);
        let below = meet(&hammer(), &b, &press(16.3e3));
        assert_eq!((below.first, &below.b.thing), (Some(Limit::Dent), &b));
        assert!(below.b.dent_m > 0.0 && below.pieces.is_empty() && below.not_known.is_empty(), "{below:?}");

        for force_n in [16.5e3, 1e5, 1e6] {
            let out = meet(&hammer(), &b, &press(force_n));
            assert_eq!((out.first, out.pieces.len(), out.b.dent_m), (Some(Limit::Split), 1, 0.0), "{force_n} N");
            assert_eq!((&out.a.thing, out.b.thing.kg), (&hammer(), b.kg / 2.0), "{force_n} N: the weaker side gives");
            assert_eq!(out.not_known, ["split.rim_deg"], "{force_n} N");
        }

        // The cobble is the tool: it still is the one that splits.
        let turned = meet(&b, &hammer(), &press(1e5));
        assert_eq!((turned.first, turned.a.thing.kg, &turned.b.thing), (Some(Limit::Split), b.kg / 2.0, &hammer()));
    }

    #[test]
    fn an_edge_cuts_and_its_wear_is_a_gap() {
        for d in [Drive::Press { force_n: 402.0, with_edge: true }, Drive::Blow { speed_m_s: HARD, body_kg: 75.0, rim_m: None, with_edge: true }] {
            let out = meet(&blade(), &beam(), &d);
            assert_eq!((out.first, out.pieces.len()), (Some(Limit::Cut), 0), "{d:?}");
            assert!(out.b.cut_m > 0.0 && out.b.cut_m < 0.1, "{d:?}: {} m", out.b.cut_m);
            assert!(out.a.thing.matter.edge.unwrap().tip_m >= 12.5e-6);
            assert_eq!(out.not_known.first().map(String::as_str), Some("edge.wear"));
        }
        let weak = meet(&blade(), &beam(), &Drive::Press { force_n: 1.0, with_edge: true });
        untouched(&blade(), &beam(), &weak);
        assert_eq!(weak.not_known, ["edge.wear"]);
        // No edge, no cut: the law does not think one up.
        let none = meet(&hammer(), &beam(), &Drive::Press { force_n: 402.0, with_edge: true });
        untouched(&hammer(), &beam(), &none);
        assert_eq!(none.not_known, ["a.edge"]);
    }

    #[test]
    fn a_cut_through_parts_the_thing_and_blunts_the_edge() {
        let set = LawSet::default();
        let laws = Laws::new(&set, table());
        let (a, b) = (blade(), stick());
        let mut out = contact(&a, &b, &Drive::Press { force_n: 1.0, with_edge: true }, &laws);
        enter(&mut out, &Cut { depth_m: 0.02, force_n: 900.0, tip_m: 2e-5, through: true, beyond_blade: true }, &laws);
        balanced(&a, &b, &out);
        assert_eq!((out.first, out.peak_n, out.b.cut_m), (Some(Limit::Cut), Some(900.0), 0.02));
        assert_eq!(out.a.thing.matter.edge.unwrap().tip_m, 2e-5);
        assert_eq!(out.pieces, [out.b.thing.clone()]);
        assert_eq!(out.pieces[0].matter.form, Form { l_m: 0.2, w_m: 0.02, t_m: 0.02, round: true });
        assert_eq!(out.not_known, ["edge.wear", "cut.deeper_than_blade"]);
    }

    #[test]
    fn an_edge_parts_only_what_it_spans() {
        let board = |w_m: f64| thing("wood_pine_red", 0.5 * w_m, 1.0, w_m, 0.001);
        for d in [Drive::Press { force_n: 402.0, with_edge: true }, Drive::Blow { speed_m_s: HARD, body_kg: 75.0, rim_m: None, with_edge: true }] {
            // 5 cm of edge on 30 cm of board: a slit.
            let wide = meet(&blade(), &board(0.3), &d);
            assert_eq!((wide.first, wide.pieces.len(), wide.b.cut_m), (Some(Limit::Cut), 0, 0.001), "{d:?}");
            assert_eq!(wide.b.thing, board(0.3), "{d:?}");
            assert_eq!(wide.not_known, ["edge.wear", "cut.shorter_than_target"], "{d:?}");

            // The same edge on a board just as wide.
            let narrow = meet(&blade(), &board(0.05), &d);
            assert_eq!((narrow.first, narrow.pieces.len(), narrow.b.cut_m), (Some(Limit::Cut), 1, 0.001), "{d:?}");
            assert_eq!((narrow.b.thing.matter.form.l_m, narrow.pieces[0].matter.form.l_m), (0.5, 0.5), "{d:?}");
            assert_eq!(narrow.not_known, ["edge.wear"], "{d:?}");
        }
    }

    #[test]
    fn a_stick_snaps_in_the_middle_or_at_the_held_end() {
        let bent = |force_n, span_m, one_end| meet(&hammer(), &stick(), &Drive::Bend { force_n, span_m, one_end });
        untouched(&hammer(), &stick(), &bent(50.0, 0.3, false));
        let out = bent(2000.0, 0.3, false);
        assert_eq!((out.first, out.b.thing.kg, out.pieces[0].kg), (Some(Limit::Snap), 0.03, 0.03));
        assert_eq!(out.pieces[0].matter.form, Form { l_m: 0.2, w_m: 0.02, t_m: 0.02, round: true });
        assert!(out.not_known.is_empty(), "{:?}", out.not_known);

        let out = bent(2000.0, 0.1, true);
        near(out.pieces[0].kg, 0.015, 1e-9);
        near(out.pieces[0].matter.form.l_m, 0.1, 1e-9);
        near(out.b.thing.matter.form.l_m, 0.3, 1e-9);

        let free = bent(2000.0, 0.4, true);
        untouched(&hammer(), &stick(), &free);
        assert_eq!(free.not_known, ["snap.nothing_held"]);

        // The point of a sharpened stick: which half keeps it is not known.
        let mut sharp = stick();
        sharp.matter.edge = Some(Edge { tip_m: 1e-3, angle_deg: 30.0, len_m: 0.01 });
        let out = meet(&hammer(), &sharp, &Drive::Bend { force_n: 2000.0, span_m: 0.3, one_end: false });
        assert_eq!(out.not_known, ["snap.edge"]);
    }
}
