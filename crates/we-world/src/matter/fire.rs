//! What burns. A fire is one described thing (`fire` of laws/matter.json): a space of gas that a draught joins to the air
//! around, and in it any number of pieces. Fuel, a body, a loaf and a hide are the same sort of piece; nothing asks what a
//! piece was. What burns, how fast, and what is left is decided by the laws alone.
use super::air::{burning_room, hot_words, Cell, PRESS};
use super::port::Memo;
use super::{
    above_traces, add_all, alight_of, burnt_down, from_kernel, glows, lay, next_mark, run_through,
    taken_from, to_kernel, HERE, ID,
};
use crate::described::TOLERANCE;
use std::collections::BTreeMap;
use std::sync::Arc;
use we_contracts::env::PlacePhysics;
use we_contracts::lump::{Grain, Lump, Stuff};
use we_contracts::makeup;
use we_core::math;
use we_core::time::Instant;
use we_laws::thing::Thing;
use we_laws::{Around, Book, LawsError, Lot, Quantity, Share, World};
use we_sim::fires::Space;

/// The nodes of the thing `fire` beside the outside one.
const SPACE: &str = "space";
const LAID: &str = "laid";
/// Fires run in whole pieces of this length on the absolute clock, and nothing but lumps and the space goes from one to the
/// next. So a fire that is asked in between, at one of these marks, gives the same bits.
const PIECE_MIN: i64 = 5;
/// How a fire is worked out: the length of its pieces, min, and how exactly.
#[derive(Copy, Clone, Debug, PartialEq)]
pub(crate) struct Pace {
    pub piece_min: i64,
    pub tolerance: f64,
}
/// A fire that somebody can deal with.
pub(crate) const TENDED: Pace = Pace {
    piece_min: PIECE_MIN,
    tolerance: TOLERANCE,
};
/// A pyre that nobody tends: its fuel is laid once, so nothing has to be told in between, and nobody reads its heat by the
/// minute. What is left of the body is asked at the end.
pub(crate) const PYRE: Pace = Pace {
    piece_min: 30,
    tolerance: 4.0 * TOLERANCE,
};
/// The gas of a fire is told as gas of this temperature, K \[unverified\]: that of a space in which wood burns.
const FLAME_K: f64 = 1000.0;
/// A space that is no more than this warmer than the air around counts as cold, K \[unverified\].
const COLD_BY_K: f64 = 5.0;
/// Density of the wood of a stack, kg/m3 \[unverified\].
const STACK_KG_M3: f64 = 400.0;
/// Share of the front of a stack through which it draws its air \[unverified\].
const HOLLOW: f64 = 0.5;
/// Sides of a stack, by the area of one, that send out the rays of its flame \[unverified\].
const SIDES: f64 = 3.0;
/// Air that an opening draws, kg/s for a m2 of it and a root of a m of its height, for the size of the space alone
/// \[unverified\]. The draught itself is a law.
const DRAWS: f64 = 0.5;
/// The least gas of a space, kg \[unverified\]: with less the laws step too finely.
const LEAST_ROOM_KG: f64 = 2.0;

/// What a fire is told of its space.
#[derive(Copy, Clone, Debug, PartialEq)]
pub(crate) struct Hearth {
    pub hollow_m2: f64,
    pub rise_m: f64,
    pub shines_m2: f64,
    pub room_kg: f64,
    /// Share of the skin of the stack that does not see its own pieces.
    pub view: f64,
}

impl Hearth {
    /// A stack of so many kg of fuel, as wide as high.
    pub fn of_stack(kg: f64) -> Hearth {
        let f = makeup::fire();
        let side = math::cbrt(kg.max(0.0) / (STACK_KG_M3 * (1.0 - f.gap)));
        // The draught of nothing has no number.
        let side = side.max(1e-3);
        let hollow = HOLLOW * side * side;
        Hearth {
            hollow_m2: hollow,
            rise_m: side,
            shines_m2: SIDES * side * side,
            room_kg: (DRAWS * hollow * math::sqrt(side) * f.breath_s).max(LEAST_ROOM_KG),
            view: f.view,
        }
    }
}

