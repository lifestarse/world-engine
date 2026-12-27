//! What moves, what resists a push, and the energy that is in motion (`movable`, `inertia`, `much`, `ke`, `kin`, lines
//! 369-373, 899-911 and 1079 of kernel.py).
//!
//! The energy of motion has no store. It is worked out from the inertia and the speed wherever it is needed, always by
//! [`Mover::energy`], so that a step, an input and [`super::Totals`] find the same grains.
use super::bind::scope::AsTheyAre;
use super::gauge::{Gauge, Reader, NO_MASS};
use super::grains::Grains;
use super::place::{Node, Places};
use super::store::{SlotId, Stores};
use crate::book::settings::Motion;
use crate::book::{Book, Grain};
use crate::error::{LawsError, Result};
use crate::expr::run::Stop;
use crate::text::g;

/// The inertia that is the mass of the node and no word of it.
const MASS: &str = "m";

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

    /// The inertia as the stores stand.
    fn much(&self, book: &Book, stores: &Stores) -> Result<f64> {
        let inertia = self.inertia.read(&AsTheyAre(stores));
        inertia.map_err(|stop| book.library.explain(stop).at(&self.node))
    }

    /// The energy of motion as the stores stand.
    pub fn now(&self, book: &Book, stores: &Stores) -> Result<Grains> {
        self.energy(self.much(book, stores)?, stores.value(self.speed))
    }
}

/// The ways on which a node moves, in the order of the names of the places: those whose speed is a state of it. None for an outside
/// node, which never moves. Refused: a node with a speed and without its inertia or its place.
pub fn movers(book: &Book, node: &Node) -> Result<Vec<Mover>> {
    let ways = book.settings.motions.iter();
    let ways = ways.map(|(place, m)| mover(book, node, place, m));
    ways.filter_map(Result::transpose).collect()
}

/// The node on one way; None if it does not move on it.
fn mover(book: &Book, node: &Node, place: &str, m: &Motion) -> Result<Option<Mover>> {
    let speed = node.state.get(&m.speed).filter(|_| !node.outside);
    let Some(speed) = speed else {
        return Ok(None);
    };
    let Some(at) = node.state.get(place) else {
        let why = format!("has the speed {}, but no place {place}", m.speed);
        return Err(LawsError::why(why).at(&node.name));
    };
    Ok(Some(Mover {
        node: node.name.clone(),
        heat: node.heat,
        place: *at,
        speed: *speed,
        inertia: inertia(book, node, m)?,
    }))
}

/// What must hold for every node at every instant. Refused: what [`movers`] refuses; an inertia by a word that is not above 0; an outside
/// node with another speed than 0, because nothing would move it; a place that moves and has limits, because a place cut to a limit while
/// its speed goes on would no longer fit the work of the pushes.
pub fn check(book: &Book, stores: &Stores, node: &Node) -> Result<()> {
    for (place, m) in &book.settings.motions {
        let speed = node.state.get(&m.speed).map_or(0.0, |s| stores.value(*s));
        if node.outside && speed != 0.0 {
            let why = format!("is outside and has the speed {}; nothing moves it", m.speed);
            return Err(LawsError::why(why).at(&node.name));
        }
        let Some(mover) = mover(book, node, place, m)? else {
            continue;
        };
        let limited = stores.row(mover.place);
        if limited.is_some_and(|r| r.lo.is_some() || r.hi.is_some()) {
            let why = format!(
                "its place {place} moves with the speed {}, so it can have no min or max; stop it with a push",
                m.speed
            );
            return Err(LawsError::why(why).at(&node.name));
        }
        let inertia = mover.much(book, stores)?;
        if m.inertia != MASS && inertia <= 0.0 {
            let much = g(inertia, 6);
            let why = format!("its inertia {} is {much}; it must be above 0", m.inertia);
            return Err(LawsError::why(why).at(&node.name));
        }
    }
    Ok(())
}

/// Nobody from outside may give a speed to nothing, or leave nothing with a speed. Refused: a node without mass that has a speed other than
/// 0 on a way on which its mass is the inertia. Standing still it may be empty.
pub fn no_empty_flight(book: &Book, stores: &Stores, node: &Node) -> Result<()> {
    let by_mass = book
        .settings
        .motions
        .iter()
        .filter(|(_, m)| m.inertia == MASS);
    for (place, m) in by_mass {
        let Some(mover) = mover(book, node, place, m)? else {
            continue;
        };
        let speed = stores.value(mover.speed);
        if speed != 0.0 && mover.much(book, stores)? <= NO_MASS {
            let v = g(speed, 6);
            let why = format!(
                "without any mass it cannot have the speed {} = {v}",
                m.speed
            );
            return Err(LawsError::why(why).at(&node.name));
        }
    }
    Ok(())
}

fn inertia(book: &Book, node: &Node, m: &Motion) -> Result<Inertia> {
    if m.inertia == MASS {
        return Ok(Inertia::Read(Gauge::mass(book, node)));
    }
    if let Some(s) = node.state.get(&m.inertia) {
        return Ok(Inertia::Read(Gauge::Level(*s)));
    }
    match node.par.get(&m.inertia) {
        Some(x) => Ok(Inertia::Fixed(*x)),
        None => {
            let why = format!(
                "has the speed {}, but not its inertia {}",
                m.speed, m.inertia
            );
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
