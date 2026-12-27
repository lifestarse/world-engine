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

    /// `wrong`: the laws whose instants the prototype gets wrong.
    fn compare_events(
        &self,
        run: &Run,
        tight: bool,
        wrong: &BTreeSet<&str>,
        out: &mut Vec<String>,
    ) {
        let told = |tight: bool| &self.row["expected"]["events"][side(tight)];
        let count = ms(&told(tight)["count"]);
        let got = done(run).count();
        if i64::try_from(got).unwrap() != count {
            out.push(format!("{got} events; the prototype has {count}"));
        }
        let rows = |tight: bool| {
            let rows = list(told(tight), "first").iter();
            by_place(rows.map(|e| (text(&e["law"]), text(&e["node"]), ms(&e["at_ms"]))))
        };
        let (want, other) = (rows(tight), rows(!tight));
        // The prototype tells only the first ones of a long list.
        let first = list(told(tight), "first").len();
        let got = done(run).take(first);
        let got = by_place(got.map(|e| (e.law.as_str(), e.node.as_str(), e.at_ms)));
        for place in want.keys().chain(got.keys()).collect::<BTreeSet<_>>() {
            let (law, node) = place;
            let none = Vec::new();
            let (w, g) = (
                want.get(place).unwrap_or(&none),
                got.get(place).unwrap_or(&none),
            );
            if w.len() != g.len() {
                out.push(format!(
                    "{law} at {node} is {} of the first {first} events; in the prototype {}",
                    g.len(),
                    w.len()
                ));
            }
            if wrong.contains(law) {
                continue;
            }
            for (n, (w, g)) in w.iter().zip(g).enumerate() {
                let other = other.get(place).and_then(|l| l.get(n));
                let aim = if tight { w } else { other.unwrap_or(w) };
                let off = match other {
                    Some(o) => (times(tight) * (o - w).abs() as f64).ceil() as Ms,
                    None => aim / 1000,
                };
                let unsteady = self.row.get("unsteady").is_some();
                let allowed = EVENT_MS + off + if unsteady { drift(*aim) } else { 0 };
                if (g - aim).abs() > allowed {
                    out.push(format!(
                        "event {n} of {law} at {node} is at {g} ms; in the prototype at {aim} ms, allowed is {allowed} ms"
                    ));
                }
            }
        }
    }

    /// What is felt at a distance of everybody who sends, by carrier and sender. A row of the prototype in which nothing was sent (all values
    /// are 0, in both runs) is no signal here and is left out.
    fn compare_signals(&self, run: &Run, tight: bool, own: &Value, out: &mut Vec<String>) {
        let rows = list(&self.row["expected"], "signals").iter();
        let rows: Vec<&Value> = rows.filter(|row| !is_silent(row)).collect();
        for (at, r_m, seen) in &run.seen {
            let mut want: BTreeMap<(&str, &str), Vec<&Value>> = BTreeMap::new();
            for row in &rows {
                if ms(&row["at_ms"]) == *at && number(&row["r_m"]) == *r_m {
                    let key = (text(&row["carrier"]), text(&row["from"]));
                    want.entry(key).or_default().push(row);
                }
            }
            let mut got: BTreeMap<(&str, &str), Vec<&Seen>> = BTreeMap::new();
            for s in seen {
                let key = (s.carrier.as_str(), s.from.as_str());
                got.entry(key).or_default().push(s);
            }
            for key in want.keys().chain(got.keys()).collect::<BTreeSet<_>>() {
                let of_it = want.get(key).map_or(&[][..], Vec::as_slice);
                let ours = got.get(key).map_or(&[][..], Vec::as_slice);
                let place = format!("at {at} ms {} of {} at {r_m} m", key.0, key.1);
                for n in 0..of_it.len().max(ours.len()) {
                    let pair = (of_it.get(n).copied(), ours.get(n).copied());
                    let off = match pair {
                        (Some(row), Some(s)) => {
                            let mut off = self.off_signal(row, s, run, tight);
                            off.extend(off_numbers(own, tight, row, Some(s)));
                            off
                        }
                        // What lasts and is silent is not told here: all of it is 0.
                        (Some(row), None) if row["sent_at_ms"].is_null() => {
                            off_numbers(own, tight, row, None)
                        }
                        (Some(_), None) => vec!["is not there".to_string()],
                        (None, _) => vec!["is not there in the prototype".to_string()],
                    };
                    out.extend(off.iter().map(|e| format!("{place}: {e}")));
                }
            }
        }
    }

    /// When it was sent, the gaps, and the time on the way.
    ///
    /// * A pulse is that of the same event of its law, counted from the start; how far the event may be off is compared with the events.
    /// * The time on the way must be `delay_exact_ms`, rounded up, within 1 ms (the short `delay_ms` is a fault of the prototype). Where that is
    ///   not given, the speed hangs on the distance: then it must be [`finer_delay_ms`].
    fn off_signal(&self, row: &Value, s: &Seen, run: &Run, tight: bool) -> Vec<String> {
        let mut out = Vec::new();
        match (row["sent_at_ms"].as_i64(), s.sent_at_ms) {
            (None, None) => {}
            (Some(theirs), Some(ours)) => {
                let events = done(run).filter(|e| e.law == s.law && e.node == s.from);
                let nth = events.map(|e| e.at_ms).position(|t| t == ours);
                let told = list(&self.row["expected"]["events"]["normal"], "first").iter();
                let mut told =
                    told.filter(|e| text(&e["law"]) == s.law && text(&e["node"]) == s.from);
                let want = told.position(|e| ms(&e["at_ms"]) == theirs);
                if nth.is_none() || nth != want {
                    out.push(format!(
                        "sent at {ours} ms by event {nth:?} of {}; in the prototype at {theirs} ms by event {want:?}",
                        s.law
                    ));
                }
            }
            (theirs, ours) => out.push(format!(
                "sent at {ours:?} ms; in the prototype at {theirs:?} ms (None: it lasts)"
            )),
        }

        let side = match &row["tight"] {
            own if tight && !own.is_null() => own,
            _ => row,
        };
        let gap: Vec<&str> = side.get("gap").map(text).into_iter().collect();
        if s.gaps != gap {
            out.push(format!(
                "the gaps are {:?}; in the prototype {gap:?}",
                s.gaps
            ));
        }
        let want = match side["delay_exact_ms"].as_f64() {
            _ if !gap.is_empty() => None,
            Some(exact) => Some(exact),
            None => finer_delay_ms(run.last.book(), s, number(&row["r_m"])),
        };
        let near = match (s.delay_ms, want) {
            (Some(ours), Some(want)) => (ours - want.ceil() as Ms).abs() <= 1,
            (ours, want) => ours.is_none() && want.is_none(),
        };
        if !near {
            out.push(format!(
                "on its way for {:?} ms; it must be {want:?} ms",
                s.delay_ms
            ));
        }
        out
    }

    /// Which laws act, and what the others lack. Both do not hang on the tolerance.
    fn compare_laws(&self, run: &Run, out: &mut Vec<String>) {
        let expected = &self.row["expected"];
        let warnings = list(expected, "warnings").iter();
        let warnings: BTreeSet<String> = warnings.map(|w| text(w).to_string()).collect();
        if self.warnings != warnings {
            out.push(format!(
                "the checker says {:?}; the prototype {warnings:?}",
                self.warnings
            ));
        }
        let mut acts: BTreeSet<String> = BTreeSet::new();
        for (id, _) in &self.things {
            acts.extend(run.last.wakes(id).laws);
        }
        let want: BTreeSet<String> = list(expected, "laws_that_act")
            .iter()
            .map(|l| text(l).to_string())
            .collect();
        if acts != want {
            out.push(format!(
                "the laws that act are {acts:?}; in the prototype {want:?}"
            ));
        }
        let nodes = &run.last.places().nodes;
        let outside = |n: &&str| nodes.get(*n).is_some_and(|n| n.outside);
        let sleeping = expected["laws_that_sleep_and_the_words_they_lack"].as_object();
        for (law, places) in sleeping.into_iter().flatten() {
            let mut lacks: Vec<(String, Vec<String>)> = Vec::new();
            for (id, _) in &self.things {
                match run.last.why(id, law) {
                    Ok(all) => {
                        for w in all {
                            let Why::Sleeps { key, lacks: l, .. } = w else {
                                continue;
                            };
                            // The prototype tells nothing of a place where nothing can change.
                            let at = nodes_of(law, &key);
                            if !l.is_empty() && !at.iter().all(outside) {
                                lacks.push((at[0].to_string(), l));
                            }
                        }
                    }
                    Err(e) => out.push(format!("why {law}: {e}")),
                }
            }
            let places = list(places, "");
            // The prototype tells at most six places, and at each mostly only the first word that it missed.
            if places.len() < 6 && places.len() != lacks.len() {
                out.push(format!(
                    "{law} sleeps at {} places ({lacks:?}); in the prototype at {}",
                    lacks.len(),
                    places.len()
                ));
            }
            for p in places {
                let (node, words) = (text(&p[0]), list(&p[1], ""));
                let same = |(n, l): &(String, Vec<String>)| {
                    n == node && words.iter().all(|w| l.iter().any(|l| says(l, text(w))))
                };
                if !lacks.iter().any(same) {
                    out.push(format!(
                        "{law} at {node} lacks {words:?} in the prototype; here {lacks:?}"
                    ));
                }
            }
        }
    }

    /// The gaps by their place and text. The prototype writes that of a budget with its sort: `~budget@<island>`.
    /// The prototype knows no gap `unpaid`. Those are compared with the laws that accounts.json names, one gap for each. Nor does it know those that
    /// begin with [`ONLY_LOOKED_AT`]; whether one comes hangs on how the steps lie, so they are left out. All others are compared with the
    /// prototype.
    fn compare_gaps(&self, run: &Run, tight: bool, own: &Value, out: &mut Vec<String>) {
        let unpaid = run.last.gaps().filter(|g| g.note.sort == "unpaid");
        let unpaid: Vec<&str> = unpaid
            .filter_map(|g| Some(g.note.at.split_once('@')?.0))
            .collect();
        let laws: Vec<&str> = list(&own["unpaid"], "laws").iter().map(text).collect();
        if unpaid != laws {
            out.push(format!(
                "unpaid is told of {unpaid:?}; accounts.json says {laws:?}"
            ));
        }
        let gaps: BTreeMap<&str, &str> = run
            .last
            .gaps()
            .filter(|g| g.note.sort != "unpaid" && !g.note.text.starts_with(ONLY_LOOKED_AT))
            .map(|g| (g.note.at.as_str(), g.note.text.as_str()))
            .collect();
        let want = self.row["expected"]["gaps"][side(tight)].as_object();
        let place = |at: &str| match (at.starts_with('~'), at.find('@')) {
            (true, Some(sort)) => sort + 1,
            _ => 0,
        };
        let want: BTreeMap<&str, &str> = want
            .into_iter()
            .flatten()
            .map(|(at, t)| (&at[place(at)..], text(t)))
            .collect();
        if gaps != want {
            out.push(format!("the gaps are {gaps:?}; in the prototype {want:?}"));
        }
    }

    /// States of links and the account of the outside.
    fn compare_rest(&self, run: &Run, tight: bool, own: &Value, out: &mut Vec<String>) {
        let links = self.row["expected"]["link_states_at_end"][side(tight)].as_object();
        for (name, want) in links.into_iter().flatten() {
            let (link, state) = name.rsplit_once('.').unwrap();
            let got = run.last.get(link, state).map(|q| q.map(|q| q.value));
            if got != Ok(Some(number(want))) {
                out.push(format!(
                    "at the end {link} {state} is {got:?}; in the prototype {want}"
                ));
            }
        }

        let (accounts, nothing) = (own, Value::Null);
        let (own, other) = (&accounts[side(tight)], &accounts[side(!tight)]);
        assert_eq!(ms(&own["at_ms"]), run.end_ms, "accounts of {}", self.id);
        // A tight run that was cut ends at another instant; then the two say nothing of each other.
        let same_end = own["at_ms"] == other["at_ms"];
        let rows = run.last.account();
        let got: BTreeMap<&str, f64> = rows.iter().map(|r| (r.name.as_str(), r.amount)).collect();
        let want = own["amounts"].as_object().unwrap();
        if !got.keys().copied().eq(want.keys().map(String::as_str)) {
            let names: Vec<&String> = want.keys().collect();
            out.push(format!(
                "the outside accounts are {got:?}; in the prototype {names:?}"
            ));
            return;
        }
        let told = |name: &str| {
            let own = &want[name];
            let beside = if same_end {
                &other["amounts"][name]
            } else {
                &nothing
            };
            if tight {
                Told::of(beside, own)
            } else {
                Told::of(own, beside)
            }
        };
        let share = rows.iter().map(|r| told(&r.name).share());
        let share = share.fold(0.0, f64::max);
        for r in &rows {
            // An account is the sum of all that went by, over every step; so ten floors: 3e-3 + 36 * 1e-3 is about ten times 4e-3.
            let most = 36.0 * number(&want[&r.name]).abs();
            let (aim, allowed) = told(&r.name).allowed(tight, share, most, &r.unit);
            let allowed = allowed.max(band(accounts, run.end_ms, &r.name, None, aim));
            if beyond(r.amount, aim, allowed) {
                out.push(format!(
                    "at the end the outside account {} is {:e} {}; the prototype has {aim:e}, allowed is {allowed:e}",
                    r.name, r.amount, r.unit
                ));
            }
        }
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

/// How many times the distance between the two runs of the prototype a run may be off the tight one: a normal run may
/// be somewhat worse than that of the prototype, a tight one must be nearer to it than that by far.
fn times(tight: bool) -> f64 {
    if tight {
        0.5
    } else {
        3.0
    }
}

/// How far the switching of an `unsteady` case may drift until this instant: a thousandth of the time.
fn drift(at: Ms) -> Ms {
    at / 1000
}

/// The smallest distance that is told apart, by the unit: what is less is rounding, whatever the tolerance. Some cases weigh 1e-15 kg.
fn least(unit: &str) -> f64 {
    match unit {
        "K" => 1e-6,
        "kg" => 1e-16,
        "J" | "kg m^2 s^-2" => 1e-3,
        _ => 1e-9,
    }
}

fn is_energy(unit: &str) -> bool {
    matches!(unit, "J" | "kg m^2 s^-2")
}

/// The rounding of f64 in the largest energy of a case, J. A store that got 3e15 J and gave them away in two parts keeps some
/// tenths of a joule or owes them, whoever adds them up.
fn rounding(rows: &[Value], own: &Value) -> f64 {
    let rows = rows.iter().filter(|v| is_energy(text(&v["unit"])));
    let values = rows.flat_map(|v| [&v["normal"], &v["tight"]]);
    let accounts = [&own["normal"], &own["tight"]].into_iter();
    let accounts = accounts.filter_map(|a| a["amounts"].as_object()).flatten();
    let joules = accounts.filter(|(name, _)| !name.contains(".kg.") && !name.contains(".M."));
    let all = values.chain(joules.map(|(_, x)| x));
    let most = all.filter_map(Value::as_f64).map(f64::abs);
    4.0 * f64::EPSILON * most.fold(0.0, f64::max)
}

/// The largest distance from `aim` that `bands` of accounts.json gives at this instant; 0 if it says nothing. Without `r_m` it is that of
/// `<node>.<word>`, with it that of `<carrier>.<word>` so far from the sender.
fn band(own: &Value, at: Ms, name: &str, r_m: Option<f64>, aim: f64) -> f64 {
    let bands = list(own, "bands").iter().filter(|b| {
        let whose = if r_m.is_some() { "carrier" } else { "node" };
        let whose = b.get(whose).map(text);
        (ms(&b["from_ms"])..=ms(&b["to_ms"])).contains(&at)
            && whose.is_some_and(|w| name == format!("{w}.{}", text(&b["word"])))
            && b.get("r_m").is_none_or(|r| r_m == Some(number(r)))
    });
    let far = bands.map(|b| match b.get("rel") {
        Some(share) => number(share) * aim.abs(),
        None => number(&b["abs"]),
    });
    far.fold(0.0, f64::max)
}

/// Are two lines of `by_hand` about the same thing?
fn same_thing(a: &Value, b: &Value) -> bool {
    let keys = [
        "event", "nth", "events", "at_ms", "node", "carrier", "r_m", "word",
    ];
    keys.iter().all(|k| a[*k] == b[*k])
}

/// A word `gets.<carrier>.<felt>` of a node where no law reads that carrier. The prototype keeps such a word, and it stays 0; here there
/// is none.
fn hears_not(world: &World, node: &str, word: &str) -> bool {
    let carrier = word.strip_prefix("gets.").and_then(|w| w.split_once('.'));
    let heard = world.places().nodes.get(node).map(|n| &n.gets);
    match (carrier, heard) {
        (Some((carrier, _)), Some(gets)) => !gets.contains_key(carrier),
        _ => false,
    }
}

/// Was nothing sent in either run?
fn is_silent(row: &Value) -> bool {
    let sent = [&row["sent"], &row["tight"]["sent"]].into_iter();
    let mut sent = sent.filter_map(Value::as_object).flatten();
    sent.all(|(_, x)| number(x) == 0.0)
}

/// What is sent and felt, by the rule of [`Told::near`] with a [`band`]. None: nothing is, all of it is 0.
fn off_numbers(own: &Value, tight: bool, row: &Value, seen: Option<&Seen>) -> Vec<String> {
    let mut out = Vec::new();
    let (at, r_m, carrier) = (
        ms(&row["at_ms"]),
        number(&row["r_m"]),
        text(&row["carrier"]),
    );
    for part in ["sent", "felt"] {
        let want = row[part].as_object();
        let want: Vec<&str> = want
            .into_iter()
            .flatten()
            .map(|(k, _)| k.as_str())
            .collect();
        let mut ours: BTreeMap<&str, f64> = want.iter().map(|k| (*k, 0.0)).collect();
        if let Some(s) = seen {
            let of_it = if part == "sent" { &s.sent } else { &s.felt };
            ours = of_it.iter().map(|(k, q)| (k.as_str(), q.value)).collect();
        }
        if !ours.keys().all(|k| want.contains(k)) || ours.len() != want.len() {
            out.push(format!("{part} is {ours:?}; in the prototype {want:?}"));
            continue;
        }
        for (name, x) in ours {
            let told = Told::of(&row[part][name], &row["tight"][part][name]);
            let both = [told.normal, told.tight].into_iter().flatten();
            let most = both.map(f64::abs).fold(0.0, f64::max);
            let (aim, allowed) = told.near(tight, told.share(), most);
            let name = format!("{carrier}.{name}");
            let allowed = allowed.max(band(own, at, &name, Some(r_m), aim));
            if beyond(x, aim, allowed) {
                out.push(format!(
                    "{part} {name} is {x:e}; the prototype has {aim:e}, allowed is {allowed:e}"
                ));
            }
        }
    }
    out
}

/// How long a signal is on its way to a distance in m, worked out apart from the kernel: the integral of dr / speed by the rule of Simpson over
/// 4000 equal parts of ln r. On the first mm the speed is that at its end. None: somewhere it does not go on.
fn finer_delay_ms(book: &Book, seen: &Seen, r_m: f64) -> Option<f64> {
    const PARTS: u32 = 4000;
    let wave = Wave::of(book, book.carriers.get(&seen.carrier)?).unwrap()?;
    // What is sent, r, and no direction: whoever hangs on one is told by a gap.
    let mut inputs: Vec<f64> = seen.sent.iter().map(|(_, q)| q.value).collect();
    let place = inputs.len();
    inputs.extend([0.0; 4]);
    let mut stack = Vec::new();
    let mut slowness = |r: f64| -> Option<f64> {
        inputs[place] = r;
        let v = worked_out(&book.library, &wave.speed, &NoEnv, &inputs, &mut stack).unwrap();
        (v > 0.0).then_some(1.0 / v)
    };
    let from = math::ln(NEAREST_M);
    let part = (math::ln(r_m) - from) / f64::from(PARTS);
    let mut sum = 0.0;
    for i in 0..=PARTS {
        let weight = match i {
            0 | PARTS => 1.0,
            _ if i % 2 == 1 => 4.0,
            _ => 2.0,
        };
        let r = math::exp(from + part * f64::from(i));
        sum += weight * r * slowness(r)?;
    }
    Some(1000.0 * (NEAREST_M * slowness(NEAREST_M)? + sum * part / 3.0))
}

impl Told {
    /// A row of `values`, or what accounts.json says `instead` of it.
    fn of_row(v: &Value, own: &Value) -> Told {
        let mut instead = list(&own["instead"], "values").iter();
        let same = |i: &&Value| ["at_ms", "node", "word"].iter().all(|k| i[*k] == v[*k]);
        let row = instead.find(same).unwrap_or(v);
        Told::of(&row["normal"], &row["tight"])
    }

    fn of(normal: &Value, tight: &Value) -> Told {
        Told {
            normal: normal.as_f64(),
            tight: tight.as_f64(),
        }
    }

    fn of_side(&self, tight: bool) -> Option<f64> {
        if tight {
            self.tight
        } else {
            self.normal
        }
    }

    /// What to compare with (the tight run if there is one) and the distance that is allowed. One rule for all cases:
    ///
    /// * [`times`] the distance between the two runs of the prototype. It is taken as the larger of its own one and `share`, the worst
    ///   share among the nodes with the same word at the same instant that are not [`NEARLY_EMPTY`]: the two runs may meet at one node by
    ///   chance;
    /// * and a floor: the tolerance of the run (0.1 or 0.001) times three thousandths of the number and one thousandth of `most`, the
    ///   largest that this word was; the steps are chosen by such a sum. And [`least`];
    /// * where there is no second run, nothing tells how far off the first one is: 20 floors.
    ///
    /// The callers add two things: a [`band`], and for energies the [`rounding`].
    ///
    /// Measured with the prototype itself at the tolerances 0.07, 0.13, 0.0007 and 0.0013: all cases of commit 2 are within half of what is
    /// allowed. One run could not be measured: regress.closed_pot at 0.07 hangs in steps of 1 ms, in the prototype as it is.
    ///
    /// The cases of commit 3 were measured at eight tolerances around each of the two and at 0.00001 (the rivers and the dam at two and at
    /// 0.00001). With the bands all are within what is allowed but these, which got no band, because neither the case nor a sum by hand gives one:
    /// * life.runner_food_ends: the speed at 30 s, normal, is off in two runs of nine (0.247 and 0.324 m/s; by hand 0.183);
    /// * time.ball_comes_to_rest, normal: 19, 19 and 18 bounces in three runs of nine, else 21, and with them the height at rest.
    ///
    /// The cases of commit 4 were measured at eight tolerances around each of the two too, with a copy of the prototype that sends from 0 ms on
    /// and has the exact time on the way. What lasts is told anew only when it is off by a tenth, so most of what is felt of it has a band.
    ///
    /// [`NEARLY_EMPTY`] came later. The runs of 78 cases that were kept, and six new ones of people.relay_mirror, were compared again with it: no
    /// reading is outside that was inside before, and the readings with a smaller distance than before use at most 0.57 of it.
    fn allowed(&self, tight: bool, share: f64, most: f64, unit: &str) -> (f64, f64) {
        let (aim, off) = self.near(tight, share, most);
        (aim, off + least(unit))
    }

    /// The same without [`least`]: what is sent and felt can be very small.
    fn near(&self, tight: bool, share: f64, most: f64) -> (f64, f64) {
        let aim = self.tight.or(self.normal).unwrap();
        let tol = if tight { TIGHT } else { World::TOLERANCE };
        let floor = tol * (3e-3 * aim.abs() + 1e-3 * most);
        let off = match (self.normal, self.tight) {
            (Some(n), Some(t)) => times(tight) * (n - t).abs().max(share * t.abs()),
            _ => 19.0 * floor,
        };
        (aim, off + floor)
    }

    /// How far the normal run was from the tight one, as a share.
    fn share(&self) -> f64 {
        match (self.normal, self.tight) {
            (Some(n), Some(t)) if t != 0.0 => ((n - t) / t).abs(),
            _ => 0.0,
        }
    }
}

fn beyond(x: f64, aim: f64, allowed: f64) -> bool {
    let off = (x - aim).abs();
    off > allowed || off.is_nan()
}

/// The name of a run in the files.
fn side(tight: bool) -> &'static str {
    if tight {
        "tight"
    } else {
        "normal"
    }
}

