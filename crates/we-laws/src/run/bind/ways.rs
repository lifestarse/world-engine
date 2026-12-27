//! Between which nodes lasting signals go while somebody moves. A step must be so short that nobody passes a sender without being told
//! ([`super::super::step`], `sends::too_far`). (The prototype has nothing like it.)
use super::super::place::{Node, Places};
use super::super::signal::Wave;
use super::super::store::SlotId;
use super::{Bound, Island, Pulse};
use crate::book::scope::AXES;
use std::collections::{BTreeMap, BTreeSet};

/// One of x, y and z of a node.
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
    /// The places of its nodes at the ends of routes to elsewhere, if they are states. An event or a hand can change one at once.
    pub places: BTreeSet<SlotId>,
    /// The islands of the goers to or from which a route leads that begins or ends here.
    pub beside: BTreeSet<usize>,
}

/// Fills [`Island::ways`]. A route with an end that has no place, or of a carrier without a speed, is none.
pub fn fill(
    places: &Places,
    laws: &[Bound],
    waves: &BTreeMap<String, Wave>,
    islands: &mut [Island],
) {
    let mut home: BTreeMap<String, usize> = BTreeMap::new();
    for (i, island) in islands.iter().enumerate() {
        home.extend(island.nodes.iter().map(|n| (n.clone(), i)));
    }
    let of_laws = laws.iter().flat_map(|l| &l.flows);
    let of_laws = of_laws.flat_map(|f| f.what.slots());
    let movers = islands.iter().flat_map(|i| &i.movers);
    let of_movers = movers.flat_map(|m| [m.place, m.speed]);
    let changing: BTreeSet<SlotId> = of_laws.chain(of_movers).collect();
    let moves = |spot: &Spot| {
        let mut all = spot.iter();
        all.any(|c| matches!(c, Coord::State(s) if changing.contains(s)))
    };

    let mut goers: BTreeMap<String, Goer> = BTreeMap::new();
    for route in routes(places, laws) {
        let ends = [&route.from, &route.to].map(|n| places.nodes.get(n));
        let ([Some(from), Some(to)], Some(wave)) = (ends, waves.get(&route.carrier)) else {
            continue;
        };
        let (Some(from_spot), Some(to_spot)) = (spot(from), spot(to)) else {
            continue;
        };
        let at = |n: &Node| home.get(&n.name).copied();

        for word in &wave.reads {
            let (node, word) = match word.split_once('.') {
                Some(("a", word)) => (from, word),
                Some(("b", word)) => (to, word),
                // What is outside never changes.
                _ => continue,
            };
            let slot = node.state.get(word).or_else(|| node.energy.get(word));
            let slot = slot.filter(|s| changing.contains(s));
            let ways = at(node).and_then(|i| islands.get_mut(i));
            if let (Some(slot), Some(island)) = (slot, ways) {
                let step = island.ways.words.entry(*slot).or_insert(wave.step);
                *step = step.min(wave.step);
            }
        }

        if at(from).is_some() && at(from) == at(to) {
            let couple = Couple {
                from: from_spot,
                to: to_spot,
                step: wave.step,
            };
            let island = at(from).and_then(|i| islands.get_mut(i));
            if let Some(island) = island.filter(|_| moves(&from_spot) || moves(&to_spot)) {
                island.ways.couples.push(couple);
            }
            continue;
        }
        for (me, spot, other) in [(from, from_spot, to), (to, to_spot, from)] {
            let Some(here) = at(me) else {
                continue;
            };
            if let Some(island) = islands.get_mut(here) {
                let states = spot.iter().filter_map(|c| match c {
                    Coord::State(s) => Some(*s),
                    Coord::Number(_) => None,
                });
                island.ways.places.extend(states);
            }
            if !moves(&spot) {
                continue;
            }
            if let Some(island) = at(other).and_then(|i| islands.get_mut(i)) {
                island.ways.beside.insert(here);
            }
            let goer = goers.entry(me.name.clone()).or_insert_with(|| Goer {
                node: me.name.clone(),
                spot,
                routes: Vec::new(),
            });
            goer.routes.push(route.clone());
        }
    }
    for (node, goer) in goers {
        if let Some(island) = home.get(&node).and_then(|i| islands.get_mut(*i)) {
            island.ways.goers.push(goer);
        }
    }
}

/// From every node that a running row sends from to every other node that hears the carrier.
fn routes(places: &Places, laws: &[Bound]) -> BTreeSet<Route> {
    let running = laws.iter().filter(|l| l.pulse == Pulse::Running);
    let sent = running.flat_map(|l| l.sends.iter().map(|s| (&l.site.a, &s.carrier)));
    let sent: BTreeSet<(&String, &String)> = sent.collect();
    let mut out = BTreeSet::new();
    for (from, carrier) in sent {
        let nodes = places.nodes.values();
        let hear = nodes.filter(|n| n.gets.contains_key(carrier) && n.name != *from);
        out.extend(hear.map(|n| Route {
            from: from.clone(),
            to: n.name.clone(),
            carrier: carrier.clone(),
        }));
    }
    out
}

fn spot(node: &Node) -> Option<Spot> {
    let [x, y, z] = AXES.map(|axis| match node.state.get(axis) {
        Some(slot) => Some(Coord::State(*slot)),
        None => node.par.get(axis).copied().map(Coord::Number),
    });
    Some([x?, y?, z?])
}
