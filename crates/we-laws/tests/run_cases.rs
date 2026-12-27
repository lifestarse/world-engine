//! The running world against the prototype kernel.py: the cases of commit 2 (`tests/data/run`), each at the tolerances 0.1 and 0.001.
//! What is compared, and how near it must be, stands in `common/case.rs`.
#![allow(clippy::unwrap_used)]

mod common;

use common::case::{data, dir, Case, Run};
use common::Plan;
use std::collections::BTreeSet;

/// Runs a case twice and compares both runs with those of the prototype.
fn agrees(id: &str) {
    let case = Case::load(id).unwrap_or_else(|e| panic!("{id} is refused: {e}"));
    let mut faults = Vec::new();
    for tight in [false, true] {
        if tight && !case.has_tight() {
            continue;
        }
        let run = case.run(&Plan {
            tight,
            ..Plan::default()
        });
        faults.extend(case.compare(&run, tight));
    }
    assert!(faults.is_empty(), "\n{}\n", faults.join("\n"));
}

/// This build must refuse the case, with this text. When a later commit can run it, the test fails and the case moves up.
fn refuses(id: &str, want: &str) {
    match Case::load(id) {
        Ok(_) => panic!("{id} is not refused any more; run it"),
        Err(e) => assert_eq!(e.to_string(), want, "{id}"),
    }
}

/// One test for each case, so that a failure names it, and the list of all.
macro_rules! cases {
    ($($name:ident = $id:literal,)*) => {
        const RUN: &[&str] = &[$($id),*];
        $(
            #[test]
            fn $name() {
                agrees($id);
            }
        )*
    };
}

macro_rules! refused {
    ($($name:ident = $id:literal: $text:literal,)*) => {
        const REFUSED: &[&str] = &[$($id),*];
        $(
            #[test]
            fn $name() {
                refuses($id, $text);
            }
        )*
    };
}

cases! {
    attack_cold_box = "attack.cold_box",
    attack_crowd = "attack.crowd",
    attack_crowd_stops = "attack.crowd_stops",
    attack_day_and_night = "attack.day_and_night",
    attack_gates = "attack.gates",
    attack_half_life = "attack.half_life",
    attack_hearth_every_day = "attack.hearth_every_day",
    attack_own_unit = "attack.own_unit",
    attack_pump_that_never_stops = "attack.pump_that_never_stops",
    b_cable_net = "b.cable_net",
    b_pile = "b.pile",
    derived_jump_in_a_rate = "derived.jump_in_a_rate",
    derived_limits_of_a_state = "derived.limits_of_a_state",
    derived_tithe = "derived.tithe",
    derived_words = "derived.words",
    five_breaker_1e30 = "five.breaker_1e30",
    five_breaker_6e32 = "five.breaker_6e32",
    five_camp_fire = "five.camp_fire",
    five_charge = "five.charge",
    g2_pile_with_floor = "g2.pile_with_floor",
    life_blossom_1 = "life.blossom_1",
    life_blossom_2 = "life.blossom_2",
    life_blossom_3 = "life.blossom_3",
    life_blossom_4 = "life.blossom_4",
    life_blossom_5 = "life.blossom_5",
    life_blossom_by_dates = "life.blossom_by_dates",
    life_diver_fast = "life.diver_fast",
    life_diver_slow = "life.diver_slow",
    life_ham_no_salt = "life.ham_no_salt",
    life_ham_no_salt_notice = "life.ham_no_salt_notice",
    life_ham_salt = "life.ham_salt",
    life_ham_salt_notice = "life.ham_salt_notice",
    life_short_illness = "life.short_illness",
    new_instead_of_acts = "new.instead_of_acts",
    new_instead_of_lacks_a_word = "new.instead_of_lacks_a_word",
    new_row_in_play = "new.row_in_play",
    people_hill_by_hand = "people.hill_by_hand",
    regress_closed_pot = "regress.closed_pot",
    regress_leaky_room = "regress.leaky_room",
    regress_shut_room = "regress.shut_room",
    time_field_for_a_year = "time.field_for_a_year",
    time_moon_feast = "time.moon_feast",
    time_old_bone = "time.old_bone",
    time_old_bone_notice = "time.old_bone_notice",
    time_own_unit_two_ways = "time.own_unit_two_ways",
    time_sixty_rooms_and_bucket = "time.sixty_rooms_and_bucket",
    time_sixty_rooms = "time.sixty_rooms",
    time_skater_as_store = "time.skater_as_store",
    time_tipping_bucket = "time.tipping_bucket",
}

// Cases of commit 2 that need something this build does not have, each with the first thing it is refused for:
// * life.scent_unread: the carrier reads the word `b.x` without `reads`. The prototype ran it and the smell never came; to be told so at
//   once is what the case asks for (its `known_fault`);
// * new.slow_hill, people.rate_word: a place where time runs at another rate;
// * time.own_unit_book_grows: the book it opens with has counted kinds. See the test of the same name without them.
refused! {
    life_scent_unread_is_refused = "life.scent_unread":
        "carrier scent: s: \"b.x\" means nothing here; known are G, dx, dy, dz, r, v, w.G, w.H_air, w.T_air, w.c, w.day, w.g, w.p_air, w.rho_air, w.rho_w, w.year",
    new_slow_hill_is_refused = "new.slow_hill":
        "x.bed: time_rate other than 1 is not in this build yet",
    people_rate_word_is_refused = "people.rate_word":
        "x.bed: time_rate other than 1 is not in this build yet",
    time_own_unit_book_grows_is_refused = "time.own_unit_book_grows":
        "kind coin_: whole (counted kinds) is not in this build yet",
}