/// The events that happened; one that was due and could not be done is told by a gap.
fn done(run: &Run) -> impl Iterator<Item = &Event> + '_ {
    run.events.iter().filter(|e| e.done)
}

/// The instants of events by law and node. Events of one instant may stand in another order in the prototype.
fn by_place<'a>(
    events: impl Iterator<Item = (&'a str, &'a str, Ms)>,
) -> BTreeMap<(&'a str, &'a str), Vec<Ms>> {
    let mut out: BTreeMap<(&str, &str), Vec<Ms>> = BTreeMap::new();
    for (law, node, at) in events {
        out.entry((law, node)).or_default().push(at);
    }
    out
}

/// The nodes in a key, that of the letter `a` first: `law@a>b>c/link:reaction`.
fn nodes_of<'a>(law: &str, key: &'a str) -> Vec<&'a str> {
    let places = key.strip_prefix(law).and_then(|k| k.strip_prefix('@'));
    let places = places.unwrap_or(key);
    let end = places.find(['/', ':']).unwrap_or(places.len());
    places[..end].split('>').collect()
}

/// Does `lack` name the word that the prototype missed? For `most` and `least` over nobody the prototype missed each `b.` in it;
/// here it is said in words: `most: no neighbour has b.x`.
fn says(lack: &str, word: &str) -> bool {
    lack == word || (word.starts_with("b.") && lack.contains(": no neighbour"))
}

