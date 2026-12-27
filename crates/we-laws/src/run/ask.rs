//! Questions to a world that change nothing (`get`, `wakes`, `whynot` of kernel.py).
use super::bind::Pulse;
use super::gauge::{Gauge, Reader, Warmth, EMPTY};
use super::place::{Link, Node};
use super::step::eval::{flags, Point};
use super::store::{SlotId, Stores};
use super::world::{listed, Wakes, Why, World};
use super::Ms;
use crate::error::{LawsError, Result};
use crate::expr::run::Stop;
use crate::quantity::Quantity;
use crate::unit::Dim;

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
        !n.outside && n.pace.at_ms < self.now_ms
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
        if let Some(id) = word.strip_prefix("kg.") {
            let Some(kind) = book.kinds.get(id) else {
                return Err(self.no_word(&n.name, word, &all_of_node(n)));
            };
            let dim = kind.dim.clone();
            return Ok(match n.stuff.get(id) {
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
                _ => Err(self.no_word(&n.name, word, &all_of_node(n))),
            };
        }
        // Stores with a number of their kind, for the sums.
        let each = |f: &dyn Fn(&crate::book::Kind) -> Option<f64>| -> Vec<(SlotId, f64)> {
            let all = n.stuff.iter();
            all.filter_map(|(id, slot)| Some((*slot, f(book.kinds.get(id)?)?)))
                .collect()
        };
        match word {
            "T" => return read(Gauge::Temperature(Warmth::of(book, n)), "K"),
            "C" => return read(Gauge::Capacity(Warmth::of(book, n)), "J K^-1"),
            "heat" => return read(Gauge::Heat(Warmth::of(book, n)), "J"),
            "m" => return read(Gauge::mass(book, n), "kg"),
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
        Err(self.no_word(&n.name, word, &all_of_node(n)))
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
    /// `T` only if something in it can hold heat. Of an outside node nothing changes. A link has its states.
    pub fn words(&self, node: &str) -> Result<Vec<String>> {
        let Some(n) = self.places.nodes.get(node) else {
            let link = self.places.links.get(node);
            let link = link.ok_or_else(|| self.no_place(node, true))?;
            return Ok(link.state.keys().cloned().collect());
        };
        if n.outside {
            return Ok(Vec::new());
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
        for (place, law) in self.binding.laws.iter().enumerate() {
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
            if law.pulse == Pulse::Event && !spent && self.holds(place) {
                out.at_once.insert(law.law.clone());
            }
        }
        out
    }

    /// Does the condition of a law hold where its island stands? A law in no island does nothing, so it does not.
    fn holds(&self, place: usize) -> bool {
        let number = self
            .binding
            .islands
            .iter()
            .position(|i| i.laws.contains(&place));
        let Some(number) = number else {
            return false;
        };
        let (Some(island), Some(law), Ok(pace)) = (
            self.binding.islands.get(number),
            self.binding.laws.get(place),
            self.pace(number),
        ) else {
            return false;
        };
        let values: Vec<f64> = island.slots.iter().map(|s| self.stores.value(*s)).collect();
        let ctx = self.ctx();
        let point = Point {
            ctx: &ctx,
            values: &values,
            at_ms: pace.at_ms,
        };
        flags(&point, law, &mut Vec::new()).on
    }

    /// Why a law does or does not act, for each place at the thing `id` where its letters fit. Empty: they fit nowhere there. An unknown
    /// thing or law is an error (`whynot`).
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
        let here = |site: &super::bind::Site| {
            let ends = [Some(&site.a), site.b.as_ref(), site.c.as_ref()];
            ends.into_iter().flatten().any(|n| belongs(n, id))
        };
        let mut out: Vec<(String, Why)> = Vec::new();
        for (place, l) in self.binding.laws.iter().enumerate() {
            if l.law == law && here(&l.site) {
                let acts = Why::Acts {
                    key: l.key.clone(),
                    now: self.holds(place),
                    text: text.to_string(),
                };
                out.push((l.key.clone(), acts));
            }
        }
        for s in &self.binding.asleep {
            if s.law == law && here(&s.site) {
                let key = s.site.key(row);
                let sleeps = Why::Sleeps {
                    key: key.clone(),
                    lacks: s.lacks.clone(),
                    because: s.because.clone(),
                };
                out.push((key, sleeps));
            }
        }
        out.sort_by(|a, b| a.0.cmp(&b.0));
        Ok(out.into_iter().map(|(_, w)| w).collect())
    }
}

/// Is `thing.node` a node of the thing `id`?
fn belongs(node: &str, id: &str) -> bool {
    node.split_once('.').is_some_and(|(thing, _)| thing == id)
}

/// Every word that [`World::get`] answers for a node.
fn all_of_node(n: &Node) -> Vec<String> {
    let mut out: Vec<String> = ["T", "m", "C", "heat", "gas", "gaskg", "age"]
        .map(String::from)
        .into();
    out.extend(n.stuff.keys().map(|id| format!("kg.{id}")));
    let named = n.energy.keys().chain(n.state.keys()).chain(n.par.keys());
    out.extend(named.cloned());
    out.extend(heard(n));
    out
}

/// The words of what a node hears, by carrier and name.
fn heard(n: &Node) -> impl Iterator<Item = String> + '_ {
    let all = n.gets.iter();
    all.flat_map(|(id, words)| words.keys().map(move |felt| format!("gets.{id}.{felt}")))
}

#[cfg(test)]
mod tests {
    use super::*;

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
