//! A world as text (`save` of kernel.py), and the form of that text. [`super::open`] reads it.
//!
//! JSON with sorted keys, so equal worlds give equal bytes. It holds everything a step reads: the instant, the tolerance, nodes
//! with their clocks and paces, links, references, every number of a thing, every store with its name, sort, scale, limits and
//! grains, the booked amounts, what each event remembers (by key), the sum of what was placed, the gaps told so far, and the hash of the
//! book. Only the look-ahead and the list of events are left out. f64 stand as the 16 hex digits of their bits, grains as decimal text.
//!
//! Every word is saved with its unit; if the book now gives it another one, the save is refused. The same for the unit of a kind,
//! and for its kg, its shares, h and c_p: with another number there would be mass or warmth from nowhere. The same for the motions of the
//! book whose speed some node has: a place and a speed are saved as states, and their energy hangs on which inertia belongs to them.
//!
//! A hosted world has one key more, `host`: its rooms with their told T, stuff and words, and the room of each outside node ([`super::host`]). These stores stand only
//! there and not under `stores`.
//!
//! Signals are saved whole, with the names and units of what each carrier sends, makes felt and reads (`save_signals`).
use super::books::kind_of;
use super::grains::Grains;
use super::host::{self, Telling};
use super::place::{Node, Pace, Places};
use super::save_signals;
use super::step::Memory;
use super::store::{Owner, Sort};
use super::world::World;
use crate::book::settings::Motion;
use crate::book::{Book, Kind};
use crate::error::{LawsError, Result};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use we_core::canon::to_canon_string;

pub use super::open::load;

/// The number of the form; another one is refused. 2: with `motions`. 3: with `signals`, `carriers` and what each node `gets`. 4: the signals also say
/// what was told before this instant.
pub const FORMAT: u32 = 4;

/// Beside these a hosted world has [`host::HOST`].
pub(super) const KEYS: [&str; 18] = [
    "format", "book", "laws", "now_ms", "tol", "kinds", "words", "fields", "motions", "carriers",
    "nodes", "links", "stores", "signals", "memory", "placed", "gaps", "about",
];
/// What the text is, for whoever opens the file.
pub(super) const ABOUT: &str = "a world of we-laws";
pub(super) const KIND_KEYS: [&str; 5] = ["unit", "kg", "h", "c_p", "of"];
pub(super) const MOTION_KEYS: [&str; 2] = ["speed", "inertia"];
pub(super) const NODE_KEYS: [&str; 12] = [
    "outside",
    "stuff",
    "energy",
    "state",
    "par",
    "gets",
    "refs",
    "born_ms",
    "age_s",
    "mass0",
    "capacity0",
    "pace",
];
pub(super) const PACE_KEYS: [&str; 4] = ["at_ms", "step_ms", "day", "steps"];
pub(super) const LINK_KEYS: [&str; 6] = ["a", "b", "c", "par", "state", "born_ms"];
pub(super) const STORE_KEYS: [&str; 7] = ["sort", "scale", "lo", "hi", "value", "grains", "booked"];
pub(super) const TOTAL_KEYS: [&str; 3] = ["joules", "kg", "parts"];
pub(super) const GAP_KEYS: [&str; 4] = ["at", "sort", "text", "first_ms"];

