//! The shipped library: every formula compiles, every worked example holds, every range is kept; and each
//! refusal of a formula by its text, on small made-up rows.
#![allow(clippy::unwrap_used)]

use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::hint::black_box;
use std::time::Instant;
use we_laws::expr::run::run_formula;
use we_laws::expr::{Expr, Node, Stop};
use we_laws::formula::examples::judge;
use we_laws::formula::{Answer, Formula, FormulaRow, Group, Library, Status};
use we_laws::{LawsError, Quantity, Units};

type World = BTreeMap<String, Quantity>;

/// The rows of the shipped file: formulas and then aliases, and the groups.
fn shipped() -> (Vec<Value>, Vec<Value>, Vec<Value>) {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../laws/library.json");
    let text = std::fs::read_to_string(path).unwrap();
    let v = we_laws::json::parse("library.json", &text).unwrap();
    let list = |k: &str| v[k].as_array().unwrap().clone();
    (list("formulas"), list("aliases"), list("groups"))
}

fn read_all(units: &Units, rows: &[Value]) -> Vec<FormulaRow> {
    rows.iter()
        .map(|v| FormulaRow::read(units, v).unwrap())
        .collect()
}

fn whole(world: &World) -> Library {
    let u = Units::default();
    let (mut rows, aliases, groups) = shipped();
    rows.extend(aliases);
    let groups = groups.iter().map(|g| Group::read(g).unwrap()).collect();
    let (lib, bad) = Library::build(&u, read_all(&u, &rows), groups, world);
    assert_eq!(bad, vec![]);
    lib
}

fn run(lib: &Library, id: &str, args: &[f64]) -> Result<f64, Stop> {
    let (place, _) = lib.find(id).unwrap();
    run_formula(lib, place, args, &mut Vec::new())
}

/// The inputs of the first worked example, with their units.
fn first_example(f: &Formula) -> BTreeMap<String, Quantity> {
    f.row
        .inputs
        .iter()
        .zip(&f.row.examples[0].inputs)
        .map(|(x, v)| {
            let q = Quantity {
                value: *v,
                dim: x.dim.clone(),
            };
            (x.name.clone(), q)
        })
        .collect()
}

#[test]
fn all_formulas_aliases_and_groups_are_accepted() {
    let (formulas, aliases, groups) = shipped();
    assert_eq!((formulas.len(), aliases.len(), groups.len()), (587, 34, 19));
    let t = Instant::now();
    let lib = whole(&World::new());
    println!("read and compiled in {:?}", t.elapsed());
    assert_eq!((lib.len(), lib.is_empty()), (621, false));
    let kept = lib.formulas().iter().filter(|f| f.row.same_as.is_some());
    assert_eq!(kept.count(), 34);
    for (i, f) in lib.formulas().iter().enumerate() {
        let (place, found) = lib.find(&f.row.id).unwrap();
        assert_eq!((place.0 as usize, &found.row.id), (i, &f.row.id));
        assert!(f.cost >= f.code.ops().len(), "{}", f.row.id);
    }
}

/// The worked examples that the kept formula of an alias does not reach, by id and number: a pole of a world, which
/// the old text of the alias could compute. A new one must be written down here.
const NOT_REACHED: [(&str, usize); 1] = [("insolation.daily_mean", 2)];

#[test]
fn all_worked_examples_hold() {
    let lib = whole(&World::new());
    let (mut n, mut ran) = (0, 0);
    let (mut worst, mut bad, mut gaps) = ((0.0, String::new()), Vec::new(), Vec::new());
    for f in lib.formulas() {
        let verdict = judge(&lib, f);
        bad.extend(verdict.faults);
        gaps.extend(verdict.gaps.iter().map(|g| format!("{}: {g}", f.row.id)));
        for x in &f.row.examples {
            n += 1;
            let room = x.rel_tol * x.out.abs().max(1e-300);
            if let Ok(got) = run(&lib, &f.row.id, &x.inputs) {
                ran += 1;
                let off = (got - x.out).abs();
                if room > 0.0 && off / room > worst.0 {
                    worst = (off / room, f.row.id.clone());
                }
            }
        }
    }
    println!(
        "{n} examples; the worst uses {} of its tolerance: {}",
        worst.0, worst.1
    );
    let text: Vec<String> = bad.iter().map(ToString::to_string).collect();
    assert_eq!(text, Vec::<String>::new());
    assert_eq!(
        gaps,
        ["insolation.daily_mean: example 2 was not run: climate.sunlight_daily: lat = 1.571 is outside -1.5707..1.5707"]
    );
    assert_eq!((n, ran), (1741, 1741 - NOT_REACHED.len()));

    let places: Vec<_> = lib
        .formulas()
        .iter()
        .map(|f| (lib.find(&f.row.id).unwrap().0, &f.row.examples[0].inputs))
        .collect();
    let mut stack = Vec::new();
    let t = Instant::now();
    for _ in 0..50 {
        for (place, args) in &places {
            black_box(run_formula::<f64>(&lib, *place, args, &mut stack).unwrap());
        }
    }
    println!("mean call: {:?}", t.elapsed() / (50 * places.len() as u32));
}

