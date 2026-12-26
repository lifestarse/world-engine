//! Property and swap tests of the contact law, from outside: only `contact`, its records and the material table.
#![allow(clippy::unwrap_used)]

use std::collections::BTreeSet;
use we_contracts::keys::{MaterialKey, PropKey};
use we_contracts::laws::{LawSet, Laws, Num};
use we_contracts::matter::{After, ContactOut, ContactTry, Drive, Edge, Form, Limit, Matter, Thing};
use we_contracts::space::{MaterialCell, MaterialTable, PropValue};
use we_contracts::validate::Record;
use we_core::math;
use we_environ::contact::contact;
use we_environ::materials::{mid, table};

const BODY_KG: f64 = 70.0;
/// The keys that DECISIONS.md 70 added to the material table.
const NEW_KEYS: [&str; 7] = ["rho_solid", "e_pa", "tens_split", "hard_pa", "grain_m", "flake_force", "cut_j_m2"];

type Meeting = (Thing, Thing, Drive);

fn key(mat: &str) -> MaterialKey {
    MaterialKey::new(mat).unwrap()
}

fn thing(mat: &str, kg: f64, form: Form) -> Thing {
    Thing { kg, water_kg_per_kg: 0.0, matter: Matter { mat: key(mat), form, edge: None, rim_deg: None } }
}

/// A flint stone of this mass; the extents follow from the density and the proportions w/l and t/l.
fn flint(kg: f64, w: f64, t: f64, rim_deg: Option<f64>) -> Thing {
    let l_m = math::cbrt(kg / mid(table(), "flint", "rho_solid").unwrap() / (w * t));
    let mut stone = thing("flint", kg, Form { l_m, w_m: w * l_m, t_m: t * l_m, round: rim_deg.is_none() });
    stone.matter.rim_deg = rim_deg;
    stone
}

/// A block of 14 x 10 x 8 cm with a rim.
fn core(mat: &str, rim_deg: f64) -> Thing {
    let mut t = thing(mat, 2.0, Form { l_m: 0.14, w_m: 0.10, t_m: 0.08, round: false });
    t.matter.rim_deg = Some(rim_deg);
    t
}

fn ball(mat: &str, kg: f64, d_m: f64) -> Thing {
    thing(mat, kg, Form { l_m: d_m, w_m: d_m, t_m: d_m, round: true })
}

fn hammer(mat: &str) -> Thing {
    ball(mat, 0.6, 0.076)
}

fn blade(mat: &str) -> Thing {
    let mut t = thing(mat, 0.05, Form { l_m: 0.06, w_m: 0.05, t_m: 0.01, round: false });
    t.matter.edge = Some(Edge { tip_m: 2e-5, angle_deg: 33.0, len_m: 0.05 });
    t
}

fn stick(mat: &str) -> Thing {
    thing(mat, 0.06, Form { l_m: 0.4, w_m: 0.02, t_m: 0.02, round: true })
}

fn blow(speed_m_s: f64, rim_m: Option<f64>) -> Drive {
    Drive::Blow { speed_m_s, body_kg: BODY_KG, rim_m, with_edge: false }
}

fn chop(speed_m_s: f64) -> Drive {
    Drive::Blow { speed_m_s, body_kg: BODY_KG, rim_m: None, with_edge: true }
}

fn press(force_n: f64, with_edge: bool) -> Drive {
    Drive::Press { force_n, with_edge }
}

/// The two things meet under a table. The input and the answer are valid records (so no NaN and no thing without
/// mass), and no dry mass is lost or made.
fn meet_in(t: &MaterialTable, a: &Thing, b: &Thing, d: &Drive) -> ContactOut {
    let input = ContactTry { a: a.clone(), b: b.clone(), drive: d.clone() };
    assert!(input.errors().is_empty(), "{:?} in {input:?}", input.errors());
    let out = contact(a, b, d, &Laws::new(&LawSet::default(), t));
    assert!(out.errors().is_empty(), "{:?} in {out:?}", out.errors());
    let before = a.kg + b.kg;
    let after = out.a.thing.kg + out.b.thing.kg + out.pieces.iter().map(|p| p.kg).sum::<f64>() + out.fines_kg;
    assert!((after - before).abs() <= 1e-12 * before, "{before} kg before, {after} kg after: {out:?}");
    if out.first.is_none() {
        let whole = |t: &Thing| After { thing: t.clone(), dent_m: 0.0, cut_m: 0.0 };
        assert_eq!((&out.a, &out.b), (&whole(a), &whole(b)), "nothing gave way, so nothing changes");
        assert!(out.pieces.is_empty() && out.fines_kg == 0.0, "{out:?}");
    }
    out
}

