//! `we laws check` and `we laws calc` through `we_cli::run_cli`, with the shipped files of `laws/`.
#![allow(clippy::unwrap_used)]
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use we_cli::run_cli;

/// A fresh directory for one test.
fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("we-cli-laws-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// Where the shipped files stand.
fn shipped() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../laws")
}

fn s(p: &Path) -> String {
    p.display().to_string()
}

/// Writes a file and returns its path as an argument.
fn put(dir: &Path, name: &str, text: &str) -> String {
    let file = dir.join(name);
    std::fs::write(&file, text).unwrap();
    s(&file)
}

/// `we laws <args>`: exit code and the bytes of the answer.
fn raw(args: &[&str]) -> (i32, String) {
    let mut out: Vec<u8> = Vec::new();
    let argv = ["we", "laws"].into_iter().chain(args.iter().copied());
    let code = run_cli(argv, &mut std::io::empty(), &mut out);
    (code, String::from_utf8(out).unwrap())
}

fn laws(args: &[&str]) -> (i32, Value) {
    let (code, out) = raw(args);
    let v = serde_json::from_str(&out).unwrap_or_else(|e| panic!("not JSON: {out:?}: {e}"));
    (code, v)
}

fn help(command: &str) -> String {
    let (code, v) = laws(&[command, "--help"]);
    assert_eq!(code, 0, "{v}");
    v["help"].as_str().unwrap().to_string()
}

/// The row with this sort and id.
fn row<'a>(v: &'a Value, sort: &str, id: &str) -> &'a Value {
    let mut rows = v["rows"].as_array().unwrap().iter();
    rows.find(|r| r["sort"] == sort && r["id"] == id)
        .unwrap_or_else(|| panic!("no {sort} {id}: {v}"))
}

/// Asserts a refusal of the command line and returns its reason.
fn refused(args: &[&str], code: &str) -> String {
    let (exit, v) = laws(args);
    assert_eq!(
        (exit, &v["ok"], &v["exit"]),
        (1, &json!(false), &json!(1)),
        "{v}"
    );
    assert_eq!(v["error"]["code"], code, "{v}");
    v["error"]["detail"].as_str().unwrap().to_string()
}

/// The words of a command line; double quotes hold a word with blanks together.
fn words(line: &str) -> Vec<String> {
    let mut out = vec![String::new()];
    let mut quoted = false;
    for c in line.trim().chars() {
        match c {
            '"' => quoted = !quoted,
            ' ' if !quoted => out.push(String::new()),
            c => out.last_mut().unwrap().push(c),
        }
    }
    out
}

