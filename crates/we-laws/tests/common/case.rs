//! A case of the prototype: its file, what is changed so that this build can read it, one run, and the comparison.
//!
//! The files in `data/run` are copies of what the prototype kernel.py wrote; nobody edits them. Two things in them do not fit
//! this build and are changed here, for every case alike: words without a unit ([`words_of_the_case`]) and limits without a unit
//! ([`limits_with_units`]).
//!
//! One file there is ours: `accounts.json`. It has the accounts of the outside at the end of each run and says itself how they were made. For
//! some cases it has more: `given` with what the file of the case lacks for this build ([`give`]), `by_hand` as in the files of the cases, `instead` with what takes the place of numbers and lines that the prototype
//! gets wrong, `unpaid` with the laws of which this build says so and the prototype says nothing, and `bands` with the distance that is allowed for a number that a small change of the step moves far in the prototype too. Each
//! says why.
//!
//! Three keys in the files of the cases say what is not compared:
//!
//! * `prototype_is_wrong` at a line of `by_hand` with an `event`: the instants of the events of that law, which are compared with the line
//!   alone. Their number still counts, and all else;
//! * `only`: all but the gaps;
//! * `unsteady`: see [`Case::may_be_switched`].
use super::Plan;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::Arc;
use we_core::math;
use we_laws::expr::{run as worked_out, NoEnv};
use we_laws::run::signal::wave::NEAREST_M;
use we_laws::run::signal::Wave;
use we_laws::run::{save, Event, Ms, Seen, Why};
use we_laws::thing::Thing;
use we_laws::{check, Book, LawsError, Quantity, Sources, World};

/// The tolerance of the runs that the prototype calls tight.
const TIGHT: f64 = 0.001;

/// Words that a law reads and no thing gives, so that no value tells the unit: the law sleeps, or the word stands on some links only.
const WORDS_WITHOUT_A_VALUE: [(&str, &str); 2] = [("damp", "1"), ("tap", "kg s^-1")];

/// The directory of the cases.
pub fn dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/data/run")
}

/// A file of [`dir`], without its ending. A case has with it what accounts.json says that is `given`.
pub fn data(name: &str) -> Value {
    let mut row = as_it_stands(name);
    if name != ACCOUNTS {
        give(&mut row, &as_it_stands(ACCOUNTS)[name]["given"]);
    }
    row
}

const ACCOUNTS: &str = "accounts";

/// A file of [`dir`] and nothing else.
fn as_it_stands(name: &str) -> Value {
    let path = dir().join(format!("{name}.json"));
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// Gives a case what it lacks: words of nodes (`nodes`) and who pays for what the moves of a law lift (`by`). kernel.py lets mass go from a node
/// with a height to one without and books nothing; here it would stand still. Each must be new, and its place must be there.
fn give(row: &mut Value, given: &Value) {
    for x in list(given, "nodes") {
        let (thing, node) = text(&x["node"]).split_once('.').unwrap();
        let mut placed = row["place"].as_array_mut().unwrap().iter_mut();
        let there = placed.find(|p| p["as"] == thing).unwrap();
        let node = there["thing"]["nodes"].get_mut(node).unwrap();
        let old = node["par"].get(text(&x["word"]));
        assert!(old.is_none(), "{x} is there: {old:?}");
        node["par"][text(&x["word"])] = x["value"].clone();
    }
    for x in list(given, "by") {
        let laws = row["book"]["laws"].as_array_mut().unwrap();
        let law = laws.iter_mut().find(|l| l["id"] == x["law"]).unwrap();
        let mut acts = law["do"].as_array_mut().unwrap().iter_mut();
        let act = acts.find(|a| a.get("move").is_some()).unwrap();
        assert!(act.get("by").is_none(), "{x} is there: {act}");
        act["by"] = x["by"].clone();
    }
}

pub struct Case {
    pub id: String,
    pub row: Value,
    book: Arc<Book>,
    things: Vec<(String, Thing)>,
    /// For each row of `reopen` the book it opens with, if that is another one.
    later: Vec<Option<Arc<Book>>>,
    /// What the checker says of pushes that hold a drive and a brake: `<law>: <note>`.
    warnings: BTreeSet<String>,
}

/// What came out of a run.
pub struct Run {
    /// The last instant that was read.
    pub end_ms: Ms,
    /// By instant, node and word; None: no value, such as the temperature of something empty.
    pub values: BTreeMap<(Ms, String, String), Option<f64>>,
    /// What is felt of all that is sent, as the case asks for it under `signals`: instant, distance in m, signals.
    pub seen: Vec<(Ms, f64, Vec<Seen>)>,
    /// All events, also those before the world was saved and opened.
    pub events: Vec<Event>,
    /// The world as it is at `end_ms`, with all its nodes at that instant.
    pub last: World,
    /// The world as text: every store with its bits.
    pub bits: String,
    /// What is wrong whatever the prototype says: books that are not 0, units that are not those of the case.
    pub faults: Vec<String>,
}

impl Run {
    /// What is felt of a carrier so far from its sender. The outer None: nobody looked there; the inner one: nothing comes there.
    fn felt(&self, at: Ms, carrier: &str, r_m: f64, word: &str) -> Option<Option<f64>> {
        let mut looked = self.seen.iter();
        let (_, _, all) = looked.find(|(t, r, _)| *t == at && *r == r_m)?;
        let of_it = all.iter().filter(|s| s.carrier == carrier);
        let mut felt = of_it.flat_map(|s| &s.felt);
        Some(felt.find(|(name, _)| name == word).map(|(_, q)| q.value))
    }
}

/// What a run does at an instant, in the order in which it is done (run.py of the prototype: read, look at signals, give or
/// set, open).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Act {
    Slice,
    Look,
    Read,
    /// What is felt at a distance. The place in `signals` of `read`.
    Far(usize),
    /// The place in `inputs`.
    Input(usize),
    /// Save and open again. The place in `reopen`; None: only the plan wants it.
    Open(Option<usize>),
}

