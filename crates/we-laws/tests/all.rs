//! All integration tests of this crate in one program: as programs of their own they cost a link each after every edit below them.
//! A test is called by its file: `cargo test -p we-laws --test all things::`. A new file here needs its line below; a test in
//! crates/we-world/tests/workspace.rs looks for it.
#![allow(clippy::duplicate_mod)]
#[path = "bands.rs"]
mod bands;
#[path = "book_rows.rs"]
mod book_rows;
#[path = "expr.rs"]
mod expr;
#[path = "guide.rs"]
mod guide;
#[path = "law_rows.rs"]
mod law_rows;
#[path = "library.rs"]
mod library;
#[path = "no_names.rs"]
mod no_names;
#[path = "refusals.rs"]
mod refusals;
#[path = "run_attack/main.rs"]
mod run_attack;
#[path = "run_attack_signals/main.rs"]
mod run_attack_signals;
#[path = "run_bind/main.rs"]
mod run_bind;
#[path = "run_cases.rs"]
mod run_cases;
#[path = "run_five.rs"]
mod run_five;
#[path = "run_give_at.rs"]
mod run_give_at;
#[path = "run_host.rs"]
mod run_host;
#[path = "run_house.rs"]
mod run_house;
#[path = "run_kept.rs"]
mod run_kept;
#[path = "run_motion.rs"]
mod run_motion;
#[path = "run_motion_things.rs"]
mod run_motion_things;
#[path = "run_prints.rs"]
mod run_prints;
#[path = "run_same_bits.rs"]
mod run_same_bits;
#[path = "run_save.rs"]
mod run_save;
#[path = "run_signals/main.rs"]
mod run_signals;
#[path = "run_step/main.rs"]
mod run_step;
#[path = "run_stores.rs"]
mod run_stores;
#[path = "run_world.rs"]
mod run_world;
#[path = "shipped.rs"]
mod shipped;
#[path = "sources.rs"]
mod sources;
#[path = "things.rs"]
mod things;
