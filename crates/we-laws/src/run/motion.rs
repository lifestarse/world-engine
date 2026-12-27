//! What moves, what resists a push, and the energy that is in motion (`movable`, `inertia`, `much`, `ke`, `kin`, lines
//! 369-373, 899-911 and 1079 of kernel.py).
//!
//! The energy of motion has no store. It is worked out from the inertia and the speed wherever it is needed, always by
//! [`Mover::energy`], so that a step, an input and [`super::Totals`] find the same grains.
use super::bind::scope::AsTheyAre;
use super::gauge::{Gauge, Reader};
use super::grains::Grains;
use super::place::{Node, Places};
use super::store::{SlotId, Stores};
use crate::book::settings::Motion;
use crate::book::{Book, Grain};
use crate::error::{LawsError, Result};
use crate::expr::run::Stop;

/// What resists a push: the mass of the node, or a word of it.
#[derive(Clone, Debug, PartialEq)]
pub enum Inertia {
    /// A number of the thing that never changes.
    Fixed(f64),
    /// The mass, or a state.
    Read(Gauge),
}

impl Inertia {
    pub fn read<R: Reader<f64>>(&self, at: &R) -> std::result::Result<f64, Stop> {
        match self {
            Inertia::Fixed(x) => Ok(*x),
            Inertia::Read(gauge) => gauge.read(at),
        }
    }
}

/// One node on one of the ways of the book. A node that can move in three ways is three of these.
#[derive(Clone, Debug, PartialEq)]
pub struct Mover {
    pub node: String,
    /// The heat of the node: what is lost when mass of another speed joins goes there.
    pub heat: SlotId,
    pub place: SlotId,
    pub speed: SlotId,
    pub inertia: Inertia,
}

impl Mover {
    /// 0.5 x inertia x speed^2 in whole grains (`ke`). The same numbers always give the same grains.
    pub fn energy(&self, inertia: f64, speed: f64) -> Result<Grains> {
        let name = format!("the energy of motion of {}", self.node);
        Grains::of(&name, 0.5 * inertia * speed * speed, Grain::Fine)
    }

    /// The energy of motion as the stores stand.
    pub fn now(&self, book: &Book, stores: &Stores) -> Result<Grains> {
        let inertia = self.inertia.read(&AsTheyAre(stores));
        let inertia = inertia.map_err(|stop| book.library.explain(stop).at(&self.node))?;
        self.energy(inertia, stores.value(self.speed))
    }
}

/// The ways on which a node moves, in the order of the names of the places: those whose speed is a state of it. None for an outside
/// node, which never moves. Refused: a node with a speed and without its inertia or its place.
pub fn movers(book: &Book, node: &Node) -> Result<Vec<Mover>> {
    let mut out = Vec::new();
    for (place, m) in book.settings.motions.iter().filter(|_| !node.outside) {
        let Some(speed) = node.state.get(&m.speed) else {
            continue;
        };
        let Some(at) = node.state.get(place) else {
            let why = format!("has the speed {}, but no place {place}", m.speed);
            return Err(LawsError::why(why).at(&node.name));
        };
        out.push(Mover {
            node: node.name.clone(),
            heat: node.heat,
            place: *at,
            speed: *speed,
            inertia: inertia(book, node, m)?,
        });
    }
    Ok(out)
}

fn inertia(book: &Book, node: &Node, m: &Motion) -> Result<Inertia> {
    if m.inertia == "m" {
        return Ok(Inertia::Read(Gauge::mass(book, node)));
    }
    if let Some(s) = node.state.get(&m.inertia) {
        return Ok(Inertia::Read(Gauge::Level(*s)));
    }
    match node.par.get(&m.inertia) {
        Some(x) => Ok(Inertia::Fixed(*x)),
        None => {
            let why = format!("has the speed {}, but not its inertia {}", m.speed, m.inertia);
            Err(LawsError::why(why).at(&node.name))
        }
    }
}

/// The energy of motion of one node, on all its ways.
pub fn of_node(book: &Book, stores: &Stores, node: &Node) -> Result<Grains> {
    let mut sum = Grains::ZERO;
    for mover in movers(book, node)? {
        let name = format!("the energy of motion of {}", node.name);
        sum = sum.add_to(&name, mover.now(book, stores)?, Grain::Fine)?;
    }
    Ok(sum)
}

/// The energy of motion of all nodes (`kin`, and its part of `total`, lines 1885-1887).
pub fn total(book: &Book, places: &Places, stores: &Stores) -> Result<Grains> {
    let mut sum = Grains::ZERO;
    for node in places.nodes.values() {
        let one = of_node(book, stores, node)?;
        sum = sum.add_to("the energy of all motion", one, Grain::Fine)?;
    }
    Ok(sum)
}
