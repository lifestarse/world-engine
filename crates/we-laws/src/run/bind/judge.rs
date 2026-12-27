//! Which laws act where several could: who takes whose place, who sleeps, who is refused.
use super::super::store::Stores;
use super::super::world::GapNote;
use super::build::Way;
use super::lists::At;
use super::sites::{turn, Found, Raw, Turn};
use super::{Asleep, Binding, Bound, Site};
use crate::book::{Book, Law};
use crate::error::{LawsError, Result};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::Arc;

/// What the laws at some places come to when all of them are asked.
#[derive(Default)]
pub(super) struct Verdict {
    asleep: Vec<Asleep>,
    awake: Vec<(Arc<Bound>, Vec<Way>)>,
}

/// Laws that change.
#[derive(Default)]
pub(super) struct News {
    /// The keys of those that act no more.
    go: BTreeSet<String>,
    /// Those that are new or do something else, by key, each with what it moves by a path.
    come: BTreeMap<String, (Arc<Bound>, Vec<Way>)>,
}

impl News {
    pub(super) fn come(&mut self, bound: Arc<Bound>, ways: Vec<Way>) {
        self.come.insert(bound.key.clone(), (bound, ways));
    }
}

/// What was changed by [`Binding::put_laws`].
#[derive(Default)]
pub(super) struct Put {
    /// The numbers of the laws that are new or do something else.
    pub(super) laws: BTreeSet<usize>,
    /// What the laws that changed send all the time, or sent.
    pub(super) carriers: BTreeSet<String>,
}

impl Binding {
    /// Which laws act at these places and which give way.
    pub(super) fn judge(&self, book: &Book, places: &BTreeSet<String>) -> Result<Verdict> {
        let mut here: BTreeMap<Turn, (&Law, &Raw)> = BTreeMap::new();
        for place in places {
            let first: At = (place.clone(), String::new(), None);
            let from = self.lists.sites.range(first..);
            for ((_, law, _), raw) in from.take_while(|((of, _, _), _)| of == place) {
                if let Some(law) = book.laws.get(law) {
                    here.insert(turn(law, &raw.site), (law, raw));
                }
            }
        }
        let mut replaced = Replaced::default();
        for (law, raw) in here.values() {
            if matches!(raw.found, Found::Awake { .. }) {
                replaced.note(law, &raw.site);
            }
        }
        for (law, raw) in here.values() {
            if matches!(raw.found, Found::Refused(_)) {
                replaced.note(law, &raw.site);
            }
        }

        let mut out = Verdict::default();
        for (law, raw) in here.values() {
            let Found::Asleep(one) = &raw.found else {
                continue;
            };
            let mut one = one.clone();
            // Where another law stands instead, nobody misses the one that sleeps.
            if !one.gaps.is_empty() && replaced.by(law, &one.site)?.is_some() {
                one.gaps.clear();
            }
            out.asleep.push(one);
        }
        let mut faults = BTreeMap::new();
        for (law, raw) in here.values() {
            let Found::Refused(e) = &raw.found else {
                continue;
            };
            match replaced.by(law, &raw.site)? {
                Some(because) => out.asleep.push(replaced_at(law, &raw.site, because)),
                None => {
                    faults.insert(raw.site.key(law), e.clone());
                }
            }
        }
        if let Some((_, e)) = faults.pop_first() {
            return Err(e);
        }
        for (law, raw) in here.values() {
            let Found::Awake { bound, ways } = &raw.found else {
                continue;
            };
            match replaced.by(law, &raw.site)? {
                Some(because) => out.asleep.push(replaced_at(law, &raw.site, because)),
                None => out.awake.push((Arc::clone(bound), ways.clone())),
            }
        }
        Ok(out)
    }

    /// Writes down who sleeps now, and gives the laws that go and those that come or do something else.
    pub(super) fn settle_sleep(
        &mut self,
        book: &Book,
        verdict: Verdict,
        gaps: &mut Vec<GapNote>,
    ) -> News {
        let mut news = News::default();
        for one in verdict.asleep {
            if let Some(law) = book.laws.get(&one.law) {
                let key = one.site.key(law);
                if self.laws.number(&key).is_some() {
                    news.go.insert(key);
                }
            }
            let name = (one.law.clone(), one.site.clone());
            if self.asleep.get(&name) != Some(&one) {
                gaps.extend(one.gaps.iter().cloned());
                self.asleep.insert(name, one);
            }
        }
        for (bound, ways) in verdict.awake {
            self.asleep.remove(&(bound.law.clone(), bound.site.clone()));
            if self.laws.named(&bound.key) != Some(&bound) {
                news.come(bound, ways);
            }
        }
        news
    }

