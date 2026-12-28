//! Questions to a world that change nothing (`get`, `wakes`, `whynot` of kernel.py).
use super::bind::{Bound, Pulse, Site};
use super::gauge::{Gauge, Reader, Warmth, EMPTY};
use super::host::{self, Telling};
use super::place::{Link, Node};
use super::step::eval::{empty_payer, flags, rates, Flags, Point, Rest};
use super::step::sends::part_done;
use super::store::{SlotId, Stores};
use super::world::{listed, Nearly, Wakes, Why, World};
use super::Ms;
use crate::book::{Book, Law};
use crate::error::{LawsError, Result};
use crate::expr::run::Stop;
use crate::quantity::Quantity;
use crate::text::g;
use crate::unit::Dim;

/// A running row that does less than this share of what it says is told by [`World::why`].
const NEARLY_ALL: f64 = 0.9;

/// The stores as they are, at one instant.
struct Now<'a> {
    stores: &'a Stores,
    at_ms: Ms,
}

impl Reader<f64> for Now<'_> {
    fn level(&self, s: SlotId) -> std::result::Result<f64, Stop> {
        Ok(self.stores.value(s))
    }
    fn since(&self, born_ms: Ms) -> std::result::Result<f64, Stop> {
        Ok((self.at_ms - born_ms) as f64 / 1000.0)
    }
    fn phase(&self, length_ms: Ms) -> std::result::Result<f64, Stop> {
        Ok(self.at_ms.rem_euclid(length_ms.max(1)) as f64 / length_ms.max(1) as f64)
    }
}

/// What a word stands for at a place.
enum Meaning {
    /// A number that never changes, or 0 of what is not there.
    Number(Quantity),
    /// Something to be read, with its unit.
    Read(Gauge, Dim),
}

impl World {
    /// What `thing.node` has under a word at this instant: `T`, `m`, `heat`, `age`, `kg.<kind>`, a state, a store, a number. None: it has no value now
    /// (the temperature of something empty). An unknown node or word is an error that names what there is (`get`). If the island stands
    /// before this instant, a look answers.
    ///
    /// Also `gets.<carrier>.<felt>`, if a law makes the node hear the carrier, and `C`, `gas` and `gaskg`, as laws read them. A link
    /// (`thing#0`) has its states, its numbers and `age`. Who asks for many words does better to take one [`World::look`] at now and ask
    /// that.
    pub fn get(&self, node: &str, word: &str) -> Result<Option<Quantity>> {
        if let Meaning::Number(q) = self.meaning(node, word)? {
            return Ok(Some(q));
        }
        let ends = self.places.links.get(node).into_iter().flat_map(|l| {
            let c = l.c.as_deref();
            [Some(l.a.as_str()), Some(l.b.as_str()), c]
        });
        let lags = ends
            .flatten()
            .chain([node])
            .filter_map(|n| self.places.nodes.get(n))
            .any(|n| self.lags(n));
        if lags {
            self.look(self.now_ms)?.read(node, word)
        } else {
            self.read(node, word)
        }
    }

    /// As [`World::get`], from the stores as they are.
    pub(super) fn read(&self, node: &str, word: &str) -> Result<Option<Quantity>> {
        let (gauge, dim) = match self.meaning(node, word)? {
            Meaning::Number(q) => return Ok(Some(q)),
            Meaning::Read(gauge, dim) => (gauge, dim),
        };
        let now = Now {
            stores: &self.stores,
            at_ms: self.now_ms,
        };
        let value: std::result::Result<f64, Stop> = gauge.read(&now);
        match value {
            Ok(value) => Ok(Some(Quantity { value, dim })),
            Err(Stop::Math(EMPTY)) => Ok(None),
            Err(stop) => Err(self.book.library.explain(stop).at(node)),
        }
    }

    /// Does it stand before now? What is outside never changes, so it never lags.
    fn lags(&self, n: &Node) -> bool {
        let pace = self.places.paces.get(&n.name);
        !n.outside && pace.is_some_and(|p| p.at_ms < self.now_ms)
    }

    fn meaning(&self, place: &str, word: &str) -> Result<Meaning> {
        if let Some(n) = self.places.nodes.get(place) {
            return self.of_node(n, word);
        }
        match self.places.links.get(place) {
            Some(l) => self.of_link(l, word),
            None => Err(self.no_place(place, true)),
        }
    }