#[test]
fn an_alias_gives_the_value_of_its_own_expression() {
    let u = Units::default();
    let lib = whole(&World::new());
    let (_, aliases, _) = shipped();
    let mut own = Vec::new();
    for a in &aliases {
        let mut v = a.clone();
        let text = v["own_expr"].as_str().unwrap().to_string();
        let tree = Expr::parse(&text).unwrap();
        let names = tree.node.names();
        let map = v.as_object_mut().unwrap();
        map.remove("same_as");
        map.remove("own_expr");
        map.insert("expr".into(), json!(text));
        // Some constants serve only the call of the kept formula.
        if let Some(c) = map.get_mut("const").and_then(Value::as_object_mut) {
            c.retain(|k, _| names.contains(k.as_str()));
        }
        own.push(v);
    }
    let (own, bad) = Library::build(&u, read_all(&u, &own), vec![], &World::new());
    assert_eq!(bad, vec![]);
    assert_eq!(own.len(), 34);
    let mut not_reached = Vec::new();
    for f in own.formulas() {
        let id = f.row.id.as_str();
        // The old text computes every example, also those that the kept formula does not reach.
        let verdict = judge(&own, f);
        assert_eq!((verdict.faults, verdict.gaps), (vec![], vec![]), "{id}");
        for (i, x) in f.row.examples.iter().enumerate() {
            let b = run(&own, id, &x.inputs).unwrap();
            match run(&lib, id, &x.inputs) {
                Ok(a) => assert!((a - b).abs() <= 1e-6 * b.abs(), "{id}: {a} and {b}"),
                Err(Stop::Range { formula, .. }) => {
                    let kept = lib.find(id).unwrap().1.row.same_as.as_deref();
                    assert_eq!(kept, Some(lib.at(formula).unwrap().row.id.as_str()));
                    not_reached.push((id, i + 1));
                }
                Err(stop) => panic!("{id}: {stop:?}"),
            }
        }
    }
    assert_eq!(not_reached, NOT_REACHED);
}

#[test]
fn a_value_outside_its_range_is_a_named_gap() {
    let lib = whole(&World::new());
    let mut ends = 0;
    for f in lib.formulas() {
        let id = &f.row.id;
        for (i, (x, l)) in f.row.inputs.iter().zip(&f.limits).enumerate() {
            let width = (l.hi - l.lo).min(1.0);
            // Far enough outside, and a hair outside.
            let mut tries = Vec::new();
            if l.lo.is_finite() {
                let far = l.lo - 1e-6 * (l.lo.abs() + width);
                tries.push((far, l.lo - 1e-10 * l.lo.abs()));
            }
            if l.hi.is_finite() {
                let far = l.hi + 1e-6 * (l.hi.abs() + width);
                tries.push((far, l.hi + 1e-10 * l.hi.abs()));
            }
            for (far, hair) in tries {
                ends += 1;
                let mut args = f.row.examples[0].inputs.clone();
                args[i] = far;
                let stop = run(&lib, id, &args).unwrap_err();
                let LawsError::Gap(gap) = lib.explain(stop) else {
                    panic!("{id}: {} = {far} gives {stop:?}", x.name);
                };
                assert_eq!((&gap.id, &gap.name), (id, &x.name));
                assert_eq!((gap.value, gap.lo, gap.hi), (far, l.lo, l.hi));
                let text = gap.to_string();
                assert!(text.starts_with(&format!("{id}: {} = ", x.name)), "{text}");
                assert!(text.contains(" is outside "), "{text}");

                args[i] = hair;
                if let Err(Stop::Range { formula, .. }) = run(&lib, id, &args) {
                    // Only the kept formula of an alias may be stricter.
                    assert_ne!(lib.at(formula).unwrap().row.id, *id, "{} = {hair}", x.name);
                }
            }
        }
    }
    println!("{ends} ends of ranges");
    assert!(ends > 3000);
}

