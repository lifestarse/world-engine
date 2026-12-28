//! The host of matter: whatever a thing was in life, its lump (`we_contracts::lump::Lump`) runs under the described book
//! of laws, in the air, the water or the ground where it lies.
//!
//! A lump is brought to now when somebody deals with it, never at midnight. For that it is laid into a law world of its own,
//! which is dropped again: what the outside gained there goes into `WorldState::matter_out` first. Where it lay before it
//! was moved stands in its stays (`Lump::past`), and they are worked out one after the other.
//!
//! * [`air`]: what lies around, row by row. `acts`: what an act does to a lump. [`fire`]: pieces that burn together, and
//!   a piece in a burning room. [`port`]: the same laws for the lots of larders and stalls, with curves for long times.
mod acts;
pub(crate) mod air;
pub(crate) mod fire;
pub(crate) mod port;

pub(crate) use acts::Heated;
use acts::COOKED;

use crate::described::{LawFile, TOLERANCE};
use crate::dispatch::MASS_EPS_KG;
use crate::engine::Engine;
use crate::error::EngineError;
use air::Cell;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use we_contracts::effect::{FoodAt, Party};
use we_contracts::items::{Item, ItemAt};
use we_contracts::keys::SpecKey;
use we_contracts::larder::Lot as FoodLot;
use we_contracts::lump::{Bed, Blaze, Grain, Lump, Shape, Sink, Stay, Stuff};
use we_contracts::makeup;
use we_contracts::scales::PlaceMedium;
use we_core::id::{ActorId, ItemId, PersonId, SiteId};
use we_core::math;
use we_core::record::EventStore;
use we_core::time::{Instant, Span};
use we_laws::thing::{NodeRow, StateRow, Thing};
use we_laws::{Around, Book, Grains, LawsError, Lot, Share, World};

/// The described thing that every lump is laid down as, with its inner and its outside node. The outside node is its own
/// room.
const LUMP: &str = "lump";
const PIECE: &str = "piece";
const HERE: &str = "here";
/// The name of the lump in its law world.
const ID: &str = "x";
/// Who deals with a thing finds it as it was at most this long ago.
const NEAR_AGE: Span = Span(3_600_000);

/// The word for the share of the skin that burns. Only what can burn is laid down with it: without it no law of fire asks
/// for a lump, and it runs faster.
const ALIGHT: &str = "alight";
/// Below this share of the skin the laws let nothing burn any more.
const OUT: f64 = 1e-3;
/// Nothing colder than this glows, and in nothing colder does anything catch fire by itself, K. It only saves work: the laws
/// themselves begin at 600 K.
const HOT_K: f64 = 500.0;
/// What burns by itself is worked out in pieces of this length on the absolute clock, until it is out.
const ALONE_MIN: i64 = 60;

/// The gas by which rot is smelt, and how long a stretch tells how much of it comes out.
const STENCH: &str = "ammonia";
const STENCH_OVER: Span = Span(600_000);

/// Remains that lie open in focus are brought up when a third of their age is not worked out yet, and at least a day.
const MILESTONE_PART: i64 = 3;
const MILESTONE_LEAST: Span = Span(86_400_000);

/// Whether a lump stands too far back for who deals with it or looks at it.
fn is_old(lump: &Lump, at: Instant) -> bool {
    let changes = lump.alight > 0.0 || !lump.past.is_empty();
    at.since(lump.aged_to) > NEAR_AGE || (changes && lump.aged_to < at)
}