/// The shipped library with the book of a case, and what the checker says of its pushes.
fn book_of(
    book: &Value,
    places: &[Value],
    shuffle: Option<u64>,
) -> Result<(Arc<Book>, BTreeSet<String>), LawsError> {
    let mut book = book.clone();
    words_of_the_case(&mut book, places);
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../laws/library.json");
    let library =
        std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let rows = match shuffle {
        Some(seed) => super::shuffled(&book, seed),
        None => book.to_string(),
    };
    let mut sources = Sources::default();
    sources.add("library.json", &library)?;
    sources.add("book", &rows)?;
    let checked = check(&sources, false);
    if let Some(e) = checked.first_fault() {
        return Err(e.clone());
    }
    let laws = checked.rows.iter().filter(|r| r.sort == "law");
    let notes = laws.flat_map(|r| r.notes.iter().map(move |n| format!("{}: {n}", r.id)));
    let pushes = notes.filter(|n| n.contains(": one push holds ")).collect();
    let book = checked.book.expect("a book without a fault");
    Ok((Arc::new(book), pushes))
}

/// The prototype read a word that the book does not describe as a plain number; this build refuses it. The case gives each
/// of them a value in the thing, and that has the unit. Then the motions are left out whose place, speed or inertia
/// still has no word: no thing of the case has it, so nothing can move that way.
fn words_of_the_case(book: &mut Value, places: &[Value]) {
    let fields: BTreeSet<String> = list(book, "fields")
        .iter()
        .map(|f| text(f).to_string())
        .collect();
    let mut words = book["words"].as_object().cloned().unwrap_or_default();
    let mut add = |word: &str, unit: &str| {
        let row = || json!([unit, "a word of the case"]);
        words.entry(word).or_insert_with(row);
    };
    for part in places.iter().flat_map(|p| parts(&p["thing"])) {
        for group in ["par", "state", "energy"] {
            for (word, v) in part[group].as_object().into_iter().flatten() {
                if group != "energy" || !fields.contains(word) {
                    add(word, unit_of(v));
                }
            }
        }
    }
    for (word, unit) in WORDS_WITHOUT_A_VALUE {
        add(word, unit);
    }
    let known = |w: &str| w == "m" || words.contains_key(w);
    if let Some(motions) = book["motions"].as_object_mut() {
        motions.retain(|place, m| {
            known(place) && known(text(&m["speed"])) && known(text(&m["inertia"]))
        });
    }
    book["words"] = Value::Object(words);
}