fn meet(a: &Thing, b: &Thing, d: &Drive) -> ContactOut {
    meet_in(table(), a, b, d)
}

fn fits_inside(part: &Form, whole: &Form) -> bool {
    part.l_m <= whole.l_m && part.w_m <= whole.w_m && part.t_m <= whole.t_m
}

/// The flake that a hard strike takes off a flint core.
fn struck_flake(rim_deg: f64, depth_m: f64) -> Thing {
    let mut out = meet(&hammer("flint"), &core("flint", rim_deg), &blow(4.0, Some(depth_m)));
    assert_eq!((out.first, out.pieces.len()), (Some(Limit::Flake), 1), "{out:?}");
    out.pieces.remove(0)
}

#[test]
fn every_piece_fits_inside_its_stone_and_no_mass_is_lost() {
    let mut seen = BTreeSet::new();
    for kg in [0.05, 0.2, 1.0, 5.0] {
        for (w, t) in [(0.8, 0.6), (0.7, 0.2)] {
            for rim_deg in [None, Some(55.0), Some(65.0), Some(75.0), Some(85.0)] {
                let b = flint(kg, w, t, rim_deg);
                for a in [0.2, 0.6, 2.0].map(|kg| flint(kg, 1.0, 1.0, None)) {
                    for rim_m in [None, Some(0.002), Some(0.006), Some(0.013)] {
                        for speed in [1.0, 2.0, 4.0, 7.0, 12.0] {
                            let out = meet(&a, &b, &blow(speed, rim_m));
                            // The hammer can split too: then the piece is a part of the hammer.
                            let from = if out.a.thing.kg < a.kg { &a } else { &b };
                            for p in &out.pieces {
                                assert!(fits_inside(&p.matter.form, &from.matter.form), "{p:?} from {from:?}");
                            }
                            for (is, was) in [(&out.a.thing, &a), (&out.b.thing, &b)] {
                                assert!(fits_inside(&is.matter.form, &was.matter.form), "{is:?} from {was:?}");
                            }
                            seen.insert(out.first);
                        }
                    }
                }
            }
        }
    }
    for first in [None, Some(Limit::Flake), Some(Limit::Crush), Some(Limit::Split)] {
        assert!(seen.contains(&first), "the sweep never met {first:?}: {seen:?}");
    }
}

#[test]
fn a_harder_blow_never_gives_a_bigger_piece() {
    for (rim_deg, depth_m) in [(75.0, 0.002), (65.0, 0.006), (75.0, 0.006), (65.0, 0.013)] {
        let b = core("flint", rim_deg);
        let mut phases: Vec<Option<Limit>> = Vec::new();
        let mut piece: Option<Thing> = None;
        for quarter in 2..=48_u32 {
            let speed = f64::from(quarter) / 4.0;
            let at = format!("rim {rim_deg}, depth {depth_m}, {speed} m/s");
            let out = meet(&hammer("flint"), &b, &blow(speed, Some(depth_m)));
            match out.first {
                None => assert!(out.not_known.is_empty(), "{at}: too weak, not unknown: {:?}", out.not_known),
                Some(Limit::Flake) => {
                    assert_eq!((out.pieces.len(), out.fines_kg), (1, 0.0), "{at}");
                    let first = piece.get_or_insert_with(|| out.pieces[0].clone());
                    assert_eq!(*first, out.pieces[0], "{at}");
                }
                Some(Limit::Crush) => {
                    assert!(out.pieces.is_empty(), "{at}: {:?}", out.pieces);
                    assert_eq!(Some(out.fines_kg), piece.as_ref().map(|p| p.kg), "{at}");
                }
                other => panic!("{at}: {other:?}"),
            }
            if phases.last() != Some(&out.first) {
                phases.push(out.first);
            }
        }
        assert_eq!(phases, [None, Some(Limit::Flake), Some(Limit::Crush)], "rim {rim_deg}, depth {depth_m}");
    }
}

/// Meetings of a stone: struck at the rim and away from it, as a hammer, as a blade. The partners are granite and pine.
fn stone_meetings(mat: &str) -> Vec<Meeting> {
    let mut all = Vec::new();
    for speed in [1.0, 3.0, 6.0] {
        for depth_m in [0.002, 0.006, 0.013] {
            all.push((hammer("granite"), core(mat, 65.0), blow(speed, Some(depth_m))));
        }
        all.push((hammer("granite"), ball(mat, 0.085, 0.04), blow(speed, None)));
        all.push((ball(mat, 0.085, 0.04), core("granite", 75.0), blow(speed, None)));
        all.push((blade(mat), stick("wood_pine_red"), chop(speed)));
    }
    all.push((hammer("granite"), core(mat, 65.0), press(400.0, false)));
    all
}

