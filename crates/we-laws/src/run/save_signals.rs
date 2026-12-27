//! The signals of a world as text and back, for [`super::save`] and [`super::open`].
//!
//! Values stand under their names, not in a row, so a book that lists what is felt in another order still reads them right. The parts of
//! [`Signals`] whose keys are pairs or more are lists of rows in the order of the maps: no two texts are joined into one.
//!
//! **What an emitter may be.** While it is in the air a law of the book sends it. When its law is gone, only its end is left: what was
//! heard of it is still felt until zeros arrive, and what was sent before is still on its way.
use super::bind::{Binding, Bound, Pulse};
use super::open::{bits, exact, instant, wrong};
use super::place::Places;
use super::save::hex;
use super::signal::{Air, Arrival, Due, Heard, HearerBefore, Lists, Path, SenderBefore, Signals};
use super::world::World;
use super::Ms;
use crate::book::scope::AXES;
use crate::book::{Book, Carrier};
use crate::error::{LawsError, Result};
use crate::json::Row;
use crate::unit::Dim;
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet};

const CARRIER_KEYS: [&str; 3] = ["sends", "feels", "reads"];
const SIGNAL_KEYS: [&str; 8] = [
    "next",
    "air",
    "way",
    "heard",
    "got",
    "strides",
    "senders_before",
    "hearers_before",
];
const AIR_KEYS: [&str; 6] = ["emitter", "carrier", "from", "sent", "pulse_ms", "peak"];
const WAY_KEYS: [&str; 7] = [
    "at_ms", "node", "carrier", "number", "emitter", "pulse", "felt",
];
const HEARD_KEYS: [&str; 5] = ["emitter", "node", "path", "loud", "delay_ms"];
const PATH_KEYS: [&str; 3] = ["r", "to", "words"];
const GOT_KEYS: [&str; 3] = ["node", "carrier", "of"];
const FELT_KEYS: [&str; 2] = ["emitter", "felt"];
const SENDER_BEFORE_KEYS: [&str; 4] = ["emitter", "carrier", "at_ms", "air"];
const AIR_BEFORE_KEYS: [&str; 3] = ["from", "sent", "peak"];
const HEARER_BEFORE_KEYS: [&str; 7] = [
    "emitter",
    "node",
    "carrier",
    "at_ms",
    "heard",
    "due_ms",
    "overtaken",
];
const HEARD_BEFORE_KEYS: [&str; 3] = ["path", "loud", "delay_ms"];
const OVERTAKEN_KEYS: [&str; 3] = ["at_ms", "number", "felt"];

/// The names of what is felt, in the order of the carrier.
pub(super) fn felt(c: &Carrier) -> impl Iterator<Item = &String> + '_ {
    c.feel.iter().map(|(name, _, _)| name)
}

// ---- to text ----

/// The carriers that some part of the signals names.
pub(super) fn named(signals: &Signals) -> BTreeSet<&str> {
    let air = signals.air.values().map(|a| a.carrier.as_str());
    let way = signals.way.keys().map(|d| d.carrier.as_str());
    let got = signals.got.keys().map(|(_, id)| id.as_str());
    let senders = signals.senders_before.keys().map(|(_, id)| id.as_str());
    let hearers = signals.hearers_before.keys().map(|(_, _, id)| id.as_str());
    let all = air.chain(way).chain(got);
    all.chain(senders).chain(hearers).collect()
}

/// What these carriers send, make felt and read, each name with its unit.
pub(super) fn carriers_json(book: &Book, ids: &BTreeSet<&str>) -> Result<Value> {
    let mut out = Map::new();
    for id in ids {
        let [sends, feels, reads] = units_of(book, known(book, id)?);
        let row = json!({"sends": sends, "feels": feels, "reads": reads});
        out.insert((*id).to_string(), row);
    }
    Ok(Value::Object(out))
}

/// In the order of [`CARRIER_KEYS`]: by name, the unit.
fn units_of(book: &Book, c: &Carrier) -> [BTreeMap<String, String>; 3] {
    let one = |(name, dim): (&String, &Dim)| (name.clone(), book.units.show(dim));
    [
        c.sends.iter().map(one).collect(),
        c.feel
            .iter()
            .map(|(name, _, dim)| one((name, dim)))
            .collect(),
        c.reads.iter().map(one).collect(),
    ]
}

