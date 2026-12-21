//! Shared fixtures of the workspace tests hosted by we-world.
#![allow(dead_code)]
use we_contracts::genesis::GenesisSpec;
use we_core::canon::Hash128;
use we_core::id::WorldSeed;
use we_core::record::{EventStore, MemStore};
use we_world::{Engine, EngineConfig};

/// A genesis spec with `persons` residents.
pub fn spec(persons: u32) -> GenesisSpec {
    let mut s: GenesisSpec = serde_json::from_str("{}").expect("default genesis spec");
    s.persons = persons;
    s
}

/// A world without a planet: fast, deterministic, mild constant weather.
pub fn bare(seed: u64, persons: u32) -> Engine<MemStore> {
    Engine::genesis(
        WorldSeed(seed),
        &spec(persons),
        EngineConfig::bare(),
        MemStore::new(),
    )
    .expect("bare genesis")
}

/// The fingerprint of `e`. Panics when the snapshot does not serialize or the hash is the zero
/// hash, so no comparison or golden can pass on a world that has no fingerprint.
pub fn fingerprint_of<S: EventStore>(e: &Engine<S>) -> Hash128 {
    let f = e
        .fingerprint()
        .unwrap_or_else(|err| panic!("the world has no fingerprint: {err}"));
    assert_ne!(
        f,
        Hash128::ZERO,
        "the zero fingerprint is never a real world"
    );
    f
}

/// The full chain on a coarse planet (subdivision 2).
pub fn full_cfg() -> EngineConfig {
    EngineConfig {
        cosmos_subdiv: 2,
        ..EngineConfig::default()
    }
}

// ---------------------------------------------------------------------------------------------
// Determinism goldens (ARCHITECTURE 11.6) and their bless log.
//
// A golden is checked with `check_golden`. Without `WE_BLESS` it only compares and, on a
// mismatch, prints every key old -> new. A golden is rewritten ("blessed") only when all of:
//   WE_BLESS=1                      (exactly "1"; any other value is refused),
//   WE_BLESS_ONLY=<test name>       (one test per run; other goldens are compared as usual),
//   WE_BLESS_REASON="<why>"         (what changed in the model and why the new value is right).
// Under CI (the `CI` variable set to anything but "", "0" or "false", as every CI runner sets it)
// any WE_BLESS is refused: a CI run only compares, so no CI job can bless a golden.
// A bless prints the old -> new diff and appends one row per changed key to <repo>/BLESS_LOG.md;
// `tests/golden_log.rs` fails when a golden value is not the latest value logged for its key.
// Empty or all-zero fingerprints are never written.
// ---------------------------------------------------------------------------------------------

/// The workspace root (two levels above this crate).
pub fn repo_root() -> std::path::PathBuf {
    std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// The bless log of the workspace.
pub fn bless_log_path() -> std::path::PathBuf {
    repo_root().join("BLESS_LOG.md")
}

/// A golden file of this crate and its repo-relative name (the `golden` column of the log).
pub fn golden_file(file: &str) -> (std::path::PathBuf, String) {
    (
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/golden").join(file),
        format!("crates/we-world/tests/golden/{file}"),
    )
}

/// The header of a new bless log.
pub const BLESS_LOG_HEADER: &str = "# Bless log of the determinism goldens\n\n\
One row per golden key whose value changed. Rows are appended by the bless helper \
(`check_golden` in `crates/we-world/tests/common/mod.rs`), never edited. A golden value that \
is not the latest `new` of its key here fails `crates/we-world/tests/golden_log.rs`. \
Values are JSON (`-` = absent).\n\n\
| date (UTC) | test | golden | key | old | new | reason |\n\
|---|---|---|---|---|---|---|\n";

/// UTC date and time of now, `YYYY-MM-DDTHH:MM:SSZ` (civil-from-days, H. Hinnant).
pub fn utc_now() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}

