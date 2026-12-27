//! `we laws run` and `we laws why`: described things in a world of their own (`we_laws::World`), with the shipped laws.
//! It touches no save of the engine.
use crate::commands::Outcome;
use crate::error::{CliError, EXIT_OK, EXIT_USAGE};
use crate::laws::{refuse, shipped, BOOK, LIBRARY, THINGS};
use crate::laws_seen::{distance_m, seen_at};
use serde_json::{json, Map, Value};
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::Arc;
use we_core::math::round_half_even;
use we_laws::book::Law;
use we_laws::run::{Totals, Why, MAX_MS};
use we_laws::thing::Thing;
use we_laws::{Book, Checked, LawsError, World};

/// Units of time and their length in ms. `m` is minutes here; metres have no place in a time.
const TIME_UNITS: [(&str, f64); 7] = [
    ("ms", 1.0),
    ("s", 1e3),
    ("m", 6e4),
    ("min", 6e4),
    ("h", 3.6e6),
    ("d", 8.64e7),
    ("y", 3.1536e10),
];

/// Most names that are suggested for an unknown one.
const SUGGESTIONS: usize = 5;

/// `we laws run FILE --for TIME [--at TIME]... [--seen-from DISTANCE]...`.
///
/// Reads the shipped library, book and things and `file` ([`crate::laws`]); any fault in them is a refusal with the first fault. Places
/// all things that `file` holds, in the order of their names, at instant 0; a file without things is refused. Runs with the
/// ordinary tolerance to each instant of `at` (sorted, doubles once; one after the end of `span` is refused) and to the end. Events, gaps,
/// the outside and the books are those of the end, where the last state stands.
///
/// The answer:
/// `{"ok": true, "wakes": {<thing>: {"laws": [..], "at_once": [..]}}, "nearly": [{"thing", "law", "at", "word", "unit", "meaning"}], "states": [{"at_ms": .., "nodes": {<node>: {<word>: {"value": .., "unit": ..}}},
/// "links": {<link>: the same}}],
/// "events": [{"at_ms", "law", "node", "done"}], "gaps": [{"at_ms", "at", "sort", "text"}], "unbooked": [{"at", "text"}],
/// "outside": [{"name", "value", "unit"}], "books": {"close": true, "off": {"J": "0", "kg": "0"}}}` (`off` in grains; `"parts"` in it holds the parts of kinds not counted in kg that are
/// not 0, if there are any). Places and speeds stand among the words of a node, like all its states. `wakes` names laws of the book only; that a
/// speed changes a place is none. `nearly` lists the laws that lack exactly one word at a place where they find others ([`World::nearly`]). `unbooked`: what moved mass would take along but does not, because one of
/// two nodes lacks a word ([`World::unbooked`]). The value of a word that has none now is null. What a node hears stands among its words as
/// `gets.<carrier>.<felt>`. Books that do not close give `"ok": false` and the exit code of a fault.
///
/// With `seen_from` there is also `seen`: what of all that is sent is felt so far from its sender ([`World::seen`]), at each instant of
/// `states`, by instant, distance (sorted, doubles once) and emitter:
/// `[{"at_ms", "from_m", "carrier", "sender", "law", "sent_at_ms", "sent": {<name>: {"value", "unit"}}, "delay_ms", "arrives_at_ms", "felt": {the same},
/// "faint", "gaps": [text]}]`. `sent_at_ms` and `arrives_at_ms` are null for what lasts, `delay_ms` if it does not come or that cannot be told. A
/// pulse stays in the list until the same law sends the next one there, also while it is still on its way.
pub fn run(
    file: &Path,
    span: &str,
    at: &[String],
    seen_from: &[String],
    laws_dir: Option<&Path>,
) -> Result<Outcome, CliError> {
    let end = time_ms(span)?;
    let mut stops = BTreeSet::new();
    for text in at {
        let ms = time_ms(text)?;
        if ms > end {
            return Err(refuse(format!(
                "--at \"{text}\" is after the end, --for \"{span}\""
            )));
        }
        stops.insert(ms);
    }
    let mut far = Vec::with_capacity(seen_from.len());
    for text in seen_from {
        far.push(distance_m(text)?);
    }
    far.sort_by(f64::total_cmp);
    far.dedup();

    let loaded = load(Some(file), laws_dir)?;
    if loaded.given.is_empty() {
        return Err(refuse(format!(
            "{} holds no thing; `we laws run --help` shows a file with one",
            file.display()
        )));
    }
    let mut world = new_world(&loaded)?;
    for id in &loaded.given {
        if let Some(thing) = loaded.things.get(id) {
            place(&mut world, id, thing)?;
        }
    }
    let wakes: Map<String, Value> = loaded
        .given
        .iter()
        .map(|id| {
            let w = world.wakes(id);
            (id.clone(), json!({"laws": w.laws, "at_once": w.at_once}))
        })
        .collect();

    let mut nearly = Vec::new();
    for id in &loaded.given {
        for n in world.nearly(id) {
            let mut row = lack_json(&loaded.book, &n.word);
            row["thing"] = json!(id);
            row["law"] = json!(n.law);
            row["at"] = json!(n.key);
            nearly.push(row);
        }
    }

    // The end is told once, also if `at` names it.
    stops.remove(&end);
    let mut states = Vec::with_capacity(stops.len() + 1);
    let mut seen = Vec::new();
    for ms in stops {
        let there = stand(&mut world, ms)?;
        states.push(state(&there)?);
        seen.extend(seen_at(&there, &far)?);
    }
    // All that follows is told from where the last state is told: in `world` a step that passes the end still waits, with its gaps
    // and with what it moves.
    let last = stand(&mut world, end)?;
    states.push(state(&last)?);
    seen.extend(seen_at(&last, &far)?);
    let events: Vec<Value> = last
        .events()
        .iter()
        .map(|e| json!({"at_ms": e.at_ms, "law": e.law, "node": e.node, "done": e.done}))
        .collect();
    let gaps: Vec<Value> = last
        .gaps()
        .map(|g| {
            json!({
                "at_ms": g.first_ms,
                "at": g.note.at,
                "sort": g.note.sort,
                "text": g.note.text,
            })
        })
        .collect();
    let unbooked: Vec<Value> = last
        .unbooked()
        .map(|(at, text)| json!({"at": at, "text": text}))
        .collect();
    let outside: Vec<Value> = last
        .account()
        .into_iter()
        .map(|a| json!({"name": a.name, "value": a.amount, "unit": a.unit}))
        .collect();
    let off = last.books().map_err(|e| refuse(e.to_string()))?;
    let close = off.is_zero();
    let mut v = json!({
        "ok": close,
        "wakes": wakes,
        "nearly": nearly,
        "states": states,
        "events": events,
        "gaps": gaps,
        "unbooked": unbooked,
        "outside": outside,
        "books": {"close": close, "off": off_json(&off)},
    });
    if !far.is_empty() {
        v["seen"] = Value::Array(seen);
    }
    Ok(Outcome {
        value: Some(v),
        exit: if close { EXIT_OK } else { EXIT_USAGE },
    })
}