pub(super) fn to_json(book: &Book, signals: &Signals) -> Result<Value> {
    let mut air = Vec::new();
    for (emitter, a) in &signals.air {
        let c = known(book, &a.carrier)?;
        air.push(json!({
            "emitter": emitter, "carrier": a.carrier, "from": a.from,
            "sent": values(c, c.sends.keys(), &a.sent)?, "pulse_ms": a.pulse_ms,
            "peak": values(c, c.sends.keys(), &a.peak)?,
        }));
    }
    let mut way = Vec::new();
    for (due, a) in &signals.way {
        let c = known(book, &due.carrier)?;
        way.push(json!({
            "at_ms": due.at_ms, "node": due.node, "carrier": due.carrier, "number": due.number,
            "emitter": a.emitter, "pulse": a.pulse, "felt": values(c, felt(c), &a.felt)?,
        }));
    }
    let mut heard = Vec::new();
    for ((emitter, node, id), h) in &signals.heard {
        // The row does not name the carrier, for it is that of the emitter.
        if signals.air.get(emitter).is_none_or(|a| a.carrier != *id) {
            let why = format!("{node} was told {id} of {emitter}, which does not send it any more");
            return Err(LawsError::why(why));
        }
        let path = match &h.path {
            Some(p) => path_json(known(book, id)?, p)?,
            None => Value::Null,
        };
        heard.push(json!({
            "emitter": emitter, "node": node, "path": path, "loud": h.loud, "delay_ms": h.delay_ms,
        }));
    }
    let mut got = Vec::new();
    for ((node, id), from) in signals.got.iter().filter(|(_, from)| !from.is_empty()) {
        let c = known(book, id)?;
        let mut of = Vec::new();
        for (emitter, xs) in from {
            of.push(json!({"emitter": emitter, "felt": values(c, felt(c), xs)?}));
        }
        got.push(json!({"node": node, "carrier": id, "of": of}));
    }
    let strides = signals.strides.iter();
    let strides: BTreeMap<&String, String> = strides.map(|(n, m)| (n, hex(*m))).collect();
    Ok(json!({
        "next": signals.next, "air": air, "way": way, "heard": heard, "got": got, "strides": strides,
        "senders_before": senders_before_json(book, signals)?,
        "hearers_before": hearers_before_json(book, signals)?,
    }))
}

fn senders_before_json(book: &Book, signals: &Signals) -> Result<Vec<Value>> {
    let mut out = Vec::new();
    for ((emitter, id), before) in &signals.senders_before {
        let c = known(book, id)?;
        let air = match &before.air {
            Some(a) => json!({
                "from": a.from, "sent": values(c, c.sends.keys(), &a.sent)?,
                "peak": values(c, c.sends.keys(), &a.peak)?,
            }),
            None => Value::Null,
        };
        out.push(json!({"emitter": emitter, "carrier": id, "at_ms": before.at_ms, "air": air}));
    }
    Ok(out)
}

fn hearers_before_json(book: &Book, signals: &Signals) -> Result<Vec<Value>> {
    let mut out = Vec::new();
    for ((emitter, node, id), before) in &signals.hearers_before {
        let c = known(book, id)?;
        let heard = match &before.heard {
            Some(h) => {
                let path = h.path.as_ref().map(|p| path_json(c, p)).transpose()?;
                json!({"path": path, "loud": h.loud, "delay_ms": h.delay_ms})
            }
            None => Value::Null,
        };
        let mut overtaken = Vec::new();
        for (due, xs) in &before.overtaken {
            let felt = values(c, felt(c), xs)?;
            overtaken.push(json!({"at_ms": due.at_ms, "number": due.number, "felt": felt}));
        }
        out.push(json!({
            "emitter": emitter, "node": node, "carrier": id, "at_ms": before.at_ms, "heard": heard,
            "due_ms": before.due_ms, "overtaken": overtaken,
        }));
    }
    Ok(out)
}

fn path_json(c: &Carrier, p: &Path) -> Result<Value> {
    let to: BTreeMap<&str, String> = AXES.into_iter().zip(p.to_m.map(hex)).collect();
    let words = values(c, c.reads.keys(), &p.words)?;
    Ok(json!({"r": hex(p.r_m), "to": to, "words": words}))
}

