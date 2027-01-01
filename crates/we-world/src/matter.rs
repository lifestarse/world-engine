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

pub(crate) use acts::{Heated, COOKED};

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
use we_core::id::{ActorId, ItemId, PersonId, PlaceId, SiteId};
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
pub(crate) fn is_old(lump: &Lump, at: Instant) -> bool {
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

/// The laws that a lump runs under.
struct Laws<'a> {
    book: &'a Arc<Book>,
    /// What a lump is laid down as.
    lump: &'a Thing,
    /// What a fire is laid down as; None = no law of a fire is described.
    fire: Option<&'a Thing>,
}

/// A stretch of the time of a lump with all that the laws ask of the world, so that it runs without the world.
struct Stretch {
    /// The stay of the lump that it is of; None: where it lies now.
    stay: Option<usize>,
    end: Instant,
    /// What lies around, as far as it is known.
    cells: Vec<Cell>,
    sink: Sink,
    /// It lies on a pyre that can burn there.
    pyre: bool,
}

/// The way of a lump up to an instant, as it was read from the world (`Engine::way_of`).
struct Way {
    lump: Lump,
    stretches: Vec<Stretch>,
    /// So many of its stays are over then.
    over: usize,
    /// What of the way is not known.
    gaps: Vec<(&'static str, String)>,
}

/// A lump that is to be worked out beside others.
struct Job {
    id: ItemId,
    spot: Spot,
    way: Way,
    /// What it is, for the gaps.
    about: String,
    /// What lies around in the next minutes; None = nobody asks how it smells.
    sniff: Option<Vec<Cell>>,
}

impl Stretch {
    /// Runs the lump, and the fuel of its pyre with it, as far as the rows go. What left it goes into `rows`.
    fn run(
        &self,
        laws: &Laws<'_>,
        now: &mut Lump,
        mut fuel: Option<&mut Lump>,
        rows: &mut Vec<(Sink, Stuff)>,
    ) -> Result<(), LawsError> {
        let Some(reached) = self.cells.last().map(|c| c.until) else {
            return Ok(());
        };
        let from = now.aged_to;
        if let Some((fuel, law)) = fuel.as_deref_mut().zip(laws.fire) {
            let hearth = fire::Hearth::of_stack(fuel.kg());
            let pieces = [fuel.clone(), now.clone()];
            let (book, long) = (laws.book, fire::PYRE);
            let burnt =
                fire::burn_through(book, law, &hearth, None, &pieces, from, &self.cells, long)?;
            let mut gained = burnt.gained;
            // Nobody keeps the gas of a fire that burns on: it goes, and new air comes in.
            if let Some(space) = &burnt.space {
                add_all(&mut gained, &space.stuff);
            }
            rows.push((Sink::Air, gained));
            let mut pieces = burnt.pieces.into_iter();
            if let (Some(left), Some(next)) = (pieces.next(), pieces.next()) {
                (*fuel, *now) = (left, next);
            }
        }
        // Without a fire, or when it went out before the end.
        if now.aged_to < reached {
            let later;
            let cells = if now.aged_to == from {
                &self.cells
            } else {
                later = between(&self.cells, now.aged_to, reached);
                &later
            };
            let (next, gained) = run_through(laws.book, laws.lump, now, now.aged_to, cells)?;
            *now = Lump {
                aged_to: reached,
                ..next
            };
            rows.push((self.sink, gained));
        }
        if let Some(fuel) = fuel {
            fuel.aged_to = now.aged_to;
        }
        Ok(())
    }
}

impl Way {
    /// What the laws make of the lump on its way. It has the stamp it reached: where the air is unknown or the laws halt,
    /// the rest is made up later, and a stay that is not over keeps its rest.
    fn run(&self, laws: &Laws<'_>, about: &str) -> Become {
        let mut now = self.lump.clone();
        let mut past = std::mem::take(&mut now.past);
        let mut over = self.over;
        let mut out = Become {
            gaps: self.gaps.clone(),
            ..Become::default()
        };
        for s in &self.stretches {
            let fire = s.stay.filter(|_| s.pyre).and_then(|i| past.get_mut(i));
            let fuel = fire.and_then(|stay| match &mut stay.fire {
                Some(Blaze::Pyre { fuel }) => Some(&mut **fuel),
                Some(Blaze::Room) | None => None,
            });
            if let Err(e) = s.run(laws, &mut now, fuel, &mut out.rows) {
                out.gaps
                    .push(("world.matter.halted", format!("{about}: {e}")));
            }
            if now.aged_to < s.end {
                over = s.stay.unwrap_or(over);
                break;
            }
        }
        // Whoever leaves a pyre leaves its ash, its coals and the wood that did not burn.
        for stay in past.drain(..over) {
            if let Some(Blaze::Pyre { fuel }) = stay.fire {
                out.rows.push((Sink::Ground, fuel.stuff));
            }
        }
        now.past = past;
        out.rows.retain(|(_, stuff)| !stuff.is_empty());
        out.next = (now != self.lump).then_some(now);
        out
    }
}

impl Job {
    fn run(&self, laws: &Laws<'_>) -> (Become, Option<f64>) {
        let what = self.way.run(laws, &self.about);
        let now = what.next.as_ref().unwrap_or(&self.way.lump);
        let sniff = self.sniff.as_ref().filter(|_| what.gaps.is_empty());
        let stench = sniff.and_then(|cells| stench_of(laws.book, laws.lump, now, cells));
        (what, stench)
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
    /// The place itself; None = some room of the settlement.
    pub room: Option<PlaceId>,
    pub bed: Bed,
    pub wet: bool,
}

impl Spot {
    fn of_stay(s: &Stay) -> Spot {
        Spot {
            site: s.site,
            indoors: s.indoors,
            room: None,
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

/// Less than a molecule, grains: the mass of one of water. So little takes part in no reaction.
const MOLECULE: Grain = Grain(37_900);
/// One part in so many of a lump decides nothing about it: a thousandth of the germs that the cleanest air brings. The
/// kernel, that would turn a part of it over and over, would get no further. // [unverified]
const TRACE: i128 = 1_000_000_000_000_000;

/// What of some matter the laws can work on, and the traces in it, which stay as they are.
fn above_traces(stuff: &Stuff) -> (Stuff, Stuff) {
    let all: i128 = stuff.values().map(|x| x.0).sum();
    let least = MOLECULE.max(Grain(all / TRACE));
    let rows = stuff.iter().map(|(kind, x)| (kind.clone(), *x));
    rows.partition(|(_, x)| *x >= least)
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
pub(crate) fn next_mark(at: Instant, minutes: i64) -> Instant {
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
        let (stuff, _) = above_traces(&lump.stuff);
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
        add_all(&mut out.stuff, &above_traces(&lump.stuff).1);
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
    let nothing = above_traces(&lump.stuff).0.is_empty();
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
        let open = |site, indoors, room| Spot {
            site,
            indoors,
            room,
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
                let here = self.here_now(*p);
                let (indoors, room) = match self.graphs.get(&site) {
                    Some(g) => (here.is_some_and(|here| g.indoors(here)), here),
                    None => (true, self.st.people.get(*p)?.ext.home),
                };
                Some(open(site, indoors, room))
            }
            ItemAt::Person {
                holder: ActorId::Creature(c),
                ..
            } => Some(open(self.st.creatures.get(*c)?.site, false, None)),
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
                    ..open(site, indoors, Some(*holder))
                })
            }
            ItemAt::In { .. } => None,
        }
    }