/// `we laws why THING LAW`: places the thing alone and tells for each place where the letters of the law fit whether it acts, whether its
/// condition holds now, and else every word that it lacks, with the unit and meaning of the word as the book has them:
/// `{"ok": true, "thing", "law", "places": [{"at": <key>, "acts": bool, "now": bool, "when": text, "lacks": [{"word", "unit", "meaning"}], "because": text or null,
/// "unbooked": [text]}]}`.
/// Where it acts, `because` tells the gap if its condition cannot be worked out now, or why the law does nothing or only a part of what it says,
/// and `unbooked` what the mass that it moves would take along but does not ([`World::unbooked`]).
/// Where it acts comes first, then where it lacks the fewest words.
/// If the letters fit nowhere, `places` is empty and `"hint"` says what the law needs (a link, a third end, a reaction).
pub fn why(
    thing: &str,
    law: &str,
    file: Option<&Path>,
    laws_dir: Option<&Path>,
) -> Result<Outcome, CliError> {
    let loaded = load(file, laws_dir)?;
    let Some(described) = loaded.things.get(thing) else {
        let near = similar(loaded.things.keys(), thing);
        return Err(refuse(format!("no thing \"{thing}\"{near}")));
    };
    let Some(row) = loaded.book.laws.get(law) else {
        let near = similar(loaded.book.laws.keys(), law);
        return Err(refuse(format!("no law \"{law}\"{near}")));
    };
    let mut world = new_world(&loaded)?;
    place(&mut world, thing, described)?;
    let when = row.when.as_ref().map_or("", |e| e.text.as_str());
    let places: Vec<Value> = world
        .why(thing, law)
        .map_err(|e| refuse(e.to_string()))?
        .into_iter()
        .map(|w| place_json(&loaded.book, when, w))
        .collect();
    let nowhere = places.is_empty();
    let mut v = json!({"ok": true, "thing": thing, "law": law, "places": places});
    if nowhere {
        v["hint"] = json!(hint(row, thing));
    }
    Ok(Outcome::value(v))
}