#[test]
fn an_alias_obeys_the_range_of_its_kept_formula() {
    let lib = whole(&World::new());
    let mut stricter = 0;
    for f in lib.formulas() {
        let Some(kept) = &f.row.same_as else { continue };
        let (place, k) = lib.find(kept).unwrap();
        let mut todo = vec![&f.row.expr.node];
        while let Some(node) = todo.pop() {
            todo.extend(node.parts());
            let Node::Call { name, named, .. } = node else {
                continue;
            };
            if name != kept {
                continue;
            }
            for (input, value) in named {
                let Node::Name(mine) = value else { continue };
                let Some(i) = f.row.inputs.iter().position(|x| x.name == *mine) else {
                    continue;
                };
                let j = k.row.inputs.iter().position(|x| x.name == *input).unwrap();
                let (own, l) = (f.limits[i], k.limits[j]);
                for x in [
                    l.lo - 1e-6 * l.lo.abs() - 1e-11,
                    l.hi + 1e-6 * l.hi.abs() + 1e-11,
                ] {
                    if !x.is_finite() || x < own.lo || x > own.hi {
                        continue;
                    }
                    let mut args = f.row.examples[0].inputs.clone();
                    args[i] = x;
                    let stop = run(&lib, &f.row.id, &args);
                    assert!(
                        matches!(stop, Err(Stop::Range { formula, .. }) if formula == place),
                        "{}: {mine} = {x} gives {stop:?}",
                        f.row.id
                    );
                    stricter += 1;
                }
            }
        }
    }
    println!("{stricter} ends where the kept formula is stricter");
    assert!(stricter >= 10);
}

/// The file says under `narrowed` where an alias is stricter than it declares; the code finds the same by itself.
#[test]
fn the_told_ranges_agree_with_the_narrowed_ones_of_the_file() {
    let lib = whole(&World::new());
    let (_, aliases, _) = shipped();
    let told = |id: &str| lib.find(id).unwrap().1.ranges.clone();
    let (mut ends, mut in_words) = (0, Vec::new());
    for a in &aliases {
        let id = a["id"].as_str().unwrap();
        let ranges = told(id);
        for entry in a["narrowed"].as_array().into_iter().flatten() {
            // `T min 0 -> 200`
            let entry = entry.as_str().unwrap();
            let Some((old, new)) = entry.split_once(" -> ") else {
                in_words.push(id);
                continue;
            };
            let old: Vec<&str> = old.split(' ').collect();
            let new: f64 = new.parse().unwrap();
            let start = format!("{}: ", old[0]);
            let mut hits = ranges.iter().filter_map(|r| r.strip_prefix(&start));
            let range = hits.next().unwrap().split(' ').next().unwrap();
            let (lo, hi) = range.split_once("..").unwrap();
            let side = match old[1] {
                "min" => lo,
                "max" => hi,
                other => panic!("{id}: {entry}: {other}"),
            };
            let got: f64 = side.parse().unwrap();
            assert!(
                (got - new).abs() <= 1e-9 * new.abs(),
                "{id}: {entry}: {got}"
            );
            ends += 1;
        }
    }
    assert_eq!(ends, 36);
    // These two limit a worked-out value.
    assert_eq!(
        in_words,
        ["heat.evaporation_energy_limited", "radio.horizon"]
    );
    let horizon = told("radio.horizon");
    let kr = "kr of light.horizon_distance: -1..0.95";
    assert!(horizon.iter().any(|r| r == kr), "{horizon:?}");
    let dry = told("heat.evaporation_energy_limited");
    let de = "de of atm.evaporation: 0..inf";
    assert!(dry.iter().any(|r| r.starts_with(de)), "{dry:?}");
}