/// What the laws make of a lump: the lump, None where it is as it was; where its matter went and what of it; and why not all
/// could be told.
#[derive(Clone, Default)]
pub(crate) struct Become {
    pub next: Option<Lump>,
    pub rows: Vec<(Sink, Stuff)>,
    pub gaps: Vec<(&'static str, String)>,
}

/// What was worked out for a look at a thing (`Engine.seen`). All but `what` and `stench` is the key: the values are a pure
/// function of it and of the state, so an act after a look stores bit for bit what it would have worked out alone.
pub(crate) struct Seen {
    /// The lump as it is stored, with its stamp and its stays.
    of: Lump,
    spot: Spot,
    at: Instant,
    /// None: only its smell was asked for.
    what: Option<Become>,
    stench: Option<f64>,
}

/// Food worked out for a look at a store.
struct SeenLot {
    /// The lot as it is stored, and where the store is.
    of: FoodLot,
    site: SiteId,
    at: Instant,
    found: FoodLot,
    /// The outer None: nobody smelt at it yet; the inner: nobody knows.
    stench: Option<Option<f64>>,
}

/// All that was worked out for looks at the present instant (`Engine.seen`).
#[derive(Default)]
pub(crate) struct SeenNow {
    things: BTreeMap<ItemId, Seen>,
    lots: Vec<SeenLot>,
}

impl SeenNow {
    /// What was noted for another instant is of no use any more.
    fn only(&mut self, at: Instant) {
        self.things.retain(|_, s| s.at == at);
        self.lots.retain(|s| s.at == at);
    }
}

/// A stretch of the time of a lump with all that the laws ask of the world, so that it runs without the world.
struct Stretch {
    from: Instant,
    end: Instant,
    cells: Vec<Cell>,
    sink: Sink,
}

/// A lump that is to be worked out beside others.
struct Job {
    id: ItemId,
    lump: Lump,
    spot: Spot,
    stretches: Vec<Stretch>,
    /// The stays that are not over yet.
    rest: Vec<Stay>,
    /// What lies around in the next minutes; None = nobody asks how it smells.
    sniff: Option<Vec<Cell>>,
}

impl Job {
    /// The same steps as `Engine::become_by`, so the same bits. None: the laws halted, and `become_by` tells of it.
    fn run(&self, book: &Arc<Book>, thing: &Thing) -> Option<(Become, Option<f64>)> {
        let mut now = self.lump.clone();
        now.past.clear();
        let mut rows = Vec::new();
        for s in &self.stretches {
            let (next, gained) = run_through(book, thing, &now, s.from, &s.cells).ok()?;
            now = Lump {
                aged_to: s.end,
                ..next
            };
            rows.push((s.sink, gained));
        }
        now.past = self.rest.clone();
        rows.retain(|(_, stuff)| !stuff.is_empty());
        let sniff = self.sniff.as_ref();
        let stench = sniff.and_then(|cells| stench_of(book, thing, &now, cells));
        let what = Become {
            next: (now != self.lump).then_some(now),
            rows,
            gaps: Vec::new(),
        };
        Some((what, stench))
    }
}

/// The gas of rot that comes out of a lump through these rows of the next minutes, kg/s.
fn stench_of(book: &Arc<Book>, thing: &Thing, lump: &Lump, cells: &[Cell]) -> Option<f64> {
    let end = cells.last()?.until;
    let (_, gained) = run_through(book, thing, lump, end - STENCH_OVER, cells).ok()?;
    let kg = gained.get(STENCH).map_or(0.0, |g| g.kg());
    Some(kg.max(0.0) / STENCH_OVER.as_seconds_f64())
}

impl Seen {
    fn is_of(&self, of: &Lump, spot: &Spot, at: Instant) -> bool {
        self.at == at && self.spot == *spot && self.of == *of
    }
}

/// Where a lump lies, as far as the laws ask.
#[derive(Copy, Clone, Debug, PartialEq)]
pub(crate) struct Spot {
    pub site: SiteId,
    pub indoors: bool,
    pub bed: Bed,
    pub wet: bool,
}

impl Spot {
    fn of_stay(s: &Stay) -> Spot {
        Spot {
            site: s.site,
            indoors: s.indoors,
            bed: s.bed,
            wet: s.wet,
        }
    }

