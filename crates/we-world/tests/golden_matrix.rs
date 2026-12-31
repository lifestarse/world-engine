//! The determinism golden matrix (ARCHITECTURE 11.6, goldens:G6): for a small matrix of
//! (seed, genesis, script) the world fingerprint after genesis, +1 day, +30 days, +1 year and a
//! +1000-year long skip. Every window must have done something before its fingerprint counts: each
//! names the subsystem events it has to contain (people act, weather days, birthdays, hazards, the
//! folded skip, the rolled-up years with their wars and cataclysms), and somebody has to live in the home
//! settlement at its end, so a golden can never pin a world in which nothing happened. The scripted scenes
//! (a fought scene and a controller's daily scene) are the scene goldens of `stage_env.rs`.
//! Blessing: see `check_golden` in tests/common (WE_BLESS=1, WE_BLESS_ONLY, WE_BLESS_REASON).
#![allow(clippy::unwrap_used)]
mod common;
use common::*;
use std::collections::BTreeMap;
use we_core::id::WorldSeed;
use we_core::record::MemStore;
use we_core::time::Span;
use we_sim::SimEvent;
use we_world::{Engine, WorldEvent};

/// Counts of the subsystem events in the log: sim event kinds, hazard kinds (`hazard:<kind>`) and
/// the world's long skips (`world.long_skip`).
fn counts(e: &Engine<MemStore>) -> BTreeMap<String, usize> {
    let mut c: BTreeMap<String, usize> = BTreeMap::new();
    for ev in e.god().events_of::<SimEvent>().unwrap() {
        *c.entry(ev.kind().to_string()).or_default() += 1;
        if let SimEvent::Hazard { kind, .. } = &ev {
            *c.entry(format!("hazard:{kind}")).or_default() += 1;
        }
    }
    for ev in e.god().events_of::<WorldEvent>().unwrap() {
        if matches!(ev, WorldEvent::LongSkip { .. }) {
            *c.entry("world.long_skip".into()).or_default() += 1;
        }
    }
    c
}

/// One window of a scenario: its label, how far the clock moves, and the event counts that must
/// grow in it.
struct Window {
    label: &'static str,
    span: Span,
    needs: &'static [&'static str],
}

/// Runs `e` through `windows`, returns its `<name>.genesis` and `<name>.<label>` fingerprints,
/// and checks that every window grew each of its needed counts and left at least one living
/// resident in the home settlement. Same inputs twice give the same fingerprints (the second engine is
/// built by `make` again).
fn scenario(
    name: &str,
    make: &dyn Fn() -> Engine<MemStore>,
    windows: &[Window],
) -> serde_json::Map<String, serde_json::Value> {
    let mut out = serde_json::Map::new();
    let mut e = make();
    let fp0 = fingerprint_of(&e);
    assert_eq!(
        fingerprint_of(&make()),
        fp0,
        "{name}: genesis is not deterministic"
    );
    out.insert(format!("{name}.genesis"), fp0.hex().into());
    let mut before = counts(&e);
    for w in windows {
        let t0 = e.now();
        e.advance(w.span).unwrap();
        assert_eq!(
            e.now().minute().0 - t0.minute().0,
            w.span.as_minutes_floor(),
            "{name}.{}: the advance did not run to its end",
            w.label
        );
        let after = counts(&e);
        let grew =
            |k: &str| after.get(k).copied().unwrap_or(0) - before.get(k).copied().unwrap_or(0);
        let delta: BTreeMap<&String, usize> = after
            .iter()
            .map(|(k, v)| (k, v - before.get(k).copied().unwrap_or(0)))
            .filter(|(_, d)| *d > 0)
            .collect();
        println!("{name}.{}: {delta:?}", w.label);
        for k in w.needs {
            assert!(
                grew(k) > 0,
                "{name}.{}: no {k} event in the window: {delta:?}",
                w.label
            );
        }
        assert!(
            !e.god().state().residents(e.info().home_site).is_empty(),
            "{name}.{}: nobody lives in the home settlement",
            w.label
        );
        out.insert(
            format!("{name}.{}", w.label),
            fingerprint_of(&e).hex().into(),
        );
        before = after;
    }
    out
}

fn planet(seed: u64, persons: u32) -> Engine<MemStore> {
    Engine::genesis(WorldSeed(seed), &spec(persons), full_cfg(), MemStore::new())
        .expect("full genesis")
}