/// A fire before one piece of its time: all that the laws are told of it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Burning {
    pub space: Option<Space>,
    /// The fuel, and what lies on it.
    pub pieces: Vec<Lump>,
    pub from: Instant,
    pub cell: Cell,
}

impl Burning {
    fn run(&self, book: &Arc<Book>, fire: &Thing) -> Result<Burnt, String> {
        let kg = self.pieces.first().map_or(0.0, Lump::kg);
        let (h, cells) = (Hearth::of_stack(kg), std::slice::from_ref(&self.cell));
        let space = self.space.clone();
        burn_through(
            book,
            fire,
            &h,
            space,
            &self.pieces,
            self.from,
            cells,
            TENDED,
        )
        .map_err(|e| e.to_string())
    }
}

/// The pieces of time of the fires that were run before somebody waits for them, under one book. A run is a function of what it
/// is told, so it is no state and is not saved.
#[derive(Debug, Default)]
pub(crate) struct Foreseen(Memo<Burning, Result<Burnt, String>>);

impl Foreseen {
    /// What becomes of it, run unless it is known, and kept for who settles it.
    pub fn foresee(&self, b: &Burning, book: &Arc<Book>, fire: &Thing) -> Result<Burnt, String> {
        let run = || b.run(book, fire);
        self.0.of(|q| q == b, || b.clone(), run)
    }

    /// What was foreseen, or a run now. Who runs it beforehand is waited for.
    pub fn burnt(&self, b: &Burning, book: &Arc<Book>, fire: &Thing) -> Result<Burnt, String> {
        let run = || b.run(book, fire);
        match self.0.asked(|q| q == b) {
            Some(row) => row.1.get_or_init(run).clone(),
            None => run(),
        }
    }

    pub fn knows(&self, b: &Burning) -> bool {
        self.0.asked(|q| q == b).is_some()
    }
}

/// What a fire made of its pieces.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Burnt {
    /// In the order in which they were given. Their stamp is the instant to which the fire was worked out: a fire that went out
    /// before the end of the rows stands at the mark at which it was out, and who asked goes on from there without it.
    pub pieces: Vec<Lump>,
    /// None: it is out, and its gas is gone into the air.
    pub space: Option<Space>,
    /// What the air around gained; what it gave is negative. Pieces, space and this add up to what was, to the grain.
    pub gained: Stuff,
    /// The heat set free in the last piece of time; 0 when it is out.
    pub watts: f64,
}

/// Runs pieces in one space through these rows, from `from` on. **The first piece is the stack of fuel**: it sees its own
/// sticks (`Hearth::view`), the others lie free. Stops when nothing burns or glows any more and the space is as cold as the
/// air around.
pub(crate) fn burn_through(
    book: &Arc<Book>,
    fire: &Thing,
    h: &Hearth,
    space: Option<Space>,
    pieces: &[Lump],
    from: Instant,
    cells: &[Cell],
    pace: Pace,
) -> Result<Burnt, LawsError> {
    let mut b = Burnt {
        pieces: pieces.to_vec(),
        space,
        gained: Stuff::new(),
        watts: 0.0,
    };
    let mut at = from;
    let mut around_k = None;
    'fire: for cell in cells {
        // Without air nothing burns.
        let airless = !cell.around.words.contains_key(PRESS);
        around_k = Some(cell.around.kelvin);
        while at < cell.until {
            if airless || is_out(&b, cell.around.kelvin) {
                break 'fire;
            }
            let until = next_mark(at, pace.piece_min).min(cell.until);
            let ms = until.since(at).as_ms();
            burn_piece(book, fire, h, &mut b, &cell.around, ms, pace.tolerance)?;
            at = until;
        }
    }
    let airless = cells
        .iter()
        .find(|c| c.until > at)
        .is_some_and(|c| !c.around.words.contains_key(PRESS));
    if airless || around_k.is_some_and(|k| is_out(&b, k)) {
        for p in &mut b.pieces {
            p.alight = 0.0;
        }
        if let Some(gas) = b.space.take() {
            add_all(&mut b.gained, &gas.stuff);
        }
        b.watts = 0.0;
    }
    for p in &mut b.pieces {
        p.aged_to = at;
    }
    Ok(b)
}

