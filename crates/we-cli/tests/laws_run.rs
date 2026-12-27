//! `we laws run` and `we laws why` through `we_cli::run_cli`, with the shipped files of `laws/`.
#![allow(clippy::unwrap_used)]
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use we_cli::run_cli;

/// A fresh directory for one test.
fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("we-cli-laws-run-{}-{name}", std::process::id()));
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

/// The answer of a command that must work.
fn good(args: &[&str]) -> Value {
    let (code, v) = laws(args);
    assert_eq!((code, &v["ok"]), (0, &json!(true)), "{args:?}: {v}");
    v
}

/// Asserts a refusal of the command line and returns its reason.
fn refused(args: &[&str]) -> String {
    let (exit, v) = laws(args);
    assert_eq!(
        (exit, &v["ok"], &v["exit"]),
        (1, &json!(false), &json!(1)),
        "{args:?}: {v}"
    );
    assert_eq!(v["error"]["code"], "laws", "{v}");
    v["error"]["detail"].as_str().unwrap().to_string()
}

fn num(v: &Value) -> f64 {
    v.as_f64().unwrap_or_else(|| panic!("no number: {v}"))
}

/// The example file in the help of a command, and its command lines with that file in place of `pan.json`.
fn example(command: &str, dir: &Path) -> (Value, String, Vec<Vec<String>>) {
    let help = good(&[command, "--help"])["help"]
        .as_str()
        .unwrap()
        .to_string();
    let (from, to) = (help.find('{').unwrap(), help.rfind('}').unwrap());
    let text = &help[from..=to];
    let file = put(dir, "pan.json", text);
    let start = format!("we laws {command} ");
    let calls = help
        .lines()
        .map(str::trim)
        .filter(|l| l.starts_with(&start) && l.contains("pan.json"))
        .map(|l| {
            let words = l.split_whitespace().skip(2);
            words
                .map(|w| {
                    if w == "pan.json" {
                        file.clone()
                    } else {
                        w.to_string()
                    }
                })
                .collect()
        })
        .collect();
    (serde_json::from_str(text).unwrap(), file, calls)
}

fn refs(call: &[String]) -> Vec<&str> {
    call.iter().map(String::as_str).collect()
}

/// A block of iron, linked to a place outside; `par` are the numbers of the block, `joint` those of the link.
fn block(par: Value, joint: Value) -> Value {
    json!({
        "nodes": {
            "body": {"stuff": {"iron": "1 kg"}, "T": "450 K", "par": par},
            "here": {"outside": true, "stuff": {"nitrogen": "1e6 kg"}}
        },
        "links": [{"a": "body", "b": "here", "par": joint}]
    })
}