    fn of_node(&self, n: &Node, word: &str) -> Result<Meaning> {
        let book = &self.book;
        let read = |gauge: Gauge, unit: &str| -> Result<Meaning> {
            Ok(Meaning::Read(gauge, book.units.parse(unit)?))
        };
        // As laws read it: in a room whose stuff was told that counts.
        let told = host::told_stuff(&self.stores, n);
        let stuff = told.as_ref().unwrap_or(&n.stuff);
        if let Some(id) = word.strip_prefix("kg.") {
            let Some(kind) = book.kinds.get(id) else {
                return Err(self.no_word(&n.name, word, &self.all_of_node(n)));
            };
            let dim = kind.dim.clone();
            return Ok(match stuff.get(id) {
                Some(slot) => Meaning::Read(Gauge::Amount(vec![*slot]), dim),
                None => Meaning::Number(Quantity { value: 0.0, dim }),
            });
        }
        if let Some(arrived) = word.strip_prefix("gets.") {
            let (id, felt) = arrived.split_once('.').unwrap_or((arrived, ""));
            let slot = n.gets.get(id).and_then(|words| words.get(felt));
            let dim = book.carriers.get(id).and_then(|c| c.felt(felt));
            return match (slot, dim) {
                (Some(slot), Some(dim)) => Ok(Meaning::Read(Gauge::Level(*slot), dim.clone())),
                _ => Err(self.no_word(&n.name, word, &self.all_of_node(n))),
            };
        }
        // Stores with a number of their kind, for the sums.
        let each = |f: &dyn Fn(&crate::book::Kind) -> Option<f64>| -> Vec<(SlotId, f64)> {
            let all = stuff.iter();
            all.filter_map(|(id, slot)| Some((*slot, f(book.kinds.get(id)?)?)))
                .collect()
        };
        match word {
            "T" => return read(Gauge::temperature(book, n), "K"),
            "C" => return read(Gauge::Capacity(Warmth::with(book, n, stuff)), "J K^-1"),
            "heat" if n.room.is_some() => {
                let why = "is outside in a hosted world; its T is told, its heat is not known";
                return Err(LawsError::why(why).at(&n.name));
            }
            "heat" => return read(Gauge::Heat(Warmth::of(book, n)), "J"),
            "m" => return read(Gauge::mass_of(book, stuff), "kg"),
            "gas" => {
                let moles = each(&|k| if k.gas { k.molar } else { None });
                return read(Gauge::Moles(moles), "mol");
            }
            "gaskg" => {
                let all = each(&|k| k.gas.then_some(1.0));
                let all = all.into_iter().map(|(slot, _)| slot).collect();
                return read(Gauge::Amount(all), "kg");
            }
            "age" => {
                let age = Gauge::Age {
                    born_ms: n.born_ms,
                    start_s: n.age_s,
                };
                return read(age, "s");
            }
            _ => {}
        }
        if let Some(slot) = host::told_word(&self.stores, n, word) {
            let dim = book.settings.word(word)?.dim.clone();
            return Ok(Meaning::Read(Gauge::Told(slot), dim));
        }
        if let Some(slot) = n.energy.get(word) {
            return read(Gauge::Level(*slot), "J");
        }
        if let Some(slot) = n.state.get(word) {
            let dim = book.settings.word(word)?.dim.clone();
            return Ok(Meaning::Read(Gauge::Level(*slot), dim));
        }
        if let Some(value) = n.par.get(word) {
            return self.number(word, *value);
        }
        if book.settings.fields.contains(word) {
            return Ok(Meaning::Number(Quantity {
                value: 0.0,
                dim: book.units.parse("J")?,
            }));
        }
        Err(self.no_word(&n.name, word, &self.all_of_node(n)))
    }

    /// What was told of the room of an outside node beside its T, as [`World::get`] knows it: kinds, then words, each by name.
    fn told_of(&self, n: &Node) -> Vec<String> {
        let Some(room) = &n.room else {
            return Vec::new();
        };
        let all = host::all_told(&self.stores).filter(|(_, of, _)| *of == room.name);
        let all = all.filter_map(|(what, _, _)| match what {
            Telling::T => None,
            Telling::Kind(kind) => Some(format!("kg.{kind}")),
            Telling::Word(word) => Some(word.to_string()),
        });
        all.collect()
    }