/// Meetings of a wood: cut, bent, dented. The partners are granite.
fn wood_meetings(mat: &str) -> Vec<Meeting> {
    let mut all = Vec::new();
    for force_n in [20.0, 402.0, 2000.0] {
        all.push((blade("granite"), stick(mat), press(force_n, true)));
        all.push((hammer("granite"), stick(mat), press(force_n, false)));
        for one_end in [false, true] {
            all.push((hammer("granite"), stick(mat), Drive::Bend { force_n, span_m: 0.3, one_end }));
        }
    }
    all.push((blade("granite"), stick(mat), chop(4.0)));
    all.push((hammer("granite"), stick(mat), blow(4.0, None)));
    all
}

/// The answer with another name of one material, in the things and in the gaps.
fn renamed(mut out: ContactOut, from: &str, to: &str) -> ContactOut {
    for t in [&mut out.a.thing, &mut out.b.thing].into_iter().chain(out.pieces.iter_mut()) {
        if t.matter.mat == key(from) {
            t.matter.mat = key(to);
        }
    }
    let prefix = format!("{from}.");
    for gap in &mut out.not_known {
        let own = gap.strip_prefix(&prefix).map(|prop| format!("{to}.{prop}"));
        if let Some(own) = own {
            *gap = own;
        }
    }
    out
}

/// Gives the numbers of `real` to the row `name` and compares every meeting. Returns what gave way.
fn behaves_like(name: &str, real: &str, meetings: fn(&str) -> Vec<Meeting>) -> Vec<Option<Limit>> {
    let mut t = table().clone();
    let row = t.0[&key(real)].clone();
    t.0.insert(key(name), row);
    let pairs = meetings(name).into_iter().zip(meetings(real));
    pairs
        .map(|((a, b, d), (real_a, real_b, real_d))| {
            let known = meet(&real_a, &real_b, &real_d);
            assert_eq!(renamed(meet_in(&t, &a, &b, &d), name, real), known, "{name} with the numbers of {real}: {d:?}");
            known.first
        })
        .collect()
}

#[test]
fn numbers_decide_and_names_do_not() {
    let flint = behaves_like("qwerty", "flint", stone_meetings);
    assert!(flint.contains(&Some(Limit::Flake)) && flint.contains(&Some(Limit::Crush)), "{flint:?}");
    let sandstone = behaves_like("flint", "sandstone", stone_meetings);
    assert!(!sandstone.contains(&Some(Limit::Flake)), "{sandstone:?}");
    assert_ne!(flint, sandstone, "the two stones differ, or the swap shows nothing");
    behaves_like("sandstone", "flint", stone_meetings);
    // A name that says wood does not make wood of a stone, nor the other way round.
    behaves_like("wood_oak_white", "flint", stone_meetings);

    for name in ["qwerty", "flint"] {
        let wood = behaves_like(name, "wood_pine_red", wood_meetings);
        for first in [None, Some(Limit::Cut), Some(Limit::Snap), Some(Limit::Dent)] {
            assert!(wood.contains(&first), "never met {first:?}: {wood:?}");
        }
    }
}

#[test]
fn a_coarse_stone_crumbles_and_the_shipped_one_is_not_known() {
    let (a, b, d) = (hammer("flint"), core("sandstone", 75.0), blow(4.0, Some(0.006)));
    let out = meet(&a, &b, &d);
    assert_eq!((out.first, out.not_known), (None, vec!["sandstone.flake_force".to_owned()]));

    // Test table: the force number of flint, once with the grain of sandstone and once with that of flint too.
    let mut t = table().clone();
    let flint = t.0[&key("flint")].clone();
    let mut copy = |prop: &str| {
        let prop = PropKey::new(prop).unwrap();
        let cell = flint[&prop].clone();
        t.0.get_mut(&key("sandstone")).unwrap().insert(prop, cell);
        meet_in(&t, &a, &b, &d)
    };
    let coarse = copy("flake_force");
    assert_eq!((coarse.first, coarse.pieces.len()), (Some(Limit::Crumble), 0), "{coarse:?}");
    assert!(coarse.fines_kg > 0.0, "{coarse:?}");
    let fine = copy("grain_m");
    assert_eq!((fine.first, fine.pieces.len()), (Some(Limit::Flake), 1), "{fine:?}");
}