#[test]
fn the_world_replaces_a_constant_of_the_same_name_and_unit() {
    let u = Units::default();
    let world = World::from([
        ("g".to_string(), Quantity::parse(&u, "3.71 m s^-2").unwrap()),
        (
            "G".to_string(),
            Quantity::parse(&u, "1 m^3 kg^-1 s^-2").unwrap(),
        ),
    ]);
    let (earth, mars) = (whole(&World::new()), whole(&world));
    let first = |lib: &Library, id: &str| {
        let f = lib.find(id).unwrap().1;
        lib.calc(&u, id, &first_example(f)).unwrap()
    };
    let same = |a: &Answer, b: &Answer| a.value.to_bits() == b.value.to_bits();
    let pull = "gravity.pair_force";
    let (a, b) = (first(&earth, pull), first(&mars, pull));
    assert!((b.value / a.value * 6.6743e-11 - 1.0).abs() < 1e-12);
    assert_eq!((a.world, b.world), (vec![], vec!["G = 1".to_string()]));
    // Here g is an input, g0 is another constant, and the last g is a plain number.
    for id in [
        "power.falling_water",
        "fluids.channel_discharge",
        "risk.probability_weight",
    ] {
        let (a, b) = (first(&earth, id), first(&mars, id));
        assert!(same(&a, &b), "{id}");
        assert_eq!(b.world, Vec::<String>::new());
    }

    // Also inside a called formula, and then it says in which.
    let mut inner = row("t.inner", "g*t");
    inner["const"] = json!({"g": {"value": 10, "unit": "m s^-2", "source": "made up"}});
    inner["out"] = json!({"name": "speed", "unit": "m s^-1"});
    inner["examples"] = json!([{"in": {"t": 3}, "out": 30}]);
    let mut outer = inner.clone();
    outer["id"] = json!("t.outer");
    outer["expr"] = json!("t.inner(t=t)");
    outer["const"] = json!({});
    let given = BTreeMap::from([("t".to_string(), Quantity::parse(&u, "3 s").unwrap())]);
    let fall = |world: &World| {
        let rows = read_all(&u, &[inner.clone(), outer.clone()]);
        let (lib, bad) = Library::build(&u, rows, Vec::new(), world);
        assert_eq!(bad, vec![]);
        lib.calc(&u, "t.outer", &given).unwrap()
    };
    let (a, b) = (fall(&World::new()), fall(&world));
    assert_eq!((a.value, a.world), (30.0, vec![]));
    // 3.71 m s^-2 for 3 s.
    assert!((b.value - 11.13).abs() < 1e-12, "{}", b.value);
    assert_eq!(b.world, ["g = 3.71 in t.inner"]);
}

/// What belongs to a planet is asked for, not hidden: its gravity, its turning, the heat capacity and molar mass of its air.
#[test]
fn the_numbers_of_a_planet_are_inputs_and_change_the_answer() {
    let lib = whole(&World::new());
    for (id, names) in [
        ("atm.wind_balanced", &["W"][..]),
        ("atm.storm_wind_profile", &["W"]),
        ("power.animal_draught", &["g"]),
        ("power.falling_water", &["g"]),
        ("work.lifting_flow", &["g"]),
        ("transport.haul_power", &["g"]),
        ("atm.lapse_rate_adiabatic", &["g", "cp", "Md"]),
        ("atm.cloud_base_height", &["g", "cp"]),
        ("storm.cyclone_limit", &["c"]),
    ] {
        let f = lib.find(id).unwrap().1;
        // The last example is that of another world, and it is warm and moist enough for each of these to count.
        let x = f.row.examples.last().unwrap();
        for name in names {
            let at = f.row.inputs.iter().position(|i| i.name == *name);
            let at = at.unwrap_or_else(|| panic!("{id} has no input {name}"));
            if *name == "Md" {
                continue; // It only counts with vapour in the air; see below.
            }
            let mut other = x.inputs.clone();
            other[at] *= 1.5;
            let (a, b) = (run(&lib, id, &x.inputs), run(&lib, id, &other));
            assert_ne!(a.unwrap(), b.unwrap(), "{id} does not hear {name}");
        }
    }
    // Moist air of a lighter gas.
    let id = "atm.lapse_rate_adiabatic";
    let f = lib.find(id).unwrap().1;
    let moist = |md: f64| {
        let given = [
            ("g", 9.80665),
            ("T", 293.15),
            ("r", 0.0149),
            ("cp", 1004.7),
            ("Md", md),
        ];
        let named = |name: &str| given.iter().find(|x| x.0 == name).unwrap().1;
        let args: Vec<f64> = f.row.inputs.iter().map(|i| named(&i.name)).collect();
        run(&lib, id, &args).unwrap()
    };
    assert!(moist(0.02) < moist(0.02896546));
}

/// A small sound row; the tests change one thing in it.
fn row(id: &str, expr: &str) -> Value {
    json!({
        "id": id, "science": "tests", "title": "Way", "kind": "value", "status": "law", "expr": expr,
        "in": {"t": {"unit": "s", "desc": "time", "min": 0, "max": 10}},
        "const": {"k": {"value": 2, "unit": "m s^-1", "source": "made up"}},
        "out": {"name": "way", "unit": "m"}, "valid": "in tests",
        "source": [{"title": "Tests", "year": 2026}],
        "examples": [{"in": {"t": 3}, "out": 6, "rel_tol": 0.001}], "used_for": "tests"
    })
}