fn known<'a>(book: &'a Book, id: &str) -> Result<&'a Carrier> {
    let c = book.carriers.get(id);
    c.ok_or_else(|| LawsError::why(format!("there is no carrier {id} in the book")))
}

/// Numbers under their names.
fn values<'a>(c: &Carrier, names: impl Iterator<Item = &'a String>, xs: &[f64]) -> Result<Value> {
    let names: Vec<&String> = names.collect();
    if names.len() != xs.len() {
        return Err(LawsError::why(format!(
            "carrier {}: {} values for {} names",
            c.id,
            xs.len(),
            names.len()
        )));
    }
    let all = names.into_iter().zip(xs);
    let all = all.map(|(name, x)| (name.clone(), Value::String(hex(*x))));
    Ok(Value::Object(all.collect()))
}

// ---- from text ----

/// The carriers of the save are those of the book, in every name and unit. Gives their names.
pub(super) fn check_carriers(book: &Book, top: &Row<'_>) -> Result<BTreeSet<String>> {
    let mut out = BTreeSet::new();
    for (id, v) in top.pairs("carriers")? {
        let at = format!("carrier {id}");
        let row = exact(&at, v, &CARRIER_KEYS)?;
        let Some(c) = book.carriers.get(id) else {
            return wrong(format!(
                "it needs the carrier {id}, which is not in the book"
            ));
        };
        for (key, is) in CARRIER_KEYS.into_iter().zip(units_of(book, c)) {
            let mut was = BTreeMap::new();
            for (name, unit) in row.pairs(key)? {
                let Some(unit) = unit.as_str() else {
                    return Err(row.fault(format!("the unit of {name} must be a text")));
                };
                was.insert(name.to_string(), unit.to_string());
            }
            if was != is {
                return wrong(format!(
                    "the carrier {id} had other names or units under {key}: {}; the book says {}",
                    listed(&was),
                    listed(&is)
                ));
            }
        }
        out.insert(id.to_string());
    }
    Ok(out)
}

/// `over in J m^-2, wind in m s^-1`, or `nothing`.
fn listed(units: &BTreeMap<String, String>) -> String {
    if units.is_empty() {
        return "nothing".to_string();
    }
    let all: Vec<String> = units.iter().map(|(n, u)| format!("{n} in {u}")).collect();
    all.join(", ")
}

/// Reads the signals. `told` are the carriers that were compared with the book.
pub(super) fn read(
    book: &Book,
    told: &BTreeSet<String>,
    places: &Places,
    now_ms: Ms,
    v: &Value,
) -> Result<Signals> {
    let top = exact("the signals", v, &SIGNAL_KEYS)?;
    let r = Reader {
        book,
        told,
        places,
        now_ms,
    };
    let air = r.air(&top)?;
    let next = whole(&top, "next")?;
    let way = r.way(&top, next)?;
    let senders_before = r.senders_before(&top)?;
    let hearers_before = r.hearers_before(&top, next, &way)?;
    let out = Signals {
        next,
        lists: Lists::of(places, &air, &way, &senders_before, &hearers_before),
        senders_before: senders_before.into(),
        hearers_before: hearers_before.into(),
        way: way.into(),
        heard: r.heard(&top, &air)?.into(),
        got: r.got(&top)?.into(),
        strides: r.strides(&top)?.into(),
        air: air.into(),
    };
    check_ends(&out)?;
    check_before(&out)?;
    Ok(out)
}

/// What [`Signals::got`] holds.
type Got = BTreeMap<(String, String), BTreeMap<String, Vec<f64>>>;

struct Reader<'a> {
    book: &'a Book,
    told: &'a BTreeSet<String>,
    places: &'a Places,
    now_ms: Ms,
}

