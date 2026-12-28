//! Tests of a full world, damaged or old saves, changed settings, run limits and deaths, a waiting controller, and a laws trial.

use super::*;

#[test]
pub(super) fn a_full_world_on_a_coarse_planet_answers_planet_weather_and_polity() {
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
pub(super) fn verify_separates_manifest_data_and_version_problems() {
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
pub(super) fn recommit_snapshot(dir: &Path, change: impl FnOnce(&mut Value)) {
    use we_core::record::{DirStore, Record, SnapshotWrite};
    let mut record = Record::open(DirStore::open(dir).unwrap()).unwrap();
    let bytes = record.load_snapshot().unwrap().expect("a snapshot");
    let mut snap: Value = serde_json::from_slice(&bytes).unwrap();
    change(&mut snap);
    let bytes = we_core::canon::to_canon_bytes(&snap).unwrap();
    record
        .commit(Some(SnapshotWrite { bytes, keep: false }))
        .unwrap();
    // Dropping the record releases the writer lock.
}

/// A save of an older snapshot format is a version mismatch (exit 3), not a corrupt save, although
/// its manifest names this build.
#[test]
pub(super) fn a_save_of_another_snapshot_format_exits_with_the_version_code() {
    let dir = tmp("snapshot-format");
    new_bare(&dir, 77, 2);
    recommit_snapshot(&dir, |snap| {
        let format = snap["format"].as_u64().expect("the format is stored");
        snap["format"] = json!(format - 1);
        snap.as_object_mut()
            .unwrap()
            .remove("names_generator")
            .expect("the hash is stored");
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
    assert!(
        v["error"]["detail"]
            .as_str()
            .unwrap()
            .contains("snapshot format"),
        "{v}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// The commands that read the saved configuration before they open the world refuse a save of
/// another snapshot format with exit 3 too, also when its configuration has a key this build does
/// not know.
#[test]
pub(super) fn the_saved_config_of_another_snapshot_format_exits_with_the_version_code() {
    let dir = tmp("snapshot-format-config");
    new_bare(&dir, 79, 2);
    recommit_snapshot(&dir, |snap| {
        let format = snap["format"].as_u64().expect("the format is stored");
        snap["format"] = json!(format - 1);
        snap["cfg"]["gone_key"] = json!(1);
    });
    let d = s(&dir);
    let run = ["run", d.as_str(), "--minutes", "30", "--quiet"];
    let run_over = [
        "run",
        d.as_str(),
        "--minutes",
        "30",
        "--quiet",
        "--save-every",
        "100",
    ];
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
pub(super) fn a_save_of_another_names_generator_exits_with_the_version_code() {
    let dir = tmp("names-generator");
    new_bare(&dir, 76, 2);
    let (code, v) = we1(&["verify", &s(&dir), "--replay"]);
    assert_eq!(code, 0, "{v}");

    // A valid commit of the same snapshot with another generator hash.
    let save = "5a".repeat(16);
    let mut engine = String::new();
    recommit_snapshot(&dir, |snap| {
        engine = snap["names_generator"]
            .as_str()
            .expect("the hash is stored")
            .to_string();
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
    assert!(
        detail.contains(&save) && detail.contains(&engine),
        "{detail}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
pub(super) fn run_refuses_to_change_the_genesis_keys_of_a_saved_world() {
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
pub(super) fn protocol_advance_and_step_defer_a_waiting_controller() {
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
pub(super) fn a_run_longer_than_one_run_may_be_is_a_usage_error() {
    let dir = tmp("too_long");
    new_bare(&dir, 7, 2);
    let (code, r) = we1(&["run", &s(&dir), "--years", "10001", "--quiet"]);
    assert_eq!(
        (code, &r["error"]["code"]),
        (1, &json!("span_too_long")),
        "{r}"
    );
    // The save is as it was, and a shorter run goes on from it.
    let (code, r) = we1(&["run", &s(&dir), "--minutes", "10", "--quiet"]);
    assert_eq!(code, 0, "{r}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
pub(super) fn a_run_reports_everyone_who_died_not_only_controlled_people() {
    // life:WB-14: a 120-year-old head with nobody controlling them lives at most 21 more years.
    let dir = tmp("deaths");
    std::fs::create_dir_all(&dir).unwrap();
    let spec = dir.join("spec.json");
    std::fs::write(&spec, r#"{"persons": 1, "age_years": 120}"#).unwrap();
    let w = dir.join("w");
    let (code, v) = we1(&[
        "new",
        &s(&w),
        "--seed",
        "5",
        "--bare",
        "--genesis",
        &s(&spec),
    ]);
    assert_eq!(code, 0, "{v}");
    let (code, r) = we1(&["run", &s(&w), "--years", "22", "--quiet"]);
    assert_eq!(code, 0, "{r}");
    assert!(r.get("died").is_none(), "renamed: {r}");
    assert_eq!(r["controlled_died"], json!([]), "{r}");
    let deaths: Vec<&str> = r["deaths"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d.as_str().unwrap())
        .collect();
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
    let again: Vec<&str> = r2["deaths"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d.as_str().unwrap())
        .collect();
    assert!(again.iter().all(|d| !deaths.contains(d)), "{r2}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// The age of the dead is their age at death, however long ago that was.
#[test]
pub(super) fn the_age_of_the_dead_stands_still() {
    let dir = tmp("age-of-the-dead");
    std::fs::create_dir_all(&dir).unwrap();
    let spec = dir.join("spec.json");
    std::fs::write(&spec, r#"{"persons": 1, "age_years": 120}"#).unwrap();
    let w = dir.join("w");
    let (code, made) = we1(&[
        "new",
        &s(&w),
        "--seed",
        "5",
        "--bare",
        "--genesis",
        &s(&spec),
    ]);
    assert_eq!(code, 0, "{made}");
    let who = made["info"]["head"]
        .as_str()
        .expect("the head of the household")
        .to_string();
    let run = |years: &str| {
        let (code, r) = we1(&["run", &s(&w), "--years", years, "--quiet"]);
        assert_eq!(code, 0, "{r}");
    };
    let seen = || {
        let (code, p) = we1(&["inspect", &s(&w), "person", &who]);
        assert_eq!(code, 0, "{p}");
        let one = p["result"].clone();
        assert_eq!(
            (&one["alive"], &one["age_band"]),
            (&json!(false), &json!("elder")),
            "{one}"
        );
        let (_, all) = we1(&["inspect", &s(&w), "people"]);
        let rows = all["result"]["people"].as_array().unwrap();
        let row = rows
            .iter()
            .find(|x| x["person"] == who.as_str())
            .expect("his row");
        assert_eq!(row["age_years"], one["age_years"], "{row}");
        one["age_years"].as_f64().unwrap()
    };
    run("22");
    let age = seen();
    assert!((120.0..=141.0).contains(&age), "{age}");
    run("10");
    assert_eq!(seen(), age);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A flint hammerstone of 0.6 kg strikes a core of 1 kg, 6 mm behind its rim of 75 degrees.
pub(super) fn blow_on_a_core(mat: &str) -> Value {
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
pub(super) fn laws_try(dir: &Path, text: &str) -> (i32, String) {
    std::fs::create_dir_all(dir).unwrap();
    let file = dir.join("try.json");
    std::fs::write(&file, text).unwrap();
    let mut out: Vec<u8> = Vec::new();
    let code = run_cli(
        ["we", "laws", "try", &s(&file)],
        &mut std::io::empty(),
        &mut out,
    );
    (code, String::from_utf8(out).unwrap())
}

#[test]
pub(super) fn laws_try_tells_what_happens_when_two_things_meet() {
    let dir = tmp("laws-try");
    // 4.6 J are brought, this flake needs 2.1 J and its rim is crushed from 8.8 J on.
    let text = blow_on_a_core("flint").to_string();
    let (code, out) = laws_try(&dir, &text);
    assert_eq!(code, 0, "{out}");
    let v: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(
        (&v["ok"], &v["laws"]),
        (&json!(true), &json!("ordinary")),
        "{v}"
    );
    let r = &v["result"];
    assert_eq!(r["first"], "flake", "{v}");
    let pieces = r["pieces"].as_array().unwrap();
    assert_eq!(pieces.len(), 1, "{v}");
    let kg = |x: &Value| x.as_f64().expect("a mass");
    let (piece, core) = (kg(&pieces[0]["kg"]), kg(&r["b"]["thing"]["kg"]));
    assert!(piece > 0.0 && core < 1.0, "{v}");
    let after = kg(&r["a"]["thing"]["kg"]) + core + piece + kg(&r["fines_kg"]);
    assert!(
        (after - 1.6).abs() < 1e-12,
        "{after} kg after the blow: {v}"
    );
    // The same file gives the same bytes.
    assert_eq!(laws_try(&dir, &text), (code, out));

    // Nobody measured the flaking force of sandstone: that is an answer, not a failure.
    let (code, out) = laws_try(&dir, &blow_on_a_core("sandstone").to_string());
    assert_eq!(code, 0, "{out}");
    let v: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["ok"], true, "{v}");
    assert_eq!(v["result"]["first"], Value::Null, "{v}");
    assert_eq!(
        v["result"]["not_known"],
        json!(["sandstone.flake_force"]),
        "{v}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