    /// Where the matter goes that leaves a lump here.
    fn sink(&self) -> Sink {
        match self.bed {
            Bed::Ground => Sink::Ground,
            Bed::Open | Bed::Stones if self.wet => Sink::Water,
            Bed::Open | Bed::Stones => Sink::Air,
        }
    }
}

/// Puts the gravity into the world of a book: `world` at the top of a file, or in the `book` of a bundle. False = the file
/// has no world.
fn tell_gravity(file: &mut Value, g: f64) -> bool {
    let has_world = file.get("world").is_some_and(Value::is_object);
    let book = if has_world {
        Some(file)
    } else {
        file.get_mut("book")
    };
    let world = book.and_then(|b| b.get_mut("world"));
    let Some(world) = world.and_then(Value::as_object_mut) else {
        return false;
    };
    world.insert("g".into(), Value::String(format!("{g} m s^-2")));
    true
}

fn numbers(shape: &Shape) -> [(&'static str, f64); 6] {
    [
        ("skin", shape.skin_m2),
        ("size", shape.size_m),
        ("thick", shape.thick_m),
        ("inner_k", shape.inner_k),
        ("bare", shape.bare),
        ("cover", shape.cover),
    ]
}

/// The kernel and the record count in the same grain, so the text of the one is that of the other.
fn to_kernel(stuff: &Stuff) -> Result<BTreeMap<String, Grains>, LawsError> {
    let mut out = BTreeMap::new();
    for (kind, x) in stuff {
        let grains: Grains = x.to_string().parse()?;
        out.insert(kind.clone(), grains);
    }
    Ok(out)
}

fn from_kernel(stuff: &BTreeMap<String, Grains>) -> Result<Stuff, LawsError> {
    let mut out = Stuff::new();
    for (kind, x) in stuff.iter().filter(|(_, x)| !x.is_zero()) {
        let grain = x.to_string().parse::<Grain>();
        let grain =
            grain.map_err(|_| LawsError::why(format!("{x} grains of {kind} are too many")))?;
        out.insert(kind.clone(), grain);
    }
    Ok(out)
}

/// Less than a molecule, grains: the mass of one of water. So little takes part in no reaction, and the kernel, that would
/// turn a part of it over and over, gets no further.
const MOLECULE: Grain = Grain(37_900);

/// What of some matter the laws can work on, and what of it is less than a molecule and stays as it is.
fn whole_molecules(stuff: &Stuff) -> (Stuff, Stuff) {
    let rows = stuff.iter().map(|(kind, x)| (kind.clone(), *x));
    rows.partition(|(_, x)| *x >= MOLECULE)
}

/// Adds rows of matter; a row of nothing is no row.
fn add_all(to: &mut Stuff, more: &Stuff) {
    for (kind, x) in more {
        let sum = to.get(kind).copied().unwrap_or_default() + *x;
        if sum == Grain::ZERO {
            to.remove(kind);
        } else {
            to.insert(kind.clone(), sum);
        }
    }
}

fn taken_from(stuff: &Stuff) -> Stuff {
    stuff.iter().map(|(kind, x)| (kind.clone(), -*x)).collect()
}

/// The next instant after `at` that is a whole number of so many minutes on the absolute clock.
fn next_mark(at: Instant, minutes: i64) -> Instant {
    Instant::at_minute((at.minute().0.div_euclid(minutes) + 1) * minutes)
}

/// The rows that hold between two instants, the last cut to the end.
fn between(cells: &[Cell], from: Instant, to: Instant) -> Vec<Cell> {
    let mut out: Vec<Cell> = Vec::new();
    for cell in cells.iter().filter(|c| c.until > from) {
        if out.last().is_some_and(|c| c.until >= to) {
            break;
        }
        out.push(Cell {
            until: cell.until.min(to),
            around: cell.around.clone(),
        });
    }
    out
}

/// Writes the words of a lump into the row of the node that it is laid down as.
fn lay(row: &mut NodeRow, lump: &Lump, burns: bool) {
    for (name, value) in numbers(&lump.shape) {
        row.par.insert(name.to_string(), value);
    }
    row.state.remove(ALIGHT);
    if burns {
        row.par.insert("kg0".into(), lump.kg());
        row.par.insert("kindles".into(), makeup::fire().kindles_s);
        row.state.insert(
            ALIGHT.into(),
            StateRow {
                value: lump.alight,
                scale: 1e-3,
                min: None,
                max: None,
            },
        );
    }
}

/// The share of the skin of a node that burns; next to nothing is nothing.
fn alight_of(w: &World, node: &str) -> Result<f64, LawsError> {
    let x = w.get(node, ALIGHT)?.map_or(0.0, |q| q.value);
    Ok(if x > OUT { x.min(1.0) } else { 0.0 })
}

/// The form of what a fire left: the skin falls with the mass as the laws of fire count it themselves, so a run that is cut
/// goes on with the same skin.
fn burnt_down(shape: &Shape, before_kg: f64, after_kg: f64) -> Shape {
    let left = math::cbrt((after_kg / before_kg).clamp(0.0, 1.0));
    // A form has a skin, also that of the last crumb.
    let left = if left > 0.0 { left } else { 1.0 };
    Shape {
        skin_m2: shape.skin_m2 * left * left,
        ..*shape
    }
}

/// A lump that lies alone in a law world of its own.
#[derive(Clone)]
struct Laid {
    world: World,
    /// What it was laid down with.
    kelvin: f64,
    burns: bool,
}

impl Laid {
    fn new(
        book: &Arc<Book>,
        thing: &Thing,
        lump: &Lump,
        around: &Around,
        burns: bool,
    ) -> Result<Laid, LawsError> {
        let mut thing = thing.clone();
        let Some(piece) = thing.nodes.get_mut(PIECE) else {
            return Err(LawsError::why(format!("{LUMP} has no node {PIECE}")));
        };
        lay(piece, lump, burns);
        // Never told: it has the temperature of what it lies in.
        let kelvin = lump.kelvin.unwrap_or(around.kelvin);
        let (stuff, _) = whole_molecules(&lump.stuff);
        let lot = Lot::at(book, to_kernel(&stuff)?, kelvin)?;
        let mut world = World::hosted(book.clone(), TOLERANCE)?;
        world.tell_around(HERE, around)?;
        let rooms = BTreeMap::from([(HERE.to_string(), HERE.to_string())]);
        let lots = BTreeMap::from([(PIECE.to_string(), lot)]);
        world.place_lot(ID, &thing, &rooms, &lots)?;
        Ok(Laid {
            world,
            kelvin,
            burns,
        })
    }

    /// Takes the lump out, as it is at the instant to which the world was run, and gives what the outside gained.
    fn take_out(mut self, book: &Book, lump: &Lump) -> Result<(Lump, Stuff), LawsError> {
        let node = format!("{ID}.{PIECE}");
        let lot = self.world.take(&node, &Share::whole())?;
        let gained = from_kernel(&self.world.outside_gain(&format!("{ID}.{HERE}"))?)?;
        let mut out = lump.clone();
        out.kelvin = lot.kelvin(book).or(Some(self.kelvin));
        out.stuff = from_kernel(lot.stuff())?;
        add_all(&mut out.stuff, &whole_molecules(&lump.stuff).1);
        out.alight = 0.0;
        if self.burns {
            out.alight = alight_of(&self.world, &node)?;
            out.shape = burnt_down(&lump.shape, lump.kg(), out.kg());
        }
        Ok((out, gained))
    }
}

/// One run through these rows, with or without the laws of fire.
fn run_once(
    book: &Arc<Book>,
    thing: &Thing,
    lump: &Lump,
    from: Instant,
    cells: &[Cell],
    burns: bool,
) -> Result<(Lump, Stuff), LawsError> {
    let nothing = whole_molecules(&lump.stuff).0.is_empty();
    let Some(first) = cells.first().filter(|_| !nothing) else {
        return Ok((lump.clone(), Stuff::new()));
    };
    let mut laid = Laid::new(book, thing, lump, &first.around, burns)?;
    for (i, cell) in cells.iter().enumerate() {
        if i > 0 {
            laid.world.tell_around(HERE, &cell.around)?;
        }
        laid.world.run_to(cell.until.since(from).as_ms())?;
    }
    laid.take_out(book, lump)
}

/// Whether a lump burns, or is hot enough to glow.
fn glows(lump: &Lump) -> bool {
    lump.dry_kg() > 0.0 && (lump.alight > 0.0 || lump.kelvin.is_some_and(|k| k > HOT_K))
}

/// Runs a lump from `from` through these rows. Gives it as it is at the end of the last, and what the outside gained. The
/// stamp stays that of the lump: the caller knows what the time means. What burns, burns on by itself until it is out.
fn run_through(
    book: &Arc<Book>,
    thing: &Thing,
    lump: &Lump,
    from: Instant,
    cells: &[Cell],
) -> Result<(Lump, Stuff), LawsError> {
    let Some(end) = cells.last().map(|c| c.until) else {
        return Ok((lump.clone(), Stuff::new()));
    };
    if lump.dry_kg() > 0.0 && cells.iter().any(|c| c.around.kelvin > HOT_K) {
        return run_once(book, thing, lump, from, cells, true);
    }
    let mut lump = lump.clone();
    let mut gained = Stuff::new();
    let mut at = from;
    while at < end && glows(&lump) {
        let until = next_mark(at, ALONE_MIN).min(end);
        let (next, more) = run_once(book, thing, &lump, at, &between(cells, at, until), true)?;
        add_all(&mut gained, &more);
        lump = next;
        at = until;
    }
    if at < end {
        let (next, more) = run_once(book, thing, &lump, at, &between(cells, at, end), false)?;
        add_all(&mut gained, &more);
        lump = next;
    }
    Ok((lump, gained))
}

impl<S: EventStore> Engine<S> {
    /// Tells the book the gravity of this world (the key `world.g` of the file that has a world) and describes it.
    /// Refused as `describe` refuses; and when no file has a world.
    pub fn describe_matter(&mut self, files: &[LawFile]) -> Result<(), EngineError> {
        let laws = |e: LawsError| EngineError::Laws(e.to_string());
        let g = self.or.gravity_ms2();
        let mut told = false;
        let mut out = Vec::with_capacity(files.len());
        for f in files {
            // Read as the kernel reads it, so that a key given twice is still refused.
            let mut v = we_laws::json::parse(&f.name, &f.text).map_err(laws)?;
            let text = if tell_gravity(&mut v, g) {
                told = true;
                v.to_string()
            } else {
                f.text.clone()
            };
            out.push(LawFile {
                name: f.name.clone(),
                text,
            });
        }
        if !told {
            return Err(EngineError::Laws(
                "no file has a world that could be told its gravity".into(),
            ));
        }
        self.describe(&out)
    }

    /// The book and the thing that lumps are run as; None = none is described.
    pub(crate) fn matter_book(&self) -> Option<(Arc<Book>, Thing)> {
        let d = self.described.as_ref()?;
        Some((d.book.clone(), d.things.get(LUMP)?.clone()))
    }

    /// Where a thing lies, by the outermost thing it is in. None = nobody knows where it is.
    pub(crate) fn spot_of(&self, it: &Item) -> Option<Spot> {
        let open = |site, indoors| Spot {
            site,
            indoors,
            bed: Bed::Open,
            wet: false,
        };
        match self.st.items.root(&it.at)? {
            ItemAt::Person {
                holder: ActorId::Person(p),
                ..
            } => {
                let site = self.st.people.get(*p)?.core.site;
                // The people of a site out of focus live in their dwellings, as the daily tick has it; who is
                // at no place is on the road.
                let indoors = self.graphs.get(&site).is_none_or(|g| {
                    self.st
                        .whereabouts
                        .place_of(ActorId::Person(*p))
                        .is_some_and(|here| g.indoors(here))
                });
                Some(open(site, indoors))
            }
            ItemAt::Person {
                holder: ActorId::Creature(c),
                ..
            } => Some(open(self.st.creatures.get(*c)?.site, false)),
            ItemAt::Place { holder, .. } => {
                let mut graphs = self.graphs.iter();
                let (site, indoors, wet) = graphs
                    .find_map(|(site, g)| {
                        let place = g.place(*holder)?;
                        let wet = place.medium == PlaceMedium::Water;
                        Some((*site, g.indoors(*holder), wet))
                    })
                    .or_else(|| {
                        let known = we_sim::remains::place_kind(&self.st, *holder)?;
                        Some((known.site, known.indoors, known.wet))
                    })?;
                // Who digs a thing up takes it out of hiding.
                let hidden = it.hidden && it.at.container().is_none();
                let bed = it.lump.as_ref().filter(|_| hidden).map(|l| l.bed);
                Some(Spot {
                    bed: bed.unwrap_or_default(),
                    wet,
                    ..open(site, indoors)
                })
            }
            ItemAt::In { .. } => None,
        }
    }

    /// What becomes of a lump up to `at`, without changing the world: stay after stay, then where it lies now. It has the
    /// stamp it reached: where the air is unknown that is the first unknown instant, and the rest is made up later. A stay that
    /// ends after `at` keeps its rest.
    fn become_by(&self, lump: &Lump, spot: Option<Spot>, at: Instant, about: &str) -> Become {
        let mut out = Become::default();
        let Some((book, thing)) = self.matter_book() else {
            out.gaps.push((
                "world.matter.no_book",
                "no laws of matter are described".into(),
            ));
            return out;
        };
        let mut now = lump.clone();
        let mut past = std::mem::take(&mut now.past).into_iter();
        while let Some(mut stay) = past.next() {
            let end = stay.until.min(at);
            if now.aged_to < end {
                self.lie_through(&book, &thing, &mut now, &mut stay, end, about, &mut out);
            }
            if now.aged_to < end || stay.until > at {
                now.past.push(stay);
                now.past.extend(past.by_ref());
                break;
            }
            // Whoever leaves a pyre leaves its ash, its coals and the wood that did not burn.
            if let Some(Blaze::Pyre { fuel }) = stay.fire {
                out.rows.push((Sink::Ground, fuel.stuff));
            }
        }
        if now.past.is_empty() && now.aged_to < at {
            match spot {
                Some(spot) => self.lie(&book, &thing, &mut now, &spot, at, about, &mut out),
                None => out
                    .gaps
                    .push(("world.matter.air", format!("no place: {about}"))),
            }
        }
        out.rows.retain(|(_, stuff)| !stuff.is_empty());
        out.next = (now != *lump).then_some(now);
        out
    }

    /// It lies at a spot up to `end`, or up to the first instant at which the air is unknown.
    fn lie(
        &self,
        book: &Arc<Book>,
        thing: &Thing,
        now: &mut Lump,
        spot: &Spot,
        end: Instant,
        about: &str,
        out: &mut Become,
    ) {
        let cells = self.known_cells(spot, now.aged_to, end, out);
        let Some(reached) = cells.last().map(|c| c.until) else {
            return;
        };
        match run_through(book, thing, now, now.aged_to, &cells) {
            Ok((next, gained)) => {
                *now = Lump {
                    aged_to: reached,
                    ..next
                };
                out.rows.push((spot.sink(), gained));
            }
            Err(e) => out
                .gaps
                .push(("world.matter.halted", format!("{about}: {e}"))),
        }
    }

    /// The rows around a spot, as far as they are known; the first unknown is a gap.
    fn known_cells(&self, spot: &Spot, from: Instant, to: Instant, out: &mut Become) -> Vec<Cell> {
        match self.around(spot, from, to) {
            Ok(cells) => cells,
            Err((cells, _)) => {
                out.gaps
                    .push(("world.matter.air", format!("{}: unknown", spot.site)));
                cells
            }
        }
    }

    /// One stay up to `end`, in its fire if it had one.
    fn lie_through(
        &self,
        book: &Arc<Book>,
        thing: &Thing,
        now: &mut Lump,
        stay: &mut Stay,
        end: Instant,
        about: &str,
        out: &mut Become,
    ) {
        let spot = Spot::of_stay(stay);
        let halted = |e: LawsError| ("world.matter.halted", format!("{about}: {e}"));
        match &mut stay.fire {
            // In the water and in the ground nothing burns.
            Some(_) if spot.wet || spot.bed == Bed::Ground => {}
            None => {}
            Some(Blaze::Room) => {
                let place = self
                    .st
                    .sites
                    .get(spot.site)
                    .and_then(|s| self.or.place(&self.st, s.lat, s.lon, now.aged_to));
                let Some(place) = place else {
                    out.gaps
                        .push(("world.matter.air", format!("{}: unknown", spot.site)));
                    return;
                };
                if place.o2_bar > 0.0 {
                    match fire::room_through(book, thing, now, &place, now.aged_to, end) {
                        Ok((next, gained)) => {
                            *now = Lump {
                                aged_to: end,
                                ..next
                            };
                            out.rows.push((Sink::Air, gained));
                        }
                        Err(e) => out.gaps.push(halted(e)),
                    }
                    return;
                }
            }
            Some(Blaze::Pyre { fuel }) => {
                let Some(law) = self.described.as_ref().and_then(|d| d.fire.as_ref()) else {
                    out.gaps.push((
                        "world.matter.no_book",
                        "no law of a fire is described".into(),
                    ));
                    return;
                };
                let from = now.aged_to;
                let cells = self.known_cells(&spot, from, end, out);
                let hearth = fire::Hearth::of_stack(fuel.kg());
                let pieces = [(**fuel).clone(), now.clone()];
                let long = fire::PYRE;
                match fire::burn_through(book, law, &hearth, None, &pieces, from, &cells, long) {
                    Ok(burnt) => {
                        let mut gained = burnt.gained;
                        // Nobody keeps the gas of a fire that burns on: it goes, and new air comes in.
                        if let Some(space) = &burnt.space {
                            add_all(&mut gained, &space.stuff);
                        }
                        out.rows.push((Sink::Air, gained));
                        let mut pieces = burnt.pieces.into_iter();
                        if let (Some(left), Some(next)) = (pieces.next(), pieces.next()) {
                            **fuel = left;
                            *now = next;
                        }
                    }
                    Err(e) => {
                        out.gaps.push(halted(e));
                        return;
                    }
                }
            }
        }
        // Without a fire, or when it went out before the end.
        if now.aged_to < end {
            self.lie(book, thing, now, &spot, end, about, out);
        }
        if let Some(Blaze::Pyre { fuel }) = &mut stay.fire {
            fuel.aged_to = now.aged_to;
        }
    }

    /// The stretches of a lump up to `at` and the stays that are not over then. None: a pyre, whose end only the laws tell, or
    /// something unknown; then `become_by` goes step by step.
    fn stretches(
        &self,
        lump: &Lump,
        spot: &Spot,
        at: Instant,
    ) -> Option<(Vec<Stretch>, Vec<Stay>)> {
        let mut out = Vec::new();
        let mut from = lump.aged_to;
        let lies = |spot: &Spot, from: Instant, end: Instant| {
            let cells = self.around(spot, from, end).ok()?;
            Some(Stretch {
                from,
                end,
                cells,
                sink: spot.sink(),
            })
        };
        for (i, stay) in lump.past.iter().enumerate() {
            let there = Spot::of_stay(stay);
            let end = stay.until.min(at);
            if from < end {
                let smothered = there.wet || there.bed == Bed::Ground;
                let stretch = match &stay.fire {
                    Some(Blaze::Pyre { .. }) => return None,
                    Some(Blaze::Room) if !smothered => {
                        let s = self.st.sites.get(there.site)?;
                        let place = self.or.place(&self.st, s.lat, s.lon, from)?;
                        if place.o2_bar > 0.0 {
                            let f = makeup::fire();
                            let around = air::burning_room(&place, f.room_k, f.room_o2)?;
                            Stretch {
                                from,
                                end,
                                cells: vec![Cell { until: end, around }],
                                sink: Sink::Air,
                            }
                        } else {
                            lies(&there, from, end)?
                        }
                    }
                    Some(Blaze::Room) | None => lies(&there, from, end)?,
                };
                out.push(stretch);
                from = end;
            }
            if stay.until > at {
                return Some((out, lump.past[i..].to_vec()));
            }
            // What is left of the fuel of a pyre goes into the ground.
            if matches!(stay.fire, Some(Blaze::Pyre { .. })) {
                return None;
            }
        }
        if from < at {
            out.push(lies(spot, from, at)?);
        }
        Some((out, Vec::new()))
    }

    /// Works out several things for now side by side and notes them, so that who asks for one of them next finds it. Each is a
    /// function of itself and of its place alone: nothing but the time it takes hangs on how many run at once.
    fn work_out(&self, ids: &[ItemId], sniff: bool) {
        let now = self.st.now;
        let Some((book, thing)) = self.matter_book().filter(|_| ids.len() > 1) else {
            return;
        };
        let mut jobs = Vec::new();
        for id in ids.iter().filter(|id| !self.is_burning(**id)) {
            let it = self.st.items.get(*id);
            let Some((lump, Some(spot))) = it.and_then(|it| self.bedded(it)) else {
                continue;
            };
            let known = |s: &Seen| s.is_of(&lump, &spot, now) && s.what.is_some();
            if lump.aged_to >= now || self.seen().things.get(id).is_some_and(known) {
                continue;
            }
            let Some((stretches, rest)) = self.stretches(&lump, &spot, now) else {
                continue;
            };
            let sniff = sniff.then(|| self.around(&spot, now, now + STENCH_OVER).ok());
            jobs.push(Job {
                id: *id,
                lump,
                spot,
                stretches,
                rest,
                sniff: sniff.flatten(),
            });
        }
        if jobs.len() < 2 {
            return;
        }
        let threads = std::thread::available_parallelism().map_or(1, |n| n.get());
        let next = AtomicUsize::new(0);
        let done = Mutex::new(Vec::new());
        std::thread::scope(|scope| {
            for _ in 0..threads.min(jobs.len()) {
                scope.spawn(|| {
                    while let Some(job) = jobs.get(next.fetch_add(1, Ordering::Relaxed)) {
                        if let Some((what, stench)) = job.run(&book, &thing) {
                            let mut done = done.lock().unwrap_or_else(PoisonError::into_inner);
                            done.push((job, what, stench));
                        }
                    }
                });
            }
        });
        for (job, what, stench) in done.into_inner().unwrap_or_else(PoisonError::into_inner) {
            self.remember(job.id, &job.lump, job.spot, now, |s| {
                s.what = Some(what);
                s.stench = stench;
            });
        }
    }

    /// The things that lie open beside a thing, or that the same actor has on him, and stand too far back: who looks at one
    /// of them looks at all.
    fn lies_with(&self, it: &Item) -> Vec<ItemId> {
        let now = self.st.now;
        let same = |other: &Item| match (&it.at, &other.at) {
            (ItemAt::Place { holder: a, .. }, ItemAt::Place { holder: b, .. }) => {
                a == b && (!other.hidden || other.id == it.id)
            }
            (ItemAt::Person { holder: a, .. }, ItemAt::Person { holder: b, .. }) => a == b,
            _ => false,
        };
        let items = self.st.items.iter();
        let old = items.filter(|o| o.lump.as_ref().is_some_and(|l| is_old(l, now)) && same(o));
        old.map(|o| o.id).collect()
    }

    fn seen(&self) -> MutexGuard<'_, SeenNow> {
        self.seen.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// `become_by` for a thing; for now it is worked out only once.
    fn become_of(
        &self,
        id: ItemId,
        lump: &Lump,
        spot: Option<Spot>,
        at: Instant,
        about: &str,
    ) -> Become {
        let Some(here) = spot.filter(|_| at == self.st.now) else {
            return self.become_by(lump, spot, at, about);
        };
        let known = self
            .seen()
            .things
            .get(&id)
            .filter(|s| s.is_of(lump, &here, at))
            .and_then(|s| s.what.clone());
        if let Some(what) = known {
            return what;
        }
        let what = self.become_by(lump, spot, at, about);
        self.remember(id, lump, here, at, |s| s.what = Some(what.clone()));
        what
    }

    /// Notes what was worked out for a thing. What was noted for another instant is of no use any more.
    fn remember(
        &self,
        id: ItemId,
        of: &Lump,
        spot: Spot,
        at: Instant,
        note: impl FnOnce(&mut Seen),
    ) {
        let mut seen = self.seen();
        seen.only(at);
        let seen = &mut seen.things;
        if !seen.get(&id).is_some_and(|s| s.is_of(of, &spot, at)) {
            let new = Seen {
                of: of.clone(),
                spot,
                at,
                what: None,
                stench: None,
            };
            seen.insert(id, new);
        }
        if let Some(s) = seen.get_mut(&id) {
            note(s);
        }
    }

    /// Books what left a lump and tells what is unknown. None = nothing changed.
    fn take_over(&mut self, run: Become) -> Option<Lump> {
        for (code, about) in run.gaps {
            self.gap(code, about);
        }
        self.st.matter_out.out_all(&run.rows);
        run.next
    }

    /// Works a lump out up to `at` and books what left it. None = nothing changed.
    pub(crate) fn bring_lump(
        &mut self,
        lump: &Lump,
        spot: Option<Spot>,
        at: Instant,
        about: &str,
    ) -> Option<Lump> {
        let run = self.become_by(lump, spot, at, about);
        self.take_over(run)
    }

    /// The lump of a thing as it lies in its place: what lies open there is in no ground and under no stones any more.
    fn bedded(&self, it: &Item) -> Option<(Lump, Option<Spot>)> {
        let mut lump = it.lump.clone()?;
        let spot = self.spot_of(it);
        if let Some(spot) = spot {
            lump.bed = spot.bed;
        }
        Some((lump, spot))
    }

    /// Whether a thing lies on a fire of the acts that burns. Then `burn_fires` works it out with the fire, and nobody else.
    fn is_burning(&self, id: ItemId) -> bool {
        self.acts_ext.elements.burns(id)
    }

    /// The matter of a thing as who looks at it now finds it. Looking is no input of the log, so nothing is stored: the
    /// decision that follows brings it to the same instant by the same steps (`bring_near`).
    pub(crate) fn lump_seen(&self, it: &Item) -> Option<Lump> {
        let now = self.st.now;
        let (lump, spot) = self.bedded(it)?;
        if !is_old(&lump, now) || self.is_burning(it.id) {
            return Some(lump);
        }
        if let Some(spot) = &spot {
            let known = |s: &Seen| s.is_of(&lump, spot, now) && s.what.is_some();
            let known = self.seen().things.get(&it.id).is_some_and(known);
            if !known {
                self.work_out(&self.lies_with(it), true);
            }
        }
        let run = self.become_of(it.id, &lump, spot, now, it.spec.as_str());
        Some(run.next.unwrap_or(lump))
    }

    /// The gas of rot that comes out of a thing now, kg/s: what the laws give in the next minutes. None = nobody knows.
    pub(crate) fn stench_kg_s(&self, it: &Item) -> Option<f64> {
        let now = self.st.now;
        let (stored, spot) = self.bedded(it)?;
        let spot = spot?;
        let known = || {
            let seen = self.seen();
            let seen = seen.things.get(&it.id);
            seen.filter(|s| s.is_of(&stored, &spot, now))
                .and_then(|s| s.stench)
        };
        if let Some(kg_s) = known() {
            return Some(kg_s);
        }
        let lump = self.lump_seen(it)?;
        // The look may have told it too.
        if let Some(kg_s) = known() {
            return Some(kg_s);
        }
        let (book, thing) = self.matter_book()?;
        let cells = self.around(&spot, now, now + STENCH_OVER).ok()?;
        let kg_s = stench_of(&book, &thing, &lump, &cells)?;
        self.remember(it.id, &stored, spot, now, |s| s.stench = Some(kg_s));
        Some(kg_s)
    }

    /// The oldest food of a spec in a larder or on a stall, as who looks at it now finds it. Nothing is stored. None = there
    /// is none.
    pub(crate) fn lot_seen(&self, at: FoodAt, spec: &SpecKey, raw: bool) -> Option<FoodLot> {
        let (larder, site) = match at {
            FoodAt::Of(Party::Person(p)) => {
                let p = self.st.people.get(p)?;
                (&p.econ.larder, p.core.site)
            }
            FoodAt::Market(site) => (&self.st.sites.get(site)?.market.larder, site),
            FoodAt::Of(_) | FoodAt::Out(_) => return None,
        };
        let lot = larder.first(spec, raw)?.clone();
        let (now, from) = (self.st.now, lot.lump.aged_to);
        if !is_old(&lot.lump, now) {
            return Some(lot);
        }
        let known = |s: &&SeenLot| s.at == now && s.site == site && s.of == lot;
        if let Some(s) = self.seen().lots.iter().find(known) {
            return Some(s.found.clone());
        }
        let Some((book, thing)) = self.matter_book() else {
            return Some(lot);
        };
        let shelf = Spot {
            site,
            indoors: true,
            bed: Bed::Open,
            wet: false,
        };
        // What is unknown is told as a gap by the daily round, which stores.
        let Ok(cells) = self.around(&shelf, from, now) else {
            return Some(lot);
        };
        let found = match port::run_lot(&book, &thing, &lot, from, &cells) {
            Ok((next, _)) => FoodLot {
                lump: Lump {
                    aged_to: now,
                    ..next
                },
                along_h: None,
                ..lot.clone()
            },
            Err(_) => lot.clone(),
        };
        let mut seen = self.seen();
        seen.only(now);
        seen.lots.push(SeenLot {
            of: lot,
            site,
            at: now,
            found: found.clone(),
            stench: None,
        });
        Some(found)
    }

    /// How a lot that `lot_seen` gave smells now, by `sniff`, which is asked once for an instant.
    pub(crate) fn lot_smelt(
        &self,
        found: &FoodLot,
        site: SiteId,
        sniff: impl FnOnce() -> Option<f64>,
    ) -> Option<f64> {
        let now = self.st.now;
        let is_it = |s: &SeenLot| s.at == now && s.site == site && s.found == *found;
        let known = self
            .seen()
            .lots
            .iter()
            .find(|s| is_it(s))
            .and_then(|s| s.stench);
        if let Some(stench) = known {
            return stench;
        }
        let stench = sniff();
        let mut seen = self.seen();
        seen.only(now);
        if let Some(s) = seen.lots.iter_mut().find(|s| is_it(s)) {
            s.stench = Some(stench);
        } else {
            // It was dealt with a moment ago, so nothing had to be worked out to look at it.
            seen.lots.push(SeenLot {
                of: found.clone(),
                site,
                at: now,
                found: found.clone(),
                stench: Some(stench),
            });
        }
        stench
    }

    /// Brings one thing to `at` and stores it. What has next to nothing left is gone.
    pub(crate) fn bring_item(&mut self, id: ItemId, at: Instant) {
        let Some(it) = self.st.items.get(id).filter(|_| !self.is_burning(id)) else {
            return;
        };
        let Some((lump, spot)) = self.bedded(it).filter(|(l, _)| l.aged_to < at) else {
            return;
        };
        let about = it.spec.as_str().to_string();
        let run = self.become_of(id, &lump, spot, at, &about);
        let Some(next) = self.take_over(run) else {
            return;
        };
        let left_kg = next.kg();
        if let Some(it) = self.st.items.get_mut(id) {
            it.set_lump(next);
        }
        if !(left_kg > MASS_EPS_KG) {
            self.st.remove_item(id);
            self.acts_ext.elements.water.remove(&id);
        }
    }

    /// Brings all lumps a person can deal with (on him, at his place, in containers there) to `at`, if they stand more than
    /// an hour back.
    pub(crate) fn bring_near(&mut self, who: PersonId, at: Instant) {
        let me = ActorId::Person(who);
        let here = self.st.whereabouts.place_of(me);
        let items = &self.st.items;
        let near = items
            .iter()
            .filter(|it| it.lump.as_ref().is_some_and(|l| is_old(l, at)))
            .filter(|it| match items.root(&it.at) {
                Some(ItemAt::Person { holder, .. }) => *holder == me,
                Some(ItemAt::Place { holder, .. }) => Some(*holder) == here,
                _ => false,
            });
        let near: Vec<ItemId> = near.map(|it| it.id).collect();
        if at == self.st.now {
            self.work_out(&near, false);
        }
        for id in near {
            self.bring_item(id, at);
        }
    }

    /// Brings the remains that lie open in these settlements to now when much of their age is not worked out yet: who looks at
    /// them then has at most the last part to wait for. Called at instants that stand in the log (a midnight, the end of a
    /// skip), so a world that was opened has the same stamps.
    pub(crate) fn milestones(&mut self, sites: &[SiteId]) {
        let now = self.st.now;
        let sites: BTreeSet<SiteId> = sites.iter().copied().collect();
        let due = |l: &Lump| {
            let back = now.since(l.aged_to);
            let age = now.since(l.born);
            back >= MILESTONE_LEAST && back.as_ms().saturating_mul(MILESTONE_PART) > age.as_ms()
        };
        let old = self
            .st
            .items
            .iter()
            .filter(|it| it.lump.as_ref().is_some_and(|l| l.was.is_some() && due(l)));
        let old = old.filter(|it| {
            self.spot_of(it)
                .is_some_and(|s| s.bed == Bed::Open && sites.contains(&s.site))
        });
        let old: Vec<ItemId> = old.map(|it| it.id).collect();
        self.work_out(&old, false);
        for id in old {
            self.bring_item(id, now);
        }
    }

    /// Brings the remains that lie at no known place of a settlement to `at`: they lie in its open country.
    pub(crate) fn bring_strays(&mut self, site: SiteId, at: Instant) {
        for i in 0..self.st.strays.len() {
            let Some(s) = self.st.strays.get(i) else {
                break;
            };
            if s.site != site || s.lump.aged_to >= at {
                continue;
            }
            let lump = s.lump.clone();
            let spot = Spot {
                site,
                indoors: false,
                bed: lump.bed,
                wet: false,
            };
            let next = self.bring_lump(&lump, Some(spot), at, "stray remains");
            if let (Some(next), Some(s)) = (next, self.st.strays.get_mut(i)) {
                s.lump = next;
            }
        }
        // The last crumbs belong to the ground they lie on.
        let (strays, gone): (Vec<_>, Vec<_>) = std::mem::take(&mut self.st.strays)
            .into_iter()
            .partition(|s| s.site != site || s.lump.kg() > MASS_EPS_KG);
        self.st.strays = strays;
        for s in gone {
            self.st.matter_out.out(Sink::Ground, &s.lump.stuff);
            for fuel in s.lump.fuel_in_stays() {
                self.st.matter_out.out(Sink::Ground, &fuel.stuff);
            }
        }
    }
}