fn refusal(v: &Value) -> String {
    FormulaRow::read(&Units::default(), v)
        .unwrap_err()
        .to_string()
}

fn changed(change: impl FnOnce(&mut Value)) -> String {
    let mut v = row("t.way", "k*t");
    change(&mut v);
    refusal(&v)
}

#[test]
fn a_row_is_read_with_its_ranges_and_sources() {
    let r = FormulaRow::read(&Units::default(), &row("t.way", "k*t")).unwrap();
    assert_eq!(r.status, Status::Law);
    assert_eq!((r.inputs[0].min, r.inputs[0].max), (0.0, 10.0));
    assert_eq!(r.sources, ["Tests (2026)"]);
    let mut v = row("t.way", "k*t");
    v["in"]["t"] = json!({"unit": "s"});
    v["examples"][0] = json!({"in": {"t": 3}, "out": 6});
    let r = FormulaRow::read(&Units::default(), &v).unwrap();
    assert_eq!(r.inputs[0].min, f64::NEG_INFINITY);
    assert_eq!(r.inputs[0].max, f64::INFINITY);
    assert_eq!(r.examples[0].rel_tol, 0.02);
}

#[test]
fn a_wrong_row_is_refused_with_the_reason() {
    type Change = fn(&mut Value);
    let cases: [(Change, &str); 21] = [
        (
            |v| {
                v.as_object_mut().unwrap().remove("valid");
                v.as_object_mut().unwrap().remove("used_for");
            },
            "t.way: missing valid; missing used_for",
        ),
        (
            |v| v["kind"] = json!("speed"),
            "t.way: kind must be value or rate",
        ),
        (
            |v| v["status"] = json!("guess"),
            "t.way: status must be law, fit, model or estimate",
        ),
        (
            |v| v["status"] = json!("decided"),
            "t.way: status must be law, fit, model or estimate",
        ),
        (|v| v["source"] = json!([]), "t.way: no source"),
        (
            |v| v["source"] = json!([{"title": "A"}, {"title": "B"}]),
            "t.way: source without year",
        ),
        (|v| v["examples"] = json!([]), "t.way: no worked example"),
        (|v| v["expr"] = json!("2*t"), "t.way: never used: k"),
        (
            |v| v["examples"][0]["in"] = json!({"x": 3}),
            "t.way: example 1: inputs differ from in",
        ),
        (
            |v| v["examples"][0]["in"]["t"] = json!(11),
            "t.way: example 1: t outside its own range",
        ),
        (
            |v| v["examples"][0]["in"]["t"] = json!("3"),
            "t.way: example 1: t must be a number",
        ),
        (
            |v| {
                v["kind"] = json!("speed");
                v["source"] = json!([]);
            },
            "t.way: kind must be value or rate; no source",
        ),
        (
            |v| v["in"]["t"]["min"] = json!(20),
            "t.way: t: min 20 is above max 10; example 1: t outside its own range",
        ),
        (
            |v| v["const"]["t"] = json!({"value": 1, "unit": "s"}),
            "t.way: t is an input and a constant",
        ),
        (
            |v| v["const"]["a.b"] = json!({"value": 1, "unit": "s"}),
            "t.way: the name \"a.b\" has a dot",
        ),
        (
            |v| v["const"]["exp"] = json!({"value": 1, "unit": "s"}),
            "t.way: \"exp\" is a word of the language; choose another name",
        ),
        (
            |v| v["in"]["t"]["unit"] = json!("ms"),
            "t.way: in t: unknown unit \"ms\" in \"ms\" (SI only, no prefixes, no slash)",
        ),
        (
            |v| v["in"]["t"]["low"] = json!(1),
            "t.way: in t: the kernel does not know \"low\"; it knows unit, desc, min, max",
        ),
        (
            |v| v["const"]["k"]["min"] = json!(1),
            "t.way: const k: the kernel does not know \"min\"; it knows value, unit, source, note",
        ),
        (
            |v| v["out"]["min"] = json!(1),
            "t.way: out: the kernel does not know \"min\"; it knows name, unit",
        ),
        (
            |v| v["examples"][0]["tol"] = json!(1),
            "t.way: example 1: the kernel does not know \"tol\"; it knows in, out, source, rel_tol",
        ),
    ];
    for (change, want) in cases {
        assert_eq!(changed(change), want);
    }
    let e = changed(|v| v["colour"] = json!("red"));
    assert!(
        e.starts_with("t.way: the kernel does not know \"colour\""),
        "{e}"
    );
    let e = changed(|v| v["source"][0]["page"] = json!(1));
    assert!(
        e.starts_with("t.way: source: the kernel does not know \"page\""),
        "{e}"
    );
    let e = changed(|v| v["expr"] = json!("k*("));
    assert!(e.starts_with("t.way: ") && e.contains("k*("), "{e}");
    assert_eq!(refusal(&json!({})), "formula: missing id");
    assert_eq!(refusal(&json!([])), "formula: must be an object with keys");
}