impl Reader<'_> {
    fn air(&self, top: &Row<'_>) -> Result<BTreeMap<String, Air>> {
        let mut out = BTreeMap::new();
        for v in top.list("air")? {
            let row = exact("a signal in the air", v, &AIR_KEYS)?;
            let emitter = emitter(&row)?;
            let id = row.str("carrier")?;
            let c = self.carrier(id)?;
            let from = row.str("from")?;
            if !self.places.nodes.contains_key(from) {
                return wrong(format!("{emitter} sends from {from}, which is no node"));
            }
            let pulse_ms = match row.need("pulse_ms")? {
                Value::Null => None,
                _ => Some(instant(&row, "pulse_ms", self.now_ms)?),
            };
            let a = Air {
                carrier: id.to_string(),
                from: from.to_string(),
                sent: numbers(&row, "sent", c.sends.keys())?,
                pulse_ms,
                peak: numbers(&row, "peak", c.sends.keys())?,
            };
            if out.insert(emitter.clone(), a).is_some() {
                return wrong(format!("{emitter} is in the air twice"));
            }
        }
        Ok(out)
    }

    fn way(&self, top: &Row<'_>, next: u64) -> Result<BTreeMap<Due, Arrival>> {
        let mut out = BTreeMap::new();
        let mut numbers_seen = BTreeSet::new();
        for v in top.list("way")? {
            let row = exact("a signal on its way", v, &WAY_KEYS)?;
            let id = row.str("carrier")?;
            let c = self.carrier(id)?;
            let node = self.hearer(row.str("node")?, id)?;
            let at_ms = instant(&row, "at_ms", Ms::MAX)?;
            // One of this very ms is there if an error stopped the world among the arrivals; it comes first.
            if at_ms < self.now_ms {
                return wrong(format!(
                    "a signal comes to {node} at {at_ms} ms, but it is {} ms already",
                    self.now_ms
                ));
            }
            let number = whole(&row, "number")?;
            if number >= next {
                return wrong(format!(
                    "a signal on its way has the number {number}, but the next one gets {next}"
                ));
            }
            if !numbers_seen.insert(number) {
                return wrong(format!("two signals on their way have the number {number}"));
            }
            let due = Due {
                at_ms,
                node,
                carrier: id.to_string(),
                number,
            };
            let arrival = Arrival {
                emitter: emitter(&row)?,
                pulse: row.flag("pulse")?,
                felt: numbers(&row, "felt", felt(c))?,
            };
            out.insert(due, arrival);
        }
        Ok(out)
    }

    fn heard(
        &self,
        top: &Row<'_>,
        air: &BTreeMap<String, Air>,
    ) -> Result<BTreeMap<(String, String, String), Heard>> {
        let mut out = BTreeMap::new();
        for v in top.list("heard")? {
            let row = exact("a signal heard", v, &HEARD_KEYS)?;
            let emitter = emitter(&row)?;
            let Some(a) = air.get(&emitter).filter(|a| a.pulse_ms.is_none()) else {
                return wrong(format!("{emitter} is heard, but sends nothing that lasts"));
            };
            let c = self.carrier(&a.carrier)?;
            let node = self.hearer(row.str("node")?, &a.carrier)?;
            let path = match row.need("path")? {
                Value::Null => None,
                v => Some(path(c, v)?),
            };
            let h = Heard {
                path,
                loud: row.flag("loud")?,
                delay_ms: instant(&row, "delay_ms", Ms::MAX)?,
            };
            let key = (emitter, node, a.carrier.clone());
            if out.contains_key(&key) {
                return wrong(format!("{} hears {} twice", key.1, key.0));
            }
            out.insert(key, h);
        }
        Ok(out)
    }

    /// What senders told before the instant at which they told something else.
    fn senders_before(&self, top: &Row<'_>) -> Result<BTreeMap<(String, String), SenderBefore>> {
        let mut out = BTreeMap::new();
        for v in top.list("senders_before")? {
            let row = exact("what was sent before", v, &SENDER_BEFORE_KEYS)?;
            let emitter = emitter(&row)?;
            let id = row.str("carrier")?;
            let c = self.carrier(id)?;
            let air = match row.need("air")? {
                Value::Null => None,
                v => {
                    let air = exact("what was sent before", v, &AIR_BEFORE_KEYS)?;
                    let from = air.str("from")?;
                    if !self.places.nodes.contains_key(from) {
                        return wrong(format!("{emitter} sent from {from}, which is no node"));
                    }
                    Some(Air {
                        carrier: id.to_string(),
                        from: from.to_string(),
                        sent: numbers(&air, "sent", c.sends.keys())?,
                        pulse_ms: None,
                        peak: numbers(&air, "peak", c.sends.keys())?,
                    })
                }
            };
            let before = SenderBefore {
                at_ms: instant(&row, "at_ms", self.now_ms)?,
                air,
            };
            let key = (emitter, id.to_string());
            if out.contains_key(&key) {
                return wrong(format!("what {} sent before stands there twice", key.0));
            }
            out.insert(key, before);
        }
        Ok(out)
    }

    /// What hearers were told before the instant at which they were told anew.
    fn hearers_before(
        &self,
        top: &Row<'_>,
        next: u64,
        way: &BTreeMap<Due, Arrival>,
    ) -> Result<BTreeMap<(String, String, String), HearerBefore>> {
        let mut out = BTreeMap::new();
        let mut numbers_seen: BTreeSet<u64> = way.keys().map(|due| due.number).collect();
        for v in top.list("hearers_before")? {
            let row = exact("what was heard before", v, &HEARER_BEFORE_KEYS)?;
            let emitter = emitter(&row)?;
            let id = row.str("carrier")?;
            let c = self.carrier(id)?;
            let node = self.hearer(row.str("node")?, id)?;
            let heard = match row.need("heard")? {
                Value::Null => None,
                v => {
                    let heard = exact("what was heard before", v, &HEARD_BEFORE_KEYS)?;
                    Some(Heard {
                        path: match heard.need("path")? {
                            Value::Null => None,
                            v => Some(path(c, v)?),
                        },
                        loud: heard.flag("loud")?,
                        delay_ms: instant(&heard, "delay_ms", Ms::MAX)?,
                    })
                }
            };
            let due_ms = match row.need("due_ms")? {
                Value::Null => None,
                _ => Some(instant(&row, "due_ms", Ms::MAX)?),
            };
            let mut overtaken = Vec::new();
            for v in row.list("overtaken")? {
                let old = exact("a signal that was overtaken", v, &OVERTAKEN_KEYS)?;
                let at_ms = instant(&old, "at_ms", Ms::MAX)?;
                if due_ms.is_none_or(|ms| at_ms < ms) {
                    return wrong(format!(
                        "nothing overtook what comes to {node} at {at_ms} ms"
                    ));
                }
                let number = whole(&old, "number")?;
                if number >= next || !numbers_seen.insert(number) {
                    return wrong(format!(
                        "a signal that was overtaken has the number {number}, which is not free"
                    ));
                }
                let due = Due {
                    at_ms,
                    node: node.clone(),
                    carrier: id.to_string(),
                    number,
                };
                overtaken.push((due, numbers(&old, "felt", felt(c))?));
            }
            let before = HearerBefore {
                at_ms: instant(&row, "at_ms", self.now_ms)?,
                heard,
                due_ms,
                overtaken,
            };
            let key = (emitter, node, id.to_string());
            if out.contains_key(&key) {
                return wrong(format!(
                    "what {} heard of {} before stands there twice",
                    key.1, key.0
                ));
            }
            out.insert(key, before);
        }
        Ok(out)
    }

    fn got(&self, top: &Row<'_>) -> Result<Got> {
        let mut out = BTreeMap::new();
        for v in top.list("got")? {
            let row = exact("what is felt", v, &GOT_KEYS)?;
            let id = row.str("carrier")?;
            let c = self.carrier(id)?;
            let node = self.hearer(row.str("node")?, id)?;
            let mut from = BTreeMap::new();
            for v in row.list("of")? {
                let one = exact("what is felt of one", v, &FELT_KEYS)?;
                let emitter = emitter(&one)?;
                let xs = numbers(&one, "felt", felt(c))?;
                if from.insert(emitter.clone(), xs).is_some() {
                    return wrong(format!("{node} feels {emitter} twice"));
                }
            }
            if from.is_empty() {
                return wrong(format!("{node} feels {id} of nobody"));
            }
            let key = (node, id.to_string());
            if out.contains_key(&key) {
                return wrong(format!("what {} feels of {id} stands there twice", key.0));
            }
            out.insert(key, from);
        }
        Ok(out)
    }

    fn strides(&self, top: &Row<'_>) -> Result<BTreeMap<String, f64>> {
        let row = Row::free("the strides", top.need("strides")?)?;
        let mut out = BTreeMap::new();
        for (node, _) in row.entries() {
            if !self.places.nodes.contains_key(node) {
                return wrong(format!("it says how far {node} may go, which is no node"));
            }
            let m = bits(&row, node)?;
            if !(m > 0.0) {
                return wrong(format!("the stride of {node} must be above 0"));
            }
            out.insert(node.to_string(), m);
        }
        Ok(out)
    }

    /// A carrier of a signal: compared with the book, and still able to travel.
    fn carrier(&self, id: &str) -> Result<&Carrier> {
        let Some(c) = self
            .book
            .carriers
            .get(id)
            .filter(|_| self.told.contains(id))
        else {
            return wrong(format!(
                "a signal of the carrier {id} is in it, whose units are not told"
            ));
        };
        if c.speed.is_none() {
            return wrong(format!(
                "a signal of the carrier {id} is in it, which has no speed in the book"
            ));
        }
        Ok(c)
    }

    fn hearer(&self, node: &str, carrier: &str) -> Result<String> {
        match self.places.nodes.get(node) {
            None => wrong(format!("a signal reaches {node}, which is no node")),
            Some(n) if !n.gets.contains_key(carrier) => wrong(format!(
                "a signal reaches {node}, which does not hear {carrier}"
            )),
            Some(_) => Ok(node.to_string()),
        }
    }
}