/// A value as one log cell: compact JSON in backticks, with the table bar escaped as a JSON
/// unicode escape (still valid JSON); `-` when absent.
pub fn log_cell(v: Option<&serde_json::Value>) -> String {
    match v {
        None => "-".to_string(),
        Some(v) => format!("`{}`", serde_json::to_string(v).unwrap().replace('|', "\\u007c")),
    }
}

/// Parses a log cell back (`-` is absent).
pub fn parse_cell(s: &str) -> Option<serde_json::Value> {
    let s = s.trim();
    if s == "-" {
        return None;
    }
    let inner = s.strip_prefix('`').and_then(|x| x.strip_suffix('`')).unwrap_or(s);
    Some(serde_json::from_str(inner).unwrap_or_else(|e| panic!("bad BLESS_LOG cell {s:?}: {e}")))
}

/// One row of the bless log.
#[derive(Debug, Clone)]
pub struct BlessRow {
    pub date: String,
    pub test: String,
    pub golden: String,
    pub key: String,
    pub old: Option<serde_json::Value>,
    pub new: Option<serde_json::Value>,
    pub reason: String,
}

/// Every table row of the bless log (rows of 7 cells; the header and separator are skipped).
pub fn bless_rows() -> Vec<BlessRow> {
    let text = std::fs::read_to_string(bless_log_path()).unwrap_or_default();
    let mut out = Vec::new();
    for line in text.lines() {
        let l = line.trim();
        if l.len() < 2 || !l.starts_with('|') || !l.ends_with('|') {
            continue;
        }
        let cells: Vec<&str> = l[1..l.len() - 1].split('|').map(str::trim).collect();
        if cells.len() != 7 || cells[0] == "date (UTC)" || cells[0].starts_with("---") {
            continue;
        }
        out.push(BlessRow {
            date: cells[0].to_string(),
            test: cells[1].to_string(),
            golden: cells[2].to_string(),
            key: cells[3].to_string(),
            old: parse_cell(cells[4]),
            new: parse_cell(cells[5]),
            reason: cells[6].to_string(),
        });
    }
    out
}

/// Refuses fingerprints that say nothing: empty strings and strings of zeros only.
pub fn refuse_degenerate(name: &str, got: &serde_json::Value) {
    let obj = got.as_object().unwrap_or_else(|| panic!("golden {name}: not a JSON object"));
    assert!(!obj.is_empty(), "golden {name}: no keys");
    for (k, v) in obj {
        if let Some(s) = v.as_str() {
            assert!(
                !s.is_empty() && !s.chars().all(|c| c == '0'),
                "golden {name}: key {k} is an empty or all-zero fingerprint {s:?}"
            );
        }
    }
}

/// A key's change: (key, old, new).
pub type KeyChange = (String, Option<serde_json::Value>, Option<serde_json::Value>);

/// Old -> new per key, changed keys only (sorted by key).
pub fn golden_diff(old: &serde_json::Value, new: &serde_json::Value) -> Vec<KeyChange> {
    let empty = serde_json::Map::new();
    let (o, n) = (old.as_object().unwrap_or(&empty), new.as_object().unwrap_or(&empty));
    let keys: std::collections::BTreeSet<&String> = o.keys().chain(n.keys()).collect();
    keys.into_iter()
        .filter(|k| o.get(*k) != n.get(*k))
        .map(|k| (k.clone(), o.get(k).cloned(), n.get(k).cloned()))
        .collect()
}

