//! End-to-end tests of the `we` command line and the JSON-lines protocol (ARCHITECTURE.md 10.3,
//! 10.4, 13 wave 7 gate). Most run the CLI in-process through `we_cli::run_cli`; a few spawn the
//! built binary.
#![allow(clippy::unwrap_used)]
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use we_cli::run_cli;

/// A fresh temp directory path (absent) for one test.
fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("we-cli-e2e-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

fn s(p: &Path) -> String {
    p.display().to_string()
}

/// Runs `we <args>` with `input` on stdin; returns the exit code and the output JSON lines.
fn we(args: &[&str], input: &str) -> (i32, Vec<Value>) {
    let mut inp = input.as_bytes();
    let mut out: Vec<u8> = Vec::new();
    let code = run_cli(
        std::iter::once("we").chain(args.iter().copied()),
        &mut inp,
        &mut out,
    );
    let text = String::from_utf8(out).unwrap();
    let lines = text
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| {
            serde_json::from_str::<Value>(l).unwrap_or_else(|e| panic!("not JSON: {l:?}: {e}"))
        })
        .collect();
    (code, lines)
}

/// The last output line.
fn we1(args: &[&str]) -> (i32, Value) {
    let (code, mut lines) = we(args, "");
    (code, lines.pop().expect("one output line"))
}

fn new_bare(dir: &Path, seed: u64, persons: u32) -> Value {
    let (code, v) = we1(&[
        "new",
        &s(dir),
        "--seed",
        &seed.to_string(),
        "--bare",
        "--persons",
        &persons.to_string(),
    ]);
    assert_eq!(code, 0, "{v}");
    assert_eq!(v["ok"], true);
    v
}

fn fingerprint(dir: &Path) -> String {
    let (code, v) = we1(&["inspect", &s(dir), "fingerprint"]);
    assert_eq!(code, 0, "{v}");
    v["result"]["fingerprint"].as_str().unwrap().to_string()
}