#[test]
fn a_constant_may_serve_only_the_old_text_of_an_alias() {
    let read = |expr: &str, own: &str, alias: bool| {
        let mut v = row("t.way", expr);
        v["own_expr"] = json!(own);
        if alias {
            v["same_as"] = json!("t.kept");
        }
        FormulaRow::read(&Units::default(), &v).map_err(|e| e.to_string())
    };
    let kept = "t.kept(t=t)";
    let r = read(kept, "k*t", true).unwrap();
    assert_eq!(r.same_as.as_deref(), Some("t.kept"));
    assert_eq!(r.consts.len(), 1);
    let fail = |expr: &str, own: &str, alias: bool| read(expr, own, alias).unwrap_err();
    assert_eq!(fail(kept, "2*t", true), "t.way: never used: k");
    // An input that changes nothing is a fault, whatever the old text did with it.
    assert_eq!(fail("t.kept(t=k)", "k*t", true), "t.way: never used: t");
    // Only the broken text is told: what it reads is not known.
    let e = fail(kept, "k*(", true);
    assert!(e.starts_with("t.way: own_expr: "), "{e}");
    assert!(!e.contains("never used"), "{e}");
    assert_eq!(
        fail("k*t", "k*t", false),
        "t.way: own_expr is the old text of an alias, but same_as is missing"
    );
}

fn build(rows: &[Value], groups: Vec<Group>) -> (Library, Vec<String>) {
    let u = Units::default();
    let (lib, bad) = Library::build(&u, read_all(&u, rows), groups, &World::new());
    (lib, bad.iter().map(|(_, e)| e.to_string()).collect())
}

#[test]
fn a_formula_that_calls_a_refused_one_is_refused_too() {
    let rows = [
        row("t.a", "t.b(t=t)+0*k*t"),
        row("t.b", "t.c(t=t)+0*k*t"),
        row("t.c", "k*t^2"),
        row("t.d", "k*t"),
    ];
    let (lib, bad) = build(&rows, vec![]);
    assert_eq!(
        bad,
        [
            "t.a: calls t.b, which is refused: t.c: unit is m s, declared m",
            "t.b: calls t.c, which is refused: t.c: unit is m s, declared m",
            "t.c: unit is m s, declared m",
        ]
    );
    // The place of the only one left is its place among the accepted.
    assert_eq!(lib.find("t.d").unwrap().0 .0, 0);
    assert!(lib.find("t.a").is_none());
}

#[test]
fn circles_are_refused() {
    let rows = [
        row("t.a", "t.b(t=t)+0*k*t"),
        row("t.b", "t.a(t=t)+0*k*t"),
        row("t.c", "t.c(t=t)+0*k*t"),
        row("t.d", "t.a(t=t)+0*k*t"),
        row("t.e", "k*t"),
    ];
    let (lib, bad) = build(&rows, vec![]);
    assert_eq!(
        bad,
        [
            "t.a: calls itself",
            "t.b: calls itself",
            "t.c: calls itself",
            "t.d: leads to t.a, which calls itself",
        ]
    );
    assert_eq!(lib.len(), 1);
}

#[test]
fn calls_find_their_formula_in_any_order_of_rows() {
    let rows = [
        row("t.a", "t.z(t=t)+0*k*t"),
        row("t.b", "k*t^2"),
        row("t.m", "t.a(t=t)+t.z(t=t)-k*t"),
        row("t.z", "k*t"),
    ];
    let back: Vec<Value> = rows.iter().rev().cloned().collect();
    for rows in [rows.to_vec(), back] {
        let (lib, bad) = build(&rows, vec![]);
        assert_eq!(bad, ["t.b: unit is m s, declared m"]);
        assert_eq!(run(&lib, "t.m", &[3.0]), Ok(6.0));
        assert_eq!(judge(&lib, lib.find("t.m").unwrap().1).faults, vec![]);
        // The range of the calling formula is asked before those inside.
        let stop = run(&lib, "t.m", &[11.0]).unwrap_err();
        assert_eq!(
            lib.explain(stop).to_string(),
            "t.m: t = 11 is outside 0..10"
        );
    }
}

