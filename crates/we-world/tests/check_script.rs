//! scripts/check.sh, the repository's full test run (there is no CI service): what it runs, that it
//! refuses to bless, that every #[ignore] test says how to run it, and that the json goldens of
//! we-world (ARCHITECTURE.md 11.6) also run in release. Frozen vectors in the other crates run in the
//! test profile only. The everyday run and the slow list are scripts/test.sh. It runs tests only: the `cargo fmt --check` and `cargo clippy` of
//! ARCHITECTURE.md 11 are run separately. It is run here with a fake cargo
//! (tests/common/fake_cargo.sh) that logs its arguments.
#![allow(clippy::unwrap_used)]
mod common;
use common::{repo_root, rs_files};
use std::path::Path;
use std::process::{Command, Output};

/// Scratch directory of the integration tests, shared by every test file: names start with check_script.
const TMP: &str = env!("CARGO_TARGET_TMPDIR");

/// Runs check.sh with `stages`; `name` keeps the logs of parallel tests apart. Returns the output
/// and the logged cargo calls.
fn check(name: &str, stages: &[&str], env: &[(&str, &str)]) -> (Output, Vec<String>) {
    // Not the root: the script must find it by itself.
    check_from(
        &repo_root().join("scripts/check.sh"),
        Path::new(TMP),
        name,
        stages,
        env,
    )
}

/// `check` with `script` as the path given to bash and `dir` as the caller's directory.
fn check_from(
    script: &Path,
    dir: &Path,
    name: &str,
    stages: &[&str],
    env: &[(&str, &str)],
) -> (Output, Vec<String>) {
    let log = Path::new(TMP).join(format!("check_script_{name}.log"));
    std::fs::write(&log, "").unwrap();
    let out = Command::new("bash")
        .arg(script)
        .args(stages)
        .current_dir(dir)
        .env_remove("WE_BLESS")
        .env_remove("CI")
        .env_remove("CDPATH")
        .env_remove("CARGO_TARGET_DIR")
        .env_remove("FAKE_CARGO_FAIL")
        .env_remove("FAKE_CARGO_ENV_LOG")
        .env(
            "CARGO",
            repo_root().join("crates/we-world/tests/common/fake_cargo.sh"),
        )
        // The everyday run, scripts/test.sh, is played by the same script: it logs its arguments.
        .env(
            "TEST_RUN",
            repo_root().join("crates/we-world/tests/common/fake_cargo.sh"),
        )
        .env("FAKE_CARGO_LOG", &log)
        .envs(env.iter().copied())
        .output()
        .expect("bash runs");
    let calls = std::fs::read_to_string(&log)
        .unwrap()
        .lines()
        .map(str::to_string)
        .collect();
    (out, calls)
}

