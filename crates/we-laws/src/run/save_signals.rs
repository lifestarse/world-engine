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
mod tests {
    use super::super::bind::Send;
    use super::*;
    use crate::{check, Sources};
    use std::sync::Arc;

    const ONE: &str = "l1@x.n!0";
    const GONE: &str = "l2@x.n!0";
    const BELL: &str = "l1@x.n!1";

    fn book(change: &dyn Fn(&mut Value)) -> (Arc<Book>, crate::thing::Thing) {
        let mut book = json!({
            "words": {"tick": ["1", "how often"], "tilt": ["1", "how it stands"]},
            "carriers": {
                "puff": {"sends": {"vim": "J"}, "num": {"v0": "10 m s^-1"}, "speed": "v0",
                         "feel": {"lean": "zest*b.tilt", "zest": "vim/r^2"}, "reads": {"b.tilt": "1"}},
                "hum": {"sends": {"tone": "s^-1"}, "num": {"v0": "10 m s^-1"}, "speed": "v0"}
            },
            "laws": [{"id": "l1", "on": ["a"], "every": "60 s", "do": [{"state": "a.tick", "by": "1"}]}]
        });
        change(&mut book);
        let things = json!({"x": {"nodes": {
            "n": {"state": {"tick": 0}},
            "o": {"par": {"tilt": "0.5"}},
            "p": {"par": {"tilt": "0.5"}},
            "yard": {"outside": true}
        }}});
        let mut s = Sources::default();
        s.add("book", &book.to_string()).unwrap();
        s.add("things", &things.to_string()).unwrap();
        let c = check(&s, false);
        assert!(c.ok(), "{:?}", c.first_fault());
        (Arc::new(c.book.unwrap()), c.things["x"].clone())
    }

    /// Two hearers and no signals, at 1000 ms.
    fn quiet() -> World {
        let (book, thing) = book(&|_| {});
        let mut w = World::new(Arc::clone(&book), World::TOLERANCE).unwrap();
        w.place("x", &thing).unwrap();
        for (node, id) in [("x.o", "puff"), ("x.o", "hum"), ("x.p", "puff")] {
            w.places.ear(&book, &mut w.stores, node, id).unwrap();
        }
        w.now_ms = 1000;
        w
    }

    fn two(a: &str, b: &str) -> (String, String) {
        (a.to_string(), b.to_string())
    }

    fn comes(id: &str, number: u64, emitter: &str, pulse: bool, felt: &[f64]) -> (Due, Arrival) {
        let due = Due {
            at_ms: 1500,
            node: "x.o".to_string(),
            carrier: id.to_string(),
            number,
        };
        let arrival = Arrival {
            emitter: emitter.to_string(),
            pulse,
            felt: felt.to_vec(),
        };
        (due, arrival)
    }

    /// After the signals were written past their methods.
    fn list_again(w: &mut World) {
        let s = &w.signals;
        let (senders, hearers) = (&s.senders_before, &s.hearers_before);
        w.signals.lists = Lists::of(&w.places, &s.air, &s.way, senders, hearers);
    }