#[test]
fn one_chop_does_not_go_through_a_log() {
    let log = thing("wood_pine_red", 65.0, Form { l_m: 2.0, w_m: 0.3, t_m: 0.3, round: true });
    for (rim_deg, depth_m) in [(75.0, 0.006), (65.0, 0.013)] {
        let flake = struck_flake(rim_deg, depth_m);
        let moved_kg = flake.kg + Num::HandShare.ordinary().value * BODY_KG;
        let out = meet(&flake, &log, &chop(math::sqrt(2.0 * 8.3 / moved_kg)));
        assert!(out.energy_j.is_some_and(|e| (e - 8.3).abs() < 1e-9), "{:?}", out.energy_j);
        assert_eq!((out.first, out.pieces.len()), (Some(Limit::Cut), 0), "{out:?}");
        assert!(out.b.cut_m > 0.0 && out.b.cut_m < 0.1 * log.matter.form.t_m, "{} m", out.b.cut_m);
        // The opening never gets wider than the blade is thick, and a cut that ends there says so.
        let half = math::to_rad(flake.matter.edge.unwrap().angle_deg / 2.0);
        let open_m = 2.0 * out.b.cut_m * math::tan(half);
        let thick_m = flake.matter.form.t_m;
        assert!(open_m <= thick_m * (1.0 + 1e-9), "{open_m} m open, blade {thick_m} m");
        let at_the_end = open_m >= thick_m * (1.0 - 1e-9);
        assert_eq!(out.not_known.iter().any(|g| g == "cut.deeper_than_blade"), at_the_end, "{out:?}");
    }
}

#[test]
fn a_flint_flake_cuts_deeper_than_an_edge_with_the_grain_of_sandstone() {
    let keen = struck_flake(75.0, 0.006);
    let mut dull = keen.clone();
    let tip_m = Num::TipPerGrain.ordinary().value * mid(table(), "sandstone", "grain_m").unwrap();
    dull.matter.edge.as_mut().unwrap().tip_m = tip_m;
    assert!(keen.matter.edge.unwrap().tip_m < tip_m);
    for force_n in [60.0, 200.0, 402.0] {
        let depth_m = |a: &Thing| meet(a, &stick("wood_pine_red"), &press(force_n, true)).b.cut_m;
        assert!(depth_m(&keen) > depth_m(&dull), "{force_n} N: {} m against {} m", depth_m(&keen), depth_m(&dull));
    }
}

/// Every way to meet a block of a material.
fn block_meetings(mat: &str) -> Vec<Meeting> {
    let b = core(mat, 75.0);
    vec![
        (hammer("granite"), b.clone(), blow(4.0, Some(0.006))),
        (hammer("granite"), b.clone(), blow(4.0, None)),
        (hammer("granite"), b.clone(), press(400.0, false)),
        (blade("flint"), b.clone(), chop(4.0)),
        (blade("flint"), b.clone(), press(402.0, true)),
        (hammer("granite"), b, Drive::Bend { force_n: 1e5, span_m: 0.1, one_end: false }),
    ]
}

#[test]
fn a_missing_number_is_named_and_never_a_default() {
    for mat in ["flint", "limestone", "sandstone", "granite", "wood_pine_red", "grass", "hide"] {
        let mut named = Vec::new();
        for prop in NEW_KEYS {
            let gap = format!("{mat}.{prop}");
            let mut t = table().clone();
            let empty = MaterialCell { v: PropValue::None, marks: Vec::new(), src: String::new() };
            t.0.get_mut(&key(mat)).unwrap().insert(PropKey::new(prop).unwrap(), empty);
            let mut is_named = false;
            for (a, b, d) in block_meetings(mat) {
                let out = meet_in(&t, &a, &b, &d);
                let names_it = out.not_known.contains(&gap);
                assert!(names_it || out == meet(&a, &b, &d), "without {gap}, {d:?}: {out:?}");
                // With a number missing the law does not say what gave way; meet_in checks that nothing changed.
                assert!(!names_it || out.first.is_none(), "without {gap}, {d:?}: {out:?}");
                is_named |= names_it;
            }
            if is_named {
                named.push(prop);
            }
        }
        match mat {
            // Struck, pressed and cut, flint is asked for every one of them.
            "flint" => assert_eq!(named, NEW_KEYS),
            "wood_pine_red" => assert!(named.contains(&"cut_j_m2"), "{named:?}"),
            "grass" | "hide" => {
                for (a, b, d) in block_meetings(mat) {
                    let out = meet(&a, &b, &d);
                    assert!(out.first.is_none() && !out.not_known.is_empty(), "{mat}, {d:?}: {out:?}");
                }
            }
            _ => assert!(named.contains(&"flake_force"), "{mat}: {named:?}"),
        }
    }
}

#[test]
fn the_same_meeting_has_the_same_end() {
    for (a, b, d) in stone_meetings("flint").into_iter().chain(wood_meetings("wood_pine_red")).chain(block_meetings("hide")) {
        assert_eq!(meet(&a, &b, &d), meet(&a, &b, &d), "{d:?}");
    }
}