fn path(c: &Carrier, v: &Value) -> Result<Path> {
    let row = exact("the path of a signal", v, &PATH_KEYS)?;
    let r_m = bits(&row, "r")?;
    if r_m < 0.0 {
        return Err(row.fault("r must not be below 0"));
    }
    let to = exact("the path of a signal", row.need("to")?, &AXES)?;
    let [x, y, z] = AXES;
    Ok(Path {
        r_m,
        to_m: [bits(&to, x)?, bits(&to, y)?, bits(&to, z)?],
        words: numbers(&row, "words", c.reads.keys())?,
    })
}

/// The numbers under exactly these names, in the order of the names.
fn numbers<'a>(
    row: &Row<'_>,
    key: &str,
    names: impl Iterator<Item = &'a String>,
) -> Result<Vec<f64>> {
    let names: Vec<&str> = names.map(String::as_str).collect();
    let there = exact(row.at, row.need(key)?, &names)?;
    names.iter().map(|name| bits(&there, name)).collect()
}

/// A whole number that may need all 64 bits.
fn whole(row: &Row<'_>, key: &str) -> Result<u64> {
    let x = row.need(key)?.as_u64();
    x.ok_or_else(|| row.fault(format!("{key} must be a whole number, not below 0")))
}

/// The name of an emitter, if it has the form of one.
fn emitter(row: &Row<'_>) -> Result<String> {
    let name = row.str("emitter")?;
    match law_and_send(name) {
        Some(_) => Ok(name.to_string()),
        None => wrong(format!("\"{name}\" is no name of a sender")),
    }
}