    /// Every word that [`World::get`] answers for a node.
    fn all_of_node(&self, n: &Node) -> Vec<String> {
        let mut out: Vec<String> = ["T", "m", "C", "heat", "gas", "gaskg", "age"]
            .map(String::from)
            .into();
        out.retain(|word| word != "heat" || n.room.is_none());
        out.extend(n.stuff.keys().map(|id| format!("kg.{id}")));
        let named = n.energy.keys().chain(n.state.keys()).chain(n.par.keys());
        out.extend(named.cloned());
        out.extend(heard(n));
        for word in self.told_of(n) {
            if !out.contains(&word) {
                out.push(word);
            }
        }
        out
    }

    fn of_link(&self, l: &Link, word: &str) -> Result<Meaning> {
        if word == "age" {
            let age = Gauge::Age {
                born_ms: l.born_ms,
                start_s: 0.0,
            };
            return Ok(Meaning::Read(age, self.book.units.parse("s")?));
        }
        if let Some(slot) = l.state.get(word) {
            let dim = self.book.settings.word(word)?.dim.clone();
            return Ok(Meaning::Read(Gauge::Level(*slot), dim));
        }
        if let Some(value) = l.par.get(word) {
            return self.number(word, *value);
        }
        let mut there: Vec<String> = l.state.keys().chain(l.par.keys()).cloned().collect();
        there.push("age".into());
        Err(self.no_word(&l.name, word, &there))
    }

    fn number(&self, word: &str, value: f64) -> Result<Meaning> {
        let dim = self.book.settings.word(word)?.dim.clone();
        Ok(Meaning::Number(Quantity { value, dim }))
    }

    fn no_word(&self, place: &str, word: &str, there: &[String]) -> LawsError {
        let there: Vec<&str> = there.iter().map(String::as_str).collect();
        LawsError::why(format!("has no \"{word}\"; {}", listed(&there))).at(place)
    }

    /// All words of a node that change: `T`, kinds, stores, states, what it hears, in this order, each group by name.
    ///
    /// `T` only if something in it can hold heat. Of an outside node nothing changes, but in a hosted world its `T` and whatever else is told of its
    /// room. A link has its states.
    pub fn words(&self, node: &str) -> Result<Vec<String>> {
        let Some(n) = self.places.nodes.get(node) else {
            let link = self.places.links.get(node);
            let link = link.ok_or_else(|| self.no_place(node, true))?;
            return Ok(link.state.keys().cloned().collect());
        };
        if n.outside {
            let t = n.room.iter().map(|_| "T".to_string());
            return Ok(t.chain(self.told_of(n)).collect());
        }
        let mut out = Vec::new();
        if Warmth::of(&self.book, n).can_hold_heat() {
            out.push("T".to_string());
        }
        out.extend(n.stuff.keys().map(|id| format!("kg.{id}")));
        out.extend(n.energy.keys().chain(n.state.keys()).cloned());
        out.extend(heard(n));
        Ok(out)
    }

    /// What the things whose name is `id` set going.
    ///
    /// Conditions are read at the instant at which the island of the law stands. Right after a thing is placed, and in a
    /// [`World::look`], that is now.
    pub fn wakes(&self, id: &str) -> Wakes {
        let mut out = Wakes::default();
        for (_, place, law) in self.binding.laws.numbered() {
            // That what has a speed changes its place is no law of the book.
            if !self.book.laws.contains_key(&law.law) {
                continue;
            }
            let site = &law.site;
            let ends = [Some(&site.a), site.b.as_ref(), site.c.as_ref()];
            let mut all = law.nodes.iter().chain(ends.into_iter().flatten());
            if !all.any(|n| belongs(n, id)) {
                continue;
            }
            out.laws.insert(law.law.clone());
            let spent = self.memory.get(place).is_some_and(|m| m.spent);
            if law.pulse == Pulse::Event && !spent && self.condition(place).on {
                out.at_once.insert(law.law.clone());
            }
        }
        out
    }