/// "2h", "30m", "1.5 h", "250ms" as whole ms, rounded half to even. Units: ms, s, m, min, h, d (86400 s), y (365 days). Refused: no
/// unit, below 0, not finite, beyond [`we_laws::run::MAX_MS`].
pub fn time_ms(text: &str) -> Result<i64, CliError> {
    let (value, unit) = number_and_unit(text);
    let length = TIME_UNITS.iter().find(|(name, _)| *name == unit);
    let (Some((_, length)), Some(value)) = (length, value) else {
        return Err(refuse(format!(
            "\"{text}\" is not a time; write a number and ms, s, m (or min), h, d or y, such as 90s or 1.5h"
        )));
    };
    if value < 0.0 {
        return Err(refuse(format!("the time \"{text}\" is below 0")));
    }
    let ms = round_half_even(value * length);
    // As f64 the limit is a hair above itself, so it is refused too.
    if ms >= MAX_MS as f64 {
        return Err(refuse(format!(
            "the time \"{text}\" is too long; the most is about 73 million years"
        )));
    }
    Ok(ms as i64)
}

/// The number, if it is one and finite, and the letters after it.
pub(crate) fn number_and_unit(text: &str) -> (Option<f64>, &str) {
    let t = text.trim();
    let number = t.trim_end_matches(char::is_alphabetic);
    let unit = t.strip_prefix(number).unwrap_or("");
    let value = number.trim().parse::<f64>().ok();
    (value.filter(|x| x.is_finite()), unit)
}

/// The accepted book and all things, shipped and given.
struct Loaded {
    book: Arc<Book>,
    things: BTreeMap<String, Thing>,
    /// The names of the things that stand in the given file.
    given: BTreeSet<String>,
}

/// Reads the shipped files and `file`. Any fault is a refusal.
fn load(file: Option<&Path>, dir: Option<&Path>) -> Result<Loaded, CliError> {
    let mut sources = shipped(dir, &[LIBRARY, BOOK, THINGS])?;
    let mut name = None;
    if let Some(path) = file {
        let label = path.display().to_string();
        let text = std::fs::read_to_string(path)
            .map_err(|e| refuse(format!("{label} cannot be read: {e}")))?;
        sources
            .add(&label, &text)
            .map_err(|e| refuse(format!("{label} is refused: {e}")))?;
        name = Some(label);
    }
    let name = name.as_deref();
    let checked = we_laws::check(&sources, true);
    if let Some(fault) = first_fault(&checked, name) {
        let more = name.map_or(String::new(), |f| {
            format!("; `we laws check {f}` lists every fault")
        });
        return Err(refuse(format!("{fault}{more}")));
    }
    let Some(book) = checked.book else {
        return Err(refuse("the book is not accepted"));
    };
    // A row that the file repeats counts as its own: the last file with a row names it.
    let given = checked
        .rows
        .iter()
        .filter(|r| r.sort == "thing" && Some(r.file.as_str()) == name)
        .map(|r| r.id.clone())
        .collect();
    Ok(Loaded {
        book: Arc::new(book),
        things: checked.things,
        given,
    })
}