/// A limit of a state written as a bare number has the unit of the state; this build wants it said.
fn limits_with_units(thing: &mut Value) {
    let nodes = thing.get_mut("nodes").and_then(Value::as_object_mut);
    let nodes = nodes.into_iter().flat_map(|n| n.values_mut());
    let states = nodes.filter_map(|n| n.get_mut("state").and_then(Value::as_object_mut));
    for state in states.flat_map(|s| s.values_mut()) {
        let unit = unit_of(state).to_string();
        for key in ["min", "max"] {
            if let Some(x) = state.get_mut(key).filter(|x| x.is_number()) {
                *x = json!(format!("{x} {unit}"));
            }
        }
    }
}

/// The nodes and links of a thing.
fn parts(thing: &Value) -> Vec<&Value> {
    let nodes = thing["nodes"].as_object();
    let nodes = nodes.into_iter().flat_map(|n| n.values());
    nodes.chain(list(thing, "links")).collect()
}

/// The unit behind the number: `"3 m"`, `{"value": "3 m", ...}`; "1" without one.
fn unit_of(v: &Value) -> &str {
    let v = v.get("value").unwrap_or(v);
    let unit = v.as_str().and_then(|t| t.trim().split_once(' '));
    unit.map_or("1", |(_, unit)| unit.trim())
}

/// The list under a key, or the value itself under an empty one; empty if there is none.
fn list<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    let v = if key.is_empty() { v } else { &v[key] };
    v.as_array().map_or(&[], Vec::as_slice)
}

fn text(v: &Value) -> &str {
    v.as_str().unwrap_or_else(|| panic!("no text: {v}"))
}

fn number(v: &Value) -> f64 {
    v.as_f64().unwrap_or_else(|| panic!("no number: {v}"))
}

/// A whole number; Python wrote some of them as 1800000.0.
fn ms(v: &Value) -> Ms {
    v.as_i64().unwrap_or_else(|| {
        let x = number(v);
        assert_eq!(x.fract(), 0.0, "no whole number: {v}");
        x as Ms
    })
}
