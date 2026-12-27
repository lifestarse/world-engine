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
        let kept = rec
            .commit(Some(SnapshotWrite { bytes, keep: true }))
            .unwrap();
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

mod config_lists_pending_keys_and_validates;

mod a_full_world_on_a_coarse_planet_answers;
use a_full_world_on_a_coarse_planet_answers::*;

mod laws_try_refuses_a_bad_file_as_a_usage_e;
