use super::*;

#[test]
pub(super) fn laws_try_refuses_a_bad_file_as_a_usage_error() {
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
        (
            blow_on_a_core("sand_stone").to_string(),
            "b.matter.mat: the material table has no row sand_stone",
        ),
        (
            slip.to_string(),
            "a.matter.mat: the material table has no row flnt",
        ),
        (too_fast.to_string(), "contact.energy_j"),
        (twice, "duplicate field"),
    ];
    for (text, reason) in cases {
        let (code, out) = laws_try(&dir, &text);
        let v: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(
            (code, &v["ok"], &v["exit"]),
            (1, &json!(false), &json!(1)),
            "{v}"
        );
        assert_eq!(v["error"]["code"], "contact", "{v}");
        assert!(
            v["error"]["detail"].as_str().unwrap().contains(reason),
            "{reason}: {v}"
        );
    }
    let absent = dir.join("absent.json");
    let (code, v) = we1(&["laws", "try", &s(&absent)]);
    assert_eq!((code, &v["error"]["code"]), (1, &json!("contact")), "{v}");
    assert!(
        v["error"]["detail"]
            .as_str()
            .unwrap()
            .contains("absent.json"),
        "{v}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// The example in the long help is a file that the command takes, and it gives a flake.
#[test]
pub(super) fn the_example_in_the_help_of_laws_try_works() {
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
