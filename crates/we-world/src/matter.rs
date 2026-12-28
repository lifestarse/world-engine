//! The host of matter: whatever a thing was in life, its lump (`we_contracts::lump::Lump`) runs under the described book
//! of laws, in the air, the water or the ground where it lies.
//!
//! A lump is brought to now when somebody deals with it, never at midnight. For that it is laid into a law world of its own,
//! which is dropped again: what the outside gained there goes into `WorldState::matter_out` first.
//!
//! * [`air`]: what lies around, row by row. `acts`: what an act does to a lump.
mod acts;
pub(crate) mod air;

use crate::described::{LawFile, TOLERANCE};
use crate::dispatch::MASS_EPS_KG;
use crate::engine::Engine;
use crate::error::EngineError;
use air::Cell;
use serde_json::Value;
use std::collections::BTreeMap;
use std::sync::Arc;
use we_contracts::items::{Item, ItemAt};
use we_contracts::lump::{Bed, Grain, Lump, Shape, Sink, Stuff};
use we_contracts::scales::PlaceMedium;
use we_core::id::{ActorId, ItemId, PersonId, SiteId};
use we_core::record::EventStore;
use we_core::time::{Instant, Span};
use we_laws::thing::Thing;
use we_laws::{Book, Grains, LawsError, Lot, Share, World};

/// The described thing that every lump is laid down as, with its inner and its outside node. The outside node is its own
/// room.
const LUMP: &str = "lump";
const PIECE: &str = "piece";
const HERE: &str = "here";
/// The name of the lump in its law world.
const ID: &str = "x";
/// Who deals with a thing finds it as it was at most this long ago.
const NEAR_AGE: Span = Span(3_600_000);

/// The gas by which rot is smelt, and how long a stretch tells how much of it comes out.
const STENCH: &str = "ammonia";
const STENCH_OVER: Span = Span(600_000);

/// Whether a lump stands too far back for who deals with it or looks at it.
fn is_old(lump: &Lump, at: Instant) -> bool {
    at.since(lump.aged_to) > NEAR_AGE
}