fn is_out(b: &Burnt, around_k: f64) -> bool {
    let warm = |s: &Space| s.kelvin > around_k + COLD_BY_K;
    !b.pieces.iter().any(glows) && !b.space.as_ref().is_some_and(warm)
}

fn node_of<'a>(fire: &'a Thing, name: &str) -> Result<&'a we_laws::thing::NodeRow, LawsError> {
    let row = fire.nodes.get(name);
    row.ok_or_else(|| LawsError::why(format!("{} has no node {name}", fire.id)))
}

/// The energy that is bound in stuff, J, by the heats of formation of the book.
fn bound_j(book: &Book, stuff: &Stuff) -> f64 {
    let rows = stuff.iter();
    rows.map(|(kind, x)| x.kg() * book.kinds.get(kind).map_or(0.0, |k| k.h))
        .sum()
}

fn bound_in(book: &Book, pieces: &[Lump]) -> f64 {
    pieces.iter().map(|p| bound_j(book, &p.stuff)).sum()
}

/// So many kg of the air around, of the gases that a fire space holds.
fn air_in(around: &Around, gases: &BTreeMap<String, f64>, kg: f64) -> Result<Space, LawsError> {
    let there = around
        .stuff
        .iter()
        .filter(|(kind, q)| gases.contains_key(*kind) && q.value > 0.0);
    let all: f64 = there.clone().map(|(_, q)| q.value).sum();
    let mut stuff = Stuff::new();
    for (kind, q) in there {
        let x = Grain::from_kg(kg * q.value / all);
        let x = x.ok_or_else(|| LawsError::why(format!("{kg} kg of gas in a fire")))?;
        if x > Grain::ZERO {
            stuff.insert(kind.clone(), x);
        }
    }
    Ok(Space {
        stuff,
        kelvin: around.kelvin,
    })
}

