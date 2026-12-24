//! scripts/check.sh, the repository's only full check run (there is no CI service): what it runs, that
//! it refuses to bless, and that nothing the default suite skips escapes it. It is run here with a
//! fake cargo (tests/common/fake_cargo.sh) that logs its arguments.
#![allow(clippy::unwrap_used)]
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// Runs check.sh with `stages`; `name` keeps the logs of parallel tests apart. Returns the output
/// and the logged cargo calls.
fn check(name: &str, stages: &[&str], env: &[(&str, &str)]) -> (Output, Vec<String>) {
    // Not the root: the script must find it by itself.
    check_from(Path::new(env!("CARGO_TARGET_TMPDIR")), name, stages, env)
}

/// `check` with `dir` as the caller's directory.
fn check_from(dir: &Path, name: &str, stages: &[&str], env: &[(&str, &str)]) -> (Output, Vec<String>) {
    let log = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("check_script_{name}.log"));
    std::fs::write(&log, "").unwrap();
    let out = Command::new("bash")
        .arg(root().join("scripts/check.sh"))
        .args(stages)
        .current_dir(dir)
        .env_remove("WE_BLESS")
        .env_remove("CI")
        .env_remove("FAKE_CARGO_FAIL")
        .env("CARGO", root().join("crates/we-world/tests/common/fake_cargo.sh"))
        .env("FAKE_CARGO_LOG", &log)
        .envs(env.iter().copied())
        .output()
        .expect("bash runs");
    let calls = std::fs::read_to_string(&log).unwrap().lines().map(str::to_string).collect();
    (out, calls)
}

fn stderr(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

#[test]
fn the_check_run_covers_every_suite_under_ci() {
    let (out, calls) = check("all", &[], &[]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    // CI=1 turns on the bless guard of the golden harness; CARGO is not passed on to cargo.
    let want = [
        "CI=1 CARGO= test --workspace --no-fail-fast",
        "CI=1 CARGO= test -p we-astro --features nbody --no-fail-fast",
        "CI=1 CARGO= test --release --workspace --tests --no-fail-fast -- --ignored",
        "CI=1 CARGO= test --release -p we-world --no-fail-fast \
         --test genesis_full --test stage_env --test golden_matrix --test golden_log",
    ];
    assert_eq!(calls, want);
    // A caller's CI=0, which would switch the guard off, is overridden.
    let (_, calls) = check("ci", &["nbody"], &[("CI", "0")]);
    assert_eq!(calls, want[1..2]);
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
    for (i, part) in ["test --workspace", "test --release --workspace", "golden_log"].into_iter().enumerate() {
        let (out, calls) = check(&format!("fail{i}"), &[], &[("FAKE_CARGO_FAIL", part)]);
        assert_eq!(out.status.code(), Some(1), "failing {part:?}");
        assert_eq!(calls.len(), 4, "failing {part:?}: {calls:?}");
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        assert_eq!(text.matches(": FAILED").count(), 1, "{text}");
    }
    // A mistyped stage or cargo is an error, not an empty pass.
    let (out, calls) = check("stage", &["default", "golden"], &[]);
    assert_eq!((out.status.code(), calls.len()), (Some(2), 0));
    let (out, _) = check("cargo", &[], &[("CARGO", "/no/such/cargo")]);
    assert_eq!(out.status.code(), Some(2));
}

#[test]
fn a_relative_cargo_is_taken_from_the_callers_directory() {
    let want = ["CI=1 CARGO= test -p we-astro --features nbody --no-fail-fast"];
    // The script changes to the root, where this path does not exist.
    let env = [("CARGO", "we-world/tests/common/fake_cargo.sh")];
    let (out, calls) = check_from(&root().join("crates"), "relative", &["nbody"], &env);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    assert_eq!(calls, want);
    // A name without a slash stays a PATH lookup.
    let common = root().join("crates/we-world/tests/common");
    let path = format!("{}:{}", common.display(), std::env::var("PATH").unwrap());
    let (out, calls) = check("bare", &["nbody"], &[("CARGO", "fake_cargo.sh"), ("PATH", path.as_str())]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    assert_eq!(calls, want);
}

/// Every .rs file under `crates/`.
fn sources() -> Vec<PathBuf> {
    let mut dirs = vec![root().join("crates")];
    let mut files = Vec::new();
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                dirs.push(path);
            } else if path.extension().is_some_and(|e| e == "rs") {
                files.push(path);
            }
        }
    }
    files.sort();
    files
}

#[test]
fn every_golden_test_file_also_runs_in_release() {
    let (_, calls) = check("goldens", &["release-goldens"], &[]);
    let run: Vec<&str> = calls[0].split(" --test ").skip(1).collect();
    let mut goldens = Vec::new();
    for path in sources().iter().filter(|p| p.parent().unwrap().ends_with("we-world/tests")) {
        let stem = path.file_stem().unwrap().to_str().unwrap();
        let text = std::fs::read_to_string(path).unwrap();
        if text.contains(concat!("check_", "golden(")) {
            assert!(run.contains(&stem), "{stem}.rs compares goldens but check.sh does not run it in release: {run:?}");
            goldens.push(stem.to_string());
        }
    }
    assert!(goldens.len() >= 3, "only {goldens:?} found");
}

#[test]
fn every_ignored_test_says_why_and_how_to_run_it() {
    let mut ignored = 0;
    for path in sources() {
        let text = std::fs::read_to_string(&path).unwrap();
        for (i, line) in text.lines().enumerate() {
            let Some(rest) = line.trim_start().strip_prefix("#[ignore") else { continue };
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