#[test]
fn the_example_in_the_help_of_run_works() {
    let dir = tmp("run-help");
    let (_, _, calls) = example("run", &dir);
    assert_eq!(calls.len(), 1);
    let v = good(&refs(&calls[0]));

    let wakes = json!({"hot_pan": {"laws": ["handle.carries", "safe.to.touch"], "at_once": []}});
    assert_eq!(v["wakes"], wakes);

    // One heat capacity and one constant loss: T falls to the 288.15 K of the kitchen as exp(-t 2/385).
    let states = v["states"].as_array().unwrap();
    let at: Vec<&Value> = states.iter().map(|x| &x["at_ms"]).collect();
    assert_eq!(at, [60_000, 180_000, 600_000]);
    for (state, want, ready) in [
        (&states[0], 406.65, 0.0),
        (&states[1], 351.69, 0.0),
        (&states[2], 295.32, 1.0),
    ] {
        let pan = &state["nodes"]["hot_pan.pan"];
        assert!((num(&pan["T"]["value"]) - want).abs() < 0.5, "{pan}");
        assert_eq!(pan["T"]["unit"], "K");
        assert_eq!(pan["kg.copper"], json!({"value": 1.0, "unit": "kg"}));
        assert_eq!(pan["ready"], json!({"value": ready, "unit": "1"}));
    }

    // 320 K is reached after 192.5 s x ln(161.85/31.85).
    let events = v["events"].as_array().unwrap();
    assert_eq!(events.len(), 1, "{v}");
    let e = &events[0];
    assert_eq!(
        (&e["law"], &e["node"], &e["done"]),
        (&json!("safe.to.touch"), &json!("hot_pan.pan"), &json!(true))
    );
    assert!((num(&e["at_ms"]) - 312_950.0).abs() < 2_000.0, "{e}");
    assert_eq!(v["gaps"], json!([]));

    // What the pan has lost is in the kitchen.
    let lost = 385.0 * (450.0 - num(&states[2]["nodes"]["hot_pan.pan"]["T"]["value"]));
    let outside = v["outside"].as_array().unwrap();
    assert_eq!(outside.len(), 1, "{v}");
    assert_eq!(outside[0]["name"], "hot_pan.kitchen.H");
    let came = num(&outside[0]["value"]);
    assert!((came / lost - 1.0).abs() < 1e-9, "{came} {lost}");
    let books = json!({"close": true, "off": {"J": "0", "kg": "0"}});
    assert_eq!(v["books"], books);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_examples_in_the_help_of_why_work() {
    let dir = tmp("why-help");
    let (_, _, calls) = example("why", &dir);
    assert_eq!(calls.len(), 2);
    let v = good(&refs(&calls[0]));
    assert_eq!(
        (&v["thing"], &v["law"]),
        (&json!("hot_pan"), &json!("radiate"))
    );
    let places = v["places"].as_array().unwrap();
    assert_eq!(places.len(), 1, "{v}");
    let p = &places[0];
    assert_eq!(p["at"], "radiate@hot_pan.pan>hot_pan.kitchen/hot_pan#0");
    assert_eq!((&p["acts"], &p["now"]), (&json!(false), &json!(false)));
    assert_eq!(
        (&p["when"], &p["because"]),
        (&json!("l.view>0"), &Value::Null)
    );
    let lacks = json!([{"word": "l.view", "unit": "1", "meaning": "share of the view"}]);
    assert_eq!(p["lacks"], lacks);
    assert!(v.get("hint").is_none(), "{v}");

    let v = good(&refs(&calls[1]));
    let p = &v["places"][0];
    assert_eq!((&p["acts"], &p["now"]), (&json!(true), &json!(true)), "{v}");
    assert_eq!((&p["when"], &p["lacks"]), (&json!(""), &json!([])));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn instants_are_sorted_told_once_and_change_nothing() {
    let dir = tmp("instants");
    let (_, file, _) = example("run", &dir);
    let looked = good(&[
        "run", &file, "--for", "10m", "--at", "3 min", "--at", "0s", "--at", "180s", "--at", "10m",
        "--at", "1m",
    ]);
    let states = looked["states"].as_array().unwrap();
    let at: Vec<&Value> = states.iter().map(|x| &x["at_ms"]).collect();
    assert_eq!(at, [0, 60_000, 180_000, 600_000]);
    let start = &states[0]["nodes"]["hot_pan.pan"];
    assert!((num(&start["T"]["value"]) - 450.0).abs() < 1e-9, "{start}");

    let plain = good(&["run", &file, "--for", "10m"]);
    assert_eq!(plain["states"].as_array().unwrap().len(), 1);
    assert_eq!(plain["states"][0], states[3]);
    for part in ["wakes", "events", "outside", "books"] {
        assert_eq!(plain[part], looked[part], "{part}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_state_of_a_link_is_told_too() {
    let dir = tmp("link");
    let (mut v, _, _) = example("run", &dir);
    v["things"]["hot_pan"]["links"][0]["state"] = json!({"ready": "0.5"});
    let file = put(&dir, "link.json", &v.to_string());
    let v = good(&["run", &file, "--for", "1s"]);
    let links = json!({"hot_pan#0": {"ready": {"value": 0.5, "unit": "1"}}});
    assert_eq!(v["states"][0]["links"], links);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_event_that_happens_at_once_is_told_before_the_run() {
    let dir = tmp("at-once");
    let mut hot = block(json!({"sets_off": "400 K"}), json!({}));
    hot["nodes"]["body"]["energy"] = json!({"held": "5 J"});
    hot["nodes"]["body"]["state"] = json!({"open": "0"});
    let mut cold = hot.clone();
    cold["nodes"]["body"]["T"] = json!("300 K");
    let file = put(
        &dir,
        "two.json",
        &json!({"hot": hot, "cold": cold}).to_string(),
    );
    let v = good(&["run", &file, "--for", "1s"]);
    let wakes = json!({
        "cold": {"laws": ["heat.opens"], "at_once": []},
        "hot": {"laws": ["heat.opens"], "at_once": ["heat.opens"]}
    });
    assert_eq!(v["wakes"], wakes);
    let event = json!({"at_ms": 0, "law": "heat.opens", "node": "hot.body", "done": true});
    assert_eq!(v["events"], json!([event]));
    let nodes = &v["states"][0]["nodes"];
    assert_eq!(nodes["hot.body"]["open"]["value"], 1.0);
    assert_eq!(nodes["cold.body"]["open"]["value"], 0.0);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_gap_is_told_with_its_instant_and_its_place() {
    let dir = tmp("gap");
    let (mut v, _, _) = example("run", &dir);
    v["things"]["hot_pan"]["nodes"]["pan"]["T"] = json!("700 K");
    let sweats = json!({
        "id": "sweats", "on": ["a", "b"], "path": "air", "status": "estimate",
        "do": [{
            "energy": "l.handle*(a.T-b.T)*water.saturation_pressure(T=a.T)/w.p_air",
            "from": "a", "to": "b"
        }]
    });
    v["book"]["laws"].as_array_mut().unwrap().push(sweats);
    let file = put(&dir, "gap.json", &v.to_string());
    let v = good(&["run", &file, "--for", "10s"]);
    let gaps = v["gaps"].as_array().unwrap();
    assert_eq!(gaps.len(), 1, "{v}");
    let gap = &gaps[0];
    assert!((0.0..=10_000.0).contains(&num(&gap["at_ms"])), "{gap}");
    assert_eq!(gap["at"], "sweats@hot_pan.pan>hot_pan.kitchen/hot_pan#0");
    assert_eq!(gap["sort"], "range water.saturation_pressure.T");
    let text = gap["text"].as_str().unwrap();
    assert!(text.contains("is outside 50..647.096"), "{text}");
    // The other law goes on.
    let t = num(&v["states"][0]["nodes"]["hot_pan.pan"]["T"]["value"]);
    assert!(t < 699.0, "{t}");
    assert_eq!(v["books"]["close"], true);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_same_command_gives_the_same_bytes() {
    let dir = tmp("bytes");
    let (_, file, _) = example("run", &dir);
    for args in [
        vec!["run", file.as_str(), "--for", "7m", "--at", "100s"],
        vec!["why", "hot_pan", "radiate", "--file", file.as_str()],
    ] {
        let first = raw(&args);
        assert_eq!(first.0, 0, "{}", first.1);
        assert_eq!(first, raw(&args));
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// The dam of the shipped files, half an hour and two hours after the breach began; the numbers are those of the prototype.
#[test]
fn the_shipped_dam_breaks_and_the_water_goes_down_the_river() {
    let dir = tmp("dam");
    let text = std::fs::read_to_string(shipped().join("things.json")).unwrap();
    let all: Value = serde_json::from_str(&text).unwrap();
    let file = put(&dir, "dam.json", &json!({"dam": all["dam"]}).to_string());
    let v = good(&["run", &file, "--for", "2h", "--at", "30m"]);
    let laws = json!(["breach.flow", "breach.wear", "river"]);
    assert_eq!(v["wakes"]["dam"]["laws"], laws);
    let level = |state: usize, node: &str, word: &str| {
        num(&v["states"][state]["nodes"][node][word]["value"])
    };
    for (state, node, word, want, off) in [
        (0, "dam.dam", "width", 1.9694, 0.01),
        (0, "dam.dam", "sill", 7.5275, 0.01),
        (0, "dam.lake", "kg.water", 9.873e8, 2e5),
        (0, "dam.r1", "kg.water", 1.0742e7, 1e5),
        (1, "dam.dam", "width", 5.5284, 0.01),
        (1, "dam.dam", "sill", 5.8001, 0.01),
        (1, "dam.lake", "kg.water", 8.5689e8, 2e5),
        (1, "dam.r5", "kg.water", 7.681e6, 1e5),
    ] {
        let got = level(state, node, word);
        assert!((got - want).abs() < off, "{node} {word}: {got}");
    }

    // The account: what is no longer in the lake and the river is in the sea.
    let account = v["outside"].as_array().unwrap();
    let names: Vec<&Value> = account.iter().map(|a| &a["name"]).collect();
    assert_eq!(names, ["dam.sea.H", "dam.sea.kg.water"]);
    assert_eq!(
        (&account[0]["unit"], &account[1]["unit"]),
        (&json!("J"), &json!("kg"))
    );
    let sea = num(&account[1]["value"]);
    assert!((sea - 2.6736e6).abs() < 5e4, "{sea}");
    let inland = ["lake", "r1", "r2", "r3", "r4", "r5"];
    let inland = inland.map(|n| level(1, &format!("dam.{n}"), "kg.water"));
    let all = sea + inland.iter().sum::<f64>();
    assert!((all - 1.001e9).abs() < 1e-3, "{all}");
    assert_eq!(v["gaps"], json!([]));
    assert_eq!(v["books"]["close"], true);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Places, speeds and heights stand among the other states. That a speed changes a place is no law of the book, so `wakes` does not name it.
#[test]
fn what_falls_is_told_with_its_place_and_its_speed() {
    let dir = tmp("fall");
    let apple = json!({"nodes": {"apple": {
        "stuff": {"rock": "1 kg"}, "state": {"z": "1000 m", "vz": "0 m s^-1"}
    }}});
    let file = put(&dir, "apple.json", &json!({ "tree": apple }).to_string());
    let v = good(&["run", &file, "--for", "10s", "--at", "4s"]);
    let wakes = json!({"tree": {"laws": ["fall"], "at_once": []}});
    assert_eq!(v["wakes"], wakes);
    let g = 9.80665_f64;
    for (state, t) in [(0_usize, 4.0_f64), (1, 10.0)] {
        let apple = &v["states"][state]["nodes"]["tree.apple"];
        assert_eq!(apple["z"]["unit"], "m");
        assert_eq!(apple["vz"]["unit"], "m s^-1");
        let fallen = g * t * t / 2.0;
        for (word, want) in [
            ("z", 1000.0 - fallen),
            ("vz", -g * t),
            ("height", -g * fallen),
        ] {
            let got = num(&apple[word]["value"]);
            assert!(
                (got - want).abs() < 1e-6,
                "{word} after {t} s: {got}, not {want}"
            );
        }
    }
    assert_eq!((&v["gaps"], &v["outside"]), (&json!([]), &json!([])));
    assert_eq!(v["books"]["close"], true);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_thing_whose_laws_send_can_be_placed_and_they_act() {
    let dir = tmp("send");
    let text = std::fs::read_to_string(shipped().join("things.json")).unwrap();
    let all: Value = serde_json::from_str(&text).unwrap();
    let fire = json!({"camp_fire": all["camp_fire"]}).to_string();
    let file = put(&dir, "fire.json", &fire);
    let v = good(&["run", &file, "--for", "1m"]);
    let laws = v["wakes"]["camp_fire"]["laws"].as_array().unwrap();
    assert!(laws.contains(&json!("burn")), "{}", v["wakes"]);
    assert_eq!(v["books"]["close"], true);

    let v = good(&["why", "camp_fire", "burn"]);
    let places = v["places"].as_array().unwrap();
    assert_eq!(places.len(), 1, "{v}");
    let p = &places[0];
    assert_eq!((&p["acts"], &p["now"]), (&json!(true), &json!(true)), "{p}");
    assert_eq!(p["lacks"], json!([]));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn run_refuses_times_that_it_cannot_keep() {
    let dir = tmp("times");
    let (_, file, _) = example("run", &dir);
    for (args, reason) in [
        (
            vec!["--for", "5"],
            "\"5\" is not a time; write a number and ms, s, m (or min)",
        ),
        (vec!["--for", "2 weeks"], "\"2 weeks\" is not a time"),
        (vec!["--for=-1s"], "the time \"-1s\" is below 0"),
        (vec!["--for", "1e9y"], "the time \"1e9y\" is too long"),
        (
            vec!["--for", "1h", "--at", "soon"],
            "\"soon\" is not a time",
        ),
        (
            vec!["--for", "1h", "--at", "30m", "--at", "61m"],
            "--at \"61m\" is after the end, --for \"1h\"",
        ),
    ] {
        let args: Vec<&str> = ["run", file.as_str()].into_iter().chain(args).collect();
        let why = refused(&args);
        assert!(why.contains(reason), "{reason}: {why}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn run_refuses_a_file_that_gives_nothing_to_run() {
    let dir = tmp("files");
    let bare = put(&dir, "bare.json", r#"{"world": {"g": "3.71 m s^-2"}}"#);
    let why = refused(&["run", &bare, "--for", "1s"]);
    assert!(why.contains("bare.json holds no thing"), "{why}");

    let absent = s(&dir.join("absent.json"));
    let why = refused(&["run", &absent, "--for", "1s"]);
    assert!(why.contains("absent.json cannot be read"), "{why}");

    let no_json = put(&dir, "no_json.json", "{nope");
    let why = refused(&["run", &no_json, "--for", "1s"]);
    assert!(why.contains("no_json.json is refused"), "{why}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_fault_is_told_by_its_own_reason_and_not_by_what_hangs_on_it() {
    let dir = tmp("faults");
    // Every thing says that it cannot be checked, but the fault is in the kind.
    let slag = json!({
        "book": {"kinds": {"slag": {"of": {"rock": 0.9}, "c_p": "900 J kg^-1 K^-1"}}},
        "things": {"bar": {"nodes": {"bar": {"stuff": {"slag": "1 kg"}}}}}
    });
    let file = put(&dir, "slag.json", &slag.to_string());
    let want = "kind slag: its composition adds up to 0.900";
    for args in [
        vec!["run", file.as_str(), "--for", "1s"],
        vec!["why", "bar", "fall", "--file", file.as_str()],
    ] {
        let why = refused(&args);
        assert!(why.starts_with(want), "{why}");
        assert!(why.contains("we laws check"), "{why}");
    }

    let odd = json!({"bar": {"nodes": {"bar": {"stuff": {"mithril": "1 kg"}}}}});
    let file = put(&dir, "odd.json", &odd.to_string());
    let why = refused(&["run", &file, "--for", "1s"]);
    assert!(why.contains("unknown kind mithril"), "{why}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_wrong_laws_dir_is_named_with_its_flag() {
    let dir = tmp("laws-dir");
    let (_, file, _) = example("run", &dir);
    let place = s(&dir.join("absent"));
    for args in [
        vec![
            "run",
            file.as_str(),
            "--for",
            "1s",
            "--laws-dir",
            place.as_str(),
        ],
        vec!["why", "hot_pan", "fall", "--laws-dir", place.as_str()],
    ] {
        let why = refused(&args);
        assert!(why.contains(&place) && why.contains("--laws-dir"), "{why}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn why_names_similar_things_and_laws() {
    let why = refused(&["why", "camp_stove", "burn"]);
    assert_eq!(why, "no thing \"camp_stove\"; perhaps camp_fire");
    assert_eq!(refused(&["why", "zz", "burn"]), "no thing \"zz\"");
    let why = refused(&["why", "camp_fire", "breach"]);
    assert_eq!(why, "no law \"breach\"; perhaps breach.flow, breach.wear");
}

#[test]
fn why_lists_every_lacking_word_with_unit_and_meaning() {
    let dir = tmp("lacks");
    let file = put(
        &dir,
        "x.json",
        &json!({"x": block(json!({}), json!({}))}).to_string(),
    );
    let v = good(&["why", "x", "radiate", "--file", &file]);
    let lacks = json!([
        {"word": "a.lid", "unit": "m^2", "meaning": "surface that sends heat rays"},
        {"word": "l.view", "unit": "1", "meaning": "share of the view"}
    ]);
    assert_eq!(v["places"][0]["lacks"], lacks);

    let v = good(&["why", "x", "river", "--file", &file]);
    let lacks = v["places"][0]["lacks"].as_array().unwrap();
    for word in [
        "a.area", "a.rough", "a.z", "b.area", "b.z", "l.length", "l.width",
    ] {
        let row = lacks.iter().find(|l| l["word"] == word);
        let row = row.unwrap_or_else(|| panic!("no {word}: {v}"));
        assert!(
            row["unit"].is_string() && row["meaning"].is_string(),
            "{row}"
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn why_tells_what_a_law_needs_if_its_letters_fit_nowhere() {
    let dir = tmp("hint");
    let lone = json!({"nodes": {"body": {"stuff": {"iron": "1 kg"}}}});
    let things = json!({"lone": lone, "pair": block(json!({}), json!({}))});
    let file = put(&dir, "x.json", &things.to_string());
    for (thing, law, hint) in [
        (
            "lone",
            "radiate",
            "radiate needs a link between two nodes (a and b); lone has no such place",
        ),
        (
            "pair",
            "breach.wear",
            "breach.wear needs a link with a third end (a, b and c); pair has no such place",
        ),
        (
            "lone",
            "boil",
            "boil needs a link between two nodes (a and b), and a reaction of the book that names it under \"by\"; lone has no such place",
        ),
    ] {
        let v = good(&["why", thing, law, "--file", &file]);
        assert_eq!((&v["places"], &v["hint"]), (&json!([]), &json!(hint)));
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn why_tells_an_acting_law_whose_condition_does_not_hold_now() {
    let dir = tmp("now");
    let x = block(json!({"lid": "1 m^2"}), json!({"view": "0"}));
    let file = put(&dir, "x.json", &json!({"x": x}).to_string());
    let v = good(&["why", "x", "radiate", "--file", &file]);
    let p = &v["places"][0];
    assert_eq!(
        (&p["acts"], &p["now"]),
        (&json!(true), &json!(false)),
        "{v}"
    );
    assert_eq!((&p["when"], &p["lacks"]), (&json!("l.view>0"), &json!([])));
    let _ = std::fs::remove_dir_all(&dir);
}