    /// The laws of matter and of fire; None = no laws of matter are described.
    fn laws(&self) -> Option<Laws<'_>> {
        let d = self.described.as_ref()?;
        Some(Laws {
            book: &d.book,
            lump: d.things.get(LUMP)?,
            fire: d.fire.as_ref(),
        })
    }

    /// What becomes of a lump up to `at`, without changing the world: stay after stay, then where it lies now.
    fn become_by(&self, lump: &Lump, spot: Option<Spot>, at: Instant, about: &str) -> Become {
        match self.laws() {
            Some(laws) => self.way_of(lump, spot, at, about).run(&laws, about),
            None => Become {
                gaps: vec![(
                    "world.matter.no_book",
                    "no laws of matter are described".into(),
                )],
                ..Become::default()
            },
        }
    }

    /// Reads all that the laws will ask about a lump up to `at`. It ends at the first instant that is unknown.
    fn way_of(&self, lump: &Lump, spot: Option<Spot>, at: Instant, about: &str) -> Way {
        let mut way = Way {
            lump: lump.clone(),
            stretches: Vec::new(),
            over: 0,
            gaps: Vec::new(),
        };
        let mut from = lump.aged_to;
        for (i, stay) in lump.past.iter().enumerate() {
            let end = stay.until.min(at);
            if from < end {
                let there = Spot::of_stay(stay);
                if !self.go_through(&mut way, Some((i, stay)), &there, from, end) {
                    return way;
                }
                from = end;
            }
            if stay.until > at {
                return way;
            }
            way.over = i + 1;
        }
        if from < at {
            match spot {
                Some(spot) => {
                    self.go_through(&mut way, None, &spot, from, at);
                }
                None => way
                    .gaps
                    .push(("world.matter.air", format!("no place: {about}"))),
            }
        }
        way
    }

