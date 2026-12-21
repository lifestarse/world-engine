//! The determinism goldens and their bless log (ARCHITECTURE 11.6): every value of every
//! `tests/golden/*.json` is the latest value logged for its key in <repo>/BLESS_LOG.md, so a
//! golden cannot change without a logged reason; and the bless switch itself refuses what it must.
#![allow(clippy::unwrap_used)]
mod common;
use common::*;
use serde_json::json;
use std::collections::BTreeMap;

#[test]
fn every_golden_value_is_the_latest_logged_value_with_a_reason() {
    let rows = bless_rows();
    // Latest row per (golden, key).
    let mut latest: BTreeMap<(String, String), &BlessRow> = BTreeMap::new();
    for r in &rows {
        latest.insert((r.golden.clone(), r.key.clone()), r);
    }
    let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/golden");
    let mut files: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .collect();
    files.sort();
    assert!(!files.is_empty(), "no goldens in {dir:?}");
    let mut bad = Vec::new();
    for path in &files {
        let name = path.file_name().unwrap().to_str().unwrap().to_string();
        let (_, golden) = golden_file(&name);
        let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        refuse_degenerate(&name, &v);
        for (k, val) in v.as_object().unwrap() {
            match latest.get(&(golden.clone(), k.clone())) {
                None => bad.push(format!("{golden} {k} = {val}: no row in BLESS_LOG.md")),
                Some(r) if r.new.as_ref() != Some(val) => bad.push(format!(
                    "{golden} {k} = {val}, but the latest logged value is {} ({} by {})",
                    log_cell(r.new.as_ref()),
                    r.date,
                    r.test
                )),
                Some(r) if r.reason.trim().is_empty() => {
                    bad.push(format!("{golden} {k}: the latest row ({}) has no reason", r.date))
                }
                Some(_) => {}
            }
        }
        // A logged key that the golden no longer has must be logged as removed.
        for ((g, k), r) in &latest {
            if *g == golden && v.get(k).is_none() && r.new.is_some() {
                bad.push(format!("{golden} {k}: logged as {} but absent from the golden", log_cell(r.new.as_ref())));
            }
        }
    }
    assert!(
        bad.is_empty(),
        "goldens changed without a bless-log row (bless through check_golden, never by hand):\n{}",
        bad.join("\n")
    );
}

#[test]
fn the_bless_switch_needs_exactly_one_test_and_a_reason() {
    let t = "scene_goldens";
    assert_eq!(bless_decision(None, None, None, None, t), Ok(false));
    assert_eq!(bless_decision(None, Some(t), Some("why"), None, t), Ok(false));
    // Any value but "1" is refused, WE_BLESS=0 included.
    for v in ["0", "", "true", "yes", " 1"] {
        assert!(bless_decision(Some(v), Some(t), Some("why"), None, t).is_err(), "WE_BLESS={v:?}");
    }
    // No test name: a whole-suite bless is refused.
    assert!(bless_decision(Some("1"), None, Some("why"), None, t).is_err());
    assert!(bless_decision(Some("1"), Some("  "), Some("why"), None, t).is_err());
    // No reason: refused.
    assert!(bless_decision(Some("1"), Some(t), None, None, t).is_err());
    assert!(bless_decision(Some("1"), Some(t), Some(" \t"), None, t).is_err());
    // The named test blesses; the others only compare.
    assert_eq!(bless_decision(Some("1"), Some(t), Some("why"), None, t), Ok(true));
    assert_eq!(bless_decision(Some("1"), Some(t), Some("why"), None, "other"), Ok(false));
    // Under CI any WE_BLESS is refused, even a complete one; CI without WE_BLESS only compares.
    for ci in ["true", "1", "yes"] {
        assert!(bless_decision(Some("1"), Some(t), Some("why"), Some(ci), t).is_err(), "CI={ci:?}");
        assert!(bless_decision(Some("0"), None, None, Some(ci), t).is_err(), "CI={ci:?}");
        assert_eq!(bless_decision(None, None, None, Some(ci), t), Ok(false));
    }
    // CI unset in effect: the local rules apply.
    for ci in ["", "0", "false", "FALSE"] {
        assert_eq!(bless_decision(Some("1"), Some(t), Some("why"), Some(ci), t), Ok(true), "CI={ci:?}");
    }
}

