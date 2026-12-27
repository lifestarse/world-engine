//! Between which nodes lasting signals go while somebody moves. A step must be so short that nobody passes a sender without being told
//! ([`super::super::step`], `sends::too_far`). (The prototype has nothing like it.)
use super::super::place::{Node, Places};
use super::super::signal::path::read_at;
use super::super::store::SlotId;
use super::{Binding, Island};
use crate::book::scope::AXES;
use std::collections::{BTreeMap, BTreeSet};

/// One of x, y and z of a node, or a word of it that a carrier reads.
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum Coord {
    /// A number of the node: it never changes.
    Number(f64),
    State(SlotId),
}

/// Where a node stands: x, y, z.
pub type Spot = [Coord; 3];

/// A way that a lasting signal can go. It counts also while nothing is sent.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Route {
    pub from: String,
    pub to: String,
    pub carrier: String,
}

/// A node that can move, and to or from which a route leads that begins or ends in another island or outside.
#[derive(Clone, Debug, PartialEq)]
pub struct Goer {
    pub node: String,
    pub spot: Spot,
    pub routes: Vec<Route>,
}

/// Both ends of a route inside one island. At least one can move.
#[derive(Clone, Debug, PartialEq)]
pub struct Couple {
    pub from: Spot,
    pub to: Spot,
    /// That of the carrier.
    pub step: f64,
}

/// What an island must know of the routes that begin or end in it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Ways {
    /// By name.
    pub goers: Vec<Goer>,
    pub couples: Vec<Couple>,
    /// The words of its nodes that a carrier reads on a route and that can change, each with the least `step` of these carriers.
    pub words: BTreeMap<SlotId, f64>,
    /// By route, the outside node at which the carrier reads each word of the outside (`m.`), in the order of [`super::super::signal::Wave::reads`].
    /// None: neither end is linked to one, and then nothing comes through. Only a new link can change this. Another node counts also if its word has
    /// the same value: so it does not matter in which order the links of one instant come, for in each order the one that counts at the end is
    /// a change.
    pub outside: BTreeMap<Route, Vec<Option<String>>>,
    /// The places of its nodes at the ends of routes to elsewhere, if they are states. An event or a hand can change one at once.
    pub places: BTreeSet<SlotId>,
    /// The goers of other islands to or from which a route leads that begins or ends here.
    pub beside: BTreeSet<String>,
}

impl Ways {
    /// Does a route that was there before read something else of the outside now? One that came or went does not count: who hears a carrier only since
    /// now is told for himself, and so is everybody when a law begins to send.
    pub(super) fn reads_elsewhere(&self, before: &Ways) -> bool {
        let mut both = before.outside.iter();
        both.any(|(route, was)| self.outside.get(route).is_some_and(|is| is != was))
    }
}

impl Binding {
    /// Fills [`Island::ways`] anew where a route may have come, gone or changed: in the islands of these nodes, and in those at the other end of a route from
    /// or to one of them. `carriers`: what laws send, or sent, that came, went or changed. `touched`: every node that is new or has a new link or a new
    /// sort of store, also those outside. Gives those islands, by first node, that have other ways now, as they were before.
    pub(super) fn refill(
        &mut self,
        places: &Places,
        nodes: &BTreeSet<String>,
        touched: &BTreeSet<String>,
        mut carriers: BTreeSet<String>,
    ) -> BTreeMap<String, Island> {
        // Who sends from outside is in no island. By a new link of his a carrier may read something else of the outside, wherever it is heard.
        let out = touched.iter().filter_map(|n| places.nodes.get(n));
        for from in out.filter(|n| n.outside) {
            let sent = self.waves.values().filter(|w| {
                w.reads.iter().any(|name| is_outside(name))
                    && self.sends_from(&w.carrier, &from.name)
            });
            carriers.extend(sent.map(|w| w.carrier.clone()));
        }
        let mut near: BTreeSet<usize> = nodes.iter().filter_map(|n| self.home(n)).collect();
        let laws = near.iter().filter_map(|i| self.islands.get(*i));
        let laws = laws.flat_map(|i| &i.laws).filter_map(|l| self.law(*l));
        carriers.extend(laws.flat_map(|l| l.sounds()).cloned());
        for carrier in &carriers {
            near.extend(places.hearers(carrier).filter_map(|n| self.home(&n.name)));
        }
        let here = nodes.iter().filter_map(|n| places.nodes.get(n));
        let heard: BTreeSet<&String> = here.flat_map(|n| n.gets.keys()).collect();
        for carrier in heard {
            near.extend(self.senders(carrier).filter_map(|n| self.home(n)));
        }

        let mut changing = Changing {
            binding: self,
            known: BTreeMap::new(),
        };
        let mut made = Vec::new();
        for number in near {
            let ways = changing.ways(places, number);
            let island = self.islands.get(number).filter(|i| i.ways != ways);
            made.extend(island.map(|i| (i.clone(), ways)));
        }
        let mut before = BTreeMap::new();
        for (island, ways) in made {
            let Some(name) = island.nodes.first().cloned() else {
                continue;
            };
            let new = Island {
                ways,
                ..island.clone()
            };
            self.islands.put(&name, new);
            before.insert(name, island);
        }
        before
    }
}

/// Which stores a law or a motion can change.
struct Changing<'b> {
    binding: &'b Binding,
    /// Those of each island that was asked about.
    known: BTreeMap<usize, BTreeSet<SlotId>>,
}