#[test]
fn golden_matrix() {
    // Each scenario twice from nothing: the making itself is on trial.
    we_core::kept::reckon_all();
    let d1 = || Span::std_days(1);
    let d29 = || Span::std_days(29);
    // Planet worlds: the full genesis chain, the weather of the planet, local hazards and the
    // cataclysm schedule of the planet; then a year (a long skip, the sites in Background) and a
    // far long skip of 999 years more (the sites Statistical). Seed 1 has local hazard events and
    // damaged places within the first month; seed 2 has cataclysm onsets from the first day; seed 20
    // has a building set on fire within the first month.
    // In the y1000 window the sites settle one timeline year after the other (ARCHITECTURE 7.2,
    // `we_sim::daily`): a Rollup and a RolledUp row each, the wars of its country (polity tier,
    // `sim.war_declared`) and the cataclysms that reach it (planetary tier, `hazard:cataclysm`).
    // Seed 2 pins the wars. Seed 1 cannot: its home country is one province that borders no other
    // country, and without a player's decision the polity simulator (`we_society::polity`) starts wars
    // only between neighbours, so the wars of that planet are all between other countries.
    // Everybody who lived at the start dies in it; at its end a new generation of the roster lives in the
    // home settlement (DECISIONS 60). A seed that lacks a tier event is a finding to explain first
    // (as the wars of seed 1 above), not a need to drop.
    let planet_windows = |needs_d30: &'static [&'static str],
                          needs_y1: &'static [&'static str],
                          needs_y1000: &'static [&'static str]| {
        [
            Window {
                label: "d1",
                span: d1(),
                needs: &["sim.action", "sim.weather"],
            },
            Window {
                label: "d30",
                span: d29(),
                needs: needs_d30,
            },
            Window {
                label: "y1",
                span: Span::std_days(365 - 30),
                needs: needs_y1,
            },
            Window {
                label: "y1000",
                span: Span::years(999).expect("999 years"),
                needs: needs_y1000,
            },
        ]
    };
    let s1 = || {
        scenario(
            "planet_s1_p8",
            &|| planet(1, 8),
            &planet_windows(
                &[
                    "sim.action",
                    "sim.weather",
                    "sim.background",
                    "hazard:event",
                    "hazard:place_damaged",
                ],
                &[
                    "world.long_skip",
                    "sim.background",
                    "sim.birthday",
                    "sim.weather",
                    "hazard:cataclysm",
                ],
                &[
                    "world.long_skip",
                    "sim.person_died",
                    "sim.rollup",
                    "sim.rolled_up",
                    "hazard:cataclysm",
                ],
            ),
        )
    };
    let s2 = || {
        scenario(
            "planet_s2_p8",
            &|| planet(2, 8),
            &planet_windows(
                &[
                    "sim.action",
                    "sim.weather",
                    "sim.background",
                    "hazard:cataclysm",
                    "hazard:cataclysm_price",
                ],
                &[
                    "world.long_skip",
                    "sim.background",
                    "sim.birthday",
                    "hazard:cataclysm",
                ],
                &[
                    "world.long_skip",
                    "sim.person_died",
                    "sim.rollup",
                    "sim.rolled_up",
                    "sim.war_declared",
                    "hazard:cataclysm",
                ],
            ),
        )
    };
    // The burning place. Fires that reach a place are rare (DECISIONS 65): of the 48 seeds from 3 to 60
    // with a genesis only seed 20 has one in the first year, in its first month. (It was seed 15 until the
    // weather and the disasters took their numbers from the planet, DECISIONS 79: its lightning fire of
    // local day 56 belonged to the old weather.) No far skip here: seeds 1 and 2 pin it.
    let s20 = || {
        scenario(
            "planet_s20_p8",
            &|| planet(20, 8),
            &[
                Window {
                    label: "d1",
                    span: d1(),
                    needs: &["sim.background"],
                },
                Window {
                    label: "d30",
                    span: d29(),
                    needs: &[
                        "sim.background",
                        "hazard:place_damaged",
                        "hazard:place_burning",
                        "sim.displaced",
                    ],
                },
                Window {
                    label: "y1",
                    span: Span::std_days(365 - 30),
                    needs: &["world.long_skip", "sim.background", "hazard:place_damaged"],
                },
            ],
        )
    };
    // A bare world (no planet) of a larger settlement for a year.
    let bare_world = || {
        scenario(
            "bare_s3_p40",
            &|| bare(3, 40),
            &[
                Window {
                    label: "d1",
                    span: d1(),
                    needs: &["sim.action"],
                },
                Window {
                    label: "d30",
                    span: d29(),
                    needs: &["sim.action", "sim.attendance"],
                },
                Window {
                    label: "y1",
                    span: Span::std_days(365 - 30),
                    needs: &["sim.birthday"],
                },
            ],
        )
    };
    // They share nothing, so they live side by side.
    let out = std::thread::scope(|t| {
        let runs = [t.spawn(s1), t.spawn(s2), t.spawn(s20), t.spawn(bare_world)];
        (runs.into_iter())
            .flat_map(|r| r.join().unwrap_or_else(|e| std::panic::resume_unwind(e)))
            .collect::<serde_json::Map<_, _>>()
    });
    check_golden(
        "golden_matrix",
        "matrix.json",
        &serde_json::Value::Object(out),
    );
}