#[test]
fn a_bless_reason_is_one_text_or_one_text_per_key() {
    let old = json!({ "a": "x", "b": 1, "c": 2 });
    let got = json!({ "a": "y", "b": 1, "c": 3 });
    // One text: every changed key gets it, unchanged keys are not logged.
    let rows = bless_rows_for(Some(&old), &got, "why|now").unwrap();
    assert_eq!(
        rows,
        vec![
            ("a".to_string(), Some(json!("x")), Some(json!("y")), "why/now".to_string()),
            ("c".to_string(), Some(json!(2)), Some(json!(3)), "why/now".to_string()),
        ]
    );
    assert!(bless_rows_for(Some(&old), &got, " ").is_err());
    // Per-key texts: each changed key gets its own; a named unchanged key is logged as reviewed.
    let rows = bless_rows_for(Some(&old), &got, r#"{"a": "a moved", "b": "b reviewed", "c": "c moved"}"#).unwrap();
    assert_eq!(
        rows,
        vec![
            ("a".to_string(), Some(json!("x")), Some(json!("y")), "a moved".to_string()),
            ("b".to_string(), Some(json!(1)), Some(json!(1)), "b reviewed".to_string()),
            ("c".to_string(), Some(json!(2)), Some(json!(3)), "c moved".to_string()),
        ]
    );
    // A changed key without its reason, an empty reason and an unknown key are refused.
    assert!(bless_rows_for(Some(&old), &got, r#"{"a": "a moved"}"#).is_err());
    assert!(bless_rows_for(Some(&old), &got, r#"{"a": "a moved", "c": " "}"#).is_err());
    assert!(bless_rows_for(Some(&old), &got, r#"{"a": "a", "c": "c", "zz": "no such key"}"#).is_err());
    // A removed key is a changed key: it needs its reason and is logged as absent.
    let rows = bless_rows_for(Some(&old), &json!({ "a": "x", "b": 1 }), r#"{"c": "c dropped"}"#).unwrap();
    assert_eq!(rows, vec![("c".to_string(), Some(json!(2)), None, "c dropped".to_string())]);
}

#[test]
fn degenerate_fingerprints_are_refused_and_diffs_are_per_key() {
    for bad in [json!({ "fp": "" }), json!({ "fp": "00000000000000000000000000000000" }), json!({})] {
        assert!(std::panic::catch_unwind(|| refuse_degenerate("t", &bad)).is_err(), "{bad}");
    }
    refuse_degenerate("t", &json!({ "fp": "46a5ef46f0600ac311669bcee2899f83", "n": 0 }));
    let d = golden_diff(&json!({ "a": 1, "b": "x", "c": 3 }), &json!({ "a": 1, "b": "y", "d": 4 }));
    assert_eq!(
        d,
        vec![
            ("b".to_string(), Some(json!("x")), Some(json!("y"))),
            ("c".to_string(), Some(json!(3)), None),
            ("d".to_string(), None, Some(json!(4))),
        ]
    );
    // Log cells round-trip, a table bar inside a value included.
    for v in [json!("a|b"), json!(13797087400.0), json!(16), json!({ "k": [1, "|"] })] {
        let cell = log_cell(Some(&v));
        assert!(!cell.contains('|'), "{cell}");
        assert_eq!(parse_cell(&cell), Some(v));
    }
    assert_eq!(parse_cell("-"), None);
    let now = utc_now();
    assert_eq!(now.len(), 20, "{now}");
    assert!(now.starts_with("20") && now.ends_with('Z'), "{now}");
}