    /// Adds the stretch from `from` to `end` at a spot, in the fire of the stay if it had one. False: not all of it is known.
    fn go_through(
        &self,
        way: &mut Way,
        stay: Option<(usize, &Stay)>,
        spot: &Spot,
        from: Instant,
        end: Instant,
    ) -> bool {
        let unknown = ("world.matter.air", format!("{}: unknown", spot.site));
        // In the water and in the ground nothing burns.
        let smothered = spot.wet || spot.bed == Bed::Ground;
        let blaze = stay.and_then(|(_, s)| s.fire.as_ref());
        let blaze = blaze.filter(|_| !smothered);
        let mut stretch = Stretch {
            stay: stay.map(|(i, _)| i),
            end,
            cells: Vec::new(),
            sink: spot.sink(),
            pyre: matches!(blaze, Some(Blaze::Pyre { .. })),
        };
        if stretch.pyre && self.described.as_ref().is_none_or(|d| d.fire.is_none()) {
            way.gaps.push((
                "world.matter.no_book",
                "no law of a fire is described".into(),
            ));
            return false;
        }
        if matches!(blaze, Some(Blaze::Room)) {
            let site = self.st.sites.get(spot.site);
            let Some(place) = site.and_then(|s| self.or.place(&self.st, s.lat, s.lon, from)) else {
                way.gaps.push(unknown);
                return false;
            };
            let f = makeup::fire();
            // Where no flame lives no room burns, and it lies there as in any other.
            let burns =
                Some(place).filter(|p| we_core::air::open_fire_lives(p.o2_bar, p.pressure_bar));
            if let Some(around) = burns.and_then(|p| air::burning_room(&p, f.room_k, f.room_o2)) {
                stretch.cells.push(Cell { until: end, around });
                stretch.sink = Sink::Air;
            }
        }
        if stretch.cells.is_empty() {
            stretch.cells = match self.around(spot, from, end) {
                Ok(cells) => cells,
                Err((cells, _)) => {
                    way.gaps.push(unknown);
                    cells
                }
            };
        }
        let known = stretch.cells.last().is_some_and(|c| c.until >= end);
        way.stretches.push(stretch);
        known
    }

