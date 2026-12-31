//! All integration tests of this crate in one program: as programs of their own they cost thirty seconds of linking each after every edit below them.
//! A test is called by its file: `cargo test -p we-world --test all workspace::`. A new file here needs its line below; a test in
//! crates/we-world/tests/workspace.rs looks for it.
#![allow(clippy::duplicate_mod)]
#[path = "check_script.rs"]
mod check_script;
#[path = "control.rs"]
mod control;
#[path = "described.rs"]
mod described;
#[path = "determinism.rs"]
mod determinism;
#[path = "engine.rs"]
mod engine;
#[path = "generations.rs"]
mod generations;
#[path = "genesis_full.rs"]
mod genesis_full;
#[path = "god_view.rs"]
mod god_view;
#[path = "golden_log.rs"]
mod golden_log;
#[path = "golden_matrix.rs"]
mod golden_matrix;
#[path = "long_acts.rs"]
mod long_acts;
#[path = "moments.rs"]
mod moments;
#[path = "persist.rs"]
mod persist;
#[path = "residents.rs"]
mod residents;
#[path = "review_fixes.rs"]
mod review_fixes;
#[path = "scene.rs"]
mod scene;
#[path = "scene_talk.rs"]
mod scene_talk;
#[path = "skip_live.rs"]
mod skip_live;
#[path = "stage_env.rs"]
mod stage_env;
#[path = "workspace.rs"]
mod workspace;