/// The fault to tell: one of the given file before one of the shipped files. While the book has a fault, things only say that they
/// cannot be checked, so they come last.
fn first_fault<'a>(checked: &'a Checked, file: Option<&str>) -> Option<&'a LawsError> {
    let blocked = checked.book.is_none();
    checked
        .rows
        .iter()
        .filter(|r| !r.faults.is_empty())
        .min_by_key(|r| (blocked && r.sort == "thing", Some(r.file.as_str()) != file))
        .and_then(|r| r.faults.first())
}

fn new_world(loaded: &Loaded) -> Result<World, CliError> {
    World::new(Arc::clone(&loaded.book), World::TOLERANCE).map_err(|e| refuse(e.to_string()))
}

fn place(world: &mut World, id: &str, thing: &Thing) -> Result<(), CliError> {
    world
        .place(id, thing)
        .map_err(|e| refuse(format!("{id} cannot be placed: {e}")))
}

/// Runs to `ms` and gives a copy whose nodes all stand at this instant, so that no question steps again. The world itself keeps its
/// longer steps, so a stop changes nothing that comes after it.
fn stand(world: &mut World, ms: i64) -> Result<World, CliError> {
    world
        .run_to(ms)
        .map_err(|e| refuse(format!("the run stopped at {} ms: {e}", world.now_ms())))?;
    world.look(ms).map_err(|e| refuse(e.to_string()))
}

/// Every word of every node and link, at the instant at which the world stands.
fn state(world: &World) -> Result<Value, CliError> {
    let places = world.places();
    Ok(json!({
        "at_ms": world.now_ms(),
        "nodes": words_of(world, places.nodes.keys())?,
        "links": words_of(world, places.links.keys())?,
    }))
}

fn words_of<'a>(world: &World, names: impl Iterator<Item = &'a String>) -> Result<Value, CliError> {
    let book = world.book();
    let mut all = Map::new();
    for name in names {
        let mut words = Map::new();
        for word in world.words(name).map_err(|e| refuse(e.to_string()))? {
            let now = world.get(name, &word).map_err(|e| refuse(e.to_string()))?;
            let told = match now {
                Some(q) => json!({"value": q.value, "unit": book.units.show(&q.dim)}),
                None => json!({"value": null, "unit": about(book, &word).unit}),
            };
            words.insert(word, told);
        }
        all.insert(name.clone(), Value::Object(words));
    }
    Ok(Value::Object(all))
}

fn off_json(off: &Totals) -> Value {
    let mut v = json!({"J": off.joules.to_string(), "kg": off.kg.to_string()});
    let parts: Map<String, Value> = off
        .parts
        .iter()
        .filter(|(_, g)| !g.is_zero())
        .map(|(name, g)| (name.clone(), json!(g.to_string())))
        .collect();
    if !parts.is_empty() {
        v["parts"] = Value::Object(parts);
    }
    v
}

fn place_json(book: &Book, when: &str, place: Why) -> Value {
    match place {
        Why::Acts {
            key,
            now,
            because,
            unbooked,
            ..
        } => json!({
            "at": key,
            "acts": true,
            "now": now,
            "when": when,
            "lacks": [],
            "because": because,
            "unbooked": unbooked,
        }),
        Why::Sleeps {
            key,
            lacks,
            because,
        } => {
            let lacks: Vec<Value> = lacks.iter().map(|word| lack_json(book, word)).collect();
            json!({
                "at": key,
                "acts": false,
                "now": false,
                "when": when,
                "lacks": lacks,
                "because": because,
                "unbooked": [],
            })
        }
    }
}