impl Case {
    /// Reads a case. An error is the refusal of this build, not a fault of the file.
    pub fn load(id: &str) -> Result<Case, LawsError> {
        let mut row = data(id);
        // What is looked for may come at another instant here; accounts.json says why.
        let at = data("accounts")[id]["instead"]["read_at_ms"].take();
        if !at.is_null() {
            row["read"]["at_ms"] = at;
        }
        Case::of(row, None)
    }

    /// The same from its JSON. With a number the rows and keys of the books are given in another order ([`super::shuffled`]).
    pub fn of(row: Value, shuffle: Option<u64>) -> Result<Case, LawsError> {
        let mut places = list(&row, "place").to_vec();
        for p in &mut places {
            limits_with_units(&mut p["thing"]);
        }
        let (book, warnings) = book_of(&row["book"], &places, shuffle)?;
        let mut things = Vec::new();
        for p in &places {
            let id = text(&p["as"]);
            things.push((id.to_string(), Thing::read(&book, id, &p["thing"])?));
        }
        let mut later = Vec::new();
        for r in list(&row, "reopen") {
            later.push(match r.get("book") {
                None | Some(Value::Null) => None,
                Some(b) => Some(book_of(b, &places, shuffle)?.0),
            });
        }
        Ok(Case {
            id: text(&row["id"]).to_string(),
            row,
            book,
            things,
            later,
            warnings,
        })
    }

    /// Whether the prototype made a tight run of it.
    pub fn has_tight(&self) -> bool {
        self.row["read"].get("no_tight").is_none()
    }

    /// The last instant of a run. The tight runs of some cases were cut, because they are long.
    fn until(&self, tight: bool) -> Ms {
        match self.row["read"].get("tight_until_ms") {
            Some(t) if tight => ms(t),
            _ => Ms::MAX,
        }
    }

    pub fn run(&self, plan: &Plan) -> Run {
        self.try_run(plan)
            .unwrap_or_else(|e| panic!("{} ({}): {e}", self.id, side(plan.tight)))
    }