    /// Asks something of a law at the instant at which its island stands. None: it is in no island, so it does nothing.
    fn at_law<T>(&self, place: usize, ask: impl FnOnce(&Point<'_>, &Bound) -> T) -> Option<T> {
        let law = self.binding.laws.get(place)?;
        let number = self.island_of(law.nodes.first()?)?;
        let island = self.binding.islands.get(number)?;
        let at_ms = self.pace(number).ok()?.at_ms;
        let values: Vec<f64> = island.slots.iter().map(|s| self.stores.value(*s)).collect();
        let ctx = self.ctx();
        let point = Point {
            ctx: &ctx,
            values: &values,
            at_ms,
        };
        Some(ask(&point, law))
    }

    /// How the condition of a law stands. A law in no island does nothing, so it does not hold.
    fn condition(&self, place: usize) -> Flags {
        self.at_law(place, |at, law| flags(at, law, &mut Vec::new()))
            .unwrap_or_default()
    }

    /// The laws that lack a single word at the thing `id` and find another one that they read: perhaps somebody forgot it. Sorted by law and
    /// place.
    ///
    /// A law of which nothing is there is left out, and so is one that only finds what the kernel works out for every node, such as its mass.
    pub fn nearly(&self, id: &str) -> Vec<Nearly> {
        let mut out = Vec::new();
        for s in self.binding.asleep.values() {
            let ([word], None) = (s.lacks.as_slice(), &s.because) else {
                continue;
            };
            let Some(row) = self.book.laws.get(&s.law) else {
                continue;
            };
            if stands_at(&s.site, id) && finds_another(&self.book, row, word) {
                out.push(Nearly {
                    law: s.law.clone(),
                    key: s.site.key(row),
                    word: word.clone(),
                });
            }
        }
        out.sort();
        out
    }

    /// Why a law does or does not act, for each place at the thing `id` where its letters fit. Empty: they fit nowhere there. An unknown
    /// thing or law is an error (`whynot`).
    ///
    /// Where it acts comes first, then where it lacks the fewest words; among equals the order is that of the keys.
    pub fn why(&self, id: &str, law: &str) -> Result<Vec<Why>> {
        if !self.places.nodes.keys().any(|n| belongs(n, id)) {
            let mut there: Vec<&str> = self
                .places
                .nodes
                .keys()
                .filter_map(|n| Some(n.split_once('.')?.0))
                .collect();
            there.dedup();
            let why = format!("no thing \"{id}\"; {}", listed(&there));
            return Err(LawsError::why(why));
        }
        let Some(row) = self.book.laws.get(law) else {
            let there: Vec<&str> = self.book.laws.keys().map(String::as_str).collect();
            let why = format!("no law \"{law}\"; {}", listed(&there));
            return Err(LawsError::why(why));
        };
        if self.places.nodes.values().any(|n| self.lags(n)) {
            return self.look(self.now_ms)?.why(id, law);
        }
        let text = row.when.as_ref().map_or("", |e| e.text.as_str());
        // How many words it lacks, one more than that where it sleeps.
        let mut out: Vec<(usize, String, Why)> = Vec::new();
        for (_, place, l) in self.binding.laws.numbered() {
            if l.law == law && stands_at(&l.site, id) {
                let Flags { on, gap, .. } = self.condition(place);
                let because = if on {
                    self.at_law(place, held_back).flatten()
                } else {
                    gap.map(|g| g.text)
                };
                let acts = Why::Acts {
                    key: l.key.clone(),
                    now: on,
                    text: text.to_string(),
                    because,
                };
                out.push((0, l.key.clone(), acts));
            }
        }
        for s in self.binding.asleep.values() {
            if s.law == law && stands_at(&s.site, id) {
                let key = s.site.key(row);
                let sleeps = Why::Sleeps {
                    key: key.clone(),
                    lacks: s.lacks.clone(),
                    because: s.because.clone(),
                };
                out.push((1 + s.lacks.len(), key, sleeps));
            }
        }
        out.sort_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)));
        Ok(out.into_iter().map(|(_, _, w)| w).collect())
    }
}

