//! Workspace-level invariants hosted by the facade crate (ARCHITECTURE.md 11): RNG domain
//! uniqueness, event kind uniqueness, crate layering.
#![allow(clippy::unwrap_used)]
mod common;
use common::{repo_root, rs_files};
use std::collections::BTreeMap;

/// Every crate's `DOMAINS` and `KIND_AUDIENCES`, in layer order. The CLI defines none, and `we-laws` has none yet: in
/// this build it draws nothing and logs nothing.
fn domains() -> Vec<&'static [we_core::rng::Domain]> {
    vec![
        we_core::DOMAINS,
        we_contracts::DOMAINS,
        we_checks::DOMAINS,
        we_names::DOMAINS,
        we_planet::DOMAINS,
        we_sky::DOMAINS,
        we_astro::DOMAINS,
        we_cosmos::DOMAINS,
        we_body::DOMAINS,
        we_perception::DOMAINS,
        we_environ::DOMAINS,
        we_fight::DOMAINS,
        we_acts::DOMAINS,
        we_society::DOMAINS,
        we_mind::DOMAINS,
        we_space::DOMAINS,
        we_hazards::DOMAINS,
        we_sim::DOMAINS,
        we_acts_material::DOMAINS,
        we_acts_social::DOMAINS,
        we_links::DOMAINS,
        we_world::DOMAINS,
    ]
}

fn kinds() -> Vec<&'static [(&'static str, we_core::event::Audience)]> {
    vec![
        we_core::KIND_AUDIENCES,
        we_contracts::KIND_AUDIENCES,
        we_checks::KIND_AUDIENCES,
        we_names::KIND_AUDIENCES,
        we_planet::KIND_AUDIENCES,
        we_sky::KIND_AUDIENCES,
        we_cosmos::KIND_AUDIENCES,
        we_body::KIND_AUDIENCES,
        we_perception::KIND_AUDIENCES,
        we_environ::KIND_AUDIENCES,
        we_fight::KIND_AUDIENCES,
        we_acts::KIND_AUDIENCES,
        we_society::KIND_AUDIENCES,
        we_mind::KIND_AUDIENCES,
        we_space::KIND_AUDIENCES,
        we_hazards::KIND_AUDIENCES,
        we_sim::KIND_AUDIENCES,
        we_acts_material::KIND_AUDIENCES,
        we_acts_social::KIND_AUDIENCES,
        we_links::KIND_AUDIENCES,
        we_world::KIND_AUDIENCES,
    ]
}

#[test]
fn rng_domains_are_unique_across_crates() {
    let all = domains();
    assert_eq!(
        all.len(),
        22,
        "one list per crate (we-cli and we-laws have none)"
    );
    we_core::rng::assert_unique_domains(&all).expect("rng domains are unique across the workspace");
}

#[test]
fn event_kinds_are_unique_across_crates() {
    let lists = kinds();
    assert_eq!(
        lists.len(),
        22,
        "one list per crate (we-cli and we-laws have none)"
    );
    we_core::event::check_kinds(&lists).expect("event kinds are unique");
}

/// Normal (non-dev) `we-*` dependencies of a crate manifest.
fn we_deps(manifest: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut in_deps = false;
    for line in manifest.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_deps = line == "[dependencies]";
            continue;
        }
        if in_deps && line.starts_with("we-") {
            if let Some(name) = line.split(['=', ' ', '.']).next() {
                out.push(name.to_string());
            }
        }
    }
    out
}

#[test]
fn crates_depend_only_downwards() {
    let plan: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(repo_root().join("requests/_crate_plan.json"))
            .expect("crate plan"),
    )
    .expect("json");
    let mut wave: BTreeMap<String, i64> = BTreeMap::new();
    for c in plan.as_array().expect("array") {
        wave.insert(
            c["name"].as_str().expect("name").to_string(),
            c["wave"].as_i64().expect("wave"),
        );
    }
    assert!(wave.len() >= 20, "plan lists {} crates", wave.len());
    let mut edges = 0;
    for (name, w) in &wave {
        let manifest =
            std::fs::read_to_string(repo_root().join("crates").join(name).join("Cargo.toml"))
                .unwrap_or_else(|_| panic!("manifest of {name}"));
        for dep in we_deps(&manifest) {
            let dw = *wave
                .get(&dep)
                .unwrap_or_else(|| panic!("{name} depends on unknown crate {dep}"));
            assert!(
                dw < *w,
                "{name} (wave {w}) depends on {dep} (wave {dw}): layering is strictly downwards"
            );
            assert!(
                dep != "we-world" || name == "we-cli",
                "only the CLI may depend on the facade, not {name}"
            );
            edges += 1;
        }
    }
    assert!(edges > 40, "only {edges} edges parsed");
    // The facade sits above every simulation crate.
    let top = wave["we-world"];
    assert!(wave
        .iter()
        .all(|(n, w)| *w < top || n == "we-world" || n == "we-cli"));
}

#[test]
fn the_facade_itself_has_no_forbidden_shortcuts() {
    // Determinism policy (ARCHITECTURE.md 5): no wall clock, no hash-order containers, no ambient RNG.
    // Every source file, submodule directories included.
    let files = rs_files(&repo_root().join("crates/we-world/src"));
    assert!(
        files.iter().any(|p| p.ends_with("dispatch/typed.rs")),
        "submodules are checked"
    );
    for path in files {
        let text = std::fs::read_to_string(&path).expect("read");
        for banned in [
            "HashMap",
            "HashSet",
            "SystemTime",
            "Instant::now",
            "thread_rng",
            "todo!(",
            "unimplemented!(",
        ] {
            assert!(!text.contains(banned), "{} uses {banned}", path.display());
        }
    }
}

/// The crates whose integration tests are one program list their files in tests/all.rs; a file not listed would never run.
#[test]
fn no_test_file_is_left_out_of_the_one_program() {
    let mut programs = 0;
    for krate in std::fs::read_dir(repo_root().join("crates")).unwrap() {
        let tests = krate.unwrap().path().join("tests");
        let Ok(all) = std::fs::read_to_string(tests.join("all.rs")) else {
            continue;
        };
        programs += 1;
        for entry in std::fs::read_dir(&tests).unwrap() {
            let path = entry.unwrap().path();
            let name = path.file_name().unwrap().to_str().unwrap().to_string();
            let file = if path.join("main.rs").exists() {
                format!("{name}/main.rs")
            } else {
                name
            };
            assert!(
                !file.ends_with(".rs") || file == "all.rs" || all.contains(&format!("\"{file}\"")),
                "{} is not in {}",
                file,
                tests.join("all.rs").display()
            );
        }
    }
    assert!(programs >= 3, "the scan is broken: {programs}");
}