/// What the laws make of a lump: the lump, where its matter went and what of it, None where nothing could be told; and why
/// not all could.
#[derive(Default)]
struct Become {
    next: Option<(Lump, Sink, Stuff)>,
    gaps: Vec<(&'static str, String)>,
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
    /// Where the matter goes that leaves a lump here.
    fn sink(&self) -> Sink {
        match self.bed {
            Bed::Ground => Sink::Ground,
            Bed::Open if self.wet => Sink::Water,
            Bed::Open => Sink::Air,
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

/// Runs a lump from `from` through these rows. Gives it as it is at the end of the last, and what the outside gained. The
/// stamp stays that of the lump: the caller knows what the time means.
fn run_through(
    book: &Arc<Book>,
    thing: &Thing,
    lump: &Lump,
    from: Instant,
    cells: &[Cell],
) -> Result<(Lump, Stuff), LawsError> {
    let Some(first) = cells.first() else {
        return Ok((lump.clone(), Stuff::new()));
    };
    let mut thing = thing.clone();
    let Some(piece) = thing.nodes.get_mut(PIECE) else {
        return Err(LawsError::why(format!("{LUMP} has no node {PIECE}")));
    };
    for (name, value) in numbers(&lump.shape) {
        piece.par.insert(name.to_string(), value);
    }
    // Never told: it has the temperature of what it lies in.
    let kelvin = lump.kelvin.unwrap_or(first.around.kelvin);
    let lot = Lot::at(book, to_kernel(&lump.stuff)?, kelvin)?;
    let mut w = World::hosted(book.clone(), TOLERANCE)?;
    w.tell_around(HERE, &first.around)?;
    let rooms = BTreeMap::from([(HERE.to_string(), HERE.to_string())]);
    let lots = BTreeMap::from([(PIECE.to_string(), lot)]);
    w.place_lot(ID, &thing, &rooms, &lots)?;
    for (i, cell) in cells.iter().enumerate() {
        if i > 0 {
            w.tell_around(HERE, &cell.around)?;
        }
        w.run_to(cell.until.since(from).as_ms())?;
    }
    let lot = w.take(&format!("{ID}.{PIECE}"), &Share::whole())?;
    let gained = from_kernel(&w.outside_gain(&format!("{ID}.{HERE}"))?)?;
    let mut out = lump.clone();
    out.kelvin = lot.kelvin(book).or(Some(kelvin));
    out.stuff = from_kernel(lot.stuff())?;
    Ok((out, gained))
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
    fn matter_book(&self) -> Option<(Arc<Book>, Thing)> {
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
                let (site, g, place) =
                    graphs.find_map(|(site, g)| Some((*site, g, g.place(*holder)?)))?;
                // Who digs a thing up takes it out of hiding.
                let buried = it.hidden
                    && it.at.container().is_none()
                    && it.lump.as_ref().is_some_and(|l| l.bed == Bed::Ground);
                Some(Spot {
                    bed: if buried { Bed::Ground } else { Bed::Open },
                    wet: place.medium == PlaceMedium::Water,
                    ..open(site, g.indoors(*holder))
                })
            }
            ItemAt::In { .. } => None,
        }
    }

    /// What becomes of a lump up to `at`, without changing the world. It has the stamp it reached: where the air is
    /// unknown that is the first unknown instant, and the rest is made up later.
    fn become_by(&self, lump: &Lump, spot: Option<Spot>, at: Instant, about: &str) -> Become {
        let mut out = Become::default();
        let Some((book, thing)) = self.matter_book() else {
            out.gaps.push((
                "world.matter.no_book",
                "no laws of matter are described".into(),
            ));
            return out;
        };
        let Some(spot) = spot else {
            out.gaps
                .push(("world.matter.air", format!("no place: {about}")));
            return out;
        };
        let (cells, reached) = match self.around(&spot, lump.aged_to, at) {
            Ok(cells) => (cells, at),
            Err((cells, unknown)) => {
                out.gaps
                    .push(("world.matter.air", format!("{}: unknown", spot.site)));
                (cells, unknown)
            }
        };
        if cells.is_empty() {
            return out;
        }
        match run_through(&book, &thing, lump, lump.aged_to, &cells) {
            Ok((mut next, gained)) => {
                next.aged_to = reached;
                out.next = Some((next, spot.sink(), gained));
            }
            Err(e) => out
                .gaps
                .push(("world.matter.halted", format!("{about}: {e}"))),
        }
        out
    }

    /// Brings a lump to `at` and books what left it. None = nothing changed; the reason is a gap.
    fn bring_lump(
        &mut self,
        lump: &Lump,
        spot: Option<Spot>,
        at: Instant,
        about: &str,
    ) -> Option<Lump> {
        let run = self.become_by(lump, spot, at, about);
        for (code, about) in run.gaps {
            self.gap(code, about);
        }
        let (next, sink, gained) = run.next?;
        self.st.matter_out.out(sink, &gained);
        Some(next)
    }

    /// The lump of a thing as it lies in its place: what lies open there is in no ground any more.
    fn bedded(&self, it: &Item) -> Option<(Lump, Option<Spot>)> {
        let mut lump = it.lump.clone()?;
        let spot = self.spot_of(it);
        if spot.is_some_and(|s| s.bed == Bed::Open) {
            lump.bed = Bed::Open;
        }
        Some((lump, spot))
    }

    /// The matter of a thing as who looks at it now finds it. Looking is no input of the log, so nothing is stored: the
    /// decision that follows brings it to the same instant by the same steps (`bring_near`).
    pub(crate) fn lump_seen(&self, it: &Item) -> Option<Lump> {
        let now = self.st.now;
        let (lump, spot) = self.bedded(it)?;
        if !is_old(&lump, now) {
            return Some(lump);
        }
        let run = self.become_by(&lump, spot, now, it.spec.as_str());
        Some(run.next.map_or(lump, |(next, _, _)| next))
    }

    /// The gas of rot that comes out of a thing now, kg/s: what the laws give in the next minutes. None = nobody knows.
    pub(crate) fn stench_kg_s(&self, it: &Item, lump: &Lump) -> Option<f64> {
        let (book, thing) = self.matter_book()?;
        let spot = self.spot_of(it)?;
        let now = self.st.now;
        let cells = self.around(&spot, now, now + STENCH_OVER).ok()?;
        let (_, gained) = run_through(&book, &thing, lump, now, &cells).ok()?;
        let kg = gained.get(STENCH).map_or(0.0, |g| g.kg());
        Some(kg.max(0.0) / STENCH_OVER.as_seconds_f64())
    }

    /// Brings one thing to `at` and stores it. What has next to nothing left is gone.
    pub(crate) fn bring_item(&mut self, id: ItemId, at: Instant) {
        let Some(it) = self.st.items.get(id) else {
            return;
        };
        let Some((lump, spot)) = self.bedded(it).filter(|(l, _)| l.aged_to < at) else {
            return;
        };
        let about = it.spec.as_str().to_string();
        let Some(next) = self.bring_lump(&lump, spot, at, &about) else {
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
        for id in near {
            self.bring_item(id, at);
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
        }
    }
}