/// A word as it stands in a law: a letter, a dot and a name; or the name of a kind that a reaction uses up.
fn lack_json(book: &Book, word: &str) -> Value {
    let a = about(book, word.split_once('.').map_or(word, |(_, name)| name));
    json!({"word": word, "unit": a.unit, "meaning": a.meaning})
}

/// What the book says about a name. Nothing is known about a reference, for example; then both are None.
#[derive(Default)]
struct About {
    unit: Option<String>,
    meaning: Option<String>,
}

fn about(book: &Book, name: &str) -> About {
    let all = |unit: String, meaning: String| About {
        unit: Some(unit),
        meaning: Some(meaning),
    };
    if let Some(w) = book.settings.words.get(name) {
        return all(book.units.show(&w.dim), w.meaning.clone());
    }
    let counted = name.strip_prefix("kg.").or_else(|| name.strip_prefix("n."));
    let kind = counted.unwrap_or(name);
    if let Some(k) = book.kinds.get(kind) {
        return all(book.units.show(&k.dim), format!("how much {kind} is there"));
    }
    let arrived = name.strip_prefix("gets.").and_then(|x| x.split_once('.'));
    let arrived =
        arrived.and_then(|(id, felt)| Some((id, felt, book.carriers.get(id)?.felt(felt)?)));
    if let Some((id, felt, dim)) = arrived {
        return all(
            book.units.show(dim),
            format!("{felt} of what arrives of {id}"),
        );
    }
    match name {
        "T" => all(
            "K".into(),
            "temperature; only what holds heat has one".into(),
        ),
        "far" => all(
            "m".into(),
            "distance; both ends need their place (x, y, z)".into(),
        ),
        _ => About::default(),
    }
}

/// Why the letters of a law fit nowhere at a thing.
fn hint(law: &Law, thing: &str) -> String {
    let needs = if law.on.contains_key("c") {
        "a link with a third end (a, b and c)"
    } else if law.on.contains_key("b") {
        "a link between two nodes (a and b)"
    } else {
        "a node that is not outside"
    };
    let reaction = if law.reacts {
        ", and a reaction of the book that names it under \"by\""
    } else {
        ""
    };
    format!(
        "{} needs {needs}{reaction}; {thing} has no such place",
        law.id
    )
}

