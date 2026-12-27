//! How long the running world takes: three things made of the shipped data, each placed alone and run at the ordinary tolerance.
//! Wall-clock time is used only to print these numbers; the library reads no clock.
//!
//! Run it with optimised code, on mains power and with nothing else at work:
//!
//!     cargo run --release -p we-laws --example speed
//!
//! Section 12 of design.md ("Speed") has estimates for the first two rows; the figures printed here belong next to them.
//!
//! * the shipped dam, 24 hours;
//! * the shipped stone from space, 60 seconds. It sends light and a blast, and signals are not in this build yet. So energy that is sent is
//!   moved to the account of its carrier instead, as `tests/common/case.rs` does;
//! * the dam with 160 parts of a river below it, 2 hours: 163 nodes in one island.
//!
//! Printed for each: the time to place it (all laws are bound then), the time of the run, the finished steps and the laws worked out in
//! them ([`World::work`]), and the time of the run for each of both. This time holds everything: solving, posting and the search for conditions too.
//! The steps and calls of the prototype stand beside them. Each thing is run several times, and the shortest times count.
use serde_json::{json, Map, Value};
use std::error::Error;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};
use we_laws::run::Ms;
use we_laws::thing::Thing;
use we_laws::{check, Book, Sources, World};

const ROUNDS: u32 = 5;
const SECOND: Ms = 1000;
const HOUR: Ms = 3600 * SECOND;
/// Parts of the long river.
const PARTS: u32 = 160;
const LONG_RIVER: &str = "long_river";

/// A thing, how long it runs, and the steps and law calls of the prototype.
const RUNS: [(&str, Ms, (u64, u64)); 3] = [
    ("dam", 24 * HOUR, (1550, 46_636)),
    ("stone", 60 * SECOND, (231, 4195)),
    (LONG_RIVER, 2 * HOUR, (758, 18_765)),
];

fn main() -> Result<(), Box<dyn Error>> {
    if cfg!(debug_assertions) {
        println!("This is not the optimised build; its times say nothing. Use --release.");
    }
    let laws = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../laws");
    let read = |name: &str| {
        let path = laws.join(name);
        std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))
    };
    let mut book: Value = serde_json::from_str(&read("book.json")?)?;
    sends_as_moves(&mut book);
    let things = read("things.json")?;
    let shipped: Value = serde_json::from_str(&things)?;
    let dam = shipped.get("dam").ok_or("things.json has no dam")?;
    let river = long_river(dam).ok_or("the dam of things.json has another form")?;

    let mut sources = Sources::default();
    sources.add("library.json", &read("library.json")?)?;
    sources.add("book.json", &book.to_string())?;
    sources.add("things.json", &things)?;
    sources.add("the long river", &json!({ LONG_RIVER: river }).to_string())?;
    let checked = check(&sources, false);
    if let Some(fault) = checked.first_fault() {
        return Err(fault.clone().into());
    }
    let book = Arc::new(checked.book.ok_or("the book is not accepted")?);

    println!(
        "{:<12}{:>10}{:>10}{:>8}{:>9}{:>12}{:>12}   prototype: steps, calls",
        "thing", "place ms", "run ms", "steps", "calls", "ns a call", "us a step"
    );
    for (id, until, (steps, calls)) in RUNS {
        let thing = checked.things.get(id);
        let thing = thing.ok_or_else(|| format!("there is no thing {id}"))?;
        let found = shortest(&book, id, thing, until)?;
        let run = found.run.as_secs_f64();
        println!(
            "{id:<12}{:>10.3}{:>10.3}{:>8}{:>9}{:>12.0}{:>12.1}   {steps}, {calls}",
            found.place.as_secs_f64() * 1e3,
            run * 1e3,
            found.steps,
            found.calls,
            run * 1e9 / found.calls as f64,
            run * 1e6 / found.steps as f64,
        );
    }
    Ok(())
}

struct Found {
    place: Duration,
    run: Duration,
    steps: u64,
    calls: u64,
}

/// Runs a thing [`ROUNDS`] times. The work must be the same each time; of the times the shortest are kept.
fn shortest(book: &Arc<Book>, id: &str, thing: &Thing, until: Ms) -> Result<Found, Box<dyn Error>> {
    let mut best = once(book, id, thing, until)?;
    for _ in 1..ROUNDS {
        let next = once(book, id, thing, until)?;
        if (next.steps, next.calls) != (best.steps, best.calls) {
            return Err(format!("{id}: two equal runs took different steps").into());
        }
        best.place = best.place.min(next.place);
        best.run = best.run.min(next.run);
    }
    Ok(best)
}

fn once(book: &Arc<Book>, id: &str, thing: &Thing, until: Ms) -> Result<Found, Box<dyn Error>> {
    let mut world = World::new(Arc::clone(book), World::TOLERANCE)?;
    let began = Instant::now();
    world.place(id, thing)?;
    let place = began.elapsed();
    let began = Instant::now();
    world.run_to(until)?;
    let run = began.elapsed();
    // The time of a wrong run says nothing.
    if !world.books()?.is_zero() {
        return Err(format!("{id}: the books do not close").into());
    }
    if let Some(gap) = world.gaps().next() {
        return Err(format!("{id}: a gap at {}: {}", gap.note.at, gap.note.text).into());
    }
    let (steps, calls) = world.work();
    Ok(Found {
        place,
        run,
        steps,
        calls,
    })
}

/// Energy that is sent goes to the account of the carrier; what is sent without energy is left out.
fn sends_as_moves(book: &mut Value) {
    let laws = book.get_mut("laws").and_then(Value::as_array_mut);
    for law in laws.into_iter().flatten() {
        if let Some(acts) = law.get_mut("do").and_then(Value::as_array_mut) {
            let all = std::mem::take(acts);
            *acts = all.into_iter().filter_map(moved).collect();
        }
    }
}

fn moved(act: Value) -> Option<Value> {
    let Some(carrier) = act.get("send") else {
        return Some(act);
    };
    let energy = act.get("energy")?;
    let from = act.get("from").cloned().unwrap_or_else(|| json!("a"));
    Some(json!({"energy": energy, "from": from, "to": carrier}))
}

/// The dam with [`PARTS`] parts of a river like its first one, from 18 m down to 10 m, and then the sea. None: the dam has not the parts that
/// this needs.
fn long_river(dam: &Value) -> Option<Value> {
    let nodes = dam.get("nodes")?;
    let links = dam.get("links")?.as_array()?;
    let (breach, bed) = (links.first()?, links.get(1)?.get("par")?);
    let first = nodes.get("r1")?;
    let mut all = Map::new();
    for name in ["lake", "dam", "sea"] {
        all.insert(name.to_string(), nodes.get(name)?.clone());
    }
    let mut ways = vec![breach.clone()];
    for i in 1..=PARTS {
        let z = 18.0 - 8.0 * f64::from(i - 1) / f64::from(PARTS - 1);
        let mut part = first.clone();
        *part.pointer_mut("/par/z")? = json!(format!("{z:.4} m"));
        let name = format!("r{i}");
        let next = if i < PARTS {
            format!("r{}", i + 1)
        } else {
            "sea".to_string()
        };
        ways.push(json!({"a": name, "b": next, "par": bed}));
        all.insert(name, part);
    }
    Some(json!({"nodes": all, "links": ways}))
}
