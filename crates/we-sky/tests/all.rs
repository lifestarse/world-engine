//! All integration tests of this crate in one program: as programs of their own they cost a link each after every edit below them.
//! A test is called by its file: `cargo test -p we-sky --test all proptests::`. A new file here needs its line below; a test in
//! crates/we-world/tests/workspace.rs looks for it.
#![allow(clippy::duplicate_mod)]
#[path = "p3_batch_optim.rs"]
mod p3_batch_optim;
#[path = "p3_bay.rs"]
mod p3_bay;
#[path = "p3_behaviour.rs"]
mod p3_behaviour;
#[path = "p3_cases.rs"]
mod p3_cases;
#[path = "p3_clock_tides.rs"]
mod p3_clock_tides;
#[path = "p3_spec_checks.rs"]
mod p3_spec_checks;
#[path = "p4_batch_names.rs"]
mod p4_batch_names;
#[path = "p4_invariants.rs"]
mod p4_invariants;
#[path = "p4_spec_checks.rs"]
mod p4_spec_checks;
#[path = "p4_weather.rs"]
mod p4_weather;
#[path = "pair.rs"]
mod pair;
#[path = "proptests.rs"]
mod proptests;