#[test]
fn what_is_too_long_or_too_deep_is_refused() {
    // Each formula runs the one before it twice.
    let mut rows = vec![row("t.n00", "k*t")];
    for i in 1..20 {
        let call = format!("t.n{:02}(t=t)", i - 1);
        rows.push(row(
            &format!("t.n{i:02}"),
            &format!("({call}+{call})/2+0*k*t"),
        ));
    }
    let (lib, bad) = build(&rows, vec![]);
    let f = lib.formulas().last().unwrap();
    assert!(f.cost > 2 * f.code.ops().len(), "{}", f.cost);
    assert!(bad[0].contains(": is too long: "), "{}", bad[0]);
    assert!(bad[0].ends_with("at most 20000"), "{}", bad[0]);

    let mut rows = vec![row("t.n00", "k*t")];
    for i in 1..70 {
        let id = format!("t.n{i:02}");
        rows.push(row(&id, &format!("t.n{:02}(t=t)+0*k*t", i - 1)));
    }
    let (lib, bad) = build(&rows, vec![]);
    assert_eq!((lib.len(), bad.len()), (64, 6));
    assert_eq!(bad[0], "t.n64: has more than 64 formulas inside each other");
    assert_eq!(run(&lib, "t.n63", &[3.0]), Ok(6.0));
}

#[test]
fn other_faults_of_a_set_are_named() {
    let (lib, bad) = build(&[row("t.a", "k*t"), row("t.a", "t*k")], vec![]);
    assert_eq!((lib.len(), bad.len()), (1, 1));
    assert_eq!(bad[0], "t.a: another formula has this id");

    let mut alias = row("t.b", "k*t");
    alias["same_as"] = json!("t.a");
    let (_, bad) = build(&[row("t.a", "k*t"), alias], vec![]);
    assert_eq!(
        bad,
        ["t.b: same_as names t.a, but the expression does not call it"]
    );

    let (_, bad) = build(&[row("t.a", "if(t<1 s, k*t, k*t)+x")], vec![]);
    assert_eq!(bad, ["t.a: unknown name x"]);
    let (_, bad) = build(&[row("t.a", "k*t<1 m")], vec![]);
    assert_eq!(bad, ["t.a: gives a condition, not a number"]);

    let mut wrong = row("t.a", "k*t");
    wrong["examples"] = json!([{"in": {"t": 3}, "out": 6}, {"in": {"t": 1}, "out": 3}]);
    let (lib, bad) = build(&[wrong], vec![]);
    assert_eq!(bad, Vec::<String>::new());
    let off = judge(&lib, &lib.formulas()[0]).faults;
    assert_eq!(off.len(), 1);
    assert_eq!(
        off[0].to_string(),
        "t.a: example 2: computed 2, source says 3"
    );
}

#[test]
fn an_example_that_the_kept_formula_does_not_reach_is_a_named_gap() {
    // The kept formula ends at 10, the calling one at 20.
    let verdict = |examples: Value, alias: bool| {
        let mut v = row("t.b", "t.a(t=t)+0*k*t");
        v["in"]["t"]["max"] = json!(20);
        v["examples"] = examples;
        if alias {
            v["same_as"] = json!("t.a");
        }
        let (lib, bad) = build(&[row("t.a", "k*t"), v], vec![]);
        assert_eq!(bad, Vec::<String>::new());
        let verdict = judge(&lib, lib.find("t.b").unwrap().1);
        let faults: Vec<String> = verdict.faults.iter().map(ToString::to_string).collect();
        (faults, verdict.gaps)
    };
    let gap = |n: usize| format!("example {n} was not run: t.a: t = 15 is outside 0..10");
    let none = Vec::<String>::new;
    let (near, far) = (
        json!({"in": {"t": 3}, "out": 6}),
        json!({"in": {"t": 15}, "out": 30}),
    );
    assert_eq!(verdict(json!([near, far]), true), (none(), vec![gap(2)]));
    // The examples of any other formula were written for the expression that runs.
    let stopped = "t.b: example 2: t.a: t = 15 is outside 0..10".to_string();
    assert_eq!(verdict(json!([near, far]), false), (vec![stopped], none()));
    let fault = |n: usize| format!("t.b: {}", gap(n));
    // Without one example that holds, nothing is proven.
    assert_eq!(verdict(json!([far]), true), (vec![fault(1)], none()));
    let off = json!({"in": {"t": 3}, "out": 7});
    assert_eq!(
        verdict(json!([off, far]), true),
        (
            vec![
                "t.b: example 1: computed 6, source says 7".to_string(),
                fault(2)
            ],
            none()
        )
    );
}