fn diff_text(d: &[KeyChange]) -> String {
    d.iter()
        .map(|(k, o, n)| format!("  {k}: {} -> {}", log_cell(o.as_ref()), log_cell(n.as_ref())))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Whether this run blesses the golden of `test`, from WE_BLESS, WE_BLESS_ONLY and
/// WE_BLESS_REASON; an error for a bless request that is not exactly WE_BLESS=1 with a test name
/// and a reason (so a stray WE_BLESS=0 or a reasonless whole-suite bless fails loudly), and for
/// any WE_BLESS under CI (`ci` = the `CI` variable).
pub fn bless_decision(
    we_bless: Option<&str>,
    only: Option<&str>,
    reason: Option<&str>,
    ci: Option<&str>,
    test: &str,
) -> Result<bool, String> {
    let Some(v) = we_bless else { return Ok(false) };
    if let Some(c) = ci.map(str::trim).filter(|c| !c.is_empty() && *c != "0" && !c.eq_ignore_ascii_case("false")) {
        return Err(format!("WE_BLESS={v:?} under CI={c:?}: CI only compares goldens; bless locally with a reason"));
    }
    if v != "1" {
        return Err(format!("WE_BLESS={v:?}: only WE_BLESS=1 blesses; unset it to compare"));
    }
    let only = only.unwrap_or("").trim();
    if only.is_empty() {
        return Err("WE_BLESS=1 needs WE_BLESS_ONLY=<test name>: one golden test per bless run".into());
    }
    if reason.unwrap_or("").trim().is_empty() {
        return Err("WE_BLESS=1 needs WE_BLESS_REASON=\"<what changed and why the new value is right>\"".into());
    }
    Ok(only == test)
}

/// Compares `got` with the golden `file` of test `test`, or blesses it (see the block comment).
pub fn check_golden(test: &str, file: &str, got: &serde_json::Value) {
    refuse_degenerate(file, got);
    let (path, golden) = golden_file(file);
    let old: Option<serde_json::Value> = std::fs::read_to_string(&path).ok().map(|t| {
        serde_json::from_str(&t).unwrap_or_else(|e| panic!("golden {path:?} is not JSON: {e}"))
    });
    let env = |k: &str| std::env::var(k).ok();
    let bless = bless_decision(
        env("WE_BLESS").as_deref(),
        env("WE_BLESS_ONLY").as_deref(),
        env("WE_BLESS_REASON").as_deref(),
        env("CI").as_deref(),
        test,
    )
    .unwrap_or_else(|e| panic!("{e}"));
    let how = format!(
        "WE_BLESS=1 WE_BLESS_ONLY={test} WE_BLESS_REASON=\"...\" cargo test -p we-world --test <file> {test}"
    );
    if !bless {
        let Some(want) = old else {
            panic!("golden {path:?} missing: a missing golden is a failure, never a silent pass; bless it with {how}");
        };
        let d = golden_diff(&want, got);
        assert!(
            d.is_empty(),
            "golden mismatch in {golden} (old -> new):\n{}\nA change is a determinism break or a deliberate model change; to accept it, explain it: {how}",
            diff_text(&d)
        );
        return;
    }
    // Bless: print the diff, log every changed key with the reason, then write the golden.
    let reason = std::env::var("WE_BLESS_REASON")
        .unwrap_or_default()
        .replace(['\n', '\r'], " ")
        .replace('|', "/");
    let d = golden_diff(old.as_ref().unwrap_or(&serde_json::Value::Null), got);
    if d.is_empty() {
        println!("bless {golden}: unchanged, nothing logged");
        return;
    }
    println!("bless {golden} (old -> new):\n{}\nreason: {reason}", diff_text(&d));
    let log = bless_log_path();
    let mut rows = match std::fs::read_to_string(&log) {
        Ok(t) if t.is_empty() || t.ends_with('\n') => String::new(),
        Ok(_) => "\n".to_string(),
        Err(_) => BLESS_LOG_HEADER.to_string(),
    };
    let date = utc_now();
    for (k, o, n) in &d {
        rows.push_str(&format!(
            "| {date} | we-world::{test} | {golden} | {k} | {} | {} | {reason} |\n",
            log_cell(o.as_ref()),
            log_cell(n.as_ref())
        ));
    }
    {
        use std::io::Write as _;
        let mut f = std::fs::OpenOptions::new().create(true).append(true).open(&log).unwrap();
        f.write_all(rows.as_bytes()).unwrap();
    }
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, serde_json::to_string_pretty(got).unwrap() + "\n").unwrap();
    let back: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(&back, got, "golden {path:?} did not read back as written");
}
