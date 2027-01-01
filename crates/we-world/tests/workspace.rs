//! Workspace-level invariants hosted by the facade crate (ARCHITECTURE.md 11): RNG domain
//! uniqueness, event kind uniqueness, crate layering.
#![allow(clippy::unwrap_used)]
mod common;
use common::{repo_root, rs_files};
use std::collections::{BTreeMap, BTreeSet};

/// The `DOMAINS` of the crates that draw, in layer order.
fn domains() -> Vec<(&'static str, &'static [we_core::rng::Domain])> {
    vec![
        ("we-core", we_core::DOMAINS),
        ("we-contracts", we_contracts::DOMAINS),
        ("we-checks", we_checks::DOMAINS),
        ("we-names", we_names::DOMAINS),
        ("we-planet", we_planet::DOMAINS),
        ("we-sky", we_sky::DOMAINS),
        ("we-astro", we_astro::DOMAINS),
        ("we-cosmos", we_cosmos::DOMAINS),
        ("we-body", we_body::DOMAINS),
        ("we-perception", we_perception::DOMAINS),
        ("we-environ", we_environ::DOMAINS),
        ("we-fight", we_fight::DOMAINS),
        ("we-acts", we_acts::DOMAINS),
        ("we-society", we_society::DOMAINS),
        ("we-mind", we_mind::DOMAINS),
        ("we-space", we_space::DOMAINS),
        ("we-hazards", we_hazards::DOMAINS),
        ("we-sim", we_sim::DOMAINS),
        ("we-acts-material", we_acts_material::DOMAINS),
        ("we-acts-social", we_acts_social::DOMAINS),
        ("we-links", we_links::DOMAINS),
        ("we-world", we_world::DOMAINS),
    ]
}

/// The `KIND_AUDIENCES` of the crates that log, in layer order.
fn kinds() -> Vec<(
    &'static str,
    &'static [(&'static str, we_core::event::Audience)],
)> {
    vec![
        ("we-core", we_core::KIND_AUDIENCES),
        ("we-contracts", we_contracts::KIND_AUDIENCES),
        ("we-checks", we_checks::KIND_AUDIENCES),
        ("we-names", we_names::KIND_AUDIENCES),
        ("we-planet", we_planet::KIND_AUDIENCES),
        ("we-sky", we_sky::KIND_AUDIENCES),
        ("we-cosmos", we_cosmos::KIND_AUDIENCES),
        ("we-body", we_body::KIND_AUDIENCES),
        ("we-perception", we_perception::KIND_AUDIENCES),
        ("we-environ", we_environ::KIND_AUDIENCES),
        ("we-fight", we_fight::KIND_AUDIENCES),
        ("we-acts", we_acts::KIND_AUDIENCES),
        ("we-society", we_society::KIND_AUDIENCES),
        ("we-mind", we_mind::KIND_AUDIENCES),
        ("we-space", we_space::KIND_AUDIENCES),
        ("we-hazards", we_hazards::KIND_AUDIENCES),
        ("we-sim", we_sim::KIND_AUDIENCES),
        ("we-acts-material", we_acts_material::KIND_AUDIENCES),
        ("we-acts-social", we_acts_social::KIND_AUDIENCES),
        ("we-links", we_links::KIND_AUDIENCES),
        ("we-world", we_world::KIND_AUDIENCES),
    ]
}

/// A source file up to the tests that are written in it, without the lines that are only a comment.
fn code_of(file: &std::path::Path) -> String {
    let text = std::fs::read_to_string(file).unwrap_or_else(|e| panic!("{}: {e}", file.display()));
    let lines: Vec<&str> = text.lines().collect();
    let tests =
        |l: &[&str]| l[0] == "#[cfg(test)]" && l[1].starts_with("mod ") && l[1].ends_with('{');
    let end = lines.windows(2).position(tests).unwrap_or(lines.len());
    let code = lines[..end]
        .iter()
        .filter(|l| !l.trim_start().starts_with("//"));
    code.copied().collect::<Vec<_>>().join("\n")
}

/// The crates of the tree by name, each with its source files without those of tests.
fn crates() -> BTreeMap<String, Vec<std::path::PathBuf>> {
    let mut out = BTreeMap::new();
    for entry in std::fs::read_dir(repo_root().join("crates")).expect("crates") {
        let dir = entry.expect("directory entry").path();
        if !dir.join("Cargo.toml").is_file() {
            continue;
        }
        let src = dir.join("src");
        let mut files = rs_files(&src);
        files.retain(|f| {
            let parts = f.strip_prefix(&src).unwrap().iter();
            !parts
                .map(|p| p.to_string_lossy())
                .any(|p| p.contains("tests"))
        });
        let name = dir.file_name().unwrap().to_string_lossy().into_owned();
        out.insert(name, files);
    }
    out
}

/// The crates whose `lib.rs` exports a list of this name.
fn exporters(list: &str) -> BTreeSet<String> {
    let is_word = |c: char| c.is_alphanumeric() || c == '_';
    let all = crates().into_iter().filter(|(name, _)| {
        let lib = repo_root().join("crates").join(name).join("src/lib.rs");
        lib.is_file() && code_of(&lib).split(|c| !is_word(c)).any(|w| w == list)
    });
    all.map(|(name, _)| name).collect()
}

/// Every kind of event that a payload in this code has, by its letters: `const KIND` itself, or what a macro puts there.
fn kinds_in(code: &str) -> Vec<&str> {
    const KIND: &str = "const KIND: &'static str = ";
    let told = code.split(KIND).skip(1);
    let mut out: Vec<&str> = (told.clone())
        .filter_map(|t| t.strip_prefix('"')?.split('"').next())
        .collect();
    if told.into_iter().any(|t| t.starts_with('$')) {
        let part = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_lowercase() || c == '_');
        let is_kind = |s: &&str| s.split_once('.').is_some_and(|(a, b)| part(a) && part(b));
        out.extend(code.split('"').skip(1).step_by(2).filter(is_kind));
    }
    out
}

#[test]
fn rng_domains_are_unique_across_crates() {
    let all = domains();
    let named: BTreeSet<String> = all.iter().map(|(name, _)| name.to_string()).collect();
    assert_eq!(
        named,
        exporters("DOMAINS"),
        "every list of the tree is here"
    );
    let all: Vec<_> = all.into_iter().map(|(_, list)| list).collect();
    we_core::rng::assert_unique_domains(&all).expect("rng domains are unique across the workspace");
}

/// No crate can log a kind that is not looked at here: every list of the tree is in `kinds`, and every payload in the list of its crate.
#[test]
fn event_kinds_are_unique_across_crates() {
    let lists: BTreeMap<&str, _> = kinds().into_iter().collect();
    let named: BTreeSet<String> = lists.keys().map(|name| name.to_string()).collect();
    assert_eq!(
        named,
        exporters("KIND_AUDIENCES"),
        "every list of the tree is here"
    );
    let mut payloads = 0;
    for (name, files) in crates() {
        let list = lists.get(name.as_str()).copied().unwrap_or_default();
        for file in files {
            let code = code_of(&file);
            for kind in kinds_in(&code) {
                let at = file.display();
                let listed = list.iter().any(|(k, _)| *k == kind);
                assert!(listed, "{kind} of {at} is in no list of {name}");
                payloads += 1;
            }
        }
    }
    assert!(payloads > 0, "no payload found in the tree");
    let lists: Vec<_> = kinds().into_iter().map(|(_, list)| list).collect();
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