fn normal(id: &str) -> Run {
    Case::load(id).unwrap().run(&Plan::default())
}

/// All values of a word at a node, in the order of time.
fn all(run: &Run, node: &str, word: &str) -> Vec<Option<f64>> {
    let of_it = run
        .values
        .iter()
        .filter(|((_, n, w), _)| n == node && w == word);
    of_it.map(|(_, x)| *x).collect()
}

#[test]
fn every_file_is_a_case_that_runs_or_is_refused_by_name() {
    let mut files = BTreeSet::new();
    for entry in std::fs::read_dir(dir()).unwrap() {
        let name = entry.unwrap().file_name().into_string().unwrap();
        files.insert(name.strip_suffix(".json").unwrap().to_string());
    }
    // What the outside gave and took; read by the harness.
    assert!(files.remove("accounts"));
    let named = || RUN.iter().chain(REFUSED).map(|id| (*id).to_string());
    assert_eq!(files, named().collect::<BTreeSet<_>>());
    // No case twice, and all of commit 2: the prototype has 53.
    assert_eq!(named().count(), 53);
    assert_eq!(files.len(), 53);
    let accounts = data("accounts");
    for id in &files {
        let row = data(id);
        assert_eq!(row["id"], id.as_str());
        assert_eq!(row["needs_commit"]["values"], 2, "{id}");
        assert!(accounts[id].is_object(), "{id}");
    }
}

/// The book it opens with has seven counted kinds that nothing in the case uses. Without them the rest of the case runs.
#[test]
fn time_own_unit_book_grows_without_the_counted_kinds() {
    let mut row = data("time.own_unit_book_grows");
    let kinds = row["reopen"][0]["book"]["kinds"].as_object_mut().unwrap();
    let before = kinds.len();
    kinds.retain(|_, k| k.get("whole").is_none());
    assert_eq!(before - kinds.len(), 7);
    let case = Case::of(row, None).unwrap();
    for tight in [false, true] {
        let run = case.run(&Plan {
            tight,
            ..Plan::default()
        });
        assert_eq!(case.compare(&run, tight), Vec::<String>::new());
        assert!(run.last.book_changed());
    }
}

/// What the case says under `holds`.
#[test]
fn a_pump_without_an_end_never_takes_the_last_warmth() {
    let warmth = all(&normal("attack.pump_that_never_stops"), "x.p", "T");
    assert_eq!(warmth.len(), 4);
    assert!(
        warmth.iter().all(|t| t.is_some_and(|t| t > 0.0)),
        "{warmth:?}"
    );
}

/// What the case says under `unsteady`.
#[test]
fn a_cold_box_stays_between_its_two_marks() {
    let warmth = all(&normal("attack.cold_box"), "x.box", "T");
    assert_eq!(warmth.len(), 6);
    let holds = |t: &Option<f64>| t.is_some_and(|t| (275.5..279.5).contains(&t));
    assert!(warmth.iter().all(holds), "{warmth:?}");
}

/// Gas that a turn gives back has the warmth of the side that gives it. The prototype takes that of the other side, so the heat the
/// outside got in these two cases is worked out without either kernel, from the equation of the law:
/// dm/dt = (sol * 0.79 * p * flesh - m) / tau, solved exactly on each stretch where the depth changes evenly. Each kg that goes in
/// takes 1040 * (288.15 - 298.15) J from the outside, each kg that comes out brings 1040 * (310 - 298.15) J. The flesh cools by
/// less than 3e-4 K; that is left out. With 288.15 K both ways it would be 0.1987 J and 0.6600 J.
#[test]
fn gas_that_comes_back_brings_the_warmth_of_its_giver() {
    let tight = Plan {
        tight: true,
        ..Plan::default()
    };
    for (id, want) in [("life.diver_fast", 6.5656), ("life.diver_slow", 7.9241)] {
        let run = Case::load(id).unwrap().run(&tight);
        let rows = run.last.account();
        let heat = rows.iter().find(|row| row.name == "x.here.H").unwrap();
        assert!(
            (heat.amount - want).abs() < 1e-3,
            "{id}: {:e} J is not {want} J",
            heat.amount
        );
    }
}

/// What the case says under `same_as`: laws written with a hundredth of the pace give after 2000 minutes what the shipped
/// ones give after 20.
#[test]
fn a_hill_slowed_by_hand_is_the_camp_fire_a_hundred_times_later() {
    let tight = Plan {
        tight: true,
        ..Plan::default()
    };
    let run = |id: &str| Case::load(id).unwrap().run(&tight).values;
    let (hill, fire) = (run("people.hill_by_hand"), run("five.camp_fire"));
    for word in ["kg.dry_wood", "kg.water", "T", "lit"] {
        let at = |t| (t, "x.bed".to_string(), word.to_string());
        let slow = hill[&at(120_000_000)].unwrap();
        let fast = fire[&at(1_200_000)].unwrap();
        // The two runs of the prototype differ by at most 3e-8 of the number.
        assert!(
            (slow - fast).abs() <= 1e-6 * fast.abs(),
            "{word}: {slow:e} and {fast:e}"
        );
    }
}