    fn try_run(&self, plan: &Plan) -> Result<Run, String> {
        let until = self.until(plan.tight);
        let (inputs, opened) = (list(&self.row, "inputs"), list(&self.row, "reopen"));
        let mut acts: Vec<(Ms, Act)> = Vec::new();
        let reads = list(&self.row["read"], "at_ms").iter().map(ms);
        acts.extend(reads.map(|t| (t, Act::Read)));
        let looks = list(&self.row["read"], "signals");
        let far = looks.iter().enumerate();
        acts.extend(far.map(|(i, x)| (ms(&x["at_ms"]), Act::Far(i))));
        let given = inputs.iter().enumerate();
        acts.extend(given.map(|(i, x)| (ms(&x["at_ms"]), Act::Input(i))));
        let opened = opened.iter().enumerate();
        acts.extend(opened.map(|(i, x)| (ms(&x["at_ms"]), Act::Open(Some(i)))));
        acts.retain(|(t, _)| *t <= until);
        let end_ms = acts.iter().map(|(t, _)| *t).max().unwrap_or(0);
        acts.extend(plan.slices.iter().map(|t| (*t, Act::Slice)));
        acts.extend(plan.looks.iter().map(|t| (*t, Act::Look)));
        acts.extend(plan.opens.iter().map(|t| (*t, Act::Open(None))));
        acts.retain(|(t, _)| *t <= end_ms);
        acts.sort();

        let mut words: BTreeMap<Ms, Vec<&Value>> = BTreeMap::new();
        for v in list(&self.row["expected"], "values") {
            words.entry(ms(&v["at_ms"])).or_default().push(v);
        }
        let told = |t: Ms| move |e: LawsError| format!("at {t} ms: {e}");
        let tol = if plan.tight { TIGHT } else { World::TOLERANCE };
        let mut world = World::new(Arc::clone(&self.book), tol).map_err(told(0))?;
        for (id, thing) in &self.things {
            world.place(id, thing).map_err(told(0))?;
            world.check_kept().map_err(told(0))?;
        }
        let mut values = BTreeMap::new();
        let mut events: Vec<Event> = Vec::new();
        let mut faults = Vec::new();
        let mut felt = Vec::new();
        for (t, act) in acts {
            world.run_to(t).map_err(told(t))?;
            match act {
                Act::Slice => {}
                Act::Look => {
                    world.look(end_ms).map_err(told(t))?;
                }
                Act::Read => {
                    let seen = world.look(t).map_err(told(t))?;
                    for w in [&world, &seen] {
                        let books = w.books().map_err(told(t))?;
                        if !books.is_zero() {
                            faults.push(format!("at {t} ms the books are off by {books:?}"));
                        }
                    }
                    for v in words.get(&t).into_iter().flatten() {
                        let (node, word) = (text(&v["node"]), text(&v["word"]));
                        let key = (t, node.to_string(), word.to_string());
                        if hears_not(&seen, node, word) {
                            values.insert(key, Some(0.0));
                            continue;
                        }
                        let got = seen.get(node, word).map_err(told(t))?;
                        let unit = seen.book().units.parse(text(&v["unit"]));
                        let unit = unit.map_err(told(t))?;
                        if let Some(q) = got.as_ref().filter(|q| q.dim != unit) {
                            let units = &seen.book().units;
                            let (is, want) = (units.show(&q.dim), units.show(&unit));
                            faults.push(format!("{node} {word} is in {is}, not in {want}"));
                        }
                        values.insert(key, got.map(|q| q.value));
                    }
                }
                Act::Far(i) => {
                    let r_m = number(&looks[i]["r_m"]);
                    let there = world.look(t).and_then(|w| w.seen(r_m));
                    felt.push((t, r_m, there.map_err(told(t))?));
                }
                Act::Input(i) => {
                    let x = &inputs[i];
                    let unit = x["unit"].as_str().unwrap_or("1");
                    let dim = world.book().units.parse(unit).map_err(told(t))?;
                    let (node, store) = (text(&x["node"]), text(&x["store"]));
                    let amount = |v: &Value| Quantity {
                        value: number(v),
                        dim: dim.clone(),
                    };
                    match x.get("set") {
                        Some(v) => world.set(node, store, &amount(v)),
                        None => world.give(node, store, &amount(&x["add"])),
                    }
                    .map_err(told(t))?;
                    world.check_kept().map_err(told(t))?;
                }
                Act::Open(row) => {
                    events.extend_from_slice(world.events());
                    let book = row.and_then(|i| self.later[i].clone());
                    let book = book.unwrap_or_else(|| Arc::new(world.book().clone()));
                    let saved = save::save(&world).map_err(told(t))?;
                    world = save::load(book, &saved).map_err(told(t))?;
                    world.check_kept().map_err(told(t))?;
                }
            }
        }
        events.extend_from_slice(world.events());
        Ok(Run {
            end_ms,
            values,
            seen: felt,
            events,
            last: world.look(end_ms).map_err(told(end_ms))?,
            bits: save::save(&world).map_err(told(end_ms))?,
            faults,
        })
    }

