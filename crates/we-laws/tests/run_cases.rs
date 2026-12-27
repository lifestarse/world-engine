//! The running world against the prototype kernel.py: the cases of commits 2 to 4 (`tests/data/run`), each at the tolerances 0.1 and 0.001.
//! What is compared, and how near it must be, stands in `common/case.rs`.
#![allow(clippy::unwrap_used)]

mod common;

use common::case::{data, dir, Case, Run};
use common::Plan;
use serde_json::{json, Value};
use std::collections::BTreeSet;
use we_core::math;
use we_laws::run::Ms;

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
    a_balloon = "a.balloon",
    a_lamp_as_signal = "a.lamp_as_signal",
    a_rocket = "a.rocket",
    a_skater = "a.skater",
    attack_cart = "attack.cart",
    attack_clock = "attack.clock",
    attack_cold_box = "attack.cold_box",
    attack_cold_box_unpaid = "attack.cold_box_unpaid",
    attack_cold_warms_hot = "attack.cold_warms_hot",
    attack_crowd = "attack.crowd",
    attack_crowd_stops = "attack.crowd_stops",
    attack_day_and_night = "attack.day_and_night",
    attack_gates = "attack.gates",
    attack_half_life = "attack.half_life",
    attack_hearth_every_day = "attack.hearth_every_day",
    attack_lift_paid = "attack.lift_paid",
    attack_lift_unpaid = "attack.lift_unpaid",
    attack_other_heat_law = "attack.other_heat_law",
    attack_own_unit = "attack.own_unit",
    attack_pump_that_never_stops = "attack.pump_that_never_stops",
    attack_quake_jar = "attack.quake_jar",
    attack_river_160 = "attack.river_160",
    attack_river_20 = "attack.river_20",
    attack_river_80 = "attack.river_80",
    attack_ship = "attack.ship",
    attack_two_bodies_meet = "attack.two_bodies_meet",
    attack_walk_to_fire = "attack.walk_to_fire",
    attack_warming = "attack.warming",
    b_cable_net = "b.cable_net",
    b_pile = "b.pile",
    derived_bell = "derived.bell",
    derived_jump_in_a_rate = "derived.jump_in_a_rate",
    derived_limits_of_a_state = "derived.limits_of_a_state",
    derived_tithe = "derived.tithe",
    derived_wind = "derived.wind",
    derived_words = "derived.words",
    five_breaker_1e30 = "five.breaker_1e30",
    five_breaker_6e32 = "five.breaker_6e32",
    five_camp_fire = "five.camp_fire",
    five_charge = "five.charge",
    five_dam = "five.dam",
    five_stone = "five.stone",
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
    life_moth = "life.moth",
    life_runner_food_ends = "life.runner_food_ends",
    life_runner_net_push = "life.runner_net_push",
    life_runner_stops_by_rule = "life.runner_stops_by_rule",
    life_scent_still = "life.scent_still",
    life_short_illness = "life.short_illness",
    life_walker_one_row = "life.walker_one_row",
    life_walker_two_rows = "life.walker_two_rows",
    new_instead_of_acts = "new.instead_of_acts",
    new_instead_of_lacks_a_word = "new.instead_of_lacks_a_word",
    new_row_in_play = "new.row_in_play",
    people_hill_by_hand = "people.hill_by_hand",
    people_relay_mirror = "people.relay_mirror",
    regress_closed_pot = "regress.closed_pot",
    regress_leaky_room = "regress.leaky_room",
    regress_shut_room = "regress.shut_room",
    time_ball_bounces = "time.ball_bounces",
    time_ball_comes_to_rest = "time.ball_comes_to_rest",
    time_field_for_a_year = "time.field_for_a_year",
    time_moon_feast = "time.moon_feast",
    time_old_bone = "time.old_bone",
    time_old_bone_notice = "time.old_bone_notice",
    time_own_unit_two_ways = "time.own_unit_two_ways",
    time_sixty_rooms = "time.sixty_rooms",
    time_sixty_rooms_and_bucket = "time.sixty_rooms_and_bucket",
    time_skater = "time.skater",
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
    // No case twice, and all of commits 2, 3 and 4: the prototype has 53, 25 and 9.
    assert_eq!(named().count(), 87);
    assert_eq!(files.len(), 87);
    let accounts = data("accounts");
    let mut of_commit = [0, 0, 0];
    for id in &files {
        let row = data(id);
        assert_eq!(row["id"], id.as_str());
        match row["needs_commit"]["values"].as_u64() {
            Some(2) => of_commit[0] += 1,
            Some(3) => of_commit[1] += 1,
            Some(4) => of_commit[2] += 1,
            other => panic!("{id} needs commit {other:?}"),
        }
        assert!(accounts[id].is_object(), "{id}");
    }
    assert_eq!(of_commit, [53, 25, 9]);
    let about = accounts.as_object().unwrap().keys();
    let about: BTreeSet<String> = about.filter(|k| *k != "about").cloned().collect();
    assert_eq!(about, files);
}

