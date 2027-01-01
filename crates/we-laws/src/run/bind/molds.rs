//! What was bound for a thing that stands alone in its world is kept with the book, and the next one like it takes over what fits.
//!
//! Who lays a piece of matter down, lets it lie and takes it up again makes a world for it each time ([`super::super::World::place_lot`]), and most pieces
//! are of a sort that lay there before. What comes of a law at a place hangs on no amount, but on these:
//!
//! | What | If it is not the same |
//! |---|---|
//! | names of nodes, links, words, references; the stores that there are; what an outside node holds and nobody tells | the thing is of another sort ([`Mold::other_numbers`]) |
//! | the numbers of a thing (`par`), such as its size | the laws that read one of them are built again ([`Raw::numbers`]), and no others |
//!
//! And these are not in the laws:
//!
//! | What | What is done with it |
//! |---|---|
//! | the heat capacity when it was placed | written anew into every [`Warmth`] |
//! | the mass when it was placed | the stores that the laws wanted are opened again, and take their scale from it |
//! | amounts, temperatures, what is told of a room | nothing: no law is bound by them |
//!
//! Everything after the single laws (who gives way, islands, routes) is worked out as always. So the binding is the one that [`Binding::change`] would make of
//! nothing, and no answer hangs on what is kept, in what order it came or what was given up.
use super::super::gauge::Warmth;
use super::super::host;
use super::super::kept::{Kept, Undo};
use super::super::place::{Link, Node, Places};
use super::super::store::{Owner, SlotId, StoreRow, Stores};
use super::lists::At;
use super::scope::{Gauges, Number, Want};
use super::sites::{Found, Raw};
use super::{Binding, Change};
use crate::book::Book;
use crate::error::Result;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

/// So many are kept; then the one goes that nobody asked for the longest. A long run brings ever new sizes.
const MOST: usize = 64;
/// So many of them of one sort, with other numbers.
const MOST_OF_A_SORT: usize = 4;

/// What a book keeps, last used first. A copy of a book starts with nothing, for it may be changed.
#[derive(Default)]
pub struct Molds(Mutex<Vec<Arc<Mold>>>);

impl Clone for Molds {
    fn clone(&self) -> Molds {
        Molds::default()
    }
}

impl std::fmt::Debug for Molds {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Molds")
    }
}

impl Molds {
    fn all(&self) -> MutexGuard<'_, Vec<Arc<Mold>>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The one of this sort with the fewest other numbers.
    fn find(&self, places: &Places, stores: &Stores) -> Option<Like> {
        let mut all = self.all();
        let like = all.iter().enumerate();
        let like = like.filter_map(|(at, m)| Some((at, m.other_numbers(places, stores)?)));
        let (at, other) = like.min_by_key(|(at, other)| (other.len(), *at))?;
        let mold = all.remove(at);
        all.insert(0, Arc::clone(&mold));
        Some(Like { mold, other })
    }

    fn keep(&self, mold: Mold) {
        let mut all = self.all();
        let sort = all.iter().enumerate();
        let sort = sort.filter(|(_, m)| same_rows(&m.rows, &mold.rows) && m.fixed == mold.fixed);
        if let Some((last, _)) = sort.skip(MOST_OF_A_SORT - 1).last() {
            all.remove(last);
        }
        all.truncate(MOST - 1);
        all.insert(0, Arc::new(mold));
    }
}

/// A store that came while the laws were bound, and how it is made again.
enum Opened {
    Want(Want),
    Account(StoreRow),
}

/// What came of each law for a thing, and for what sort of thing.
struct Mold {
    nodes: Vec<Node>,
    links: Vec<Link>,
    rows: Vec<StoreRow>,
    /// The bits of what the outside holds ([`told_by_none`]).
    fixed: Vec<u64>,
    opened: Vec<Opened>,
    ears: BTreeSet<(String, String)>,
    gauges: Gauges,
    sites: Kept<At, Raw>,
}