impl Changing<'_> {
    /// What is outside has no seat and never changes.
    fn has(&mut self, slot: SlotId) -> bool {
        let binding = self.binding;
        let Some(seat) = binding.seat(slot) else {
            return false;
        };
        let known = self.known.entry(seat.island).or_insert_with(|| {
            let island = binding.islands.get(seat.island);
            let laws = island.into_iter().flat_map(|i| &i.laws);
            let flows = laws.filter_map(|l| binding.law(*l)).flat_map(|l| &l.flows);
            let movers = island.into_iter().flat_map(|i| &i.movers);
            let of_movers = movers.flat_map(|m| [m.place, m.speed]);
            flows
                .flat_map(|f| f.what.slots())
                .chain(of_movers)
                .collect()
        });
        known.contains(&slot)
    }

    fn moves(&mut self, spot: &Spot) -> bool {
        let mut all = spot.iter();
        all.any(|c| matches!(c, Coord::State(s) if self.has(*s)))
    }

    /// The ways of one island. A route with an end that has no place, or of a carrier without a speed, is none.
    fn ways(&mut self, places: &Places, island: usize) -> Ways {
        let binding = self.binding;
        let here = |n: &Node| binding.home(&n.name) == Some(island);
        let mut ways = Ways::default();
        let mut goers: BTreeMap<String, Goer> = BTreeMap::new();
        for route in routes(binding, places, island) {
            let ends = [&route.from, &route.to].map(|n| places.nodes.get(n));
            let ([Some(from), Some(to)], Some(wave)) = (ends, binding.waves.get(&route.carrier))
            else {
                continue;
            };
            let (Some(from_spot), Some(to_spot)) = (spot(from), spot(to)) else {
                continue;
            };

            let mut outside = Vec::new();
            for name in &wave.reads {
                let (node, word) = read_at(places, name, &route.from, &route.to);
                let node = node.and_then(|n| places.nodes.get(n));
                let found = node.and_then(|n| given(n, word));
                if is_outside(name) {
                    // Nothing changes there, but another node can take its place.
                    outside.push(node.map(|n| n.name.clone()));
                } else if let (Some(node), Some(Coord::State(slot))) = (node, found) {
                    if here(node) && self.has(slot) {
                        let step = ways.words.entry(slot).or_insert(wave.step);
                        *step = step.min(wave.step);
                    }
                }
            }
            if !outside.is_empty() {
                ways.outside.insert(route.clone(), outside);
            }

            if here(from) && here(to) {
                if self.moves(&from_spot) || self.moves(&to_spot) {
                    ways.couples.push(Couple {
                        from: from_spot,
                        to: to_spot,
                        step: wave.step,
                    });
                }
                continue;
            }
            for (me, spot) in [(from, from_spot), (to, to_spot)] {
                let moves = self.moves(&spot);
                if !here(me) {
                    if moves {
                        ways.beside.insert(me.name.clone());
                    }
                    continue;
                }
                ways.places.extend(spot.iter().filter_map(|c| match c {
                    Coord::State(s) => Some(*s),
                    Coord::Number(_) => None,
                }));
                if moves {
                    let goer = goers.entry(me.name.clone()).or_insert_with(|| Goer {
                        node: me.name.clone(),
                        spot,
                        routes: Vec::new(),
                    });
                    goer.routes.push(route.clone());
                }
            }
        }
        ways.goers = goers.into_values().collect();
        ways
    }
}

/// From every node that a running row sends from to every other node that hears the carrier: those that begin or end in this island.
fn routes(binding: &Binding, places: &Places, island: usize) -> BTreeSet<Route> {
    let mut out = BTreeSet::new();
    let Some(row) = binding.islands.get(island) else {
        return out;
    };
    let mut add = |from: &String, to: &String, carrier: &String| {
        if from != to {
            out.insert(Route {
                from: from.clone(),
                to: to.clone(),
                carrier: carrier.clone(),
            });
        }
    };
    let laws = row.laws.iter().filter_map(|l| binding.law(*l));
    let sent: BTreeSet<(&String, &String)> = laws
        .filter(|l| binding.home(&l.site.a) == Some(island))
        .flat_map(|l| l.sounds().map(move |carrier| (&l.site.a, carrier)))
        .collect();
    for (from, carrier) in sent {
        for to in places.hearers(carrier) {
            add(from, &to.name, carrier);
        }
    }
    // Who is outside can send too.
    for to in row.nodes.iter().filter_map(|n| places.nodes.get(n)) {
        for carrier in to.gets.keys() {
            for from in binding.senders(carrier) {
                add(from, &to.name, carrier);
            }
        }
    }
    out
}

/// Is this one of [`super::super::signal::Wave::reads`] a word of the outside?
fn is_outside(name: &str) -> bool {
    name.starts_with("m.")
}

/// Where a node has a word that a carrier reads: a state, a store or a number, as [`super::super::signal::Path::between`] takes it.
fn given(node: &Node, word: &str) -> Option<Coord> {
    let slot = node.state.get(word).or_else(|| node.energy.get(word));
    slot.map(|slot| Coord::State(*slot))
        .or_else(|| node.par.get(word).copied().map(Coord::Number))
}

fn spot(node: &Node) -> Option<Spot> {
    let [x, y, z] = AXES.map(|axis| match node.state.get(axis) {
        Some(slot) => Some(Coord::State(*slot)),
        None => node.par.get(axis).copied().map(Coord::Number),
    });
    Some([x?, y?, z?])
}