/// `; perhaps x, y`: names that contain a part of the asked one, those with the most parts first; else nothing.
fn similar<'a>(names: impl Iterator<Item = &'a String>, asked: &str) -> String {
    let asked = asked.to_lowercase();
    let parts: Vec<&str> = asked
        .split(|c: char| !c.is_alphanumeric())
        .filter(|p| p.chars().count() > 2)
        .collect();
    let mut hits: Vec<(Reverse<usize>, &str)> = names
        .map(|name| {
            let low = name.to_lowercase();
            let n = parts.iter().filter(|p| low.contains(**p)).count();
            (Reverse(n), name.as_str())
        })
        .filter(|(n, _)| n.0 > 0)
        .collect();
    hits.sort();
    let hits: Vec<&str> = hits.into_iter().take(SUGGESTIONS).map(|(_, n)| n).collect();
    if hits.is_empty() {
        String::new()
    } else {
        format!("; perhaps {}", hits.join(", "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_time_is_a_number_and_a_unit() {
        for (text, want) in [
            ("250ms", 250),
            ("90s", 90_000),
            ("30m", 1_800_000),
            ("30 min", 1_800_000),
            ("2h", 7_200_000),
            (" 1.5 h ", 5_400_000),
            ("1d", 86_400_000),
            ("1y", 31_536_000_000),
            ("1e3s", 1_000_000),
            ("0s", 0),
            // Half a ms goes to the even side.
            ("0.5ms", 0),
            ("1.5ms", 2),
            ("2.5ms", 2),
            ("1.001 s", 1001),
        ] {
            assert_eq!(time_ms(text), Ok(want), "{text}");
        }
    }

    #[test]
    fn what_is_no_time_is_refused() {
        for (text, reason) in [
            ("", "is not a time"),
            ("5", "is not a time"),
            ("h", "is not a time"),
            ("2H", "is not a time"),
            ("2 hours", "is not a time"),
            ("2h 30m", "is not a time"),
            ("nan s", "is not a time"),
            ("inf s", "is not a time"),
            ("1e999 s", "is not a time"),
            ("-1s", "is below 0"),
            ("1e9y", "is too long"),
            ("1e308y", "is too long"),
            ("2305843009213693951ms", "is too long"),
        ] {
            let e = time_ms(text).unwrap_err();
            assert_eq!(e.code, "laws");
            assert!(e.detail.contains(reason), "{text}: {}", e.detail);
        }
        assert!(time_ms("73000000y").is_ok());
    }

    #[test]
    fn a_lacking_word_is_told_as_the_book_explains_it() {
        let loaded = load(None, None).unwrap();
        assert!(loaded.given.is_empty());
        for (word, unit, meaning) in [
            ("a.lid", json!("m^2"), json!("surface that sends heat rays")),
            ("l.view", json!("1"), json!("share of the view")),
            ("water", json!("kg"), json!("how much water is there")),
            ("a.kg.water", json!("kg"), json!("how much water is there")),
            (
                "a.T",
                json!("K"),
                json!("temperature; only what holds heat has one"),
            ),
            (
                "a.gets.radiant_heat.flux",
                json!("kg s^-3"),
                json!("flux of what arrives of radiant_heat"),
            ),
            ("a.gets.radiant_heat.smell", Value::Null, Value::Null),
            ("a.owner", Value::Null, Value::Null),
        ] {
            let want = json!({"word": word, "unit": unit, "meaning": meaning});
            assert_eq!(lack_json(&loaded.book, word), want);
        }
    }

    /// The steps of a constant rate grow, each to 8 times the one before: from 599 s on one step passes the end of the run, and in it
    /// the condition loses its value.
    #[test]
    fn a_gap_in_the_step_that_passes_the_end_is_told() {
        let given = json!({
            "book": {
                "words": {"sunk": ["1", "a number that falls"], "mark": ["1", "1: it was set"]},
                "laws": [
                    {"id": "sinks", "on": ["a"], "status": "decided",
                     "do": [{"state": "a.sunk", "by": "-0.001 s^-1"}]},
                    {"id": "marks", "on": ["a"], "event": true, "status": "decided",
                     "when": "sqrt(a.sunk)>2", "do": [{"state": "a.mark", "by": "1"}]}
                ]
            },
            "things": {"lone": {"nodes": {"body": {
                "stuff": {"iron": "1 kg"}, "T": "300 K", "state": {"sunk": "3", "mark": "0"}
            }}}}
        });
        let file =
            std::env::temp_dir().join(format!("we-laws-run-end-{}.json", std::process::id()));
        std::fs::write(&file, given.to_string()).unwrap();
        let told = |at: &[String]| run(&file, "1h", at, &[], None).unwrap();
        let plain = told(&[]);
        let looked = told(&["1h".to_string(), "10m".to_string(), "1m".to_string()]);
        std::fs::remove_file(&file).unwrap();

        assert_eq!(plain.exit, EXIT_OK);
        let (plain, looked) = (plain.value.unwrap(), looked.value.unwrap());
        let sunk = &plain["states"][0]["nodes"]["lone.body"]["sunk"]["value"];
        assert!((sunk.as_f64().unwrap() + 0.6).abs() < 1e-6, "{plain}");
        // It falls below 0 after 3000 s. A gap has the instant at which its step began.
        let gaps = plain["gaps"].as_array().unwrap();
        assert_eq!(gaps.len(), 1, "{plain}");
        assert_eq!(gaps[0]["at"], "marks@lone.body");
        assert_eq!(gaps[0]["sort"], "math");
        assert_eq!(gaps[0]["text"], "cannot be computed: sqrt");
        let since = gaps[0]["at_ms"].as_i64().unwrap();
        assert!((1..=3_000_000).contains(&since), "{since}");

        // Stops, also one at the end, change nothing of what is told at the end.
        let at: Vec<&Value> = looked["states"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| &s["at_ms"])
            .collect();
        assert_eq!(at, [60_000, 600_000, 3_600_000]);
        assert_eq!(looked["states"][2], plain["states"][0]);
        for part in ["events", "gaps", "outside", "books"] {
            assert_eq!(looked[part], plain[part], "{part}");
        }
    }

    #[test]
    fn a_run_that_stops_says_when_and_why() {
        let given = json!({
            "book": {"laws": [
                {"id": "floods", "on": ["a"], "outside": "for the test", "status": "decided",
                 "path": "work", "do": [{"energy": "1e37 W", "from": "w", "to": "a.held"}]}
            ]},
            "things": {"lone": {"nodes": {"body": {
                "stuff": {"iron": "1 kg"}, "T": "300 K", "energy": {"held": "0 J"}
            }}}}
        });
        let file =
            std::env::temp_dir().join(format!("we-laws-run-stops-{}.json", std::process::id()));
        std::fs::write(&file, given.to_string()).unwrap();
        let told = run(&file, "20s", &[], &[], None);
        std::fs::remove_file(&file).unwrap();
        let Err(e) = told else {
            panic!("more than 2^127 J in one store");
        };
        assert_eq!((e.exit, e.code), (EXIT_USAGE, "laws"));
        // 2^127 J are there after 17014.1 ms.
        for part in [
            "the run stopped at 17014 ms: ",
            "is more than the ledger can hold",
        ] {
            assert!(e.detail.contains(part), "{}", e.detail);
        }
    }

    #[test]
    fn a_condition_that_cannot_be_worked_out_says_so() {
        let given = json!({
            "book": {
                "words": {"sunk": ["1", "a number"], "mark": ["1", "1: it was set"]},
                "laws": [{"id": "marks", "on": ["a"], "event": true, "status": "decided",
                    "when": "sqrt(a.sunk)>2", "do": [{"state": "a.mark", "by": "1"}]}]
            },
            "things": {"lone": {"nodes": {"body": {
                "stuff": {"iron": "1 kg"}, "T": "300 K", "state": {"sunk": "-1", "mark": "0"}
            }}}}
        });
        let file =
            std::env::temp_dir().join(format!("we-laws-why-gap-{}.json", std::process::id()));
        std::fs::write(&file, given.to_string()).unwrap();
        let told = why("lone", "marks", Some(&file), None);
        std::fs::remove_file(&file).unwrap();
        let v = told.unwrap().value.unwrap();
        let place = &v["places"][0];
        assert_eq!(
            (&place["acts"], &place["now"], &place["because"]),
            (
                &json!(true),
                &json!(false),
                &json!("cannot be computed: sqrt")
            )
        );
    }

    #[test]
    fn books_that_are_off_name_every_part() {
        let mut off = Totals::default();
        assert_eq!(off_json(&off), json!({"J": "0", "kg": "0"}));
        off.kg = "-3".parse().unwrap();
        off.parts.insert("gold".into(), "7".parse().unwrap());
        off.parts.insert("silver".into(), "0".parse().unwrap());
        assert_eq!(
            off_json(&off),
            json!({"J": "0", "kg": "-3", "parts": {"gold": "7"}})
        );
    }
}