    /// Works out several things for now side by side and notes them, so that who asks for one of them next finds it. Each is a
    /// function of itself and of its place alone: nothing but the time it takes hangs on how many run at once.
    fn work_out(&self, ids: &[ItemId], sniff: bool) {
        let now = self.st.now;
        let Some(laws) = self.laws().filter(|_| ids.len() > 1) else {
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
            let about = it.map_or("", |it| it.spec.as_str());
            let sniff = sniff.then(|| self.around(&spot, now, now + STENCH_OVER).ok());
            jobs.push(Job {
                id: *id,
                spot,
                way: self.way_of(&lump, Some(spot), now, about),
                about: about.to_string(),
                sniff: sniff.flatten(),
            });
        }
        if jobs.is_empty() {
            return;
        }
        let threads = std::thread::available_parallelism().map_or(1, |n| n.get());
        let next = AtomicUsize::new(0);
        let done = Mutex::new(Vec::new());
        std::thread::scope(|scope| {
            for _ in 0..threads.min(jobs.len()) {
                scope.spawn(|| {
                    while let Some(job) = jobs.get(next.fetch_add(1, Ordering::Relaxed)) {
                        let (what, stench) = job.run(&laws);
                        let mut done = done.lock().unwrap_or_else(PoisonError::into_inner);
                        done.push((job, what, stench));
                    }
                });
            }
        });
        for (job, what, stench) in done.into_inner().unwrap_or_else(PoisonError::into_inner) {
            self.remember(job.id, &job.way.lump, job.spot, now, |s| {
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
    /// What went into the ground lies where the lump was; in the open country when that is no place.
    fn take_over(&mut self, run: Become, spot: Option<Spot>) -> Option<Lump> {
        for (code, about) in run.gaps {
            self.gap(code, about);
        }
        let place = spot.map(|s| s.room.unwrap_or_else(|| self.st.wild_place(s.site)));
        for (to, stuff) in &run.rows {
            self.st.gone(*to, place, stuff);
        }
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
        self.take_over(run, spot)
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

    /// Whether a thing lies on a fire that burns. Then `burn_fires` works it out with the fire, and nobody else.
    fn is_burning(&self, id: ItemId) -> bool {
        we_sim::fires::burns(&self.st, id)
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
        self.lots_seen(at, &[spec], raw).pop().flatten()
    }

    /// \[NEW\] `lot_seen` for many foods of one store, in their order: what is old is worked out side by side.
    pub(crate) fn lots_seen(
        &self,
        at: FoodAt,
        specs: &[&SpecKey],
        raw: bool,
    ) -> Vec<Option<FoodLot>> {
        let store = match at {
            FoodAt::Of(Party::Person(p)) => {
                (self.st.people.get(p)).map(|p| (&p.econ.larder, p.core.site))
            }
            FoodAt::Market(site) => (self.st.sites.get(site)).map(|s| (&s.market.larder, site)),
            FoodAt::Of(_) | FoodAt::Out(_) => None,
        };
        let Some((larder, site)) = store else {
            return vec![None; specs.len()];
        };
        let now = self.st.now;
        let lots: Vec<Option<&FoodLot>> = specs.iter().map(|s| larder.first(s, raw)).collect();
        let known = |lot: &FoodLot| {
            let is_it = |s: &&SeenLot| s.at == now && s.site == site && s.of == *lot;
            self.seen().lots.iter().find(is_it).map(|s| s.found.clone())
        };
        let new: Vec<&FoodLot> = (lots.iter().flatten().copied())
            .filter(|lot| is_old(&lot.lump, now) && known(lot).is_none())
            .collect();
        let found = we_sim::larder::lots_at(&self.st, &self.or, at, &new, now);
        {
            let mut seen = self.seen();
            seen.only(now);
            // What is unknown is told as a gap by the daily round, which stores.
            for (of, found) in new.into_iter().zip(found) {
                let Some(found) = found else { continue };
                seen.lots.push(SeenLot {
                    of: of.clone(),
                    site,
                    at: now,
                    found,
                    stench: None,
                });
            }
        }
        let as_seen = |lot: &FoodLot| {
            let old = is_old(&lot.lump, now);
            old.then(|| known(lot))
                .flatten()
                .unwrap_or_else(|| lot.clone())
        };
        lots.into_iter().map(|lot| lot.map(as_seen)).collect()
    }

    /// How lots that `lots_seen` gave smell now, by `sniff`, which is asked once for an instant, for all of them side by side.
    pub(crate) fn lots_smelt(
        &self,
        found: &[FoodLot],
        site: SiteId,
        sniff: &(impl Fn(&FoodLot) -> Option<f64> + Sync),
    ) -> Vec<Option<f64>> {
        let now = self.st.now;
        let is_it = |s: &SeenLot, lot: &FoodLot| s.at == now && s.site == site && s.found == *lot;
        let known = |lot: &FoodLot| {
            let seen = self.seen();
            seen.lots
                .iter()
                .find(|s| is_it(s, lot))
                .and_then(|s| s.stench)
        };
        let new: Vec<&FoodLot> = found.iter().filter(|lot| known(lot).is_none()).collect();
        let stenches = we_sim::many::side_by_side(new.clone(), 1, &sniff);
        {
            let mut seen = self.seen();
            seen.only(now);
            for (lot, stench) in new.into_iter().zip(stenches) {
                if let Some(s) = seen.lots.iter_mut().find(|s| is_it(s, lot)) {
                    s.stench = Some(stench);
                } else {
                    // It was dealt with a moment ago, so nothing had to be worked out to look at it.
                    seen.lots.push(SeenLot {
                        of: lot.clone(),
                        site,
                        at: now,
                        found: lot.clone(),
                        stench: Some(stench),
                    });
                }
            }
        }
        found.iter().map(|lot| known(lot).flatten()).collect()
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
        let Some(next) = self.take_over(run, spot) else {
            return;
        };
        let left_kg = next.kg();
        if let Some(it) = self.st.items.get_mut(id) {
            it.set_lump(next);
        }
        if !(left_kg > MASS_EPS_KG) {
            self.st.remove_item(id);
        }
    }

    /// Brings all lumps a person can deal with (on him, at his place, in containers there) to `at`, if they stand more than
    /// an hour back.
    pub(crate) fn bring_near(&mut self, who: PersonId, at: Instant) {
        let me = ActorId::Person(who);
        let here = we_sim::agents::where_at(&self.st, who, at);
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
                room: None,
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
            let place = Some(self.st.wild_place(site));
            self.st.to_ground(place, &s.lump.stuff);
            for fuel in s.lump.fuel_in_stays() {
                self.st.to_ground(place, &fuel.stuff);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::air::{air_around, full_kpa};
    use super::*;
    use we_contracts::env::PlacePhysics;

    const DAY: i64 = 86_400_000;

    /// The shipped laws of matter, and the thing `lump`.
    fn shipped() -> (Arc<Book>, Thing) {
        let (book, mut things) = shipped_things();
        (book, things.remove(LUMP).unwrap())
    }

    fn shipped_things() -> (Arc<Book>, BTreeMap<String, Thing>) {
        let mut files = we_laws::Sources::default();
        for (name, text) in [
            ("library.json", include_str!("../../../laws/library.json")),
            ("book.json", include_str!("../../../laws/book.json")),
            ("matter.json", include_str!("../../../laws/matter.json")),
        ] {
            files.add(name, text).unwrap();
        }
        let checked = we_laws::check(&files, false);
        assert!(checked.ok(), "{:?}", checked.first_fault());
        (Arc::new(checked.book.unwrap()), checked.things)
    }

    fn air(kelvin: f64, damp: f64) -> Around {
        air_at(kelvin, damp, 9.80665, 1.01325)
    }

    fn air_at(kelvin: f64, damp: f64, gravity_ms2: f64, pressure_bar: f64) -> Around {
        let place = PlacePhysics {
            gravity_ms2,
            pressure_bar,
            o2_bar: 0.2122 / 1.01325 * pressure_bar,
            r_dry: 287.05,
            cp_j_kg_k: 1005.0,
        };
        air_around(kelvin, damp * full_kpa(kelvin), 0.1, &place, true)
    }

    /// The book, but it knows nothing of what was laid under it.
    fn anew(book: &Arc<Book>) -> Arc<Book> {
        Arc::new((**book).clone())
    }

    /// What lay there before makes no difference, whatever it was: every make-up and every kind alone, of two sizes, in air and without any, under another
    /// weight, burning and not.
    #[test]
    fn a_piece_is_bound_the_same_whatever_was_laid_down_before() {
        let (book, thing) = shipped();
        let start = Instant::at_minute(0);
        let places = [
            air(287.15, 0.8),
            air_at(265.15, 0.3, 3.7, 0.4),
            air_at(330.0, 0.1, 24.8, 3.0),
            air_at(250.0, 0.0, 1.6, 0.0),
        ];
        let specs = we_contracts::makeup::data().specs.keys();
        let mut lumps: Vec<Lump> = specs
            .filter_map(|s| Lump::of_spec(s, 0.7, Some(290.0), start))
            .collect();
        assert!(lumps.len() > 20, "{}", lumps.len());
        let like = lumps[0].clone();
        for kind in book.kinds.keys() {
            let stuff = Stuff::from([(kind.clone(), Grain::from_kg(0.3).unwrap())]);
            lumps.push(Lump {
                stuff,
                ..like.clone()
            });
        }
        let mut laid = 0;
        // From the second round on the book knows every one of them.
        for (round, part) in [(0, 1.0), (1, 0.5), (2, 1.0)] {
            for (i, lump) in lumps.iter().enumerate() {
                let mut lump = lump.clone();
                lump.shape.size_m *= part;
                lump.shape.skin_m2 *= part * part;
                let burns = (i + round) % 2 == 0 && lump.dry_kg() > 0.0;
                lump.alight = if burns { 0.5 } else { 0.0 };
                let around = &places[(i + round) % places.len()];
                let known = Laid::new(&book, &thing, &lump, around, burns);
                let new = Laid::new(&anew(&book), &thing, &lump, around, burns);
                let (Ok(mut known), Ok(mut new)) = (known, new) else {
                    panic!("{:?} cannot be laid down", lump.stuff);
                };
                known.world.check_kept().unwrap();
                assert_eq!(known.world.save(), new.world.save(), "{:?}", lump.stuff);
                for w in [&mut known.world, &mut new.world] {
                    w.run_to(600_000).unwrap();
                }
                assert_eq!(known.world.save(), new.world.save(), "{:?}", lump.stuff);
                laid += 1;
            }
        }
        assert_eq!(laid, 3 * lumps.len());
    }

    /// A piece that burns down or melts has another size at every mark, and so has a fire in which several lie.
    #[test]
    fn what_burns_down_or_melts_goes_on_the_same_whatever_was_laid_down_before() {
        let (book, things) = shipped_things();
        let (thing, fire) = (&things[LUMP], &things["fire"]);
        let start = Instant::at_minute(0);
        let at = |i: i64| start + Span(i * 300_000);
        let mut wood = Lump::of_spec("firewood", 2.0, Some(600.0), start).unwrap();
        wood.alight = 1.0;
        // So large that not all of its skin is in the fire.
        let ice = Lump::of_spec("water", 20.0, Some(260.0), start).unwrap();
        let (mut space, mut lie) = (None, vec![wood.clone(), ice.clone()]);
        let (mut pieces, mut sizes) = ([wood, ice], Vec::new());
        for i in 0..24 {
            let cell = [Cell {
                until: at(i + 1),
                around: air(if i < 12 { 288.15 } else { 320.0 }, 0.5),
            }];
            let [known, new] = [Arc::clone(&book), anew(&book)].map(|book| {
                let h = fire::Hearth::of_stack(lie[0].kg());
                let space = space.clone();
                fire::burn_through(&book, fire, &h, space, &lie, at(i), &cell, fire::TENDED)
                    .unwrap()
            });
            assert_eq!(known, new, "the fire after {i}");
            sizes.extend(known.pieces.iter().map(|p| p.shape.skin_m2.to_bits()));
            (space, lie) = (known.space, known.pieces);
            for piece in &mut pieces {
                let burns = glows(piece);
                let known = run_once(&book, thing, piece, at(i), &cell, burns).unwrap();
                let new = run_once(&anew(&book), thing, piece, at(i), &cell, burns).unwrap();
                assert_eq!(known, new, "after {i}");
                *piece = known.0;
                // What melted runs off.
                let water = Grain::from_kg(0.97 * piece.water_kg());
                piece.shape = burnt_down(&piece.shape, 1.0, 0.97);
                if let Some(w) = water.filter(|_| !burns) {
                    piece.stuff.insert("water".into(), w);
                }
                sizes.push(piece.shape.skin_m2.to_bits());
            }
        }
        sizes.sort_unstable();
        sizes.dedup();
        assert!(sizes.len() > 40, "{}", sizes.len());
    }

    /// While a block of ice freezes or melts, a film of water of 1e-7 kg on it is in balance. The solver once went through that by steps of 60 ms.
    #[test]
    fn an_open_tub_goes_through_a_year_of_frost_and_thaw_in_few_steps() {
        let (book, thing) = shipped();
        let mut tub = Lump::of_spec("water", 40.0, Some(285.15), Instant::at_minute(0)).unwrap();
        tub.shape = Shape {
            bare: 1.0,
            inner_k: 10.0,
            size_m: 0.342,
            skin_m2: 0.7018,
            thick_m: 0.342,
            ..tub.shape
        };
        tub.stuff = Stuff::from([("water".to_string(), Grain::from_kg(40.0).unwrap())]);
        let year = [
            (15, 268.0),
            (15, 274.0),
            (15, 270.0),
            (15, 277.0),
            (30, 284.0),
            (30, 290.0),
            (60, 268.0),
            (60, 290.0),
            (62, 262.0),
            (63, 286.0),
        ];
        let mut laid = Laid::new(&book, &thing, &tub, &air(year[0].1, 0.8), false).unwrap();
        let mut end = 0;
        for (days, kelvin) in year {
            laid.world.tell_around(HERE, &air(kelvin, 0.8)).unwrap();
            end += days * DAY;
            laid.world.run_to(end).unwrap();
        }
        assert_eq!(laid.world.gaps().count(), 0);
        assert!(laid.world.books().unwrap().is_zero());
        assert!(laid.world.work().0 < 3_000, "{:?}", laid.world.work());
        let (left, gained) = laid.take_out(&book, &tub).unwrap();
        // With a tolerance 25 times smaller 17.626 kg of water are left.
        assert!(
            (left.of("water") - 17.626).abs() < 0.1,
            "{}",
            left.of("water")
        );
        let grains = |s: &Stuff| s.values().map(|x| x.0).sum::<i128>();
        assert_eq!(grains(&left.stuff) + grains(&gained), grains(&tub.stuff));
    }

    /// Wood that went through a burning room is char with a crumb of wood. The laws themselves put it out in the cold, else every hour of
    /// the years after is worked out alone; and what is cold turns no wood to char.
    #[test]
    fn a_flame_on_cold_char_goes_out_and_chars_nothing() {
        let (book, thing) = shipped();
        let start = Instant::at_minute(0);
        let mut wood = Lump::of_spec("firewood", 10.0, Some(287.15), start).unwrap();
        let dry = Grain::from_kg(wood.dry_kg()).unwrap();
        let left = dry.part(0.001);
        wood.stuff.insert("dry_wood".into(), left);
        wood.stuff.insert("char".into(), dry - left);
        wood.alight = 0.8;
        let day = [Cell {
            until: start + Span(DAY),
            around: air(287.15, 0.8),
        }];
        let (after, _) = run_through(&book, &thing, &wood, start, &day).unwrap();
        assert_eq!(after.alight, 0.0);
        let wood_kg = after.of("dry_wood") / wood.of("dry_wood");
        assert!((wood_kg - 1.0).abs() < 1e-3, "{wood_kg}");
    }

    /// Salt and sugar keep food as drying does, by what they leave of the activity of the water; there is no law of salted meat.
    #[test]
    fn what_is_dissolved_in_it_keeps_food_the_better_the_more_there_is() {
        use we_contracts::lump::Rot;
        let (book, thing) = shipped();
        let start = Instant::at_minute(0);
        // So much of a food with so many kilograms of salt rubbed in and with the germs of meat, after some warm days.
        let after = |food: &str, salt_kg: f64, days: i64| {
            let mut lump = Lump::of_spec(food, 1.0, Some(293.15), start).unwrap();
            let salt = Grain::from_kg(lump.of("salt") + salt_kg).unwrap();
            lump.stuff.insert("salt".into(), salt);
            lump.stuff
                .insert("germs".into(), Grain::from_kg(1e-7).unwrap());
            let time = [Cell {
                until: start + Span(days * DAY),
                around: air(293.15, 0.8),
            }];
            run_through(&book, &thing, &lump, start, &time).unwrap().0
        };
        let two_days = |salt_kg: f64| after("meat", salt_kg, 2).of("germs");
        let (none, some, brine) = (two_days(0.0), two_days(0.03), two_days(0.1));
        // 3 % of salt only slows them; brine in the meat (12 % of its water) all but stops them.
        assert!(
            some < 0.7 * none && some > 0.1 * none,
            "{some:e} of {none:e}"
        );
        assert!(brine < 0.1 * none, "{brine:e} of {none:e}");
        assert_eq!(after("meat", 0.0, 3).rot(), Rot::Spoiled);
        assert_eq!(after("meat", 0.1, 3).rot(), Rot::Fresh);
        let honey = after("honey", 0.0, 30);
        assert!(honey.of("germs") <= 1e-7, "{:e}", honey.of("germs"));
    }

    /// Food spoils by its germs: the cold holds them back, the fire kills them. The water that dries out of it takes no energy along.
    #[test]
    fn cold_keeps_meat_and_the_fire_kills_its_germs() {
        use we_contracts::lump::Rot;
        let (book, thing) = shipped();
        let start = Instant::at_minute(0);
        let after = |lump: &Lump, hours: i64, around: Around| {
            let time = [Cell {
                until: start + Span(hours * 3_600_000),
                around,
            }];
            run_through(&book, &thing, lump, start, &time).unwrap().0
        };
        let meat = Lump::of_spec("meat", 1.0, Some(293.15), start).unwrap();
        // In a warm room it is spoiled on the third day; at 4 C it is not on the fourth.
        let warm = after(&meat, 72, air(293.15, 0.8));
        let cold = after(&meat, 96, air(277.15, 0.8));
        assert_eq!(
            (meat.rot(), cold.rot(), warm.rot()),
            (Rot::Fresh, Rot::Stale, Rot::Spoiled)
        );

        let hung = after(&meat, 48, air(283.15, 0.3));
        assert!(
            hung.water_kg() < 0.9 * meat.water_kg(),
            "{}",
            hung.water_kg()
        );
        assert!(
            (hung.kcal() / meat.kcal() - 1.0).abs() < 0.01,
            "{}",
            hung.kcal()
        );

        let roast = after(&warm, 2, air(473.15, 0.0));
        assert!(roast.kelvin.unwrap() > 344.0);
        assert!(roast.of("germs") < 1e-3 * warm.of("germs"));
        // What the germs were stays in it: nothing gets fresh over the fire.
        assert!(roast.rot() >= warm.rot());
    }
}