fn said(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn stderr(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

#[test]
fn the_check_run_covers_every_suite_under_ci() {
    let (out, calls) = check("all", &[], &[]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    // The everyday run and the slow list get CARGO, for they build with it.
    let fake = repo_root().join("crates/we-world/tests/common/fake_cargo.sh");
    let (every_day, rest) = calls.split_at(2);
    assert_eq!(every_day[0], format!("CI=1 CARGO={} ", fake.display()));
    assert_eq!(
        every_day[1],
        format!("CI=1 CARGO={} --slow", fake.display())
    );
    // CI=1 turns on the bless guard of the golden harness; CARGO is not passed on to cargo.
    let want = [
        "CI=1 CARGO= test --workspace --doc --no-fail-fast",
        "CI=1 CARGO= test -p we-astro --features nbody --no-fail-fast",
        // The feature is named so that a slow N-body test would not depend on the self
        // dev-dependency of we-astro.
        "CI=1 CARGO= test --release --workspace --features we-astro/nbody --tests --no-fail-fast -- --ignored",
        "CI=1 CARGO= test --release -p we-world --no-fail-fast \
         --test all -- genesis_full:: stage_env:: golden_matrix:: golden_log::",
    ];
    assert_eq!(rest, want);
    assert!(!said(&out).contains("NOT RUN"), "{}", said(&out));
    // A caller's CI=0, which would switch the guard off, is overridden; and what was not asked for is named.
    let (out, calls) = check("ci", &["nbody"], &[("CI", "0")]);
    assert_eq!(calls, want[1..2]);
    for stage in ["default", "slow", "docs", "ignored", "release-goldens"] {
        assert!(
            said(&out).contains(&format!("NOT RUN: {stage}\n")),
            "{stage}"
        );
    }
}

#[test]
fn the_check_run_refuses_to_bless() {
    // Set to anything, the empty string and 0 included.
    for (i, v) in ["1", "0", ""].into_iter().enumerate() {
        let (out, calls) = check(&format!("bless{i}"), &[], &[("WE_BLESS", v)]);
        assert_eq!(out.status.code(), Some(2), "WE_BLESS={v:?}");
        assert!(stderr(&out).contains("WE_BLESS"), "{}", stderr(&out));
        assert!(calls.is_empty(), "WE_BLESS={v:?} still ran {calls:?}");
    }
}

#[test]
fn a_failed_stage_fails_the_check_run_and_the_rest_still_runs() {
    for (i, part) in [
        "--slow",
        "test --workspace --doc",
        "test --release --workspace",
        "golden_log",
    ]
    .into_iter()
    .enumerate()
    {
        let (out, calls) = check(&format!("fail{i}"), &[], &[("FAKE_CARGO_FAIL", part)]);
        assert_eq!(out.status.code(), Some(1), "failing {part:?}");
        assert_eq!(calls.len(), 6, "failing {part:?}: {calls:?}");
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        assert_eq!(text.matches(": FAILED").count(), 1, "{text}");
    }
    // A mistyped stage or cargo is an error, not an empty pass. Several names in one argument are no
    // stage either: they used to pass without running anything.
    let bad: [&[&str]; 5] = [
        &["default", "golden"],
        &["nbody ignored"],
        &["ignored release-goldens", "nbody"],
        &["default nbody ignored release-goldens"],
        &[""],
    ];
    for (i, stages) in bad.into_iter().enumerate() {
        let (out, calls) = check(&format!("stage{i}"), stages, &[]);
        assert_eq!(out.status.code(), Some(2), "{stages:?}");
        assert!(calls.is_empty(), "{stages:?} ran {calls:?}");
    }
    let (out, _) = check("cargo", &[], &[("CARGO", "/no/such/cargo")]);
    assert_eq!(out.status.code(), Some(2));
}

#[test]
fn a_relative_cargo_is_taken_from_the_callers_directory() {
    let want = ["CI=1 CARGO= test -p we-astro --features nbody --no-fail-fast"];
    // The script changes to the root, where this path does not exist.
    let env = [("CARGO", "we-world/tests/common/fake_cargo.sh")];
    let (out, calls) = check_from(
        &repo_root().join("scripts/check.sh"),
        &repo_root().join("crates"),
        "relative",
        &["nbody"],
        &env,
    );
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    assert_eq!(calls, want);
    // A name without a slash stays a PATH lookup.
    let common = repo_root().join("crates/we-world/tests/common");
    let path = format!("{}:{}", common.display(), std::env::var("PATH").unwrap());
    let (out, calls) = check(
        "bare",
        &["nbody"],
        &[("CARGO", "fake_cargo.sh"), ("PATH", path.as_str())],
    );
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    assert_eq!(calls, want);
}

/// Runs the `nbody` stage and returns the working directory and the CARGO_TARGET_DIR cargo saw.
fn cargo_env(script: &Path, dir: &Path, name: &str, var: (&str, &str)) -> (String, String) {
    let log = Path::new(TMP).join(format!("check_script_{name}.env"));
    std::fs::write(&log, "").unwrap();
    let env = [var, ("FAKE_CARGO_ENV_LOG", log.to_str().unwrap())];
    let (out, _) = check_from(script, dir, name, &["nbody"], &env);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    let text = std::fs::read_to_string(&log).unwrap();
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 2, "one cargo call: {lines:?}");
    (lines[0].to_string(), lines[1].to_string())
}

#[test]
fn a_relative_target_dir_is_taken_from_the_callers_directory() {
    let (script, tmp) = (repo_root().join("scripts/check.sh"), Path::new(TMP));
    let (_, target) = cargo_env(
        &script,
        tmp,
        "target_rel",
        ("CARGO_TARGET_DIR", "check_script_x"),
    );
    let target = Path::new(&target);
    assert!(target.is_absolute(), "{target:?}");
    assert_eq!(target.file_name().unwrap(), "check_script_x");
    assert_eq!(
        target.parent().unwrap().canonicalize().unwrap(),
        tmp.canonicalize().unwrap()
    );
    let abs = tmp.join("check_script_y");
    let (_, target) = cargo_env(
        &script,
        tmp,
        "target_abs",
        ("CARGO_TARGET_DIR", abs.to_str().unwrap()),
    );
    assert_eq!(Path::new(&target), abs);
}

/// `cd scripts/..` looks in CDPATH first, so a CDPATH entry with its own scripts/ took the run there.
#[test]
fn cdpath_does_not_move_the_run_to_another_directory() {
    let other = Path::new(TMP).join("check_script_cdpath");
    std::fs::create_dir_all(other.join("scripts")).unwrap();
    // Only a relative script path makes the script's cd relative.
    let (dir, _) = cargo_env(
        Path::new("scripts/check.sh"),
        &repo_root(),
        "cdpath",
        ("CDPATH", other.to_str().unwrap()),
    );
    assert_eq!(
        Path::new(&dir).canonicalize().unwrap(),
        repo_root().canonicalize().unwrap()
    );
}

/// Two we-acts tests return early without corpora kept outside the repository; the summary must say so.
/// A copy of the script runs in a scratch tree, so the real corpora do not matter.
#[test]
fn missing_reference_corpora_are_reported() {
    const DIR: &str = "books/ryu-an/engine/sim/acts/data/sources";
    const FILES: [&str; 4] = [
        "vn_pred_prims.tsv",
        "verbnet.json",
        "atus.tsv",
        "compendium.tsv",
    ];
    let acts = std::fs::read_to_string(
        repo_root().join("crates/we-acts/src/tests/grasp_coverage_lowering.rs"),
    )
    .unwrap();
    assert!(
        acts.contains(&format!("../../../{DIR}")),
        "the we-acts tests read another directory than check.sh looks in"
    );
    let tmp = Path::new(TMP).join("check_script_corpora");
    let (scripts, data) = (tmp.join("repo/scripts"), tmp.join(DIR));
    std::fs::create_dir_all(&scripts).unwrap();
    std::fs::create_dir_all(&data).unwrap();
    let script = scripts.join("check.sh");
    std::fs::copy(repo_root().join("scripts/check.sh"), &script).unwrap();
    let summary = || {
        let (out, _) = check_from(&script, &tmp, "corpora", &["default"], &[]);
        assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    for f in FILES {
        assert!(
            acts.contains(&format!("\"{f}\"")),
            "no we-acts test reads {f}"
        );
        std::fs::write(data.join(f), "").unwrap();
    }
    let text = summary();
    assert!(!text.contains("NOT CHECKED"), "{text}");
    for f in FILES {
        std::fs::remove_file(data.join(f)).unwrap();
        let text = summary();
        assert!(
            text.lines()
                .any(|l| l.contains("NOT CHECKED") && l.ends_with(&format!(": {f}"))),
            "{f}: {text}"
        );
        std::fs::write(data.join(f), "").unwrap();
    }
}

/// The goldens of ARCHITECTURE.md 11.6 are the json files of tests/golden, compared by `check_golden`
/// (tests/common), which only the tests of we-world can call.
#[test]
fn every_we_world_json_golden_also_runs_in_release() {
    let (_, calls) = check("goldens", &["release-goldens"], &[]);
    let run: Vec<&str> = calls[0]
        .split(' ')
        .filter_map(|word| word.strip_suffix("::"))
        .collect();
    let mut goldens = Vec::new();
    let tests = repo_root().join("crates/we-world/tests");
    // Not tests/common, which defines `check_golden` and is no test target.
    for path in rs_files(&tests)
        .iter()
        .filter(|p| p.parent() == Some(tests.as_path()))
    {
        let stem = path.file_stem().unwrap().to_str().unwrap();
        let text = std::fs::read_to_string(path).unwrap();
        if text.contains(concat!("check_", "golden(")) {
            assert!(
                run.contains(&stem),
                "{stem}.rs compares goldens but check.sh does not run it in release: {run:?}"
            );
            goldens.push(stem.to_string());
        }
    }
    assert!(goldens.len() >= 3, "only {goldens:?} found");
}

#[test]
fn every_ignored_test_says_why_and_how_to_run_it() {
    let mut ignored = 0;
    for path in rs_files(&repo_root().join("crates")) {
        let text = std::fs::read_to_string(&path).unwrap();
        for (i, line) in text.lines().enumerate() {
            let Some(rest) = line.trim_start().strip_prefix("#[ignore") else {
                continue;
            };
            ignored += 1;
            assert!(
                rest.contains("cargo test"),
                "{}:{}: #[ignore] needs a reason with the `cargo test` command that runs it",
                path.display(),
                i + 1
            );
        }
    }
    assert!(ignored >= 1, "no ignored test found: the scan is broken");
}

/// .config/nextest.toml names the slow list twice: what the everyday run leaves out must be what the slow run runs, or a test runs nowhere.
#[test]
fn the_slow_list_is_left_out_of_the_everyday_run_and_run_by_the_slow_one() {
    let text = std::fs::read_to_string(repo_root().join(".config/nextest.toml")).unwrap();
    let filters: Vec<Vec<&str>> = text
        .split("default-filter = '''")
        .skip(1)
        .map(|rest| {
            let filter = rest.split("'''").next().unwrap();
            let lines = filter.lines().map(str::trim);
            lines.filter(|l| l.contains("test(=")).collect()
        })
        .collect();
    assert_eq!(filters.len(), 2, "one filter for each profile");
    assert!(!filters[0].is_empty());
    assert_eq!(filters[0], filters[1]);
    assert!(text.contains("default-filter = '''not ("));
}