    /// What is not as it should be, one text for each; empty: all is right. In this order: what is worked out by hand, then what
    /// the prototype got.
    pub fn compare(&self, run: &Run, tight: bool) -> Vec<String> {
        let mut out = run.faults.clone();
        let own = data("accounts")[self.id.as_str()].take();
        // A line of `instead` takes the place of that about the same thing.
        let instead = list(&own["instead"], "by_hand");
        let of_the_case = list(&self.row, "by_hand").iter();
        let by_hand: Vec<&Value> = of_the_case
            .filter(|h| !instead.iter().any(|i| same_thing(h, i)))
            .chain(instead)
            .chain(list(&own, "by_hand"))
            .collect();
        for h in &by_hand {
            out.extend(self.off_by_hand(h, run, tight));
        }
        self.compare_gaps(run, tight, &own, &mut out);
        if self.row.get("only").is_none() {
            // Where the prototype is wrong its instants say nothing.
            let wrong = by_hand
                .iter()
                .filter(|h| h.get("prototype_is_wrong").is_some());
            let wrong: BTreeSet<&str> = wrong.map(|h| text(&h["event"])).collect();
            self.compare_values(run, tight, &own, &mut out);
            self.compare_events(run, tight, &wrong, &mut out);
            self.compare_signals(run, tight, &own, &mut out);
            self.compare_laws(run, &mut out);
            self.compare_rest(run, tight, &own, &mut out);
        }
        out.iter()
            .map(|e| format!("{} ({}): {e}", self.id, side(tight)))
            .collect()
    }

    /// One line of `by_hand`: an event, the count of all, a word of a node, or what is felt of a `carrier` at a distance.
    fn off_by_hand(&self, h: &Value, run: &Run, tight: bool) -> Option<String> {
        let want = number(&h["value"]);
        if h.get("events").is_some() {
            // The count is that of the whole time.
            let whole = self.until(tight) >= self.until_read();
            let n = done(run).count();
            return (whole && n as f64 != want)
                .then(|| format!("{n} events; by hand there are {want}"));
        }
        if let Some(law) = h.get("event").map(text) {
            let nth = h.get("nth").map_or(0, ms);
            let allowed = number(&h["abs_tol_ms"]);
            let at = done(run)
                .filter(|e| e.law == law)
                .nth(usize::try_from(nth).unwrap());
            return match at {
                Some(e) if (e.at_ms as f64 - want).abs() <= allowed => None,
                Some(e) => Some(format!(
                    "event {nth} of {law} is at {} ms; by hand it is at {want} ms, allowed is {allowed} ms",
                    e.at_ms
                )),
                None if want > run.end_ms as f64 => None,
                None => Some(format!("there is no event {nth} of {law}; by hand it is at {want} ms")),
            };
        }
        let (at, word) = (ms(&h["at_ms"]), text(&h["word"]));
        if at > self.until(tight) {
            return None;
        }
        let (place, got) = match h.get("carrier").map(text) {
            Some(carrier) => {
                let r_m = number(&h["r_m"]);
                let place = format!("at {at} ms {carrier} {word} at {r_m} m");
                (place, run.felt(at, carrier, r_m, word))
            }
            None => {
                let node = text(&h["node"]);
                let key = (at, node.to_string(), word.to_string());
                let got = run.values.get(&key).copied();
                (format!("at {at} ms {node} {word}"), got)
            }
        };
        // As run.py: beside 0 the distance is not relative.
        let size = if want == 0.0 { 1.0 } else { want.abs() };
        let allowed = number(&h["rel_tol"]) * size;
        match got {
            None => Some(format!("{place} is worked out by hand, but never read")),
            Some(None) => Some(format!("{place} has no value; by hand it is {want:e}")),
            Some(Some(x)) if (x - want).abs() <= allowed => None,
            Some(Some(x)) => Some(format!(
                "{place} is {x:e}; by hand it is {want:e}, allowed is {allowed:e}"
            )),
        }
    }

    /// The last instant that the case reads.
    fn until_read(&self) -> Ms {
        let at = list(&self.row["read"], "at_ms").iter().map(ms);
        at.max().unwrap_or(0)
    }