    /// Something in every part: what lasts, a pulse, one whose law is gone and whose end is on its way.
    fn loud() -> World {
        let mut w = quiet();
        let air = |id: &str, sent: f64, pulse_ms: Option<Ms>, peak: f64| Air {
            carrier: id.to_string(),
            from: "x.n".to_string(),
            sent: vec![sent],
            pulse_ms,
            peak: vec![peak],
        };
        let path = Path {
            r_m: 2.5,
            to_m: [-0.0, 2.5, 0.0],
            words: vec![0.5],
        };
        let puff_at = |node: &str| (ONE.to_string(), node.to_string(), "puff".to_string());
        let heard = |path: Option<Path>, loud: bool| Heard {
            path,
            loud,
            delay_ms: 250,
        };
        w.signals = Signals {
            next: u64::MAX,
            air: BTreeMap::from([
                (ONE.to_string(), air("puff", 5.0, None, 7.0)),
                (BELL.to_string(), air("hum", 3.0, Some(1000), 0.0)),
            ])
            .into(),
            way: BTreeMap::from([
                comes("puff", 3, ONE, false, &[2.0, 1.0]),
                comes("puff", 4, GONE, false, &[0.0, -0.0]),
                comes("hum", 5, BELL, true, &[-0.0]),
                comes("hum", u64::MAX - 1, BELL, true, &[3.0]),
            ])
            .into(),
            heard: BTreeMap::from([
                (puff_at("x.o"), heard(Some(path), true)),
                (puff_at("x.p"), heard(None, false)),
            ])
            .into(),
            got: BTreeMap::from([(
                two("x.o", "puff"),
                BTreeMap::from([
                    (ONE.to_string(), vec![1.0, 2.0]),
                    (GONE.to_string(), vec![0.5, -1.0]),
                ]),
            )])
            .into(),
            strides: BTreeMap::from([("x.o".to_string(), 0.25)]).into(),
            // The end was told at this very instant, and news that would come later went for it.
            senders_before: BTreeMap::from([
                (
                    two(GONE, "puff"),
                    SenderBefore {
                        at_ms: 1000,
                        air: Some(air("puff", 4.0, None, 6.0)),
                    },
                ),
                (
                    two(ONE, "puff"),
                    SenderBefore {
                        at_ms: 1000,
                        air: None,
                    },
                ),
            ])
            .into(),
            hearers_before: BTreeMap::from([(
                (GONE.to_string(), "x.o".to_string(), "puff".to_string()),
                HearerBefore {
                    at_ms: 1000,
                    heard: Some(heard(None, true)),
                    due_ms: Some(1500),
                    overtaken: vec![(
                        Due {
                            at_ms: 1600,
                            node: "x.o".to_string(),
                            carrier: "puff".to_string(),
                            number: 2,
                        },
                        vec![0.25, 0.5],
                    )],
                },
            )])
            .into(),
            lists: Lists::default(),
        };
        list_again(&mut w);
        set_words(&mut w).unwrap();
        w
    }

    /// Only what is left of a law that is gone, so that the book itself sends nothing.
    fn ending() -> World {
        let mut w = loud();
        w.signals.air.clear();
        w.signals.heard.clear();
        w.signals.strides.clear();
        let way = w.signals.way.iter().filter(|(_, a)| a.emitter != ONE);
        let way: BTreeMap<Due, Arrival> = way.map(|(d, a)| (d.clone(), a.clone())).collect();
        w.signals.way = way.into();
        w.signals.got = BTreeMap::from([(
            two("x.o", "puff"),
            BTreeMap::from([(GONE.to_string(), vec![0.5, -1.0])]),
        )])
        .into();
        list_again(&mut w);
        set_words(&mut w).unwrap();
        w
    }

    fn saved(w: &World) -> Value {
        serde_json::from_str(&w.save().unwrap()).unwrap()
    }

    fn read_again(w: &World, v: &Value) -> Result<Signals> {
        let told = BTreeSet::from(["puff".to_string(), "hum".to_string()]);
        read(&w.book, &told, &w.places, w.now_ms, v)
    }

    #[test]
    fn all_parts_come_back_with_the_same_bits() {
        let w = loud();
        let v = saved(&w);
        let back = read_again(&w, &v["signals"]).unwrap();
        assert_eq!(back, w.signals);
        // 0 and -0 are equal as numbers, but not as texts.
        assert_eq!(to_json(&w.book, &back).unwrap(), v["signals"]);
        assert_eq!(v["signals"]["heard"][0]["path"]["to"]["x"], hex(-0.0));
        // The pair of equal instants stands in the order in which it arrives.
        let numbers = v["signals"]["way"].as_array().unwrap().iter();
        let numbers: Vec<u64> = numbers.map(|a| a["number"].as_u64().unwrap()).collect();
        assert_eq!(numbers, [5, u64::MAX - 1, 3, 4]);
        // By name, whatever the order in the carrier.
        let felt = json!({"zest": hex(1.0), "lean": hex(2.0)});
        assert_eq!(v["signals"]["got"][0]["of"][0]["felt"], felt);
        let show = |text: &str| w.book.units.show(&w.book.units.parse(text).unwrap());
        let told = json!({
            "sends": {"vim": show("J")}, "reads": {"b.tilt": "1"},
            "feels": {"zest": show("J m^-2"), "lean": show("J m^-2")}
        });
        assert_eq!(v["carriers"]["puff"], told);
        assert_eq!(v["nodes"]["x.o"]["gets"], json!(["hum", "puff"]));
    }