/// The parts of [`Bound::emitter`]: the key of the law, and the place among its sends.
fn law_and_send(emitter: &str) -> Option<(&str, usize)> {
    let (key, n) = emitter.rsplit_once('!')?;
    let place: usize = n.parse().ok()?;
    (!key.is_empty() && place.to_string() == n).then_some((key, place))
}

/// A lasting signal that is no longer in the air must have an end on its way wherever it is felt or will be. Else it would be felt for ever.
fn check_ends(signals: &Signals) -> Result<()> {
    let lasts = |emitter: &str, carrier: &str| {
        let air = signals.air.get(emitter);
        air.is_some_and(|a| a.pulse_ms.is_none() && a.carrier == carrier)
    };
    // Is the last that comes nothing? The order of the map is that of arrival.
    let mut last: BTreeMap<(&str, &str, &str), bool> = BTreeMap::new();
    for (due, a) in signals.way.iter().filter(|(_, a)| !a.pulse) {
        let key = (a.emitter.as_str(), due.node.as_str(), due.carrier.as_str());
        last.insert(key, a.felt.iter().all(|x| *x == 0.0));
    }
    for ((node, carrier), from) in &signals.got {
        for emitter in from.keys() {
            let ends = last.contains_key(&(emitter.as_str(), node.as_str(), carrier.as_str()));
            if !ends && !lasts(emitter, carrier) {
                return wrong(format!(
                    "{node} feels {carrier} of {emitter}, but nobody sends it and no end is on its way"
                ));
            }
        }
    }
    for ((emitter, node, carrier), nothing) in last {
        if !nothing && !lasts(emitter, carrier) {
            return wrong(format!(
                "{carrier} of {emitter} comes to {node} and never ends; nobody sends it"
            ));
        }
    }
    Ok(())
}