/// A mold for a thing of its sort.
pub(super) struct Like {
    mold: Arc<Mold>,
    /// The numbers that are others in this thing.
    other: BTreeSet<Number>,
}

impl Like {
    /// What comes of the law at this place. None: it read a number that is another one now.
    pub(super) fn raw(&self, at: &At) -> Option<&Raw> {
        let raw = self.mold.sites.get(at)?;
        raw.numbers.is_disjoint(&self.other).then_some(raw)
    }

    /// Did the laws that were built again open the same stores as those in the mold did?
    fn opens_the_same(&self, sites: &BTreeMap<At, Raw>) -> bool {
        let same = |(at, raw): (&At, &Raw)| match (&raw.found, self.mold.sites.get(at)) {
            (_, None) => false,
            (Found::Awake { bound, .. }, Some(old)) => {
                matches!(&old.found, Found::Awake { bound: old, .. } if Arc::ptr_eq(bound, old) || bound.books() == old.books())
            }
            (_, Some(old)) => raw.found == old.found,
        };
        sites.len() == self.mold.sites.len() && sites.iter().all(same)
    }
}

impl Mold {
    /// The numbers that are others in a world with these places and stores, in which nothing is bound yet. None: it is of another sort.
    fn other_numbers(&self, places: &Places, stores: &Stores) -> Option<BTreeSet<Number>> {
        let same = self.nodes.len() == places.nodes.len()
            && self.links.len() == places.links.len()
            && self.nodes.iter().zip(places.nodes.values()).all(same_node)
            && self.links.iter().zip(places.links.values()).all(same_link)
            && same_rows(&self.rows, stores.rows())
            && self.fixed == told_by_none(places, stores);
        if !same {
            return None;
        }
        let nodes = self.nodes.iter().zip(places.nodes.values());
        let nodes = nodes.map(|(one, other)| (&one.name, &one.par, &other.par));
        let links = self.links.iter().zip(places.links.values());
        let links = links.map(|(one, other)| (&one.name, &one.par, &other.par));
        let mut out = BTreeSet::new();
        for (name, one, other) in nodes.chain(links) {
            let both = one.iter().zip(other.values());
            let other = both.filter(|((_, x), y)| x.to_bits() != y.to_bits());
            out.extend(other.map(|((word, _), _)| (name.clone(), word.clone())));
        }
        Some(out)
    }
}

/// Everything of two nodes but the numbers, and the mass and the heat capacity when they were placed.
fn same_node((one, other): (&Node, &Node)) -> bool {
    one.name == other.name
        && one.outside == other.outside
        && one.room == other.room
        && one.stuff == other.stuff
        && one.heat == other.heat
        && one.energy == other.energy
        && one.state == other.state
        && one.par.keys().eq(other.par.keys())
        && one.gets == other.gets
        && one.refs == other.refs
        && one.born_ms == other.born_ms
        && one.age_s.to_bits() == other.age_s.to_bits()
}

fn same_link((one, other): (&Link, &Link)) -> bool {
    one.name == other.name
        && (&one.a, &one.b, &one.c) == (&other.a, &other.b, &other.c)
        && one.par.keys().eq(other.par.keys())
        && one.state == other.state
        && one.born_ms == other.born_ms
}

/// Everything of two lists of stores but what counts as little in them: that hangs on the mass, and no law asks it as it is bound.
fn same_rows(one: &[StoreRow], other: &[StoreRow]) -> bool {
    let same = |(one, other): (&StoreRow, &StoreRow)| {
        one.name == other.name
            && one.sort == other.sort
            && one.owner == other.owner
            && (one.lo, one.hi, one.fixed) == (other.lo, other.hi, other.fixed)
    };
    one.len() == other.len() && one.iter().zip(other).all(same)
}

