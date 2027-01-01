//! What comes of each law at each place, before any other law is asked.
use super::super::place::{Link, Node, Places};
use super::super::store::Stores;
use super::build::{self, Built, Way};
use super::lists::At;
use super::molds::Like;
use super::scope::{Number, Want};
use super::{Asleep, Binding, Bound, Site};
use crate::book::{Book, Law};
use crate::error::{LawsError, Result};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

/// Most rounds in which the laws may ask for stores that are not there yet.
const ROUNDS: usize = 60;

/// The order in which laws are bound: by law, by link or node, by reaction.
pub(super) type Turn = (String, String, Option<String>);

/// What came of a law at a place, before any other law is asked.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Found {
    Awake {
        bound: Arc<Bound>,
        ways: Vec<Way>,
    },
    Asleep(Asleep),
    /// It has every word here, but does what cannot be done.
    Refused(LawsError),
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Raw {
    pub(super) site: Site,
    pub(super) found: Found,
    /// The nodes that were looked at, without the ends of the site.
    pub(super) seen: BTreeSet<String>,
    /// The numbers on which it hangs.
    pub(super) numbers: BTreeSet<Number>,
}

impl Raw {
    fn gauges(&self) -> &[u32] {
        match &self.found {
            Found::Awake { bound, .. } => &bound.gauges,
            Found::Asleep(_) | Found::Refused(_) => &[],
        }
    }
}

impl Binding {
    /// Notes the links that were never bound, and gives their ends.
    pub(super) fn note_links(&mut self, places: &Places) -> BTreeSet<String> {
        let mut ends = BTreeSet::new();
        // No link ever goes away.
        if self.lists.links.len() == places.links.len() {
            return ends;
        }
        for link in places.links.values() {
            if self.lists.links.contains_key(&link.name) {
                continue;
            }
            self.lists.links.insert(link.name.clone(), ());
            ends.extend([link.a.clone(), link.b.clone()]);
            ends.extend(link.c.clone());
        }
        ends
    }

    /// Builds the laws near the touched nodes, and makes the stores that they want, until they want none. Gives the places at which something came
    /// out differently. Nodes with new stores come to `touched`. What `like` knows is not built.
    pub(super) fn rounds(
        &mut self,
        book: &Book,
        places: &mut Places,
        stores: &mut Stores,
        touched: &mut BTreeSet<String>,
        ears: &mut BTreeSet<(String, String)>,
        like: Option<&Like>,
    ) -> Result<BTreeSet<String>> {
        let mut judged = BTreeSet::new();
        let mut nodes = self.widened(places, touched);
        // Those that wait for a store. What was known of them before stays until then.
        let mut waiting: BTreeMap<Turn, Site> = BTreeMap::new();
        for _ in 0..ROUNDS {
            let mut todo = self.sites_at(book, places, &nodes);
            todo.append(&mut waiting);
            let mut wants: BTreeSet<Want> = BTreeSet::new();
            for (turn, site) in todo {
                let Some(law) = book.laws.get(&turn.0) else {
                    continue;
                };
                let place = site.place(law);
                let at = (place.clone(), law.id.clone(), site.reaction.clone());
                if let Some(raw) = like.and_then(|l| l.raw(&at)) {
                    if self.keep(at, raw.clone()) {
                        judged.insert(place);
                    }
                    continue;
                }
                let (mut seen, mut numbers) = (BTreeSet::new(), BTreeSet::new());
                let built = build::law(
                    book,
                    places,
                    stores,
                    &mut self.gauges,
                    law,
                    &site,
                    &mut seen,
                    &mut numbers,
                );
                let found = match built {
                    Ok(Built::Awake { bound, ways }) => Found::Awake {
                        bound: Arc::from(bound),
                        ways,
                    },
                    Ok(Built::Asleep(a)) => Found::Asleep(a),
                    Ok(Built::Wants(w)) => {
                        wants.extend(w);
                        waiting.insert(turn, site);
                        continue;
                    }
                    Err(e) => Found::Refused(e),
                };
                let raw = Raw {
                    site,
                    found,
                    seen,
                    numbers,
                };
                if self.keep(at, raw) {
                    judged.insert(place);
                }
            }
            if wants.is_empty() {
                return Ok(judged);
            }
            nodes.clear();
            for want in wants {
                want.open(book, places, stores)?;
                nodes.insert(match want {
                    Want::Kind { node, .. } | Want::Field { node, .. } => node,
                    Want::Ear { node, carrier } => {
                        ears.insert((node.clone(), carrier));
                        node
                    }
                });
            }
            touched.extend(nodes.iter().cloned());
        }
        Err(LawsError::why(format!(
            "after {ROUNDS} rounds the laws still ask for new stores"
        )))
    }