/// The news that is said to have gone out last is on its way.
fn check_before(signals: &Signals) -> Result<()> {
    let news = signals.way.iter().filter(|(_, a)| !a.pulse);
    let news = news.map(|(due, a)| (&a.emitter, &due.node, &due.carrier, due.at_ms));
    let news: BTreeSet<(&String, &String, &String, Ms)> = news.collect();
    for ((emitter, node, carrier), before) in &signals.hearers_before {
        let sent = before.due_ms.map(|ms| (emitter, node, carrier, ms));
        if sent.is_some_and(|sent| !news.contains(&sent)) {
            return wrong(format!(
                "{node} was told of {emitter} last, but that is not on its way"
            ));
        }
    }
    Ok(())
}

// ---- with the laws ----

fn law_of<'a>(binding: &'a Binding, emitter: &str) -> Option<(&'a Bound, usize)> {
    let (key, send) = law_and_send(emitter)?;
    let law: &Bound = binding.laws.named(key)?;
    Some((law, send))
}

/// Does a law in the binding still send this under this name: the same carrier from the same node, and still as a pulse or still as
/// what lasts?
pub(super) fn still_sends(binding: &Binding, emitter: &str, air: &Air) -> bool {
    law_of(binding, emitter).is_some_and(|(law, send)| {
        let lasting = law.pulse == Pulse::Running;
        law.site.a == air.from
            && lasting == air.pulse_ms.is_none()
            && law
                .sends
                .get(send)
                .is_some_and(|s| s.carrier == air.carrier)
    })
}

/// The laws (by id) that are still there, but no longer send what an emitter of theirs told last.
pub(super) fn changed(binding: &Binding, signals: &Signals) -> BTreeSet<String> {
    let other = signals.air.iter();
    let other = other.filter(|(emitter, air)| !still_sends(binding, emitter, air));
    let laws = other.filter_map(|(emitter, _)| law_of(binding, emitter));
    laws.map(|(law, _)| law.law.clone()).collect()
}

/// For a world opened with its own book: everything in the air is sent by a law, each word that arrives is that of the signals, and whoever goes by
/// somebody has a stride, and nobody else.
pub(super) fn check_bound(world: &World) -> Result<()> {
    for (emitter, air) in &world.signals.air {
        if !still_sends(&world.binding, emitter, air) {
            let sort = air.pulse_ms.map_or("a lasting", |_| "a pulse of");
            return wrong(format!(
                "{emitter} is said to send {sort} {} from {}, but no law does",
                air.carrier, air.from
            ));
        }
    }
    for node in world.places.nodes.values() {
        for (slot, x) in world.signals.words(&world.book, node)? {
            if world.stores.value(slot) != x {
                let name = world.stores.row(slot).map_or("", |r| r.name.as_str());
                return wrong(format!("{name} is not what the signals there make"));
            }
        }
    }
    let goers = world.binding.islands.iter().flat_map(|i| &i.ways.goers);
    let goers: BTreeSet<&String> = goers.map(|g| &g.node).collect();
    let strides: BTreeSet<&String> = world.signals.strides.keys().collect();
    if let Some(node) = goers.symmetric_difference(&strides).next() {
        return wrong(format!("the stride of {node} is missing, or it needs none"));
    }
    Ok(())
}

/// Works out all words that arrive from what is felt of each emitter. A book may now let the strongest count where the sum did.
pub(super) fn set_words(world: &mut World) -> Result<()> {
    let mut all = Vec::new();
    for node in world.places.nodes.values() {
        all.extend(world.signals.words(&world.book, node)?);
    }
    for (slot, x) in all {
        if world.stores.value(slot) != x {
            world.stores.set_state(slot, x)?;
        }
    }
    Ok(())
}

/// Before a grown book is bound: a node that hears a carrier only since the save was opened is to be told of all that lasts, like any
/// new hearer. So it must not count as one that heard before. Its stores stay and are found again.
pub(super) fn forget_new_ears(places: &mut Places, saved: &Places) -> Result<()> {
    let mut new = Vec::new();
    for (name, node) in &places.nodes {
        let before = saved.nodes.get(name);
        let ears = node.gets.keys();
        let ears = ears.filter(|id| before.is_none_or(|n| !n.gets.contains_key(*id)));
        new.extend(ears.map(|id| (name.clone(), id.clone())));
    }
    let mut new = new.iter();
    new.try_for_each(|(node, id)| places.deafen(node, id))
}

#[cfg(test)]
mod tests;