pub fn save(world: &World) -> Result<String> {
    let book = &*world.book;
    let mut kinds: BTreeSet<&str> = BTreeSet::new();
    let mut words: BTreeSet<&str> = BTreeSet::new();
    let mut fields: BTreeSet<&str> = BTreeSet::new();

    let mut carriers = save_signals::named(&world.signals);

    let mut nodes = Map::new();
    for (name, n) in &world.places.nodes {
        carriers.extend(n.gets.keys().map(String::as_str));
        kinds.extend(n.stuff.keys().map(String::as_str));
        words.extend(n.par.keys().chain(n.state.keys()).map(String::as_str));
        for e in n.energy.keys() {
            match book.settings.fields.contains(e) {
                true => fields.insert(e),
                false => words.insert(e),
            };
        }
        let pace = world.places.paces.get(name);
        let pace = pace.ok_or_else(|| LawsError::why("stands nowhere in time").at(name))?;
        nodes.insert(name.clone(), node_json(n, pace));
    }
    let mut links = Map::new();
    for (name, l) in &world.places.links {
        words.extend(l.par.keys().chain(l.state.keys()).map(String::as_str));
        let row = json!({
            "a": l.a, "b": l.b, "c": l.c, "par": numbers(&l.par),
            "state": names(&l.state), "born_ms": l.born_ms,
        });
        links.insert(name.clone(), row);
    }

    for (what, _, _) in host::all_told(&world.stores) {
        match what {
            Telling::T => {}
            Telling::Kind(kind) => {
                kinds.insert(kind);
            }
            Telling::Word(word) => {
                words.insert(word);
            }
        }
    }

    let mut stores = Map::new();
    for (slot, row) in world.stores.by_name() {
        // It stands under "host".
        if row.owner == Owner::Room {
            continue;
        }
        if row.owner == Owner::Account && row.sort != Sort::Energy {
            let kind = kind_of(book, &row.name)
                .ok_or_else(|| LawsError::why("holds an unknown kind").at(&row.name))?;
            kinds.insert(&kind.id);
        }
        let levels = &world.stores.levels;
        let place = usize::try_from(slot.0).ok();
        let grains = place.and_then(|i| levels.grains.get(i));
        let grains = grains.filter(|_| row.sort != Sort::State);
        let booked = levels.booked.get(&slot).filter(|g| !g.is_zero());
        let row_json = json!({
            "sort": sort_name(row.sort),
            "scale": hex(row.scale),
            "lo": row.lo.map(hex),
            "hi": row.hi.map(hex),
            "value": hex(world.stores.value(slot)),
            "grains": grains.map(Grains::to_string),
            "booked": booked.map(Grains::to_string),
        });
        stores.insert(row.name.clone(), row_json);
    }

    let mut of_kinds = Map::new();
    for id in kinds {
        let k = book
            .kinds
            .get(id)
            .ok_or_else(|| LawsError::why(format!("there is no kind {id} in the book")))?;
        of_kinds.insert(id.to_string(), kind_json(book, k));
    }
    let mut of_words = Map::new();
    for w in words {
        let unit = book.units.show(&book.settings.word(w)?.dim);
        of_words.insert(w.to_string(), Value::String(unit));
    }

    let of_carriers = save_signals::carriers_json(book, &carriers)?;
    let signals = save_signals::to_json(book, &world.signals)?;

    let mut moving = Map::new();
    for (place, m) in motions(book, &world.places) {
        let row = json!({"speed": m.speed, "inertia": m.inertia});
        moving.insert(place.to_string(), row);
    }

    let mut memory = Map::new();
    for (key, number, _) in world.binding.laws.numbered() {
        let m = world.memory.get(number);
        let m = m.ok_or_else(|| LawsError::why("nothing says what it remembers").at(key))?;
        if *m != Memory::default() {
            let row = json!({"spent": m.spent, "fired_ms": m.fired_ms});
            memory.insert(key.to_string(), row);
        }
    }
    let gaps: Vec<Value> = world
        .gaps
        .values()
        .map(|g| {
            json!({
                "at": g.note.at, "sort": g.note.sort, "text": g.note.text, "first_ms": g.first_ms,
            })
        })
        .collect();
    let parts = world.placed.parts.iter();
    let parts: BTreeMap<&String, String> = parts.map(|(k, g)| (k, g.to_string())).collect();

    let mut all = json!({
        "about": ABOUT,
        "format": FORMAT,
        "book": book.hash.hex(),
        "laws": book.laws.keys().collect::<Vec<_>>(),
        "now_ms": world.now_ms,
        "tol": hex(world.tol),
        "kinds": of_kinds,
        "words": of_words,
        "fields": fields,
        "motions": moving,
        "carriers": of_carriers,
        "nodes": nodes,
        "links": links,
        "stores": stores,
        "signals": signals,
        "memory": memory,
        "placed": {
            "joules": world.placed.joules.to_string(),
            "kg": world.placed.kg.to_string(),
            "parts": parts,
        },
        "gaps": gaps,
    });
    if world.hosted {
        all[host::HOST] = host::to_json(world);
    }
    to_canon_string(&all).map_err(|e| LawsError::why(format!("the world cannot be saved: {e}")))
}

/// The motions of the book whose speed is a state of some node, by place. An outside node counts too: it stands still only as long as this is
/// a speed.
pub(super) fn motions<'a>(book: &'a Book, places: &Places) -> BTreeMap<&'a str, &'a Motion> {
    let has = |speed: &str| places.nodes.values().any(|n| n.state.contains_key(speed));
    let all = book.settings.motions.iter();
    let there = all.filter(|(_, m)| has(&m.speed));
    there.map(|(place, m)| (place.as_str(), m)).collect()
}

fn node_json(n: &Node, pace: &Pace) -> Value {
    json!({
        "outside": n.outside,
        "stuff": names(&n.stuff),
        "energy": names(&n.energy),
        "state": names(&n.state),
        "par": numbers(&n.par),
        "gets": names(&n.gets),
        "refs": n.refs,
        "born_ms": n.born_ms,
        "age_s": hex(n.age_s),
        "mass0": hex(n.mass0),
        "capacity0": hex(n.capacity0),
        "pace": {
            "at_ms": pace.at_ms, "step_ms": pace.step_ms, "day": pace.day, "steps": pace.steps,
        },
    })
}

fn kind_json(book: &Book, k: &Kind) -> Value {
    json!({
        "unit": book.units.show(&k.dim),
        "kg": hex(k.kg),
        "h": hex(k.h),
        "c_p": hex(k.c_p),
        "of": numbers(&k.of),
    })
}

pub(super) fn sort_name(s: Sort) -> &'static str {
    match s {
        Sort::Kind(_) => "kind",
        Sort::Energy => "energy",
        Sort::State => "state",
    }
}

fn names<T>(m: &BTreeMap<String, T>) -> Vec<&String> {
    m.keys().collect()
}

fn numbers(m: &BTreeMap<String, f64>) -> Value {
    let all = m.iter().map(|(k, x)| (k.clone(), Value::String(hex(*x))));
    Value::Object(all.collect())
}

pub(super) fn hex(x: f64) -> String {
    format!("{:016x}", x.to_bits())
}