#[test]
fn a_group_needs_members_that_exist() {
    let read = |v: Value| Group::read(&v).map_err(|e| e.to_string());
    let group = |q: &str, members: &[&str]| {
        read(json!({"quantity": q, "members": members, "prefer": members[0], "why": "made up"}))
            .unwrap()
    };
    assert_eq!(
        read(json!({"quantity": "way", "members": ["t.a"], "prefer": "t.b", "why": ""})),
        Err("group way: prefer t.b is not one of the members".into())
    );
    assert_eq!(
        read(json!({"quantity": "way", "members": [], "prefer": "t.b", "why": ""})),
        Err("group way: has no members".into())
    );
    assert_eq!(
        read(json!({"quantity": "way", "members": ["t.a", "t.a"], "prefer": "t.a", "why": ""})),
        Err("group way: names t.a twice".into())
    );
    let e = read(json!({"quantity": "way", "members": ["t.a"], "best": "t.a"})).unwrap_err();
    assert!(
        e.starts_with("group way: the kernel does not know \"best\""),
        "{e}"
    );

    let rows = [row("t.a", "k*t"), row("t.b", "k*t^2"), row("t.c", "k*t")];
    let groups = vec![
        group("a", &["t.a", "t.c"]),
        group("a", &["t.c"]),
        group("b", &["t.x"]),
        group("c", &["t.b"]),
        group("d", &["t.c"]),
    ];
    let (_, bad) = build(&rows, groups);
    assert_eq!(
        bad,
        [
            "group a: another group has this quantity",
            "group b: no formula t.x",
            "group c: its member t.b is refused",
            "group d: t.c is already in group a",
            "t.b: unit is m s, declared m",
        ]
    );
}

#[test]
fn calc_answers_with_all_that_belongs_to_the_value() {
    let u = Units::default();
    let lib = whole(&World::new());
    let ask = |id: &str, given: &[(&str, &str)]| {
        let given = given
            .iter()
            .map(|(k, v)| ((*k).to_string(), Quantity::parse(&u, v).unwrap()))
            .collect();
        lib.calc(&u, id, &given)
    };
    let fail = |id: &str, given: &[(&str, &str)]| ask(id, given).unwrap_err().to_string();
    let id = "metabolism.basal";

    let a = ask(id, &[("M", "10 kg"), ("c", "0.019 W"), ("k", "0.72")]).unwrap();
    assert!((a.value - 14.41).abs() < 0.01, "{}", a.value);
    assert_eq!((a.name.as_str(), a.unit.as_str()), ("B", "W"));
    assert_eq!((a.status, a.same_as, a.group), (Status::Fit, None, None));
    assert_eq!(a.ranges, ["M: 1e-17..inf kg", "c: 0..inf W", "k: 0..1.3"]);
    assert!(a.sources[0].ends_with("(2019)"), "{}", a.sources[0]);
    assert!(!a.valid.is_empty() && !a.title.is_empty());

    let needs = "needs M in kg, c in W, k in 1";
    assert_eq!(
        fail(id, &[("M", "10 kg"), ("c", "0.019 W")]),
        format!("{id}: missing k; {needs}")
    );
    assert_eq!(
        fail(id, &[("M", "10"), ("c", "1 K"), ("k", "0.7"), ("z", "1")]),
        format!("{id}: has no input \"z\"; M needs a unit: kg; c has unit K, needs W; {needs}")
    );
    assert_eq!(
        fail(id, &[("M", "10 kg"), ("c", "0.019 W"), ("k", "2")]),
        format!("{id}: k = 2 is outside 0..1.3")
    );
    assert_eq!(
        fail("xyz.Basal", &[]),
        format!("no formula \"xyz.Basal\"; perhaps {id}")
    );
    // Those with both parts come first, and there are never more than five.
    let e = fail("body.power", &[]);
    assert!(
        e.starts_with("no formula \"body.power\"; perhaps body."),
        "{e}"
    );
    assert_eq!(e.matches(", ").count(), 4, "{e}");
    assert_eq!(fail("qqqqq", &[]), "no formula \"qqqqq\"");

    let other = "atm.vapour_pressure_saturation";
    let (_, f) = lib.find(other).unwrap();
    let group = lib.calc(&u, other, &first_example(f)).unwrap().group;
    assert_eq!(group.unwrap().prefer, "water.saturation_pressure");

    let alias = "fluids.bed_load";
    let (_, f) = lib.find(alias).unwrap();
    let a = lib.calc(&u, alias, &first_example(f)).unwrap();
    assert_eq!(a.same_as.as_deref(), Some("sediment.bedload"));
}