    #[test]
    fn what_was_heard_of_a_carrier_that_is_not_sent_any_more_is_not_saved() {
        let mut w = loud();
        let mut told = w.signals.heard.keys().next().cloned().unwrap();
        told.2 = "hum".to_string();
        let row = w.signals.heard.values().next().cloned().unwrap();
        w.signals.heard.insert(told, row);
        let why = w.save().unwrap_err().to_string();
        assert!(why.contains("which does not send it any more"), "{why}");
    }

    #[test]
    fn a_world_with_signals_opens_and_is_the_same() {
        let w = ending();
        let text = w.save().unwrap();
        let back = World::load(Arc::clone(&w.book), &text).unwrap();
        assert_eq!(back.signals, w.signals);
        assert_eq!(back.save().unwrap(), text);
    }

    #[test]
    fn signals_that_do_not_fit_each_other_are_refused() {
        let w = loud();
        let good = saved(&w)["signals"].clone();
        let broken = |says: &str, change: &dyn Fn(&mut Value)| {
            let mut v = good.clone();
            change(&mut v);
            let why = read_again(&w, &v).unwrap_err().to_string();
            assert!(why.contains(says), "{says}: {why}");
        };
        let remove = |v: &mut Value, key: &str| {
            v.as_object_mut().unwrap().remove(key);
        };
        // In the order of the maps: 0 and 1 are pulses of hum, 2 lasts, 3 is an end.
        broken("missing heard", &|v| remove(v, "heard"));
        broken("next must be a whole number", &|v| v["next"] = json!(-1));
        broken("colour", &|v| v["way"][0]["colour"] = json!(1));
        broken("missing lean", &|v| {
            remove(&mut v["way"][2]["felt"], "lean")
        });
        broken("does not know \"wet\"", &|v| {
            v["air"][0]["sent"]["wet"] = json!(hex(1.0));
        });
        broken("16 hex digits", &|v| {
            v["air"][0]["peak"]["vim"] = json!("1")
        });
        broken("missing b.tilt", &|v| {
            remove(&mut v["heard"][0]["path"]["words"], "b.tilt");
        });
        broken("r must not be below 0", &|v| {
            v["heard"][0]["path"]["r"] = json!(hex(-1.0));
        });
        broken("which is no node", &|v| v["way"][0]["node"] = json!("x.q"));
        broken("which is no node", &|v| v["air"][0]["from"] = json!("x.q"));
        broken("does not hear hum", &|v| {
            v["way"][0]["node"] = json!("x.p");
        });
        broken("does not hear puff", &|v| {
            v["heard"][1]["node"] = json!("x.n");
        });
        broken("whose units are not told", &|v| {
            v["way"][0]["carrier"] = json!("smoke");
        });
        for name in ["l1@x.n", "!0", "l1@x.n!", "l1@x.n!+1", "l1@x.n!01"] {
            broken("is no name of a sender", &|v| {
                v["way"][0]["emitter"] = json!(name);
            });
        }
        broken("it is 1000 ms already", &|v| {
            v["way"][0]["at_ms"] = json!(999);
        });
        let mut now = good.clone();
        now["way"][0]["at_ms"] = json!(1000);
        assert_eq!(read_again(&w, &now).unwrap().way.len(), 4);
        broken("pulse_ms must be a whole number", &|v| {
            v["air"][1]["pulse_ms"] = json!(1001);
        });
        broken("the next one gets 5", &|v| v["next"] = json!(5));
        broken("two signals on their way have the number 3", &|v| {
            v["way"][0]["number"] = json!(3);
        });
        for (part, says) in [
            ("air", "is in the air twice"),
            ("heard", "twice"),
            ("got", "stands there twice"),
        ] {
            broken(says, &|v| {
                let first = v[part][0].clone();
                v[part].as_array_mut().unwrap().push(first);
            });
        }
        broken("feels l1@x.n!0 twice", &|v| {
            let first = v["got"][0]["of"][0].clone();
            v["got"][0]["of"].as_array_mut().unwrap().push(first);
        });
        broken("missing strides", &|v| remove(v, "strides"));
        broken("how far x.q may go", &|v| {
            v["strides"]["x.q"] = json!(hex(1.0));
        });
        broken("must be above 0", &|v| {
            v["strides"]["x.o"] = json!(hex(0.0));
        });
        broken("of nobody", &|v| v["got"][0]["of"] = json!([]));
        broken("missing senders_before", &|v| remove(v, "senders_before"));
        broken("missing hearers_before", &|v| remove(v, "hearers_before"));
        for (part, says) in [
            ("senders_before", "sent before stands there twice"),
            ("hearers_before", "is not free"),
        ] {
            broken(says, &|v| {
                let first = v[part][0].clone();
                v[part].as_array_mut().unwrap().push(first);
            });
        }
        broken("at_ms must be a whole number from 0 to 1000", &|v| {
            v["senders_before"][0]["at_ms"] = json!(1001);
        });
        broken("at_ms must be a whole number from 0 to 1000", &|v| {
            v["hearers_before"][0]["at_ms"] = json!(1001);
        });
        broken("sent from x.q, which is no node", &|v| {
            v["senders_before"][1]["air"]["from"] = json!("x.q");
        });
        broken("but that is not on its way", &|v| {
            v["hearers_before"][0]["due_ms"] = json!(1501);
        });
        broken("nothing overtook what comes to x.o at 1499 ms", &|v| {
            v["hearers_before"][0]["overtaken"][0]["at_ms"] = json!(1499);
        });
        broken("has the number 3, which is not free", &|v| {
            v["hearers_before"][0]["overtaken"][0]["number"] = json!(3);
        });
        broken("sends nothing that lasts", &|v| {
            v["heard"][0]["emitter"] = json!(BELL);
        });
        broken("sends nothing that lasts", &|v| {
            v["heard"][0]["emitter"] = json!(GONE);
        });
        broken("no end is on its way", &|v| {
            v["way"].as_array_mut().unwrap().pop();
        });
        broken("never ends", &|v| {
            v["way"][3]["felt"]["lean"] = json!(hex(1.0));
        });
    }