/// One piece of time: everything is laid down anew, run, and taken out again.
fn burn_piece(
    book: &Arc<Book>,
    fire: &Thing,
    h: &Hearth,
    b: &mut Burnt,
    around: &Around,
    ms: i64,
    tolerance: f64,
) -> Result<(), LawsError> {
    let mut gas = node_of(fire, SPACE)?.clone();
    let mut around = around.clone();
    // What a room is not told counts as not there, and the gases of a fire go out into it.
    let outside = node_of(fire, HERE)?;
    let unit = |kind: &String| book.kinds.get(kind).map(|k| k.dim.clone());
    for kind in outside.stuff.keys() {
        if let Some(dim) = unit(kind).filter(|_| !around.stuff.contains_key(kind)) {
            around
                .stuff
                .insert(kind.clone(), Quantity { value: 0.0, dim });
        }
    }
    let space = match b.space.take() {
        Some(space) => space,
        None => {
            let new = air_in(&around, &gas.stuff, h.room_kg)?;
            add_all(&mut b.gained, &taken_from(&new.stuff));
            new
        }
    };
    for (word, x) in hot_words(&around, FLAME_K)? {
        gas.par.insert(word, x.value);
    }
    for (word, x) in [
        ("hollow", h.hollow_m2),
        ("rise", h.rise_m),
        ("shines_m2", h.shines_m2),
        ("room_kg", h.room_kg),
        ("mixes", makeup::fire().mixes_s),
    ] {
        gas.par.insert(word.to_string(), x);
    }

    let mut thing = Thing {
        id: fire.id.clone(),
        nodes: BTreeMap::from([
            (SPACE.to_string(), gas),
            (HERE.to_string(), outside.clone()),
        ]),
        links: Vec::new(),
    };
    let (gases, wisps) = above_traces(&space.stuff);
    let mut lots = BTreeMap::from([(
        SPACE.to_string(),
        Lot::at(book, to_kernel(&gases)?, space.kelvin)?,
    )]);
    let laid = node_of(fire, LAID)?;
    let parts: Vec<(Stuff, Stuff)> = b.pieces.iter().map(|p| above_traces(&p.stuff)).collect();
    let named: Vec<Option<String>> = parts
        .iter()
        .enumerate()
        .map(|(i, (stuff, _))| (!stuff.is_empty()).then(|| format!("{LAID}{i}")))
        .collect();
    for ((p, name), (stuff, _)) in b.pieces.iter().zip(&named).zip(&parts) {
        let Some(name) = name else { continue };
        let mut row = laid.clone();
        lay(&mut row, p, true);
        let kelvin = p.kelvin.unwrap_or(around.kelvin);
        lots.insert(name.clone(), Lot::at(book, to_kernel(stuff)?, kelvin)?);
        thing.nodes.insert(name.clone(), row);
    }
    for link in &fire.links {
        if link.a != LAID && link.b != LAID {
            thing.links.push(link.clone());
            continue;
        }
        for (i, name) in named.iter().enumerate() {
            let Some(name) = name else { continue };
            let mut link = link.clone();
            for end in [&mut link.a, &mut link.b] {
                if end.as_str() == LAID {
                    *end = name.clone();
                }
            }
            let view = if i == 0 { h.view } else { 1.0 };
            link.par.insert("view".into(), view);
            // The flame is as wide as its stack: of a thing that lies on it only so much skin is in the fire.
            let skin = b.pieces.get(i).map_or(0.0, |p| p.shape.skin_m2);
            if i > 0 && skin > h.shines_m2 {
                link.par.insert("touch".into(), h.shines_m2 / skin);
            }
            thing.links.push(link);
        }
    }

    let before = bound_in(book, &b.pieces) + bound_j(book, &space.stuff);
    let mut w = World::hosted(book.clone(), tolerance)?;
    w.tell_around(HERE, &around)?;
    let rooms = BTreeMap::from([(HERE.to_string(), HERE.to_string())]);
    w.place_lot(ID, &thing, &rooms, &lots)?;
    w.run_to(ms)?;
    for ((p, name), (_, dust)) in b.pieces.iter_mut().zip(&named).zip(&parts) {
        let Some(name) = name else { continue };
        let node = format!("{ID}.{name}");
        let lot = w.take(&node, &Share::whole())?;
        let was_kg = p.kg();
        p.kelvin = lot.kelvin(book).or(p.kelvin).or(Some(around.kelvin));
        p.stuff = from_kernel(lot.stuff())?;
        add_all(&mut p.stuff, dust);
        p.alight = if p.stuff.is_empty() {
            0.0
        } else {
            alight_of(&w, &node)?
        };
        p.shape = burnt_down(&p.shape, was_kg, p.kg());
    }
    let lot = w.take(&format!("{ID}.{SPACE}"), &Share::whole())?;
    let gained = from_kernel(&w.outside_gain(&format!("{ID}.{HERE}"))?)?;
    let mut stuff = from_kernel(lot.stuff())?;
    add_all(&mut stuff, &wisps);
    let gas = Space {
        stuff,
        kelvin: lot.kelvin(book).unwrap_or(around.kelvin),
    };
    let after = bound_in(book, &b.pieces) + bound_j(book, &gas.stuff) + bound_j(book, &gained);
    b.watts = ((before - after) / (ms as f64 / 1000.0)).max(0.0);
    b.space = Some(gas);
    add_all(&mut b.gained, &gained);
    Ok(())
}

/// A piece in a room that burns, from `from` to `to`: around it is the gas of makeup.json `fire.room_k` and
/// `fire.room_o2`. The gases that come out of it burn outside this account, so they are booked as they are. The stamp stays
/// that of the piece.
pub(crate) fn room_through(
    book: &Arc<Book>,
    thing: &Thing,
    piece: &Lump,
    place: &PlacePhysics,
    from: Instant,
    to: Instant,
) -> Result<(Lump, Stuff), LawsError> {
    let f = makeup::fire();
    let around = burning_room(place, f.room_k, f.room_o2)
        .ok_or_else(|| LawsError::why("without air no room burns"))?;
    let cells = [Cell { until: to, around }];
    run_through(book, thing, piece, from, &cells)
}