/// The rows of a list; none if there is no list.
fn rows(v: &Value) -> impl Iterator<Item = &Value> + '_ {
    v.as_array().into_iter().flatten()
}

/// A number `instead` and a band of accounts.json that belong to no reading would do nothing, and nobody would see it.
#[test]
fn all_that_accounts_json_says_of_a_reading_belongs_to_one() {
    let accounts = data("accounts");
    let mut found = 0;
    let mut of_signals = 0;
    for (id, own) in accounts.as_object().unwrap() {
        let instead = rows(&own["instead"]["values"]);
        let of_nodes = rows(&own["bands"]).filter(|b| b.get("carrier").is_none());
        for x in of_nodes.chain(instead).chain(rows(&own["by_hand"])) {
            let row = data(id);
            let from = x.get("from_ms").unwrap_or(&x["at_ms"]).as_i64().unwrap();
            let to = x.get("to_ms").unwrap_or(&x["at_ms"]).as_i64().unwrap();
            let node = x["node"].as_str().unwrap();
            let word = x["word"].as_str().unwrap();
            let reads = row["expected"]["values"].as_array().unwrap().iter();
            let read = reads.filter(|v| v["node"] == node && v["word"] == word);
            let mut at = read.filter_map(|v| v["at_ms"].as_i64());
            // An account is read at the end of each run.
            let name = format!("{node}.{word}");
            let account = own["normal"]["amounts"].get(name).is_some();
            let end = own["normal"]["at_ms"].as_i64().unwrap();
            assert!(
                at.any(|t| (from..=to).contains(&t)) || (account && (from..=to).contains(&end)),
                "{id}: {x}"
            );
            found += 1;
        }
        for x in rows(&own["bands"]).filter(|b| b.get("carrier").is_some()) {
            let row = data(id);
            let ends = [&x["from_ms"], &x["to_ms"]].map(|t| t.as_i64().unwrap());
            let word = x["word"].as_str().unwrap();
            let mut signals = rows(&row["expected"]["signals"]);
            assert!(
                signals.any(|s| {
                    let at = s["at_ms"].as_i64().unwrap();
                    let there = x.get("r_m").is_none_or(|r| r.as_f64() == s["r_m"].as_f64());
                    let has = |part: &str| s[part].get(word).is_some();
                    (ends[0]..=ends[1]).contains(&at)
                        && s["carrier"] == x["carrier"]
                        && there
                        && (has("sent") || has("felt"))
                }),
                "{id}: {x}"
            );
            of_signals += 1;
        }
    }
    assert!(found > 0 && of_signals > 0);
}

/// A line `instead` of one by hand must be about the same event as one of the case, and another instant is read only where the case is about one thing.
#[test]
fn what_accounts_json_puts_in_place_of_a_line_is_about_the_same_event() {
    let mut found = [0, 0];
    for (id, own) in data("accounts").as_object().unwrap() {
        for x in rows(&own["instead"]["by_hand"]) {
            let row = data(id);
            let same = |h: &&Value| h["event"] == x["event"] && h["nth"] == x["nth"];
            assert!(x["event"].is_string(), "{id}: {x}");
            assert_eq!(rows(&row["by_hand"]).filter(same).count(), 1, "{id}: {x}");
            found[0] += 1;
        }
        if own["instead"].get("read_at_ms").is_some() {
            assert!(data(id)["only"].is_string(), "{id}");
            found[1] += 1;
        }
    }
    assert_eq!(found, [1, 1]);
}