    #[test]
    fn a_text_that_does_not_fit_its_world_is_refused() {
        let w = ending();
        let good = saved(&w);
        let refused = |book: &Arc<Book>, says: &str, change: &dyn Fn(&mut Value)| {
            let mut v = good.clone();
            change(&mut v);
            match World::load(Arc::clone(book), &v.to_string()) {
                Err(LawsError::Save(why)) => assert!(why.contains(says), "{says}: {why}"),
                Err(other) => panic!("{says}: {other}"),
                Ok(_) => panic!("{says}: it was opened"),
            }
        };
        let broken = |says: &str, change: &dyn Fn(&mut Value)| refused(&w.book, says, change);
        broken("is not what the signals there make", &|v| {
            v["stores"]["x.o.gets.puff.zest"]["value"] = json!(hex(9.0));
        });
        broken("has no limits", &|v| {
            v["stores"]["x.o.gets.puff.zest"]["hi"] = json!(hex(9.0));
        });
        broken("the store x.o.gets.puff.lean is missing", &|v| {
            let stores = v["stores"].as_object_mut().unwrap();
            stores.remove("x.o.gets.puff.lean");
        });
        broken("a store of nothing that is there", &|v| {
            v["nodes"]["x.p"]["gets"] = json!([]);
        });
        broken("is named twice", &|v| {
            v["nodes"]["x.p"]["gets"] = json!(["puff", "puff"]);
        });
        broken("x.yard is outside", &|v| {
            v["nodes"]["x.yard"]["gets"] = json!(["puff"]);
        });
        broken("whose units are not told", &|v| {
            v["carriers"].as_object_mut().unwrap().remove("puff");
        });
        broken("other names or units under sends: vim in kg", &|v| {
            v["carriers"]["puff"]["sends"]["vim"] = json!("kg");
        });
        broken("the stride of x.o is missing, or it needs none", &|v| {
            v["signals"]["strides"]["x.o"] = json!(hex(1.0));
        });
        for (pulse_ms, says) in [
            (Value::Null, "a lasting puff from x.n, but no law does"),
            (json!(1000), "a pulse of puff from x.n, but no law does"),
        ] {
            broken(says, &|v| {
                v["signals"]["air"] = json!([{
                    "emitter": ONE, "carrier": "puff", "from": "x.n", "sent": {"vim": hex(5.0)},
                    "pulse_ms": pulse_ms, "peak": {"vim": hex(0.0)}
                }]);
            });
        }

        let (other, _) = book(&|b| {
            b["carriers"].as_object_mut().unwrap().remove("puff");
        });
        let says = "it needs the carrier puff, which is not in the book";
        refused(&other, says, &|_| {});
        let (other, _) = book(&|b| b["carriers"]["puff"]["sends"]["vim"] = json!("W"));
        refused(&other, "the carrier puff had other names or units", &|_| {});
        let (other, _) = book(&|b| {
            b["carriers"]["puff"]["feel"]["more"] = json!("vim");
        });
        refused(&other, "other names or units under feels", &|_| {});
        let (other, _) = book(&|b| {
            b["carriers"]["puff"]
                .as_object_mut()
                .unwrap()
                .remove("speed");
        });
        refused(&other, "has no speed in the book", &|_| {});
    }