#[test]
fn new_run_inspect_and_verify_a_bare_world() {
    let dir = tmp("basic");
    let made = new_bare(&dir, 7, 4);
    assert_eq!(made["persons"], 4);
    assert!(made["fingerprint"].as_str().unwrap().len() == 32);
    assert!(dir.join("world.json").exists());
    assert!(dir.join("manifest.json").exists());
    // A second `new` into the same directory is refused.
    let (code, v) = we1(&["new", &s(&dir), "--seed", "7", "--bare"]);
    assert_eq!(code, 1, "{v}");
    assert_eq!(v["error"]["code"], "not_empty");

    let t0 = made["now"]["minute"].as_i64().unwrap();
    let (code, lines) = we(&["run", &s(&dir), "--days", "1"], "");
    assert_eq!(code, 0, "{lines:?}");
    let sum = lines.last().unwrap();
    assert_eq!(sum["ok"], true);
    assert_eq!(sum["now"]["minute"].as_i64().unwrap(), t0 + 1440);
    assert_eq!(sum["stopped"], "budget_spent");
    assert!(lines.len() >= 2, "progress lines expected: {lines:?}");
    assert!(lines[0].get("progress").is_some());
    // Inspecting reads the same world and never writes to the save.
    let head_before = sum["head"].as_u64().unwrap();
    assert_eq!(fingerprint(&dir), sum["fingerprint"].as_str().unwrap());
    let (_, w) = we1(&["inspect", &s(&dir)]);
    assert_eq!(w["select"], "world");
    let world = &w["result"];
    assert_eq!(world["head"].as_u64().unwrap(), head_before);
    assert_eq!(world["seed"], 7);
    assert_eq!(world["planet"], false);
    assert_eq!(world["people"]["total"], 4);
    let site = world["info"]["home_site"].as_str().unwrap().to_string();

    let (code, p) = we1(&["inspect", &s(&dir), "people", "--site", &site]);
    assert_eq!(code, 0, "{p}");
    let people = p["result"]["people"].as_array().unwrap();
    assert_eq!(people.len(), 4);
    let pid = people[0]["person"].as_str().unwrap().to_string();
    assert!(pid.starts_with("p_"));
    let (code, one) = we1(&["inspect", &s(&dir), "person", &pid]);
    assert_eq!(code, 0, "{one}");
    assert_eq!(one["result"]["person"], pid.as_str());
    assert!(one["result"]["state"]["core"].is_object());
    let (code, miss) = we1(&["inspect", &s(&dir), "person", "p_0000000000000001"]);
    assert_eq!(
        (code, miss["error"]["code"].as_str()),
        (1, Some("not_found"))
    );

    let (code, st) = we1(&["inspect", &s(&dir), "site", &site]);
    assert_eq!(code, 0, "{st}");
    assert_eq!(st["result"]["residents"].as_array().unwrap().len(), 4);
    assert!(st["result"]["places"]["count"].as_u64().unwrap() >= 1);

    let (_, ev) = we1(&[
        "inspect",
        &s(&dir),
        "events",
        "--kind",
        "world.event",
        "--limit",
        "5",
    ]);
    let evs = ev["result"]["events"].as_array().unwrap();
    assert!(!evs.is_empty() && evs.len() <= 5);
    assert!(evs
        .iter()
        .all(|e| e["kind"] == "world.event" && e["seq"].is_u64()));
    let (_, ev2) = we1(&[
        "inspect",
        &s(&dir),
        "events",
        "--since",
        "3",
        "--limit",
        "2",
    ]);
    assert!(ev2["result"]["events"][0]["seq"].as_u64().unwrap() >= 3);

    let (_, planet) = we1(&["inspect", &s(&dir), "planet"]);
    assert!(planet["result"]["planet"].is_null());
    let (_, wx) = we1(&[
        "inspect",
        &s(&dir),
        "weather",
        "--at",
        "45,10",
        "--hours",
        "3",
    ]);
    let hours = wx["result"]["hours"].as_array().unwrap();
    assert_eq!(hours.len(), 3);
    assert_eq!(hours[0]["sample"]["air_c"], 16.0);
    let (_, sky) = we1(&["inspect", &s(&dir), "sky", "--at", "-33.9,151.2"]);
    assert_eq!(sky["result"]["lux"], 10_000.0);
    assert!(sky["result"]["season"].is_string());
    let (code, _) = we1(&["inspect", &s(&dir), "gaps"]);
    assert_eq!(code, 0);
    let (code, sc) = we1(&["inspect", &s(&dir), "scenes"]);
    assert_eq!(code, 0);
    assert!(sc["result"]["scenes"].is_array());
    let (code, bad) = we1(&["inspect", &s(&dir), "sky", "--at", "95,0"]);
    assert_eq!((code, bad["error"]["code"].as_str()), (1, Some("at")));

    // Nothing above wrote to the save.
    let (_, w2) = we1(&["inspect", &s(&dir), "world"]);
    assert_eq!(w2["result"]["head"].as_u64().unwrap(), head_before);

    let (code, v) = we1(&["verify", &s(&dir)]);
    assert_eq!(code, 0, "{v}");
    assert_eq!(v["ok"], true);
    assert_eq!(v["versions"]["match"], true);
    assert_eq!(v["world_file"]["seed_match"], true);
    assert_eq!(v["world_file"]["genesis_match"], true, "{v}");
    // A world.json whose genesis spec was edited no longer matches the snapshot: exit 2.
    let wf = dir.join("world.json");
    let orig = std::fs::read_to_string(&wf).unwrap();
    let mut wv: Value = serde_json::from_str(&orig).unwrap();
    let persons = wv["genesis"]["persons"].as_u64().unwrap();
    wv["genesis"]["persons"] = json!(persons + 1);
    std::fs::write(&wf, wv.to_string()).unwrap();
    let (code, bad) = we1(&["verify", &s(&dir)]);
    assert_eq!(code, 2, "{bad}");
    assert!(
        bad["problems"]
            .as_array()
            .unwrap()
            .contains(&json!("world_file_genesis")),
        "{bad}"
    );
    std::fs::write(&wf, orig).unwrap();
    let (code, v) = we1(&["verify", &s(&dir), "--replay"]);
    assert_eq!(code, 0, "{v}");
    assert_eq!(v["replay"]["fingerprint"], sum["fingerprint"]);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_same_seed_gives_the_same_world_and_cuts_do_not_matter() {
    let (a, b, c) = (tmp("det-a"), tmp("det-b"), tmp("det-c"));
    let fa = new_bare(&a, 11, 3)["fingerprint"].clone();
    let fb = new_bare(&b, 11, 3)["fingerprint"].clone();
    let fc = new_bare(&c, 12, 3)["fingerprint"].clone();
    assert_eq!(fa, fb);
    assert_ne!(fa, fc);
    // One run of a day against two runs of half a day (separate processes' worth of reopen).
    assert_eq!(we1(&["run", &s(&a), "--hours-not-a-flag"]).0, 1);
    let (code, ra) = we1(&["run", &s(&a), "--days", "1", "--quiet"]);
    assert_eq!(code, 0, "{ra}");
    we1(&["run", &s(&b), "--minutes", "720", "--quiet"]);
    let (code, rb) = we1(&["run", &s(&b), "--days", "0.5", "--quiet"]);
    assert_eq!(code, 0, "{rb}");
    assert_eq!(ra["now"], rb["now"]);
    assert_eq!(ra["fingerprint"], rb["fingerprint"]);
    // --until an instant that has passed does nothing.
    let now = ra["now"]["minute"].as_i64().unwrap();
    let (code, ru) = we1(&[
        "run",
        &s(&a),
        "--until",
        &format!("m{}", now - 10),
        "--quiet",
    ]);
    assert_eq!(code, 0, "{ru}");
    assert_eq!(ru["now"]["minute"].as_i64().unwrap(), now);
    assert_eq!(ru["calls"], 0);
    let (code, ru) = we1(&[
        "run",
        &s(&a),
        "--until",
        &format!("m{}", now + 60),
        "--quiet",
    ]);
    assert_eq!(code, 0, "{ru}");
    assert_eq!(ru["now"]["minute"].as_i64().unwrap(), now + 60);
    for d in [a, b, c] {
        let _ = std::fs::remove_dir_all(&d);
    }
}

#[test]
fn rollback_returns_to_a_save_point_and_the_same_future_follows() {
    let dir = tmp("rollback");
    new_bare(&dir, 21, 3);
    let input = [
        json!({"id": 1, "op": "save_point"}),
        json!({"id": 2, "op": "advance", "span_ms": 3_600_000 * 5}),
        json!({"id": 3, "op": "fingerprint"}),
        json!({"id": 4, "op": "quit"}),
    ]
    .iter()
    .map(|v| v.to_string())
    .collect::<Vec<_>>()
    .join("\n");
    let (code, out) = we(&["serve", &s(&dir)], &input);
    assert_eq!(code, 0, "{out:?}");
    let seq = out[0]["seq"].as_u64().unwrap();
    let fp_future = out[2]["fingerprint"].clone();
    let (code, list) = we1(&["rollback", &s(&dir)]);
    assert_eq!(code, 0);
    assert!(list["save_points"]
        .as_array()
        .unwrap()
        .contains(&json!(seq)));
    let (code, rb) = we1(&["rollback", &s(&dir), "--to", &seq.to_string()]);
    assert_eq!(code, 0, "{rb}");
    let (code, bad) = we1(&["rollback", &s(&dir), "--to", "2"]);
    assert_eq!(
        (code, bad["error"]["code"].as_str()),
        (1, Some("not_kept")),
        "{bad}"
    );
    let (code, r) = we1(&["run", &s(&dir), "--minutes", "300", "--quiet"]);
    assert_eq!(code, 0, "{r}");
    assert_eq!(r["fingerprint"], fp_future);
    assert_eq!(we1(&["verify", &s(&dir)]).0, 0);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A save point of another snapshot format is one of another build: `we rollback` exits 3 and the
/// protocol answers with the same code; the save itself still opens.
#[test]
fn rollback_to_a_save_point_of_another_format_exits_3() {
    use we_core::record::{DirStore, Record, SnapshotWrite};
    use we_world::engine::SNAPSHOT_FORMAT;
    let dir = tmp("rollback-format");
    new_bare(&dir, 22, 2);
    let seq = {
        let mut rec = Record::open(DirStore::open(&dir).unwrap()).unwrap();
        let current = rec.load_snapshot().unwrap().unwrap();
        let mut older: Value = serde_json::from_slice(&current).unwrap();
        older["format"] = json!(SNAPSHOT_FORMAT - 1);
        let bytes = serde_json::to_vec(&older).unwrap();
        let kept = rec.commit(Some(SnapshotWrite { bytes, keep: true })).unwrap();
        rec.commit(Some(SnapshotWrite {
            bytes: current,
            keep: false,
        }))
        .unwrap();
        kept.seq.0
    };
    let before = fingerprint(&dir);
    let (code, v) = we1(&["rollback", &s(&dir), "--to", &seq.to_string()]);
    assert_eq!(
        (code, v["error"]["code"].as_str()),
        (3, Some("version_mismatch")),
        "{v}"
    );
    let input = json!({"id": 1, "op": "rollback", "to": seq}).to_string();
    let (code, out) = we(&["serve", &s(&dir)], &input);
    assert_eq!(code, 0, "{out:?}");
    assert_eq!(out[0]["error"]["code"], "version_mismatch", "{out:?}");
    assert_eq!(fingerprint(&dir), before);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Does a text carry an entity id in its text form (`<tag>_<16 hex>`)?
fn has_id_text(t: &str) -> bool {
    let b = t.as_bytes();
    (0..b.len()).any(|i| {
        b[i] == b'_'
            && i > 0
            && b[i - 1].is_ascii_lowercase()
            && b.len() >= i + 17
            && b[i + 1..i + 17].iter().all(|c| c.is_ascii_hexdigit())
    })
}

fn lines_of(reqs: &[Value]) -> String {
    reqs.iter()
        .map(|v| v.to_string())
        .collect::<Vec<_>>()
        .join("\n")
        + "\n"
}

#[test]
fn the_json_lines_protocol_drives_an_embodied_person() {
    let dir = tmp("serve");
    new_bare(&dir, 31, 4);
    let first = lines_of(&[
        json!({"id": 1, "op": "hello"}),
        json!({"id": 2, "op": "candidates", "filter": {"limit": 2}}),
    ]);
    let (code, out) = we(&["serve", &s(&dir), "--dry-run"], &first);
    assert_eq!(code, 0, "{out:?}");
    assert_eq!(out[0]["id"], 1);
    assert_eq!(out[0]["ok"], true);
    assert_eq!(out[0]["format"], 1);
    assert!(out[0]["fingerprint"].is_string());
    let people = out[1]["people"].as_array().unwrap();
    assert_eq!(people.len(), 2);
    let who = people[0]["person"].as_str().unwrap().to_string();

    let reqs = lines_of(&[
        json!({"id": 1, "op": "attach", "person": who}),
        json!({"id": 2, "op": "step", "budget_ms": 3_600_000}),
        json!({"id": 3, "op": "observe", "controller": 1}),
        json!({"id": 4, "op": "submit", "controller": 1, "intent": {"choice": "wait"}}),
        json!({"id": 5, "op": "advance", "span_ms": 7_200_000}),
        json!({"id": 6, "op": "observe", "controller": 99}),
        json!({"id": "x", "op": "inspect"}),
        json!({"id": 8, "op": "no_such_op"}),
        json!({"id": 9, "op": "attach", "person": who}),
        json!({"id": 10, "op": "day_plan", "controller": 1}),
        json!({"id": 11, "op": "waiting"}),
        json!({"id": 12, "op": "detach", "controller": 1}),
        json!({"id": 13, "op": "detach", "controller": 1}),
        json!({"id": 14, "op": "fingerprint"}),
        json!({"id": 15, "op": "quit"}),
    ]) + "this is not json\n";
    let (code, out) = we(&["serve", &s(&dir)], &reqs);
    assert_eq!(code, 0, "{out:?}");
    assert_eq!(out.len(), 15, "the line after quit is not read: {out:?}");
    for (i, line) in out.iter().enumerate() {
        assert!(
            line.get("event").is_none(),
            "no unsolicited lines without subscribe"
        );
        assert!(line.get("ok").is_some(), "line {i}: {line}");
    }
    assert_eq!(out[0]["controller"], 1);
    assert_eq!(out[1]["stopped"], "need_decision");
    assert_eq!(out[1]["waiting"], json!([1]));
    let obs = &out[2]["observation"];
    assert!(
        obs["menu"].as_array().is_some_and(|m| !m.is_empty()),
        "{obs}"
    );
    assert!(obs["tick"].is_object());
    // The observation never carries world ids.
    assert!(
        !has_id_text(&out[2].to_string()),
        "id text leaked: {}",
        out[2]
    );
    assert_eq!(out[3]["issues"], json!([]));
    assert_eq!(out[4]["ok"], true);
    assert_eq!(out[5]["error"]["code"], "not_attached");
    assert_eq!(out[6]["id"], "x");
    assert_eq!(out[6]["error"]["code"], "god_only");
    assert_eq!(out[7]["error"]["code"], "unknown_op");
    assert_eq!(out[8]["error"]["code"], "taken");
    assert!(out[9]["plan"].is_array());
    assert_eq!(out[11]["ok"], true);
    assert_eq!(out[12]["error"]["code"], "not_attached");
    let fp = out[13]["fingerprint"].clone();
    assert_eq!(out[14]["fingerprint"], fp);
    // The session was saved: reopening gives the same world, and replay agrees.
    assert_eq!(json!(fingerprint(&dir)), fp);
    let (code, v) = we1(&["verify", &s(&dir), "--replay"]);
    assert_eq!(code, 0, "{v}");
    assert_eq!(v["replay"]["fingerprint"], fp);
    // A bad line gets a bad_json answer with a null id; end of input closes cleanly.
    let (code, out) = we(&["serve", &s(&dir)], "{nope\n\n[1,2]\n{\"id\":3}\n");
    assert_eq!(code, 0);
    assert_eq!(out[0]["error"]["code"], "bad_json");
    assert!(out[0]["id"].is_null());
    assert_eq!(out[1]["error"]["code"], "bad_request");
    assert_eq!(out[2]["error"]["code"], "bad_request");
    assert_eq!(out[2]["id"], 3);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn god_sessions_inspect_watch_and_stream_events() {
    let dir = tmp("god");
    let made = new_bare(&dir, 41, 3);
    let site = made["home_site"].as_str().unwrap().to_string();
    let reqs = lines_of(&[
        json!({"id": 1, "op": "inspect", "select": "people"}),
        json!({"id": 2, "op": "subscribe", "kinds": ["world.event"]}),
        json!({"id": 3, "op": "advance", "span_ms": 3_600_000}),
        json!({"id": 4, "op": "events", "since": 1, "kind": "world.event", "limit": 3}),
        json!({"id": 5, "op": "watch", "site": site, "on": false}),
        json!({"id": 6, "op": "watch", "site": "s_999_9"}),
        json!({"id": 7, "op": "unsubscribe"}),
        json!({"id": 8, "op": "advance", "span_ms": 3_600_000}),
        json!({"id": 9, "op": "inspect", "select": "person", "person": "p_0000000000000001"}),
        json!({"id": 10, "op": "inspect", "select": "bogus"}),
        json!({"id": 11, "op": "quit"}),
    ]);
    let (code, out) = we(&["serve", &s(&dir), "--god"], &reqs);
    assert_eq!(code, 0, "{out:?}");
    let responses: Vec<&Value> = out.iter().filter(|v| v.get("event").is_none()).collect();
    let events: Vec<&Value> = out.iter().filter(|v| v.get("event").is_some()).collect();
    assert_eq!(responses.len(), 11);
    assert_eq!(
        responses[0]["result"]["people"].as_array().unwrap().len(),
        3
    );
    assert!(!events.is_empty(), "the advance commits world events");
    assert!(events.iter().all(|e| e["event"]["kind"] == "world.event"));
    // Events stream right after the response that committed them and stop after unsubscribe.
    let pos3 = out.iter().position(|v| v["id"] == 3).unwrap();
    let pos4 = out.iter().position(|v| v["id"] == 4).unwrap();
    assert!(out[pos3 + 1].get("event").is_some());
    let pos7 = out.iter().position(|v| v["id"] == 7).unwrap();
    assert!(out[pos7..].iter().all(|v| v.get("event").is_none()));
    assert!(pos4 > pos3);
    assert_eq!(responses[3]["events"].as_array().unwrap().len(), 3);
    assert_eq!(responses[4]["watched"], json!([]));
    assert_eq!(responses[5]["error"]["code"], "not_found");
    assert_eq!(responses[8]["error"]["code"], "not_found");
    assert_eq!(responses[9]["error"]["code"], "bad_selector");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn observe_prints_observations_and_reads_intents() {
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
fn a_kept_session_is_deferred_by_later_runs() {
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

#[test]
fn config_lists_pending_keys_and_validates_files() {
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
        assert!(!v["pending"].as_array().unwrap().contains(&json!(key)), "{key}");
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
fn a_planet_path_outside_the_tree_is_a_usage_error() {
    let dir = tmp("bad-path");
    std::fs::create_dir_all(&dir).unwrap();
    let spec = dir.join("spec.json");
    // A star has at most 12 planets, so index 12 names none.
    std::fs::write(&spec, r#"{"planet_preset": {"path": [0, 0, 0, 0, 12]}}"#).unwrap();
    let save = dir.join("w");
    let (code, v) = we1(&["new", &s(&save), "--seed", "1", "--genesis", &s(&spec)]);
    assert_eq!(
        (code, v["error"]["code"].as_str()),
        (1, Some("genesis_spec")),
        "{v}"
    );
    assert!(v["error"]["detail"].as_str().unwrap().contains("component 4 = 12"), "{v}");
    assert!(!save.exists(), "nothing is left behind for a bad spec");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn usage_verification_and_version_errors_have_their_exit_codes() {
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
fn a_locked_save_refuses_a_second_writer() {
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
fn pretty_output_is_one_indented_object() {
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
fn the_binary_speaks_json() {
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

#[test]
fn a_full_world_on_a_coarse_planet_answers_planet_weather_and_polity() {
    let dir = tmp("full");
    std::fs::create_dir_all(&dir).unwrap();
    let cfg = dir.join("cfg.json");
    std::fs::write(&cfg, r#"{"cosmos_subdiv": 2}"#).unwrap();
    let save = dir.join("world");
    let (code, made) = we1(&[
        "new",
        &s(&save),
        "--seed",
        "1",
        "--config",
        &s(&cfg),
        "--persons",
        "3",
    ]);
    assert_eq!(code, 0, "{made}");
    assert_eq!(made["genesis"], "full");
    let (code, p) = we1(&["inspect", &s(&save), "planet"]);
    assert_eq!(code, 0, "{p}");
    assert!(
        p["result"]["planet"]["fingerprints"]["planet"].is_string(),
        "{p}"
    );
    assert_eq!(p["result"]["consistency"], json!([]));
    let (_, w) = we1(&["inspect", &s(&save), "world"]);
    let world = &w["result"];
    assert_eq!(world["planet"], true);
    let polity = world["sites"][0]["polity"].as_u64().unwrap();
    let (code, pol) = we1(&["inspect", &s(&save), "polity", &polity.to_string()]);
    assert_eq!(code, 0, "{pol}");
    assert!(pol["result"]["facts"]["population"].as_u64().unwrap() > 0);
    assert_eq!(pol["result"]["unavailable"], json!(null));
    let (_, wx) = we1(&[
        "inspect",
        &s(&save),
        "weather",
        "--at",
        "10,20",
        "--hours",
        "2",
    ]);
    assert!(wx["result"]["hours"][1]["sample"]["air_c"].is_f64(), "{wx}");
    let (_, sky) = we1(&["inspect", &s(&save), "sky", "--at", "10,20"]);
    // The facade's sky query (GodView::sky_at) has the moons: no "moons" gap any more.
    assert!(sky["result"]["gap"].is_null(), "{sky}");
    assert!(sky["result"]["moons"].is_array(), "{sky}");
    assert!(sky["result"]["lux"].is_f64(), "{sky}");
    assert!(sky["result"]["cloud"].is_f64());
    let sun = &sky["result"]["sun"];
    let alt = sun["altitude_deg"].as_f64().expect("a planet has a sun");
    assert!((-90.0..=90.0).contains(&alt), "{sky}");
    assert!(
        sun["light"].is_string() && sun["azimuth_deg"].is_f64(),
        "{sky}"
    );
    let lux = sky["result"]["lux"].as_f64().unwrap();
    assert_eq!(sky["result"]["is_day"], json!(lux >= 100.0));
    // Half a turn of the globe away the sun stands on the other side.
    let (_, far) = we1(&["inspect", &s(&save), "sky", "--at", "-10,-160"]);
    let alt2 = far["result"]["sun"]["altitude_deg"].as_f64().unwrap();
    assert!(alt * alt2 <= 0.0 || (alt - alt2).abs() > 1.0, "{sky} {far}");
    let (code, r) = we1(&["run", &s(&save), "--days", "1", "--quiet"]);
    assert_eq!(code, 0, "{r}");
    let (code, v) = we1(&["verify", &s(&save), "--replay"]);
    assert_eq!(code, 0, "{v}");
    assert_eq!(v["replay"]["fingerprint"], r["fingerprint"]);
    // The same seed again: the same planet and the same first day.
    let again = dir.join("again");
    we1(&[
        "new",
        &s(&again),
        "--seed",
        "1",
        "--config",
        &s(&cfg),
        "--persons",
        "3",
    ]);
    let (_, r2) = we1(&["run", &s(&again), "--days", "1", "--quiet"]);
    assert_eq!(r2["fingerprint"], r["fingerprint"]);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn verify_separates_manifest_data_and_version_problems() {
    let dir = tmp("manifest");
    new_bare(&dir, 73, 2);
    let man = dir.join("manifest.json");
    let m = std::fs::read_to_string(&man).unwrap();
    let mv: Value = serde_json::from_str(&m).unwrap();
    // A different embedded-data hash is a version mismatch.
    let mut other = mv.clone();
    other["data"] = json!("07".repeat(mv["data"].as_str().map_or(8, |d| d.len() / 2)));
    std::fs::write(&man, other.to_string()).unwrap();
    let (code, v) = we1(&["verify", &s(&dir)]);
    assert_eq!(code, 3, "{v}");
    assert_eq!(v["ok"], false);
    let has = |v: &Value, p: &str| v["problems"].as_array().unwrap().contains(&json!(p));
    assert!(has(&v, "data") && !has(&v, "version"), "{v}");
    // The replay is refused for the same reason: the mismatch is not reported a second time.
    let (code, r) = we1(&["verify", &s(&dir), "--replay"]);
    assert_eq!(code, 3, "{r}");
    assert_eq!(r["replay"]["error"]["code"], "version_mismatch", "{r}");
    assert_eq!(r["problems"], v["problems"], "{r}");
    // A garbage manifest and a missing one are verification failures, not version mismatches.
    std::fs::write(&man, "not json").unwrap();
    let (code, v) = we1(&["verify", &s(&dir)]);
    assert_eq!(code, 2, "{v}");
    std::fs::remove_file(&man).unwrap();
    let (code, v) = we1(&["verify", &s(&dir)]);
    assert_eq!(code, 2, "{v}");
    assert!(v["problems"].to_string().contains("manifest"));
    std::fs::write(&man, m).unwrap();
    assert_eq!(we1(&["verify", &s(&dir)]).0, 0);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Commits the current snapshot of the save again, changed by `change` (a valid record commit).
fn recommit_snapshot(dir: &Path, change: impl FnOnce(&mut Value)) {
    use we_core::record::{DirStore, Record, SnapshotWrite};
    let mut record = Record::open(DirStore::open(dir).unwrap()).unwrap();
    let bytes = record.load_snapshot().unwrap().expect("a snapshot");
    let mut snap: Value = serde_json::from_slice(&bytes).unwrap();
    change(&mut snap);
    let bytes = we_core::canon::to_canon_bytes(&snap).unwrap();
    record.commit(Some(SnapshotWrite { bytes, keep: false })).unwrap();
    // Dropping the record releases the writer lock.
}

/// A save of an older snapshot format is a version mismatch (exit 3), not a corrupt save, although
/// its manifest names this build.
#[test]
fn a_save_of_another_snapshot_format_exits_with_the_version_code() {
    let dir = tmp("snapshot-format");
    new_bare(&dir, 77, 2);
    recommit_snapshot(&dir, |snap| {
        let format = snap["format"].as_u64().expect("the format is stored");
        snap["format"] = json!(format - 1);
        snap.as_object_mut().unwrap().remove("names_generator").expect("the hash is stored");
    });
    let (code, v) = we1(&["verify", &s(&dir)]);
    assert_eq!(code, 3, "{v}");
    assert_eq!(v["problems"], json!(["version_mismatch"]), "{v}");
    let (code, v) = we1(&["verify", &s(&dir), "--replay"]);
    assert_eq!(code, 3, "{v}");
    assert_eq!(v["problems"], json!(["version_mismatch"]), "{v}");
    let (code, v) = we1(&["inspect", &s(&dir), "fingerprint"]);
    assert_eq!(code, 3, "{v}");
    assert_eq!(v["error"]["code"], "version_mismatch", "{v}");
    assert!(v["error"]["detail"].as_str().unwrap().contains("snapshot format"), "{v}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// The commands that read the saved configuration before they open the world refuse a save of
/// another snapshot format with exit 3 too, also when its configuration has a key this build does
/// not know.
#[test]
fn the_saved_config_of_another_snapshot_format_exits_with_the_version_code() {
    let dir = tmp("snapshot-format-config");
    new_bare(&dir, 79, 2);
    recommit_snapshot(&dir, |snap| {
        let format = snap["format"].as_u64().expect("the format is stored");
        snap["format"] = json!(format - 1);
        snap["cfg"]["gone_key"] = json!(1);
    });
    let d = s(&dir);
    let run = ["run", d.as_str(), "--minutes", "30", "--quiet"];
    let run_over = ["run", d.as_str(), "--minutes", "30", "--quiet", "--save-every", "100"];
    let config = ["config", "--dir", d.as_str()];
    for args in [&run[..], &run_over[..], &config[..]] {
        let (code, v) = we1(args);
        assert_eq!(code, 3, "{args:?}: {v}");
        assert_eq!(v["error"]["code"], "version_mismatch", "{args:?}: {v}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// s05 8.10: a save of another names generator is a version mismatch (exit 3) for `verify`, with and
/// without `--replay`, and for every command that opens the world.
#[test]
fn a_save_of_another_names_generator_exits_with_the_version_code() {
    let dir = tmp("names-generator");
    new_bare(&dir, 76, 2);
    let (code, v) = we1(&["verify", &s(&dir), "--replay"]);
    assert_eq!(code, 0, "{v}");

    // A valid commit of the same snapshot with another generator hash.
    let save = "5a".repeat(16);
    let mut engine = String::new();
    recommit_snapshot(&dir, |snap| {
        engine = snap["names_generator"].as_str().expect("the hash is stored").to_string();
        snap["names_generator"] = json!(save);
    });
    assert_ne!(save, engine);

    // The record itself is sound; the snapshot names another generator.
    let (code, v) = we1(&["verify", &s(&dir)]);
    assert_eq!(code, 3, "{v}");
    assert_eq!(v["problems"], json!(["names_generator"]), "{v}");
    let (code, v) = we1(&["verify", &s(&dir), "--replay"]);
    assert_eq!(code, 3, "{v}");
    assert_eq!(v["ok"], false, "{v}");
    assert_eq!(v["problems"], json!(["names_generator"]), "{v}");
    assert_eq!(v["replay"]["ok"], false, "{v}");
    assert_eq!(v["replay"]["error"]["code"], "names_generator", "{v}");

    let (code, v) = we1(&["inspect", &s(&dir), "fingerprint"]);
    assert_eq!(code, 3, "{v}");
    assert_eq!(v["error"]["code"], "names_generator", "{v}");
    let detail = v["error"]["detail"].as_str().unwrap();
    assert!(detail.contains(&save) && detail.contains(&engine), "{detail}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn run_refuses_to_change_the_genesis_keys_of_a_saved_world() {
    let dir = tmp("cfgkeys");
    new_bare(&dir, 74, 2);
    let cfg = tmp("cfgkeys-file");
    std::fs::create_dir_all(&cfg).unwrap();
    let bad = cfg.join("bad.json");
    std::fs::write(&bad, r#"{"bare_population": 12345}"#).unwrap();
    let (code, v) = we1(&["run", &s(&dir), "--minutes", "60", "--config", &s(&bad)]);
    assert_eq!(code, 1, "{v}");
    assert_eq!(v["error"]["code"], "config");
    let ok = cfg.join("ok.json");
    std::fs::write(&ok, r#"{"knowledge_limit": 7}"#).unwrap();
    let (code, v) = we1(&["run", &s(&dir), "--minutes", "60", "--config", &s(&ok)]);
    assert_eq!(code, 0, "{v}");
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&cfg);
}

#[test]
fn protocol_advance_and_step_defer_a_waiting_controller() {
    let dir = tmp("defers");
    new_bare(&dir, 75, 3);
    let (_, out) = we(
        &["serve", &s(&dir), "--dry-run"],
        &lines_of(&[json!({"id": 1, "op": "candidates", "filter": {"limit": 1}})]),
    );
    let who = out[0]["people"][0]["person"].as_str().unwrap().to_string();
    let reqs = lines_of(&[
        json!({"id": 1, "op": "attach", "person": who}),
        json!({"id": 2, "op": "advance", "span_ms": 86_400_000}),
        json!({"id": 3, "op": "advance", "span_ms": 86_400_000}),
        json!({"id": 4, "op": "step", "budget_ms": 3_600_000}),
        json!({"id": 5, "op": "step", "budget_ms": 3_600_000}),
        json!({"id": 6, "op": "step", "budget_ms": 3_600_000}),
    ]);
    let (code, out) = we(&["serve", &s(&dir), "--dry-run"], &reqs);
    assert_eq!(code, 0, "{out:?}");
    let t = |i: usize| out[i]["now"]["minute"].as_i64().unwrap();
    assert_eq!(out[1]["stopped"], "budget_spent", "{out:?}");
    assert_eq!(t(2) - t(1), 1440, "{out:?}");
    // Two steps in a row without a decision: the second defers the first's decision.
    assert!(t(5) > t(3), "{out:?}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_run_longer_than_one_run_may_be_is_a_usage_error() {
    let dir = tmp("too_long");
    new_bare(&dir, 7, 2);
    let (code, r) = we1(&["run", &s(&dir), "--years", "10001", "--quiet"]);
    assert_eq!((code, &r["error"]["code"]), (1, &json!("span_too_long")), "{r}");
    // The save is as it was, and a shorter run goes on from it.
    let (code, r) = we1(&["run", &s(&dir), "--minutes", "10", "--quiet"]);
    assert_eq!(code, 0, "{r}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_run_reports_everyone_who_died_not_only_controlled_people() {
    // life:WB-14: a 120-year-old head with nobody controlling them lives at most 21 more years.
    let dir = tmp("deaths");
    std::fs::create_dir_all(&dir).unwrap();
    let spec = dir.join("spec.json");
    std::fs::write(&spec, r#"{"persons": 1, "age_years": 120}"#).unwrap();
    let w = dir.join("w");
    let (code, v) = we1(&["new", &s(&w), "--seed", "5", "--bare", "--genesis", &s(&spec)]);
    assert_eq!(code, 0, "{v}");
    let (code, r) = we1(&["run", &s(&w), "--years", "22", "--quiet"]);
    assert_eq!(code, 0, "{r}");
    assert!(r.get("died").is_none(), "renamed: {r}");
    assert_eq!(r["controlled_died"], json!([]), "{r}");
    let deaths: Vec<&str> = r["deaths"].as_array().unwrap().iter().map(|d| d.as_str().unwrap()).collect();
    let (code, p) = we1(&["inspect", &s(&w), "people"]);
    assert_eq!(code, 0, "{p}");
    let mut dead: Vec<&str> = p["result"]["people"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|x| x["alive"] == false)
        .map(|x| x["person"].as_str().unwrap())
        .collect();
    assert!(!dead.is_empty(), "the old head died: {p}");
    let mut got = deaths.clone();
    got.sort_unstable();
    dead.sort_unstable();
    assert_eq!(got, dead, "{r}");
    // A later run counts only its own deaths: the earlier ones are not reported again.
    let (code, r2) = we1(&["run", &s(&w), "--days", "1", "--quiet"]);
    assert_eq!(code, 0, "{r2}");
    let again: Vec<&str> = r2["deaths"].as_array().unwrap().iter().map(|d| d.as_str().unwrap()).collect();
    assert!(again.iter().all(|d| !deaths.contains(d)), "{r2}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A flint hammerstone of 0.6 kg strikes a core of 1 kg, 6 mm behind its rim of 75 degrees.
fn blow_on_a_core(mat: &str) -> Value {
    json!({
        "a": {"kg": 0.6, "matter": {
            "mat": "flint",
            "form": {"l_m": 0.076, "w_m": 0.076, "t_m": 0.076, "round": true},
        }},
        "b": {"kg": 1.0, "matter": {
            "mat": mat,
            "form": {"l_m": 0.073, "w_m": 0.073, "t_m": 0.072},
            "rim_deg": 75.0,
        }},
        "drive": {"how": "blow", "speed_m_s": 3.0, "body_kg": 75.0, "rim_m": 0.006},
    })
}

/// Writes `text` to a file in `dir` and tries it; returns the exit code and the raw output.
fn laws_try(dir: &Path, text: &str) -> (i32, String) {
    std::fs::create_dir_all(dir).unwrap();
    let file = dir.join("try.json");
    std::fs::write(&file, text).unwrap();
    let mut out: Vec<u8> = Vec::new();
    let code = run_cli(["we", "laws", "try", &s(&file)], &mut std::io::empty(), &mut out);
    (code, String::from_utf8(out).unwrap())
}

#[test]
fn laws_try_tells_what_happens_when_two_things_meet() {
    let dir = tmp("laws-try");
    // 4.6 J are brought, this flake needs 2.1 J and its rim is crushed from 8.8 J on.
    let text = blow_on_a_core("flint").to_string();
    let (code, out) = laws_try(&dir, &text);
    assert_eq!(code, 0, "{out}");
    let v: Value = serde_json::from_str(&out).unwrap();
    assert_eq!((&v["ok"], &v["laws"]), (&json!(true), &json!("ordinary")), "{v}");
    let r = &v["result"];
    assert_eq!(r["first"], "flake", "{v}");
    let pieces = r["pieces"].as_array().unwrap();
    assert_eq!(pieces.len(), 1, "{v}");
    let kg = |x: &Value| x.as_f64().expect("a mass");
    let (piece, core) = (kg(&pieces[0]["kg"]), kg(&r["b"]["thing"]["kg"]));
    assert!(piece > 0.0 && core < 1.0, "{v}");
    let after = kg(&r["a"]["thing"]["kg"]) + core + piece + kg(&r["fines_kg"]);
    assert!((after - 1.6).abs() < 1e-12, "{after} kg after the blow: {v}");
    // The same file gives the same bytes.
    assert_eq!(laws_try(&dir, &text), (code, out));

    // Nobody measured the flaking force of sandstone: that is an answer, not a failure.
    let (code, out) = laws_try(&dir, &blow_on_a_core("sandstone").to_string());
    assert_eq!(code, 0, "{out}");
    let v: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["ok"], true, "{v}");
    assert_eq!(v["result"]["first"], Value::Null, "{v}");
    assert_eq!(v["result"]["not_known"], json!(["sandstone.flake_force"]), "{v}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn laws_try_refuses_a_bad_file_as_a_usage_error() {
    let dir = tmp("laws-try-bad");
    let mut no_edge = blow_on_a_core("flint");
    no_edge["drive"] = json!({"how": "press", "force_n": 50.0, "with_edge": true});
    let mut label = blow_on_a_core("flint");
    label["a"]["matter"]["sharp"] = json!(true);
    // A bend does not read the material of a: a slip there is refused all the same.
    let mut slip = blow_on_a_core("flint");
    slip["a"]["matter"]["mat"] = json!("flnt");
    slip["drive"] = json!({"how": "bend", "force_n": 50.0, "span_m": 0.05});
    let mut too_fast = blow_on_a_core("flint");
    too_fast["drive"]["speed_m_s"] = json!(1e200);
    let one = blow_on_a_core("flint").to_string();
    let twice = one.replace(r#""kg":0.6"#, r#""kg":0.5,"kg":0.6"#);
    assert_ne!(one, twice);
    let cases = [
        (no_edge.to_string(), "drive.with_edge"),
        (label.to_string(), "sharp"),
        ("{nope".to_string(), "try.json"),
        (blow_on_a_core("sand_stone").to_string(), "b.matter.mat: the material table has no row sand_stone"),
        (slip.to_string(), "a.matter.mat: the material table has no row flnt"),
        (too_fast.to_string(), "contact.energy_j"),
        (twice, "duplicate field"),
    ];
    for (text, reason) in cases {
        let (code, out) = laws_try(&dir, &text);
        let v: Value = serde_json::from_str(&out).unwrap();
        assert_eq!((code, &v["ok"], &v["exit"]), (1, &json!(false), &json!(1)), "{v}");
        assert_eq!(v["error"]["code"], "contact", "{v}");
        assert!(v["error"]["detail"].as_str().unwrap().contains(reason), "{reason}: {v}");
    }
    let absent = dir.join("absent.json");
    let (code, v) = we1(&["laws", "try", &s(&absent)]);
    assert_eq!((code, &v["error"]["code"]), (1, &json!("contact")), "{v}");
    assert!(v["error"]["detail"].as_str().unwrap().contains("absent.json"), "{v}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// The example in the long help is a file that the command takes, and it gives a flake.
#[test]
fn the_example_in_the_help_of_laws_try_works() {
    let dir = tmp("laws-try-help");
    let (code, v) = we1(&["laws", "try", "--help"]);
    assert_eq!(code, 0, "{v}");
    let help = v["help"].as_str().unwrap();
    let (from, to) = (help.find('{').unwrap(), help.rfind('}').unwrap());
    let (code, out) = laws_try(&dir, &help[from..=to]);
    assert_eq!(code, 0, "{out}");
    let v: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["result"]["first"], "flake", "{v}");
    let _ = std::fs::remove_dir_all(&dir);
}