    /// Puts laws in and takes laws out. `nodes` gets all their nodes, those of before too; `numbers` the numbers whose law came or went.
    pub(super) fn put_laws(
        &mut self,
        stores: &Stores,
        news: News,
        nodes: &mut BTreeSet<String>,
        numbers: &mut Vec<usize>,
    ) -> Result<Put> {
        let mut put = Put::default();
        for key in news.go.iter().chain(news.come.keys()) {
            if let Some(old) = self.laws.named(key).cloned() {
                nodes.extend(old.nodes.iter().cloned());
                put.carriers.extend(old.sounds().cloned());
                self.unlist(&old);
            }
        }
        for key in &news.go {
            numbers.extend(self.laws.remove(key));
        }
        let mut moved: BTreeSet<Way> = BTreeSet::new();
        for (key, (bound, ways)) in news.come {
            nodes.extend(bound.nodes.iter().cloned());
            put.carriers.extend(bound.sounds().cloned());
            self.list(stores, &bound, &ways);
            moved.extend(ways);
            let is_new = self.laws.number(&key).is_none();
            let number = self.laws.put(&key, bound);
            if is_new {
                numbers.push(number);
            }
            put.laws.insert(number);
        }
        numbers.sort_unstable();
        numbers.dedup();
        self.no_doubles(&moved)?;
        Ok(put)
    }

    /// Refuses two laws that move the same by one of these ways. Of several such pairs the one is told that is met first when all laws are gone through
    /// in the order of their keys.
    fn no_doubles(&self, ways: &BTreeSet<Way>) -> Result<()> {
        let mut found: Option<((&String, usize), LawsError)> = None;
        for way in ways {
            let Some(who) = self.lists.taken.get(way) else {
                continue;
            };
            let mut pairs = who.iter().zip(who.iter().skip(1));
            let Some((first, second)) = pairs.find(|((_, (a, _)), (_, (b, _)))| a != b) else {
                continue;
            };
            let ((key, (law, _)), (other_key, (other_law, place))) = (first, second);
            let rank = (other_key, *place);
            if found.as_ref().is_none_or(|(least, _)| rank < *least) {
                found = Some((rank, twice([law, key], [other_law, other_key], way)));
            }
        }
        found.map_or(Ok(()), |(_, e)| Err(e))
    }
}

/// Two laws, each with its key. The keys name the links.
fn twice([law, key]: [&String; 2], [other_law, other_key]: [&String; 2], way: &Way) -> LawsError {
    let Way {
        one,
        other,
        what,
        path,
    } = way;
    LawsError::why(format!(
        "{law} and {other_law} both move {what} between {one} and {other} by the path \"{path}\"; one of them must go, or, if both flows are real, one needs another path, a new name under \"paths\" (they are {key} and {other_key})"
    ))
}

fn replaced_at(law: &Law, site: &Site, because: String) -> Asleep {
    Asleep {
        law: law.id.clone(),
        site: site.clone(),
        lacks: Vec::new(),
        because: Some(because),
        gaps: Vec::new(),
    }
}

/// A law at a place: its reaction (None: it has none, and takes the place of another for all), and its name.
type Taker = (Option<String>, String);

/// Which laws give way at which places: by law and place, who takes it.
#[derive(Default)]
struct Replaced(BTreeMap<(String, String), Vec<Taker>>);

impl Replaced {
    fn note(&mut self, law: &Law, site: &Site) {
        for other in &law.instead_of {
            let by = (site.reaction.clone(), law.id.clone());
            let place = (other.clone(), site.place(law));
            self.0.entry(place).or_default().push(by);
        }
    }

    /// Who takes the place of a law at a place.
    fn takers(&self, (reaction, law): &Taker, place: &str) -> Vec<&Taker> {
        let all = self.0.get(&(law.clone(), place.to_string()));
        all.into_iter()
            .flatten()
            .filter(|(r, _)| r.is_none() || r == reaction)
            .collect()
    }

    /// Why a law gives way. None: nobody takes its place. It names the nearest one that does not give way itself: who takes the place, or
    /// who takes the place of that one. An error: there is none, they all give way to each other.
    fn by(&self, law: &Law, site: &Site) -> Result<Option<String>> {
        let place = site.place(law);
        let this = (site.reaction.clone(), law.id.clone());
        let mut todo = VecDeque::from(self.takers(&this, &place));
        if todo.is_empty() {
            return Ok(None);
        }
        let mut seen = BTreeSet::new();
        while let Some(taker) = todo.pop_front() {
            let next = self.takers(taker, &place);
            if next.is_empty() {
                return Ok(Some(format!("{} takes its place", taker.1)));
            }
            if seen.insert(taker) {
                todo.extend(next);
            }
        }
        Err(self.circle(&this, &place))
    }

    /// The refusal of the circle that is met on the way from a law to who takes its place.
    fn circle(&self, from: &Taker, place: &str) -> LawsError {
        let mut way = vec![from];
        let mut last = from;
        while let Some(next) = self.takers(last, place).first().copied() {
            if let Some(first) = way.iter().position(|t| *t == next) {
                way.drain(..first);
                break;
            }
            way.push(next);
            last = next;
        }
        let names: BTreeSet<&str> = way.iter().map(|(_, law)| law.as_str()).collect();
        let names: Vec<&str> = names.into_iter().collect();
        LawsError::why(format!(
            "{} take each other's place at {}",
            names.join(" and "),
            place.trim_start_matches('@')
        ))
    }
}