/// What the outside nodes hold, as far as it is not told of their rooms: a law that reads it has it as a constant ([`super::scope`]). The heat of a node in
/// a room is read by nobody.
fn told_by_none(places: &Places, stores: &Stores) -> Vec<u64> {
    let mut out = Vec::new();
    for node in places.nodes.values().filter(|n| n.outside) {
        let mut slots: Vec<&SlotId> = node.energy.values().chain(node.state.values()).collect();
        if node.room.is_none() {
            slots.push(&node.heat);
        }
        if host::told_stuff(stores, node).is_none() {
            slots.extend(node.stuff.values());
            out.push(node.capacity0.to_bits());
        }
        out.extend(slots.into_iter().map(|s| stores.value(*s).to_bits()));
    }
    out
}

/// The stores from this number on, in their order, and how each was opened.
fn opened(places: &Places, stores: &Stores, from: usize) -> Option<Vec<Opened>> {
    // By its first store; of an ear the others come with it.
    let mut wants: BTreeMap<SlotId, Option<Want>> = BTreeMap::new();
    for n in places.nodes.values() {
        for (kind, slot) in &n.stuff {
            let (node, kind) = (n.name.clone(), kind.clone());
            wants.insert(*slot, Some(Want::Kind { node, kind }));
        }
        for (field, slot) in &n.energy {
            let (node, field) = (n.name.clone(), field.clone());
            wants.insert(*slot, Some(Want::Field { node, field }));
        }
        for (carrier, words) in &n.gets {
            wants.extend(words.values().map(|slot| (*slot, None)));
            if let Some(first) = words.values().min() {
                let (node, carrier) = (n.name.clone(), carrier.clone());
                wants.insert(*first, Some(Want::Ear { node, carrier }));
            }
        }
    }
    let mut out = Vec::new();
    for row in stores.rows().get(from..)? {
        let want = wants.remove(&stores.find(&row.name)?);
        match (want, &row.owner) {
            (Some(Some(want)), _) => out.push(Opened::Want(want)),
            (Some(None), _) => {}
            (None, Owner::Account) => out.push(Opened::Account(row.clone())),
            (None, _) => return None,
        }
    }
    Some(out)
}

impl Binding {
    /// [`Binding::change`], but the first thing of a world takes over what came of the laws for one of its sort, if the book still knows one.
    pub(in crate::run) fn change_or_take(
        &mut self,
        book: &Book,
        places: &mut Places,
        stores: &mut Stores,
        touched: &BTreeSet<String>,
    ) -> Result<Change> {
        if !self.is_untouched() || !touched.iter().eq(places.nodes.keys()) {
            return self.change(book, places, stores, touched);
        }
        let nodes = places.nodes.values().cloned().collect();
        let links = places.links.values().cloned().collect();
        let rows = stores.rows().to_vec();
        let fixed = told_by_none(places, stores);
        let change = match book.molds.find(places, stores) {
            None => self.change(book, places, stores, touched)?,
            Some(like) => {
                let marks = (self.mark(), places.mark(), stores.mark());
                match self.take(book, places, stores, touched, &like) {
                    Ok(Some(change)) if like.other.is_empty() => return Ok(change),
                    Ok(Some(change)) => change,
                    // Of a fault too only what comes of nothing is told.
                    Ok(None) | Err(_) => {
                        self.back(marks.0);
                        places.back(marks.1);
                        stores.back(marks.2);
                        self.change(book, places, stores, touched)?
                    }
                }
            }
        };
        if let Some(opened) = opened(places, stores, rows.len()) {
            book.molds.keep(Mold {
                nodes,
                links,
                rows,
                fixed,
                opened,
                ears: change.ears.clone(),
                gauges: self.gauges.clone(),
                sites: self.lists.sites.clone(),
            });
        }
        Ok(change)
    }

    /// Binds a thing by what came of the laws for one of its sort. None: with its numbers the laws need other stores. Then, and on an error, the caller
    /// goes back.
    fn take(
        &mut self,
        book: &Book,
        places: &mut Places,
        stores: &mut Stores,
        touched: &BTreeSet<String>,
        like: &Like,
    ) -> Result<Option<Change>> {
        for one in &like.mold.opened {
            match one {
                Opened::Want(want) => want.open(book, places, stores)?,
                Opened::Account(row) => drop(stores.open(row.clone(), 0.0)?),
            }
        }
        let there = stores.len();
        self.gauges.take_over(&like.mold.gauges, |w: &mut Warmth| {
            if let Some(node) = places.nodes.get(&w.node) {
                w.capacity0 = node.capacity0;
            }
        });
        let mut change = self.change_by(book, places, stores, touched, Some(like))?;
        change.ears.extend(like.mold.ears.iter().cloned());
        let same = stores.len() == there && like.opens_the_same(&self.lists.sites);
        Ok(same.then_some(change))
    }