    #[test]
    fn a_sender_is_known_by_its_law_carrier_node_and_sort() {
        let mut w = loud();
        let one = w.signals.air[ONE].clone();
        // The law of this book sends nothing.
        assert!(!still_sends(&w.binding, ONE, &one));
        assert_eq!(
            changed(&w.binding, &w.signals),
            BTreeSet::from(["l1".to_string()])
        );

        w.signals.air.remove(&BELL.to_string());
        let mut law = Bound::clone(w.binding.laws.named("l1@x.n").unwrap());
        law.pulse = Pulse::Running;
        law.sends.push(Send {
            carrier: "puff".to_string(),
            with: Vec::new(),
        });
        let laws = &mut Arc::make_mut(&mut w.binding).laws;
        laws.put("l1@x.n", Arc::new(law));
        assert!(still_sends(&w.binding, ONE, &one));
        assert!(changed(&w.binding, &w.signals).is_empty());
        assert!(!still_sends(&w.binding, BELL, &one));
        assert!(!still_sends(&w.binding, GONE, &one));
        for other in [
            Air {
                carrier: "hum".to_string(),
                ..one.clone()
            },
            Air {
                from: "x.o".to_string(),
                ..one.clone()
            },
            Air {
                pulse_ms: Some(1),
                ..one
            },
        ] {
            assert!(!still_sends(&w.binding, ONE, &other));
        }
        // A law that is gone changes nothing: its signals are ended when all is bound.
        let air = w.signals.air[ONE].clone();
        w.signals.air.remove(&ONE.to_string());
        w.signals.air.insert(GONE.to_string(), air);
        assert!(changed(&w.binding, &w.signals).is_empty());
    }

    #[test]
    fn words_are_the_sum_or_the_strongest() {
        let mut w = loud();
        let read = |w: &World| {
            let word = |felt: &str| {
                let name = format!("x.o.gets.puff.{felt}");
                w.stores.value(w.stores.find(&name).unwrap())
            };
            (word("zest"), word("lean"))
        };
        assert_eq!(read(&w), (1.5, 1.0));
        w.book = book(&|b| b["carriers"]["puff"]["joins"] = json!("max")).0;
        set_words(&mut w).unwrap();
        assert_eq!(read(&w), (1.0, 2.0));
        w.signals.got.clear();
        set_words(&mut w).unwrap();
        assert_eq!(read(&w), (0.0, 0.0));
    }

    #[test]
    fn who_hears_only_since_the_opening_is_a_new_hearer() {
        let mut w = quiet();
        let before = w.places.clone();
        let book = Arc::clone(&w.book);
        w.places.ear(&book, &mut w.stores, "x.p", "hum").unwrap();
        assert_ne!(w.places, before);
        forget_new_ears(&mut w.places, &before).unwrap();
        assert_eq!(w.places, before);
        // The store is found again.
        let stores = w.stores.len();
        w.places.ear(&book, &mut w.stores, "x.p", "hum").unwrap();
        assert_eq!(w.stores.len(), stores);
    }
}