/// What accounts.json gives to a case is what it lacks: without it a law stands still and says why.
#[test]
fn what_is_given_to_a_case_is_what_it_lacks() {
    let gaps = |row: &Value| -> BTreeSet<String> {
        let run = Case::of(row.clone(), None).unwrap().run(&Plan::default());
        run.last.gaps().map(|g| g.note.sort.clone()).collect()
    };
    let mut ids = Vec::new();
    for (id, own) in data("accounts").as_object().unwrap() {
        let given = &own["given"];
        if given.is_null() {
            continue;
        }
        assert!(given["why"].is_string(), "{id}");
        let mut row = data(id);
        row["read"] = json!({"at_ms": [0]});
        assert_eq!(gaps(&row), BTreeSet::new(), "{id}");
        let mut want = BTreeSet::new();
        for x in rows(&given["nodes"]) {
            let (node, word) = (x["node"].as_str().unwrap(), x["word"].as_str().unwrap());
            let name = node.strip_prefix("x.").unwrap();
            let par = &mut row["place"][0]["thing"]["nodes"][name]["par"];
            let had = par.as_object_mut().unwrap().remove(word);
            assert_eq!(had.as_ref(), Some(&x["value"]), "{id}: {x}");
            want.insert(format!("no word {node} {word}"));
        }
        assert!(!want.is_empty(), "{id}");
        assert_eq!(gaps(&row), want, "{id}");
        ids.push(id.clone());
    }
    let all = [
        "a.balloon",
        "a.rocket",
        "attack.river_160",
        "attack.river_20",
        "attack.river_80",
        "attack.walk_to_fire",
        "attack.warming",
        "five.dam",
        "people.relay_mirror",
    ];
    assert_eq!(ids, all);
}