    fn compare_values(&self, run: &Run, tight: bool, own: &Value, out: &mut Vec<String>) {
        let rows = list(&self.row["expected"], "values");
        let rounding = rounding(rows, own);
        // The largest amount of each word at its node, over the whole case.
        let mut most: BTreeMap<(&str, &str), f64> = BTreeMap::new();
        // The largest amount of each word at an instant, over all nodes.
        let mut largest: BTreeMap<(Ms, &str), f64> = BTreeMap::new();
        for v in rows {
            let (node, word) = (text(&v["node"]), text(&v["word"]));
            let told = Told::of_row(v, own);
            let m = most.entry((node, word)).or_default();
            *m = [told.normal, told.tight]
                .iter()
                .flatten()
                .fold(*m, |m, x| m.max(x.abs()));
            let l = largest.entry((ms(&v["at_ms"]), word)).or_default();
            *l = l.max(told.tight.map_or(0.0, f64::abs));
        }
        // How far the normal run was from the tight one, as a share: the worst of all nodes that have the word at that instant, without
        // those that are nearly empty beside the others.
        let mut share: BTreeMap<(Ms, &str), f64> = BTreeMap::new();
        for v in rows {
            let key = (ms(&v["at_ms"]), text(&v["word"]));
            let told = Told::of_row(v, own);
            let least = NEARLY_EMPTY * largest.get(&key).copied().unwrap_or(0.0);
            if told.tight.is_some_and(|t| t.abs() >= least) {
                let s = share.entry(key).or_default();
                *s = s.max(told.share());
            }
        }
        for v in rows {
            let (at, node, word) = (ms(&v["at_ms"]), text(&v["node"]), text(&v["word"]));
            if at > self.until(tight) || self.may_be_switched(at) {
                continue;
            }
            let told = Told::of_row(v, own);
            let place = format!("at {at} ms {node} {word}");
            let got = run.values.get(&(at, node.to_string(), word.to_string()));
            let (Some(got), want) = (got, told.of_side(tight)) else {
                out.push(format!("{place} was not read"));
                continue;
            };
            let x = match (got, want) {
                (Some(x), Some(_)) => *x,
                (None, None) => continue,
                (got, want) => {
                    out.push(format!("{place} is {got:?}; the prototype has {want:?}"));
                    continue;
                }
            };
            let most = most.get(&(node, word)).copied().unwrap_or(0.0);
            let share = share.get(&(at, word)).copied().unwrap_or(0.0);
            let unit = text(&v["unit"]);
            let (aim, allowed) = told.allowed(tight, share, most, unit);
            let name = format!("{node}.{word}");
            let mut allowed = allowed.max(band(own, at, &name, None, aim));
            if is_energy(unit) {
                allowed += rounding;
            }
            if beyond(x, aim, allowed) {
                out.push(format!(
                    "{place} is {x:e}; the prototype has {aim:e}, allowed is {allowed:e}"
                ));
            }
        }
    }

    /// In an `unsteady` case the instants of switching drift. A reading that is so near to a switching that it may fall on the
    /// other side of it says nothing.
    fn may_be_switched(&self, at: Ms) -> bool {
        let sides = ["normal", "tight"];
        let events = sides.map(|s| list(&self.row["expected"]["events"][s], "first"));
        self.row.get("unsteady").is_some()
            && events
                .iter()
                .copied()
                .flatten()
                .any(|e| (ms(&e["at_ms"]) - at).abs() <= drift(at))
    }

}

/// What the two runs of the prototype say of one number.
struct Told {
    normal: Option<f64>,
    tight: Option<f64>,
}

/// An event may be so many ms from that of the prototype, whatever else: the search for its instant ends at one ms, and it may begin at another one.
const EVENT_MS: Ms = 2;

/// A node that has less than this part of the largest amount of a word says nothing about how far its neighbours may be off: two runs can
/// stand many times its own amount apart. Its own distance counts for itself all the same.
const NEARLY_EMPTY: f64 = 1e-3;

/// The gap of a condition that was only looked at in places begins so. The prototype searches in the same way, but says nothing.
const ONLY_LOOKED_AT: &str = "its condition could not be proved";

mod compare_laws;
use compare_laws::*;

mod off_numbers;
use off_numbers::*;