    /// The touched nodes, and for each new one those that it names and those that name it.
    fn widened(&self, places: &Places, touched: &BTreeSet<String>) -> BTreeSet<String> {
        let mut out = touched.clone();
        for name in touched {
            if self.lists.home.contains_key(name) {
                continue;
            }
            let whom = places.nodes.get(name).into_iter();
            out.extend(whom.flat_map(|n| n.refs.values().cloned()));
            out.extend(places.naming(name).map(|n| n.name.clone()));
        }
        out
    }

    /// Every law at these nodes and at their links, and every law that looked at one of them from elsewhere.
    fn sites_at(
        &self,
        book: &Book,
        places: &Places,
        nodes: &BTreeSet<String>,
    ) -> BTreeMap<Turn, Site> {
        let here: Vec<&Node> = nodes.iter().filter_map(|n| places.nodes.get(n)).collect();
        let links = nodes.iter().flat_map(|n| places.links_of(n));
        let links: BTreeMap<&String, &Link> = links.map(|l| (&l.name, l)).collect();
        let mut out = BTreeMap::new();
        for law in book.laws.values() {
            let all = build::sites(book, law, here.iter().copied(), links.values().copied());
            out.extend(all.into_iter().map(|site| (turn(law, &site), site)));
        }
        for node in nodes {
            let first: At = (String::new(), String::new(), None);
            let from = self.lists.watch.range((node.clone(), first)..);
            for ((_, at), ()) in from.take_while(|((of, _), ())| of == node) {
                if let (Some(law), Some(raw)) = (book.laws.get(&at.1), self.lists.sites.get(at)) {
                    out.insert(turn(law, &raw.site), raw.site.clone());
                }
            }
        }
        out
    }

    /// Keeps what came of a law at a place. Gives whether it is something else than before; who was looked at does not count for that.
    fn keep(&mut self, at: At, mut raw: Raw) -> bool {
        let Site { a, b, c, .. } = &raw.site;
        for end in [Some(a), b.as_ref(), c.as_ref()].into_iter().flatten() {
            raw.seen.remove(end);
        }
        let old = self.lists.sites.get(&at);
        if old == Some(&raw) {
            return false;
        }
        let differs = old.is_none_or(|old| old.found != raw.found);
        let held = old.map(|old| old.gauges().to_vec()).unwrap_or_default();
        let seen = old.map(|old| old.seen.clone()).unwrap_or_default();
        self.gauges.hold(raw.gauges());
        self.gauges.let_go(&held);
        for node in seen.difference(&raw.seen) {
            self.lists.watch.remove(&(node.clone(), at.clone()));
        }
        for node in raw.seen.difference(&seen) {
            self.lists.watch.insert((node.clone(), at.clone()), ());
        }
        self.lists.sites.insert(at, raw);
        differs
    }
}

pub(super) fn turn(law: &Law, site: &Site) -> Turn {
    let name = site.link.as_ref().unwrap_or(&site.a);
    (law.id.clone(), name.clone(), site.reaction.clone())
}