#[test]
fn the_example_in_the_help_of_check_works() {
    let dir = tmp("check-help");
    let text = help("check");
    let (from, to) = (text.find('{').unwrap(), text.rfind('}').unwrap());
    let file = put(&dir, "pan.json", &text[from..=to]);
    let (code, v) = laws(&["check", &file]);
    assert_eq!((code, &v["ok"]), (0, &json!(true)), "{v}");
    assert_eq!(v["files"], json!([{"file": file, "kind": "bundle"}]));
    assert_eq!(v["changed"], json!([]));
    assert_eq!(v["hash"].as_str().unwrap().len(), 32);
    let rows = v["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 4, "{v}");
    for r in rows {
        assert_eq!((&r["file"], &r["ok"]), (&json!(file), &json!(true)), "{r}");
        assert_eq!(r["faults"], json!([]), "{r}");
    }
    row(&v, "kind", "copper");
    row(&v, "word", "handle");
    row(&v, "law", "handle.carries");
    row(&v, "thing", "hot_pan");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_examples_in_the_help_of_calc_work() {
    let text = help("calc");
    let lines = text.lines().map(str::trim);
    let calls: Vec<Vec<String>> = lines
        .filter(|l| l.starts_with("we laws calc "))
        .map(words)
        .collect();
    assert_eq!(calls.len(), 2, "{text}");
    for call in calls {
        let args: Vec<&str> = call.iter().skip(2).map(String::as_str).collect();
        let (code, v) = laws(&args);
        assert_eq!((code, &v["ok"]), (0, &json!(true)), "{args:?}: {v}");
        assert!(v["value"].as_f64().unwrap() > 0.0, "{v}");
    }
}

#[test]
fn the_shipped_files_are_accepted() {
    let files = ["library.json", "book.json", "things.json"].map(|n| s(&shipped().join(n)));
    let (code, v) = laws(&["check", &files[0], &files[1], &files[2]]);
    assert_eq!((code, &v["ok"]), (0, &json!(true)), "{}", v["files"]);
    let kinds: Vec<&Value> = v["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| &f["kind"])
        .collect();
    assert_eq!(kinds, ["library", "book", "things"]);
    // Repeating the shipped files changes nothing, and all their rows are told.
    assert_eq!(v["changed"], json!([]));
    let rows = v["rows"].as_array().unwrap();
    let count = |sort: &str| rows.iter().filter(|r| r["sort"] == sort).count();
    assert_eq!(
        (count("formula"), count("group"), count("thing")),
        (626, 19, 5)
    );
}

#[test]
fn a_wrong_row_is_told_and_the_others_are_still_checked() {
    let dir = tmp("wrong-row");
    let file = put(
        &dir,
        "kinds.json",
        r#"{"kinds": {
            "copper": {"of": {"Cu": 1}, "h": "0 J kg^-1", "c_p": "385 J kg^-1 K^-1"},
            "slag": {"of": {"rock": 0.9}, "h": "0 J kg^-1", "c_p": "900 J kg^-1 K^-1"}
        }}"#,
    );
    let (code, v) = laws(&["check", &file]);
    assert_eq!((code, &v["ok"]), (1, &json!(false)), "{v}");
    assert_eq!(v["files"], json!([{"file": file, "kind": "book"}]));
    let bad = row(&v, "kind", "slag");
    assert_eq!(bad["ok"], false);
    assert_eq!(
        bad["faults"],
        json!(["kind slag: its composition adds up to 0.900"])
    );
    assert_eq!(row(&v, "kind", "copper")["ok"], true);
    // No book, so no hash.
    assert!(v.get("hash").is_none(), "{v}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_changed_setting_is_told_and_a_shipped_row_that_it_breaks_too() {
    let dir = tmp("setting");
    let mars = put(&dir, "mars.json", r#"{"world": {"g": "3.71 m s^-2"}}"#);
    let (code, v) = laws(&["check", &mars]);
    assert_eq!(code, 0, "{v}");
    assert_eq!(
        v["changed"],
        json!(["world g: 3.71 m s^-2 instead of 9.80665 m s^-2"])
    );
    assert_eq!(v["rows"].as_array().unwrap().len(), 1, "{v}");
    assert_eq!(row(&v, "world", "g")["ok"], true);

    // The density of water in a wrong unit: laws of the shipped book cannot use it.
    let wrong = put(&dir, "wrong.json", r#"{"world": {"rho_w": "1000 kg"}}"#);
    let (code, v) = laws(&["check", &wrong]);
    assert_eq!(code, 1, "{v}");
    let law = row(&v, "law", "river");
    assert_eq!(law["ok"], false, "{v}");
    assert!(
        law["file"].as_str().unwrap().ends_with("book.json"),
        "{law}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_file_that_cannot_be_read_is_told_with_its_reason() {
    let dir = tmp("unreadable");
    let good = put(
        &dir,
        "good.json",
        r#"{"kinds": {"copper": {"of": {"Cu": 1}, "c_p": "385 J kg^-1 K^-1"}}}"#,
    );
    let twice = put(
        &dir,
        "twice.json",
        r#"{"kinds": {"x": {"of": {"Cu": 1}, "of": {"Fe": 1}}}}"#,
    );
    let no_json = put(&dir, "no_json.json", "{nope");
    let clash = put(
        &dir,
        "clash.json",
        r#"{"kinds": {"iron": {"of": {"Fe": 1}}}}"#,
    );
    let absent = s(&dir.join("absent.json"));
    let (code, v) = laws(&["check", &twice, &no_json, &clash, &absent, &good]);
    assert_eq!((code, &v["ok"]), (1, &json!(false)), "{v}");
    let files = v["files"].as_array().unwrap();
    assert_eq!(files.len(), 5, "{v}");
    for (i, (file, reason)) in [
        (&twice, "the key \"of\" is given twice"),
        (&no_json, "no_json.json"),
        (&clash, "kind iron: is also in"),
        (&absent, "absent.json"),
    ]
    .into_iter()
    .enumerate()
    {
        assert_eq!(
            (&files[i]["file"], &files[i]["kind"]),
            (&json!(file), &Value::Null),
            "{v}"
        );
        let fault = files[i]["fault"].as_str().unwrap();
        assert!(fault.contains(reason), "{reason}: {fault}");
    }
    // The file that can be read is checked all the same.
    assert_eq!(files[4], json!({"file": good, "kind": "book"}));
    assert_eq!(row(&v, "kind", "copper")["ok"], true);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn alone_leaves_out_the_shipped_book_and_things() {
    let dir = tmp("alone");
    let bar = |node: Value| {
        json!({
            "book": {"kinds": {"copper": {"of": {"Cu": 1}, "c_p": "385 J kg^-1 K^-1"}}},
            "things": {"bar": {"nodes": {"bar": node}}}
        })
        .to_string()
    };
    // Only the shipped world says how warm the air is.
    let no_t = put(
        &dir,
        "no_t.json",
        &bar(json!({"stuff": {"copper": "1 kg"}})),
    );
    let (code, v) = laws(&["check", &no_t]);
    assert_eq!(code, 0, "{v}");
    let (code, v) = laws(&["check", "--alone", &no_t]);
    assert_eq!(code, 1, "{v}");
    let fault = row(&v, "thing", "bar")["faults"][0].as_str().unwrap();
    assert!(fault.contains("the world has no T_air"), "{fault}");

    // The library is all it needs of the shipped files.
    let lib = dir.join("lib");
    std::fs::create_dir_all(&lib).unwrap();
    std::fs::copy(shipped().join("library.json"), lib.join("library.json")).unwrap();
    let warm = put(
        &dir,
        "warm.json",
        &bar(json!({"stuff": {"copper": "1 kg"}, "T": "300 K"})),
    );
    let (code, v) = laws(&["check", "--alone", "--laws-dir", &s(&lib), &warm]);
    assert_eq!((code, v["rows"].as_array().unwrap().len()), (0, 2), "{v}");
    let why = refused(&["check", "--laws-dir", &s(&lib), &warm], "laws");
    assert!(
        why.contains("book.json") && why.contains("--laws-dir"),
        "{why}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_wrong_laws_dir_is_named_with_its_flag() {
    let dir = tmp("laws-dir");
    let file = put(&dir, "x.json", r#"{"world": {}}"#);
    let empty = dir.join("empty");
    std::fs::create_dir_all(&empty).unwrap();
    for place in [&empty, &dir.join("absent")] {
        let place = s(place);
        for args in [
            vec!["check", file.as_str(), "--laws-dir", place.as_str()],
            vec![
                "calc",
                "water.saturation_pressure",
                "--laws-dir",
                place.as_str(),
            ],
        ] {
            let why = refused(&args, "laws");
            assert!(why.contains(&place) && why.contains("--laws-dir"), "{why}");
        }
    }
    // A file of another form under a shipped name is refused, not used.
    std::fs::write(empty.join("library.json"), r#"{"world": {}}"#).unwrap();
    let why = refused(&["check", &file, "--laws-dir", &s(&empty)], "laws");
    assert!(why.contains("must be \"library\""), "{why}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn calc_takes_units_and_gives_all_that_is_known_about_the_answer() {
    let (code, v) = laws(&["calc", "water.saturation_pressure", "T=373.1243 K"]);
    assert_eq!(code, 0, "{v}");
    assert!(
        (v["value"].as_f64().unwrap() - 101_325.0).abs() < 11.0,
        "{v}"
    );
    assert_eq!((&v["name"], &v["unit"]), (&json!("ps"), &json!("Pa")));
    assert_eq!(v["status"], "fit");
    assert_eq!(v["ranges"], json!(["T: 50..647.096 K"]));
    assert!(!v["valid"].as_str().unwrap().is_empty());
    assert!(!v["sources"].as_array().unwrap().is_empty());
    assert_eq!((&v["same_as"], &v["world"]), (&Value::Null, &json!([])));
    assert_eq!(v["group"]["preferred"], true, "{v}");
}

#[test]
fn calc_names_the_preferred_formula_of_a_group_and_the_kept_one_of_an_alias() {
    let (code, v) = laws(&[
        "calc",
        "atm.vapour_pressure_saturation",
        "T=293.15 K",
        "ice=0",
    ]);
    assert_eq!(code, 0, "{v}");
    let group = &v["group"];
    assert_eq!(group["prefer"], "water.saturation_pressure", "{v}");
    assert_eq!(group["preferred"], false);
    assert!(!group["why"].as_str().unwrap().is_empty());

    let args = [
        "calc",
        "radio.horizon",
        "ke=1.33333",
        "Rp=6370000 m",
        "h1=100 m",
        "h2=0 m",
    ];
    let (code, v) = laws(&args);
    assert_eq!(code, 0, "{v}");
    assert_eq!(v["same_as"], "light.horizon_distance");
    let ranges = json!([
        "Rp: 1000..inf m",
        "h1: 0..inf m",
        "h2: 0..inf m",
        "ke: 0.3..20",
        "kr of light.horizon_distance: -1..0.95"
    ]);
    assert_eq!(v["ranges"], ranges);
    assert_eq!(v["group"], Value::Null);
    assert!(
        (v["value"].as_f64().unwrap() / 41_200.0 - 1.0).abs() < 0.02,
        "{v}"
    );
}

#[test]
fn calc_uses_the_constants_of_the_world_and_says_so() {
    let dir = tmp("world");
    std::fs::copy(shipped().join("library.json"), dir.join("library.json")).unwrap();
    let book = std::fs::read_to_string(shipped().join("book.json")).unwrap();
    let other = book.replace("\"6.6743e-11 m^3 kg^-1 s^-2\"", "\"1e-10 m^3 kg^-1 s^-2\"");
    assert_ne!(book, other);
    std::fs::write(dir.join("book.json"), other).unwrap();
    let place = s(&dir);
    let args = [
        "calc",
        // Gravity is an input of the formulas; what they still read from the world are constants of nature.
        "gravity.pair_force",
        "m1=1e6 kg",
        "m2=1e6 kg",
        "r=10 m",
        "--laws-dir",
        place.as_str(),
    ];
    let (code, v) = laws(&args);
    assert_eq!(code, 0, "{v}");
    assert!((v["value"].as_f64().unwrap() - 1.0).abs() < 1e-9, "{v}");
    assert_eq!(v["world"], json!(["G = 1e-10"]));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_value_outside_the_range_is_a_gap() {
    let why = refused(&["calc", "water.saturation_pressure", "T=700 K"], "gap");
    assert_eq!(
        why,
        "water.saturation_pressure: T = 700 is outside 50..647.096"
    );
}

#[test]
fn calc_refuses_what_it_cannot_read() {
    let id = "water.saturation_pressure";
    for (args, reason) in [
        (vec!["calc", id], "missing T; needs T in K"),
        (vec!["calc", id, "T=300"], "T needs a unit: K"),
        (vec!["calc", id, "T=300 kg"], "T has unit kg, needs K"),
        (vec!["calc", id, "T=300K"], "a number, a blank and a unit"),
        (vec!["calc", id, "T=300 kelvins"], "T: "),
        (vec!["calc", id, "T=300 K", "T=300 K"], "T is given twice"),
        (vec!["calc", id, "T=300", "K"], "\"K\" is not NAME=VALUE"),
        (vec!["calc", id, "=300 K"], "\"=300 K\" is not NAME=VALUE"),
        (vec!["calc", id, "T=300 K", "x=1"], "has no input \"x\""),
        (
            vec!["calc", "water.saturation"],
            "perhaps water.saturation_pressure",
        ),
    ] {
        let why = refused(&args, "laws");
        assert!(why.contains(reason), "{reason}: {why}");
    }
}

#[test]
fn the_same_command_gives_the_same_bytes() {
    let dir = tmp("bytes");
    let file = put(&dir, "mars.json", r#"{"world": {"g": "3.71 m s^-2"}}"#);
    for args in [
        vec!["check", file.as_str()],
        vec!["calc", "water.saturation_pressure", "T=300 K"],
    ] {
        assert_eq!(raw(&args), raw(&args));
    }
    let _ = std::fs::remove_dir_all(&dir);
}