/// Why a running row whose condition holds does nothing, or less than [`NEARLY_ALL`] of what it says. None: it does what it says, or is no
/// running row.
fn held_back(at: &Point<'_>, law: &Bound) -> Option<String> {
    if law.pulse != Pulse::Running {
        return None;
    }
    let mut stack = Vec::new();
    let here = flags(at, law, &mut stack);
    match rates(at, law, &here, &mut stack) {
        Err(Rest::Gap(note)) => return Some(note.text),
        Err(Rest::Empty) => return Some(format!("does nothing: it needs {EMPTY}")),
        Ok(_) => {}
    }
    if let Some(row) = empty_payer(at, law, &mut stack).and_then(|s| at.ctx.stores.row(s)) {
        return Some(format!("does nothing: {} is empty", row.name));
    }
    let part = part_done(at, law, &mut stack).filter(|part| *part < NEARLY_ALL)?;
    Some(format!(
        "does only {} of what it says: it stands near a strict threshold, the end of a store or 0 K",
        g(part, 2)
    ))
}

/// Is one of the ends at a node of the thing `id`?
fn stands_at(site: &Site, id: &str) -> bool {
    let ends = [Some(&site.a), site.b.as_ref(), site.c.as_ref()];
    ends.into_iter().flatten().any(|n| belongs(n, id))
}

/// Does the law read a word of its nodes or its link that the book explains, other than the one that is lacking?
fn finds_another(book: &Book, law: &Law, lacking: &str) -> bool {
    let names = law.exprs().into_iter().flat_map(|e| e.node.names());
    names.filter(|name| *name != lacking).any(|name| {
        let Some((letter, word)) = name.split_once('.') else {
            return false;
        };
        let own = law.on.contains_key(letter) || (letter == "l" && law.on.contains_key("b"));
        own && book.settings.words.contains_key(word)
    })
}

/// Is `thing.node` a node of the thing `id`?
fn belongs(node: &str, id: &str) -> bool {
    node.split_once('.').is_some_and(|(thing, _)| thing == id)
}

