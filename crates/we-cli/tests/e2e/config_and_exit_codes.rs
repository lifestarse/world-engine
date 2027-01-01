//! Tests of observe, kept sessions, the config command, exit codes, the save lock, output form and the binary.

use super::*;

#[test]
pub(super) fn observe_prints_observations_and_reads_intents() {
    let dir = tmp("observe");
    new_bare(&dir, 51, 3);
    let (_, p) = we1(&["inspect", &s(&dir), "people"]);
    let who = p["result"]["people"][0]["person"]
        .as_str()
        .unwrap()
        .to_string();
    let fp0 = fingerprint(&dir);
    // A dry run changes nothing.
    let (code, out) = we(
        &[
            "observe",
            &s(&dir),
            "--person",
            &who,
            "--steps",
            "2",
            "--dry-run",
        ],
        "",
    );
    assert_eq!(code, 0, "{out:?}");
    let obs: Vec<&Value> = out
        .iter()
        .filter(|v| v.get("observation").is_some())
        .collect();
    assert_eq!(obs.len(), 2, "{out:?}");
    let sum = out.last().unwrap();
    assert_eq!(sum["decisions"], 2);
    assert_eq!(sum["persisted"], false);
    assert_eq!(fingerprint(&dir), fp0);
    // Interactive: an intent, a bad line, a wait, then quit.
    let input = "{\"choice\":\"wait\"}\nnot json\n{\"wait_ms\":600000}\n{\"quit\":true}\n";
    let (code, out) = we(
        &[
            "observe",
            &s(&dir),
            "--person",
            &who,
            "--steps",
            "5",
            "--interactive",
        ],
        input,
    );
    assert_eq!(code, 0, "{out:?}");
    let sum = out.last().unwrap();
    assert_eq!(sum["end"], "quit");
    assert_eq!(sum["decisions"], 2);
    assert_eq!(sum["persisted"], true);
    assert!(out
        .iter()
        .any(|v| v["decision"] == "intent" && v["issues"] == json!([])));
    assert!(out.iter().any(|v| v["error"]["code"] == "bad_answer"));
    assert!(out.iter().any(|v| v["decision"] == "wait"));
    assert_ne!(fingerprint(&dir), fp0);
    let (code, bad) = we1(&["observe", &s(&dir), "--person", "p_0000000000000001"]);
    assert_eq!(
        (code, bad["error"]["code"].as_str()),
        (1, Some("unknown_person"))
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
pub(super) fn a_kept_session_is_deferred_by_later_runs() {
    let dir = tmp("keep");
    new_bare(&dir, 52, 3);
    let (_, p) = we1(&["inspect", &s(&dir), "people"]);
    let who = p["result"]["people"][1]["person"]
        .as_str()
        .unwrap()
        .to_string();
    let (code, out) = we(&["observe", &s(&dir), "--person", &who, "--keep"], "");
    assert_eq!(code, 0, "{out:?}");
    assert_eq!(out.last().unwrap()["attached"], true);
    // With --no-defer the run stops at the saved session's next decision.
    let (code, r) = we1(&["run", &s(&dir), "--days", "1", "--quiet", "--no-defer"]);
    assert_eq!(code, 0, "{r}");
    assert_eq!(r["stopped"], "need_decision", "{r}");
    assert_ne!(r["now"], r["target"]);
    // Otherwise the run defers it to the NPC policy and reaches its end.
    let (code, r) = we1(&["run", &s(&dir), "--days", "1", "--quiet"]);
    assert_eq!(code, 0, "{r}");
    assert!(r["deferred"].as_u64().unwrap() >= 1, "{r}");
    assert_eq!(r["stopped"], "budget_spent");
    assert_eq!(r["now"], r["target"]);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A kept session is not lost to its own user: the next `observe` of the same person goes on with it.
#[test]
pub(super) fn a_kept_session_is_continued_by_the_next_observe() {
    let dir = tmp("continue");
    new_bare(&dir, 53, 3);
    let (_, p) = we1(&["inspect", &s(&dir), "people"]);
    let who = p["result"]["people"][1]["person"]
        .as_str()
        .unwrap()
        .to_string();
    // The minute of the first observation and the final object.
    let observe = |keep: bool| -> (i64, Value) {
        let d = s(&dir);
        let mut args = vec!["observe", d.as_str(), "--person", who.as_str()];
        if keep {
            args.push("--keep");
        }
        let (code, mut out) = we(&args, "");
        assert_eq!(code, 0, "{out:?}");
        let seen = out.iter().find(|v| v.get("observation").is_some());
        let at = seen.expect("an observation")["now"]["minute"]
            .as_i64()
            .unwrap();
        (at, out.pop().unwrap())
    };
    let sessions = || we1(&["inspect", &s(&dir), "world"]).1["result"]["sessions"].clone();

    let (t1, sum) = observe(true);
    assert_eq!(
        (&sum["controller"], &sum["continued"]),
        (&json!(1), &Value::Null),
        "{sum}"
    );
    assert_eq!(sum["attached"], true, "{sum}");
    assert_eq!(
        sessions(),
        json!([{"controller": 1, "person": who, "mode": "deferred", "died": false}])
    );
    // The policy decides for him for an hour; then he is asked again, in the same session.
    let (t2, sum) = observe(false);
    assert_eq!(
        (&sum["controller"], &sum["continued"]),
        (&json!(1), &json!("deferred")),
        "{sum}"
    );
    assert_eq!(sum["attached"], false, "{sum}");
    assert!(t2 >= t1 + 60, "{t1} and {t2}");
    assert_eq!(sessions(), json!([]));
    let (_, sum) = observe(false);
    assert_eq!(
        (&sum["controller"], &sum["continued"]),
        (&json!(2), &Value::Null),
        "{sum}"
    );
    let (code, v) = we1(&["verify", &s(&dir), "--replay"]);
    assert_eq!(code, 0, "{v}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A line that is not UTF-8, or that says two things at once, is a bad answer; the next line is read.
#[test]
pub(super) fn an_unreadable_answer_does_not_end_the_session() {
    let dir = tmp("bad-answers");
    new_bare(&dir, 54, 3);
    let (_, p) = we1(&["inspect", &s(&dir), "people"]);
    let who = p["result"]["people"][0]["person"]
        .as_str()
        .unwrap()
        .to_string();
    let inputs: [&[u8]; 2] = [
        b"\xff\n{\"defer\":true}\n",
        b"{\"defer\":true,\"wait_ms\":5}\n{\"defer\":true}\n",
    ];
    for mut input in inputs {
        let mut out: Vec<u8> = Vec::new();
        let d = s(&dir);
        let args = [
            "we",
            "observe",
            &d,
            "--person",
            &who,
            "--steps",
            "1",
            "--interactive",
            "--dry-run",
        ];
        let code = run_cli(args, &mut input, &mut out);
        let text = String::from_utf8(out).unwrap();
        assert_eq!(code, 0, "{text}");
        let lines: Vec<Value> = text
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        let bad = lines
            .iter()
            .filter(|v| v["error"]["code"] == "bad_answer")
            .count();
        assert_eq!(bad, 1, "{text}");
        let decisions: Vec<&Value> = lines
            .iter()
            .filter(|v| v.get("decision").is_some())
            .collect();
        assert_eq!(decisions.len(), 1, "{text}");
        assert_eq!(decisions[0]["decision"], "defer", "{text}");
        assert_eq!(lines.last().unwrap()["decisions"], 1, "{text}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
pub(super) fn config_lists_pending_keys_and_validates_files() {
    let (code, v) = we1(&["config", "--pending"]);
    assert_eq!(code, 0);
    assert!(v["pending"]
        .as_array()
        .unwrap()
        .contains(&json!("sim.death_penalty")));
    assert!(v["pending"]
        .as_array()
        .unwrap()
        .contains(&json!("sim.hazards.grain_demand_elasticity")));
    assert!(v.get("config").is_none());
    let (code, v) = we1(&["config", "--defaults", "--bare"]);
    assert_eq!(code, 0);
    assert_eq!(v["config"]["genesis"], "bare");
    let (_, both) = we1(&["config"]);
    assert!(both["config"].is_object() && both["pending"].is_array());
    let dir = tmp("config");
    std::fs::create_dir_all(&dir).unwrap();
    let good = dir.join("good.json");
    std::fs::write(
        &good,
        r#"{"sim":{"death_penalty":false,"hazards":{"grain_demand_elasticity":-0.3}},"scene":{"idle_moments":6}}"#,
    )
    .unwrap();
    let (code, v) = we1(&["config", "--config", &s(&good)]);
    assert_eq!(code, 0, "{v}");
    assert_eq!(v["config"]["scene"]["idle_moments"], 6);
    assert_eq!(v["config"]["scene"]["min_moments"], 3);
    for key in ["sim.death_penalty", "sim.hazards.grain_demand_elasticity"] {
        assert!(
            !v["pending"].as_array().unwrap().contains(&json!(key)),
            "{key}"
        );
    }
    let bad = dir.join("bad.json");
    std::fs::write(&bad, r#"{"no_such_key": 1}"#).unwrap();
    let (code, v) = we1(&["config", "--config", &s(&bad)]);
    assert_eq!((code, v["error"]["code"].as_str()), (1, Some("config")));
    std::fs::write(&bad, r#"{"cosmos_subdiv": 1}"#).unwrap();
    assert_eq!(we1(&["config", "--config", &s(&bad)]).0, 1);
    // A save's own configuration, and --save-every keeps the new value in the save.
    let save = dir.join("save");
    new_bare(&save, 61, 2);
    let (code, v) = we1(&["config", "--dir", &s(&save), "--defaults"]);
    assert_eq!(code, 0, "{v}");
    assert_eq!(v["config"]["genesis"], "bare");
    let (code, _) = we1(&[
        "run",
        &s(&save),
        "--minutes",
        "30",
        "--save-every",
        "77",
        "--quiet",
    ]);
    assert_eq!(code, 0);
    let (_, v) = we1(&["config", "--dir", &s(&save), "--defaults"]);
    assert_eq!(v["config"]["snapshot_every_rows"], 77);
    // A genesis spec file and a data dir.
    let spec = dir.join("spec.json");
    std::fs::write(&spec, r#"{"persons": 2, "age_years": 30}"#).unwrap();
    let w2 = dir.join("w2");
    let (code, v) = we1(&[
        "new",
        &s(&w2),
        "--seed",
        "3",
        "--bare",
        "--genesis",
        &s(&spec),
        "--data-dir",
        &s(&dir),
    ]);
    assert_eq!(code, 0, "{v}");
    assert_eq!(v["persons"], 2);
    assert_eq!(v["data_dir"]["used"], false);
    std::fs::write(&spec, r#"{"persons": 2, "colour": "red"}"#).unwrap();
    let w3 = dir.join("w3");
    let (code, v) = we1(&[
        "new",
        &s(&w3),
        "--seed",
        "3",
        "--bare",
        "--genesis",
        &s(&spec),
    ]);
    assert_eq!(
        (code, v["error"]["code"].as_str()),
        (1, Some("genesis_spec"))
    );
    assert!(!w3.exists(), "nothing is created for a bad spec");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A planet path outside the address tree is a wrong input file (exit 1), not a failed genesis
/// (exit 4). Only the cosmos knows the fan-out, so the error comes from inside genesis.
#[test]
pub(super) fn a_planet_path_outside_the_tree_is_a_usage_error() {
    let dir = tmp("bad-path");
    std::fs::create_dir_all(&dir).unwrap();
    let spec = dir.join("spec.json");
    // The star of this seed has fewer planets than 13, so index 12 names none.
    std::fs::write(&spec, r#"{"planet_preset": {"path": [0, 0, 0, 0, 12]}}"#).unwrap();
    let save = dir.join("w");
    let (code, v) = we1(&["new", &s(&save), "--seed", "1", "--genesis", &s(&spec)]);
    assert_eq!(
        (code, v["error"]["code"].as_str()),
        (1, Some("genesis_spec")),
        "{v}"
    );
    assert!(
        v["error"]["detail"]
            .as_str()
            .unwrap()
            .contains("there is no planet 12"),
        "{v}"
    );
    assert!(!save.exists(), "nothing is left behind for a bad spec");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
pub(super) fn usage_verification_and_version_errors_have_their_exit_codes() {
    let (code, v) = we1(&[]);
    assert_eq!(code, 1);
    assert_eq!(v["ok"], false);
    assert_eq!(v["error"]["code"], "usage");
    let (code, v) = we1(&["--help"]);
    assert_eq!(code, 0);
    assert!(v["help"].as_str().unwrap().contains("serve"));
    let (code, _) = we1(&["--version"]);
    assert_eq!(code, 0);
    let missing = tmp("missing");
    let (code, v) = we1(&["inspect", &s(&missing)]);
    assert_eq!(code, 4, "{v}");

    // A tampered row fails verification (exit 2).
    let dir = tmp("tamper");
    new_bare(&dir, 71, 2);
    let mut segs: Vec<PathBuf> = std::fs::read_dir(dir.join("log"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    segs.sort();
    let seg = segs[0].clone();
    let text = std::fs::read_to_string(&seg).unwrap();
    let tampered = text.replacen("\"persons\":2", "\"persons\":3", 1);
    assert_ne!(text, tampered, "the start row is in the first segment");
    std::fs::write(&seg, tampered).unwrap();
    let (code, v) = we1(&["verify", &s(&dir)]);
    assert_eq!(code, 2, "{v}");
    assert_eq!(v["ok"], false);
    std::fs::write(&seg, text).unwrap();
    assert_eq!(we1(&["verify", &s(&dir)]).0, 0);

    // Another engine version: exit 3 for verify and for opening the world.
    let man = dir.join("manifest.json");
    let m = std::fs::read_to_string(&man).unwrap();
    let mut mv: Value = serde_json::from_str(&m).unwrap();
    mv["engine"] = json!("0.0.0-other");
    std::fs::write(&man, mv.to_string()).unwrap();
    let (code, v) = we1(&["verify", &s(&dir)]);
    assert_eq!(code, 3, "{v}");
    let (code, v) = we1(&["inspect", &s(&dir)]);
    assert_eq!(code, 3, "{v}");
    std::fs::write(&man, m).unwrap();
    assert_eq!(we1(&["verify", &s(&dir)]).0, 0);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
pub(super) fn a_locked_save_refuses_a_second_writer() {
    let dir = tmp("lock");
    new_bare(&dir, 81, 2);
    let held = we_core::record::DirStore::open(&dir).unwrap();
    let (code, v) = we1(&["run", &s(&dir), "--minutes", "10"]);
    assert_eq!(
        (code, v["error"]["code"].as_str()),
        (4, Some("locked")),
        "{v}"
    );
    // Readers still work while the writer holds the lock.
    assert_eq!(we1(&["inspect", &s(&dir), "fingerprint"]).0, 0);
    drop(held);
    assert_eq!(we1(&["run", &s(&dir), "--minutes", "10", "--quiet"]).0, 0);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
pub(super) fn pretty_output_is_one_indented_object() {
    let mut inp: &[u8] = b"";
    let mut out = Vec::new();
    let code = run_cli(
        ["we", "--pretty", "config", "--pending"],
        &mut inp,
        &mut out,
    );
    assert_eq!(code, 0);
    let text = String::from_utf8(out).unwrap();
    assert!(text.lines().count() > 1);
    let v: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(v["ok"], true);
}

#[test]
pub(super) fn the_binary_speaks_json() {
    let exe = env!("CARGO_BIN_EXE_we");
    let out = std::process::Command::new(exe)
        .args(["config", "--defaults"])
        .output()
        .unwrap();
    assert!(out.status.success());
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["config"]["genesis"], "full");
    let out = std::process::Command::new(exe)
        .arg("bogus")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["error"]["code"], "usage");
    // A serve session through pipes.
    let dir = tmp("binary");
    new_bare(&dir, 91, 2);
    use std::io::Write;
    let mut child = std::process::Command::new(exe)
        .args(["serve", &s(&dir)])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"{\"id\":1,\"op\":\"hello\"}\n{\"id\":2,\"op\":\"quit\"}\n")
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    let text = String::from_utf8(out.stdout).unwrap();
    let lines: Vec<Value> = text
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(lines.len(), 2);
    assert_eq!(lines[0]["id"], 1);
    assert_eq!(lines[1]["ok"], true);
    let _ = std::fs::remove_dir_all(&dir);
}