/// The soil that is worn off a dam at 39 m comes to rest at 18 m. The sum by hand has nothing from a kernel but how much soil went.
#[test]
fn the_soil_of_a_dam_falls_from_the_dam_to_the_river() {
    let run = Case::load("five.dam").unwrap().run(&Plan::default());
    let at_end = |node: &str, word: &str| run.last.get(node, word).unwrap().unwrap().value;
    let worn = 5e7 - at_end("x.dam", "kg.soil");
    assert!(worn > 3.5e6, "{worn} kg");
    let fell = worn * 9.80665 * (39.0 - 18.0);
    let height = at_end("x.dam", "height");
    assert!(
        (height + fell).abs() < 1e-9 * fell,
        "{height:e} J, by hand -{fell:e} J"
    );
    // The breach went on growing.
    assert!(at_end("x.dam", "width") > 5.0);
    assert_eq!(run.last.gaps().count(), 0);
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

/// Both runs of the prototype: at the tolerances 0.1 and 0.001.
fn both() -> [Plan; 2] {
    [false, true].map(|tight| Plan {
        tight,
        ..Plan::default()
    })
}

/// A case that reads these words (each with its unit) of one node at these instants instead of its own.
fn watched(id: &str, node: &str, words: &[(&str, &str)], at: &[Ms]) -> Case {
    let mut row = data(id);
    row["read"] = json!({ "at_ms": at });
    let values = at.iter().flat_map(|t| {
        let one = move |(word, unit): &(&str, &str)| json!({"at_ms": t, "node": node, "word": word, "unit": unit});
        words.iter().map(one)
    });
    row["expected"]["values"] = values.collect();
    Case::of(row, None).unwrap()
}

/// What the case says under `holds`, looked at ten times a second: who can pay no more is pushed no more, but never turned round.
#[test]
fn a_runner_whose_food_ends_comes_to_rest_and_never_runs_backwards() {
    let at: Vec<Ms> = (1..=600).map(|i| i * 100).collect();
    let words = [("vx", "m s^-1"), ("food", "J")];
    let case = watched("life.runner_food_ends", "x.hare", &words, &at);
    for plan in both() {
        let run = case.run(&plan);
        assert_eq!(run.faults, Vec::<String>::new());
        let of = |word: &str| -> Vec<f64> {
            let all = all(&run, "x.hare", word).into_iter();
            all.map(Option::unwrap).collect()
        };
        let (speed, food) = (of("vx"), of("food"));
        assert_eq!((speed.len(), food.len()), (600, 600));
        assert!(speed.iter().all(|v| *v >= -1e-3), "{speed:?}");
        assert!(food.iter().all(|e| *e >= 0.0), "{food:?}");
        assert!(speed[599].abs() < 1e-3, "{}", speed[599]);
        assert!(food[599] < 1.0, "{}", food[599]);
    }
}

/// What the case says under `holds`: the legs stop somewhere below their mark of 100 J.
#[test]
fn a_runner_who_stops_by_a_rule_keeps_some_of_the_last_hundred_joules() {
    let case = Case::load("life.runner_stops_by_rule").unwrap();
    for plan in both() {
        let food = all(&case.run(&plan), "x.hare", "food");
        let last = food.last().copied().flatten().unwrap();
        assert!((0.0..=100.0).contains(&last), "{last}");
    }
}

/// What the case says under `holds`: the far ring sends on what falls on one m2 of the near one, so a man one m from it gets that over 4 pi. What
/// lasts is told anew when it is off by a tenth of itself, but not when it is less than a tenth of a tenth of its most; the time steps add
/// a little to both.
#[test]
fn a_man_at_a_far_ring_sees_the_light_that_falls_on_the_near_one() {
    let case = Case::load("people.relay_mirror").unwrap();
    for plan in both() {
        let run = case.run(&plan);
        let lux = |node: &str| -> Vec<f64> {
            let all = all(&run, node, "gets.light.lux").into_iter();
            all.map(Option::unwrap).collect()
        };
        let (ring, man) = (lux("x.ring1"), lux("x.man"));
        assert_eq!((ring.len(), man.len()), (8, 8));
        let want: Vec<f64> = ring
            .iter()
            .map(|x| x / (4.0 * std::f64::consts::PI))
            .collect();
        let most = want.iter().copied().fold(0.0, f64::max);
        assert!(most > 15.0, "{want:?}");
        for (got, want) in man.iter().zip(&want) {
            let allowed = 0.12 * got.max(*want) + 0.012 * most;
            assert!(
                (got - want).abs() <= allowed,
                "{got} lx and not {want} lx, allowed is {allowed} lx"
            );
        }
    }
}

/// What the case says under `independent`: the closed formula for the height at which a stone bursts counts with an even speed on the
/// way. The stepped stone gets slower, so it bursts a little lower: 0.5 % (the prototype: 7123.3 m, the formula: 7162.5 m). In one ms it falls 12 m.
#[test]
fn a_stone_bursts_a_little_below_the_height_of_the_closed_formula() {
    let id = "five.stone";
    let row = data(id);
    let formula = &row["independent"]["burst height"];
    assert_eq!(formula["unit"], "m");
    let formula = formula["value"].as_f64().unwrap();
    let case = Case::load(id).unwrap();
    for plan in both() {
        let run = case.run(&plan);
        let burst = run.events.iter().find(|e| e.law == "comes.apart").unwrap();
        let there = watched(id, "x.body", &[("z", "m")], &[burst.at_ms]).run(&plan);
        let z = all(&there, "x.body", "z")[0].unwrap();
        let lower = (formula - z) / formula;
        assert!(
            (0.0..0.0075).contains(&lower),
            "{z} m at {} ms, by the formula {formula} m",
            burst.at_ms
        );
    }
}

/// The energy of a rocket, added up without either kernel. With v(t) = 2500 ln(5000 / (5000 - 40 t)) - g t the fuel gives 1.25e10 J in 100 s; the ship
/// has 0.5 * 1000 * v(100)^2 = 4.6297e9 J of motion then, and it stands at z(100) = 1 m + 2500 * (100 - 25 ln 5) m - g * 5000 = 100378 m. All had 5000 g * 1 m
/// at the start, so the height of the ship is 1000 g z(100) - 5000 g * 1 m = 9.8432e8 J. The gas falls to the ground and has the rest,
/// 6.8860e9 J, less 4000 * 1500 * 10 J because it leaves at 288.15 K and heat is counted from 298.15 K. The prototype has 1.4e9 J of it in the ship.
#[test]
fn the_gas_of_a_rocket_takes_its_motion_along() {
    let tight = Plan {
        tight: true,
        ..Plan::default()
    };
    let run = Case::load("a.rocket").unwrap().run(&tight);
    let rows = run.last.account();
    let heat = rows.iter().find(|row| row.name == "x.sky.H").unwrap();
    let height = run.last.get("x.ship", "height").unwrap().unwrap();
    for (got, want, off) in [
        (heat.amount, 6.8260e9, 1e-3),
        (height.value, 9.8432e8, 2e-3),
    ] {
        assert!(
            (got - want).abs() < off * want,
            "{got:e} J is not {want:e} J"
        );
    }
}

/// What is left of a value, or of a distance, that shrinks after it was told, before it is told anew. A tenth of what was told is let pass, and
/// that is looked at only at the end of a step; in one step it changes by a quarter at most. So he may be at 0.9 x 0.75 of the distance
/// that he was told of. The fire has grown, so what he was told of it is at least the same part of what it sends now.
const PART: f64 = 0.9 * 0.75;
/// The flux goes with the power and with 1/r^2. With all of this at its worst at once he is told this part of the true flux, 0.31. That is the limit
/// of the rules; design.md, section 16, names 40 % too little at 13 m for the prototype, so 0.6. The limit is that wide because the two may meet.
/// So the test also looks at the distance and at the power alone, and asks that each new telling is right when it comes.
const LEAST: f64 = PART * PART * PART;
/// At this instant he has come to rest.
const STANDS_MS: Ms = 720_000;
/// Two ways to end a step give places that differ by the error of a step: the tolerance 0.1 x the scale 0.1 m of his place.
const NEAR_M: f64 = 0.01;
/// The same for the power and the flux, as a share. 0.01 m are 0.8 % of the 1.3 m at which he stands, so 1.6 % of the flux.
const NEAR: f64 = 0.02;

/// The rays of the fire in W, by hand from what is left of it: share of the heat that leaves as rays x heat of burning x share that glows x burning rate
/// of a pile (NBS Technical Note 991: 5 kg at first, 500 kg/m3, sticks of 4 cm, gaps of 0.1). Its heat of burning is that of the reaction,
/// from the `h` of dry wood, carbon dioxide and steam.
fn rays_by_hand(lit: f64, wood_kg: f64) -> f64 {
    let heat = 1.629 * 8.942e6 + 0.556 * 13.423e6 - 5.65e6;
    let by_surface =
        4.0 * 1.24e-3 / (500.0 * 0.04) * math::powf(0.04, -0.6) * math::sqrt(wood_kg * 5.0);
    let by_air = 0.22 * 5.0 / (500.0 * 0.04) * 0.1;
    0.32 * heat * lit * by_surface.min(by_air)
}

/// P / (4 pi r^2).
fn flux_by_hand(power: f64, r_m: f64) -> f64 {
    power / (4.0 * std::f64::consts::PI * r_m * r_m)
}

/// The band of this case for the flux while he walks is 100 %, because two runs tell him at other instants. So here what he is told is compared, once a
/// second, with P / (4 pi r^2) from the state of the fire and his place at the same instant, without the carrier and without the prototype.
#[test]
fn who_walks_to_a_fire_is_told_anew_as_he_comes_nearer() {
    let id = "attack.walk_to_fire";
    let at: Vec<Ms> = (300..=1200).map(|s| s * 1000).collect();
    let heard = [
        ("x", "m"),
        ("gets.radiant_heat.flux", "W m^-2"),
        ("gets.radiant_heat.all", "W"),
    ];
    let man = watched(id, "x.man", &heard, &at);
    let bed = watched(id, "x.bed", &[("lit", "1"), ("kg.dry_wood", "kg")], &at);
    for plan in both() {
        let (man, bed) = (man.run(&plan), bed.run(&plan));
        assert_eq!(man.faults, Vec::<String>::new());
        assert_eq!(bed.faults, Vec::<String>::new());
        let of = |run: &Run, node: &str, word: &str| -> Vec<f64> {
            let all: Vec<f64> = all(run, node, word)
                .into_iter()
                .map(Option::unwrap)
                .collect();
            assert_eq!(all.len(), at.len(), "{node} {word}");
            all
        };
        let far = of(&man, "x.man", "x");
        let flux = of(&man, "x.man", "gets.radiant_heat.flux");
        // The power of which he was told last.
        let all = of(&man, "x.man", "gets.radiant_heat.all");
        let (lit, wood) = (of(&bed, "x.bed", "lit"), of(&bed, "x.bed", "kg.dry_wood"));
        let power: Vec<f64> = lit
            .iter()
            .zip(&wood)
            .map(|(l, m)| rays_by_hand(*l, *m))
            .collect();

        // How often he was told because he moved, and not the fire.
        let mut by_way = 0;
        // Where he was when the fire told him last, and the least part of the flux he would be told if only the fire told him anything.
        let (mut way_of_fire, mut without) = (far[0], f64::MAX);
        let mut told_at_rest = false;
        for (i, t) in at.iter().enumerate().skip(1) {
            let walks = *t < STANDS_MS;
            let (r, p) = (far[i], power[i]);
            let there = flux_by_hand(p, r);
            let place = format!("tight {}, at {t} ms, {r} m from {p} W", plan.tight);
            if flux[i] == 0.0 {
                // Below 0.5 W/m2 nobody feels it (`least` of the carrier).
                assert!(LEAST * there < 0.5, "{place}: nothing of {there}");
                continue;
            }

            // While he walks the fire grows and he comes nearer, so he is never told too much. Later the fire goes down.
            let most = if walks { 1.0 } else { 1.0 / PART };
            let part = flux[i] / there;
            assert!(
                part > LEAST * (1.0 - NEAR) && part < most * (1.0 + NEAR),
                "{place}: told {} W/m2, by hand {there}",
                flux[i]
            );
            // The place he was told for.
            let way = math::sqrt(flux_by_hand(all[i], 1.0) / flux[i]);
            assert!(r > PART * way - NEAR_M, "{place}: told as at {way} m");
            assert!(way > r - NEAR_M, "{place}: told as at {way} m");
            let of_power = all[i] / p;
            assert!(
                of_power > PART * (1.0 - NEAR) && of_power < most * (1.0 + NEAR),
                "{place}: told of {} W",
                all[i]
            );

            // In this second he was told anew: for a place in it, and by the fire for its power in it.
            let of_fire = all[i] != all[i - 1];
            if of_fire || flux[i] != flux[i - 1] {
                let (low, high) = (r.min(far[i - 1]), r.max(far[i - 1]));
                assert!(
                    way > low - NEAR_M && way < high + NEAR_M,
                    "{place}: told anew as at {way} m, he went from {} m",
                    far[i - 1]
                );
            }
            if of_fire {
                let (low, high) = (p.min(power[i - 1]), p.max(power[i - 1]));
                assert!(
                    all[i] > low * (1.0 - NEAR) && all[i] < high * (1.0 + NEAR),
                    "{place}: told anew of {} W",
                    all[i]
                );
                way_of_fire = way;
                told_at_rest |= !walks;
            } else if walks && flux[i] != flux[i - 1] {
                by_way += 1;
            }
            if walks {
                without = without.min(flux_by_hand(all[i], way_of_fire) / there);
            } else {
                let last = far[far.len() - 1];
                assert!((r - last).abs() < NEAR_M, "{place}: he does not stand");
                // Told while he stands, it is for the very place where he stands.
                assert!(
                    !told_at_rest || (way - r).abs() < NEAR_M,
                    "{place}: told as at {way} m"
                );
            }
        }
        // This test would fail if nobody told him anew because he walks.
        assert!(by_way > 3, "{by_way}");
        assert!(without < LEAST * (1.0 - NEAR), "{without}");
        assert!(told_at_rest);
    }
}