/// The words of what a node hears, by carrier and name.
fn heard(n: &Node) -> impl Iterator<Item = String> + '_ {
    let all = n.gets.iter();
    all.flat_map(|(id, words)| words.keys().map(move |felt| format!("gets.{id}.{felt}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{check, Sources};
    use serde_json::json;
    use std::sync::Arc;

    #[test]
    fn a_condition_without_a_value_says_why_it_does_not_hold() {
        let law = |id: &str, when: &str| json!({"id": id, "on": ["a"], "when": when, "do": [{"state": "a.mark", "by": "1 s^-1"}]});
        let book = json!({
            "words": {"low": ["1", "a number"], "mark": ["1", "how long it ran"]},
            "laws": [
                law("lost", "sqrt(a.low)>2"),
                law("rests", "a.low>2"),
                law("saved", "sqrt(a.low)>2 or a.low<0")
            ]
        });
        let node = json!({"state": {"low": "-1", "mark": "0"}});
        let mut s = Sources::default();
        s.add("book", &book.to_string()).unwrap();
        s.add("things", &json!({"x": {"nodes": {"n": node}}}).to_string())
            .unwrap();
        let c = check(&s, false);
        assert!(c.ok(), "{:?}", c.first_fault());
        let mut w = World::new(Arc::new(c.book.unwrap()), World::TOLERANCE).unwrap();
        w.place("x", &c.things["x"]).unwrap();
        for (law, holds, reason) in [
            ("lost", false, Some("cannot be computed: sqrt")),
            ("rests", false, None),
            ("saved", true, None),
        ] {
            let all = w.why("x", law).unwrap();
            let [Why::Acts { now, because, .. }] = all.as_slice() else {
                panic!("{all:?}");
            };
            assert_eq!((*now, because.as_deref()), (holds, reason), "{law}");
        }
    }

    /// The world of one thing `x` with these nodes, and a book with these laws.
    fn placed(laws: serde_json::Value, nodes: serde_json::Value) -> World {
        let book = json!({
            "world": {"T_air": "300 K"},
            "motions": {"way": {"speed": "pace", "inertia": "m"}},
            "words": {
                "low": ["1", "a number"], "mark": ["1", "how long it ran"], "high": ["1", "another number"],
                "way": ["m", "where it is"], "pace": ["m s^-1", "how fast it goes"], "held": ["J", "what is stored"]
            },
            "kinds": {"k1": {"of": {"e": 1}, "c_p": "1000 J kg^-1 K^-1"}},
            "laws": laws
        });
        let mut s = Sources::default();
        s.add("book", &book.to_string()).unwrap();
        s.add("things", &json!({"x": {"nodes": nodes}}).to_string())
            .unwrap();
        let c = check(&s, false);
        assert!(c.ok(), "{:?}", c.first_fault());
        let mut w = World::new(Arc::new(c.book.unwrap()), World::TOLERANCE).unwrap();
        w.place("x", &c.things["x"]).unwrap();
        w
    }

    #[test]
    fn a_row_that_is_held_back_says_by_what() {
        let marks = |id: &str, when: &str, by: &str| json!({"id": id, "on": ["a"], "when": when, "do": [{"state": "a.mark", "by": by}]});
        let laws = json!([
            {"id": "pushes", "on": ["a"], "do": [{"push": "5 N", "along": "way", "by": "a.held"}]},
            marks("strict", "a.low>1", "1 s^-1"),
            marks("switches", "a.low>=1", "1 s^-1"),
            marks("asks", "a.low>=1", "sqrt(-a.low)*(1 s^-1)"),
            marks("feels", "a.low>=1", "a.T/(1 K s)")
        ]);
        let state = json!({"way": "0 m", "pace": "0 m s^-1", "low": "1.001", "mark": "0"});
        let node = json!({"stuff": {"k1": "1 kg"}, "energy": {"held": "0 J"}, "state": state});
        let bare = json!({"state": {"low": "1.001", "mark": "0"}});
        let w = placed(laws, json!({"n": node, "bare": bare}));
        let part = "does only 0.5 of what it says: it stands near a strict threshold, the end of a store or 0 K";
        for (law, key, reason) in [
            (
                "pushes",
                "pushes@x.n",
                Some("does nothing: x.n.E.held is empty"),
            ),
            ("strict", "strict@x.n", Some(part)),
            ("switches", "switches@x.n", None),
            ("asks", "asks@x.n", Some("cannot be computed: sqrt")),
            ("feels", "feels@x.n", None),
            (
                "feels",
                "feels@x.bare",
                Some("does nothing: it needs the temperature of something empty"),
            ),
        ] {
            let all = w.why("x", law).unwrap();
            let told = all.iter().find_map(|w| match w {
                Why::Acts {
                    key: k,
                    now,
                    because,
                    ..
                } if k == key => Some((*now, because.as_deref())),
                _ => None,
            });
            assert_eq!(told, Some((true, reason)), "{key}: {all:?}");
        }
    }

    #[test]
    fn a_law_that_lacks_one_word_and_finds_another_is_named() {
        let marks = |id: &str, by: &str| json!({"id": id, "on": ["a"], "do": [{"state": "a.mark", "by": by}]});
        let laws = json!([
            marks("three", "a.low*a.high*(1 s^-1)"),
            marks("one", "a.high*(1 s^-1)"),
            marks("heavy", "a.high*a.m/(1 kg s)")
        ]);
        let nodes = json!({
            "none": {"state": {"mark": "0"}},
            "some": {"state": {"mark": "0"}, "par": {"low": "1"}},
            "all": {"state": {"mark": "0"}, "par": {"low": "1", "high": "1"}}
        });
        let w = placed(laws, nodes);
        let missing = Nearly {
            law: "three".to_string(),
            key: "three@x.some".to_string(),
            word: "a.high".to_string(),
        };
        assert_eq!(w.nearly("x"), [missing]);
        assert!(w.nearly("y").is_empty());

        // Where it acts comes first, then where it lacks least.
        let keys: Vec<String> = w
            .why("x", "three")
            .unwrap()
            .into_iter()
            .map(|w| match w {
                Why::Acts { key, .. } | Why::Sleeps { key, .. } => key,
            })
            .collect();
        assert_eq!(keys, ["three@x.all", "three@x.some", "three@x.none"]);
    }

    #[test]
    fn a_node_belongs_to_the_thing_before_the_dot() {
        assert!(belongs("x.n", "x"));
        assert!(!belongs("xy.n", "x"));
        assert!(!belongs("x", "x"));
    }

    #[test]
    fn time_is_read_in_whole_ms() {
        let stores = Stores::default();
        let now = Now {
            stores: &stores,
            at_ms: 2500,
        };
        assert_eq!(now.since(1000), Ok(1.5));
        assert_eq!(now.phase(1000), Ok(0.5));
        assert!(now.level(SlotId(0)).unwrap().is_nan());
    }
}