    /// Was nothing ever bound here?
    fn is_untouched(&self) -> bool {
        self.laws.end() == 0
            && self.islands.end() == 0
            && self.seats.is_empty()
            && self.gauges.is_untouched()
            && self.lists.home.is_empty()
            && self.lists.sites.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::thing::Thing;
    use crate::{check, Sources};
    use serde_json::json;

    /// Laws that change `z` by another word of the node, act at dates (one of them never, for another stands instead), push, and bring a kind which is not
    /// there yet. And a thing `t`.
    fn book() -> (Book, Thing) {
        let kind = json!({"of": {"e": 1}, "c_p": "1000 J kg^-1 K^-1"});
        let book = json!({
            "world": {"T_air": "300 K"},
            "words": {"x": ["1", "a number"], "y": ["1", "another"], "z": ["1", "a third"], "often": ["s", "how often"], "rare": ["s", "how rarely"],
                "way": ["m", "a place"], "pace": ["m s^-1", "a speed"]},
            "motions": {"way": {"speed": "pace", "inertia": "m"}},
            "kinds": {"k1": kind, "k2": kind},
            "reactions": [{"id": "r1", "by": ["w4"], "turn": {"k1": -1, "k2": 1}}],
            "laws": [
                {"id": "w1", "on": ["a"], "do": [{"state": "a.z", "by": "a.x*1 s^-1"}]},
                {"id": "w2", "on": ["a"], "event": true, "when": "a.z>a.y", "do": [{"state": "a.z", "by": "0-a.y"}]},
                {"id": "w3", "on": ["a"], "every": "a.often", "outside": "somebody warms it", "do": [{"energy": "a.x*1 J", "from": "w", "to": "a"}]},
                {"id": "w4", "on": ["a", "r"], "do": [{"turn": "left*a.y*1 s^-1"}]},
                {"id": "w5", "on": ["a"], "every": "a.rare", "outside": "somebody warms it", "do": [{"energy": "1 J", "from": "w", "to": "a"}]},
                {"id": "w6", "on": ["a"], "instead_of": ["w5"], "do": [{"state": "a.z", "by": "a.y*1 s^-1"}]},
                {"id": "w7", "on": ["a"], "do": [{"push": "1 N", "along": "way", "of": "a", "by": "a"}]}
            ]
        });
        let node = json!({"stuff": {"k1": "1 kg"}, "T": "310 K", "state": {"z": "0"},
            "par": {"x": "2", "y": "3", "often": "60 s", "rare": "60 s", "pace": "0 m s^-1"}});
        let things = json!({"t": {"nodes": {"n": node}}});
        let mut s = Sources::default();
        s.add("book", &book.to_string()).unwrap();
        s.add("things", &things.to_string()).unwrap();
        let mut c = check(&s, false);
        assert!(c.ok(), "{:?}", c.first_fault());
        (c.book.unwrap(), c.things.remove("t").unwrap())
    }

    /// The thing with its node under this name, with these numbers and so much in it.
    fn like(thing: &Thing, name: &str, numbers: &[(&str, f64)], kg: f64) -> Thing {
        let mut node = thing.nodes["n"].clone();
        for (word, x) in numbers {
            assert!(node.par.insert((*word).to_string(), *x).is_some());
        }
        node.stuff.insert("k1".to_string(), kg);
        Thing {
            nodes: BTreeMap::from([(name.to_string(), node)]),
            ..thing.clone()
        }
    }

    type Made = (Binding, Places, Stores, Change);

    fn bind(book: &Book, thing: &Thing) -> Result<Made> {
        let (mut places, mut stores) = (Places::default(), Stores::default());
        places.add(book, &mut stores, "t", thing, 0)?;
        let all = places.nodes.keys().cloned().collect();
        let mut made = Binding::default();
        let change = made.change_or_take(book, &mut places, &mut stores, &all)?;
        Ok((made, places, stores, change))
    }

    /// Binds under a book that knows things, and looks whether that is the same as under one that knows nothing.
    fn bind_as_anew(book: &Book, thing: &Thing) -> Made {
        let made = bind(book, thing).unwrap();
        let anew = bind(&book.clone(), thing).unwrap();
        assert_eq!(made.0.differs(&anew.0), None);
        assert_eq!(anew.0.differs(&made.0), None);
        assert!((&made.1, &made.2) == (&anew.1, &anew.2));
        assert_eq!(made.3, anew.3);
        made
    }

    #[test]
    fn only_the_laws_that_read_another_number_are_built_again() {
        let (book, t) = book();
        let first = bind_as_anew(&book, &t);
        let keys: Vec<&str> = first.0.laws.iter().map(|l| l.law.as_str()).collect();
        assert_eq!(keys, ["w1", "w2", "w3", "w4", "w6"]);
        let kept = |made: &Made| -> Vec<bool> {
            let laws = first.0.laws.iter().zip(made.0.laws.iter());
            laws.map(|(one, other)| Arc::ptr_eq(one, other)).collect()
        };
        // Another amount changes no law, another x those that read it.
        let more = bind_as_anew(&book, &like(&t, "n", &[], 7.0));
        assert_eq!(kept(&more), [true; 5]);
        let other = bind_as_anew(&book, &like(&t, "n", &[("x", 5.0)], 1.0));
        assert_eq!(kept(&other), [false, true, false, true, true]);
        assert_eq!(book.molds.all().len(), 2);
    }

    #[test]
    fn a_number_with_which_a_law_cannot_be_is_refused_as_ever() {
        let (book, t) = book();
        bind_as_anew(&book, &t);
        for (word, x, want) in [
            ("often", 0.0, "at least 0.001 s"),
            ("pace", 1.0, "only as a number"),
        ] {
            let never = like(&t, "n", &[(word, x)], 1.0);
            let why = bind(&book, &never).map(drop).unwrap_err();
            assert_eq!(why, bind(&book.clone(), &never).map(drop).unwrap_err());
            assert!(why.to_string().contains(want), "{why}");
        }
        bind_as_anew(&book, &like(&t, "n", &[("often", 30.0)], 1.0));
    }

    /// Another stands instead of w5, so nobody misses it; but then it opens no account either.
    #[test]
    fn a_law_that_is_refused_and_replaced_leaves_no_store_of_the_one_before() {
        let (book, t) = book();
        let (_, _, stores, _) = bind_as_anew(&book, &t);
        let account = "~out.E.given/w5";
        assert!(stores.find(account).is_some());
        let (_, _, stores, _) = bind_as_anew(&book, &like(&t, "n", &[("rare", 0.0)], 1.0));
        assert!(stores.find(account).is_none());
        bind_as_anew(&book, &t);
    }

    #[test]
    fn a_book_keeps_no_more_than_so_many_and_no_answer_hangs_on_it() {
        let (book, t) = book();
        for n in 0..3 * MOST_OF_A_SORT {
            bind_as_anew(&book, &like(&t, "n", &[("x", n as f64)], 1.0 + n as f64));
            assert!(book.molds.all().len() <= MOST_OF_A_SORT);
        }
        for n in 0..MOST + 9 {
            bind_as_anew(&book, &like(&t, &format!("n{n}"), &[], 1.0));
        }
        assert_eq!(book.molds.all().len(), MOST);
        // Whether it is still known or not.
        for name in ["n", "n0", "n1", "n70"] {
            bind_as_anew(&book, &like(&t, name, &[("x", 1.0), ("y", 4.0)], 2.0));
        }
    }
}
