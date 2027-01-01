//! \[NEW\] The food of households and of the stall of a settlement as matter: lots that move, age, are cooked, eaten,
//! burnt and thrown away. Nothing here makes food: it comes out of the fields and stores of the country (Sink::Grown)
//! and leaves for a stomach, the ground, the air or the water, and the book of matter (WorldState::matter_out) has
//! every grain. What becomes of a lot is told by the laws of matter behind oracles::MatterOracle, never here.
//!
//! The larder of a household is that of who keeps its purse (household::purse_head), as the cash is.
use crate::air::RoomAirs;
use crate::daily::OFFSCREEN_PAL;
use crate::effects::apply_effects;
use crate::events::SimEvent;
use crate::household::{pay_from_purse, purse_head};
use crate::many::side_by_side;
use crate::oracles::{Fate, MatterOracle, RoomAir, WorldOracles};
use crate::state::{ControlKind, Person, WorldState};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, OnceLock};
use we_body::book::Meal;
use we_body::illness::FoodPoisoning;
use we_checks::dice::RollKey;
use we_checks::{DiceScope, DiceSource};
use we_contracts::effect::{Effect, FoodAt, Party};
use we_contracts::items::ItemAt;
use we_contracts::keys::SpecKey;
use we_contracts::larder::{market, Larder, Lot};
use we_contracts::lump::{Grain, Lump, MatterBook, Rot, Shape, Sink, Stuff};
use we_contracts::makeup;
use we_contracts::scales::{ItemKind, ItemSize, PersonSlot, PlaceSlot};
use we_core::id::{ActorId, ItemId, PersonId, PlaceId, SiteId};
use we_core::math;
use we_core::sched::Lod;
use we_core::time::{Instant, LocalDay, Span, MINUTES_PER_YEAR, STD_DAY_MINUTES};
use we_core::units::Money;
use we_mind::person::money::{food_price, grams_for, main_ware, SitePrices};
use we_mind::person::ties::TieAxis;

/// Marks of a lump.
const COOKED: &str = "cooked";
const UNDER: &str = "under";
/// So hot inside, K, food is cooked through \[unverified\].
pub(crate) const DONE_K: f64 = 353.15;
/// What is asked for may be missing by so much: weights are told in whole grams.
const GRAM: f64 = 1.0;
/// kg or kcal that are nothing.
const NOTHING: f64 = 1e-9;
/// A lot that lay long is worked out by the air of so many moments at most.
const CELLS: i64 = 32;
/// So many households are asked for food \[unverified\].
const ASKED: usize = 4;
/// So little may be missing from shop_days for everybody, and it is no scarce time: weights are whole grams \[A\].
const LAID_IN: f64 = 0.01;
/// Batches cooked for one eater in a row.
const TRIES: usize = 4;
const ML_PER_KG: f64 = 1000.0;
const G_PER_KG: f64 = 1000.0;
/// Steps of the air in the table of cooking: K, bar, kPa.
const STEP_K: f64 = 10.0;
const STEP_BAR: f64 = 0.05;
const STEP_KPA: f64 = 0.5;

/// Why food does not go where it should.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum FoodNo {
    /// No such larder or stall.
    NotThere,
    NotEnough {
        have_g: u32,
    },
    /// No make-up is known.
    NoRow,
    NoHands,
    NotFood,
}

/// What an eater got.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct Served {
    pub kcal: u32,
    pub water_ml: u32,
    /// Dry matter of the food, mg.
    pub dry_mg: u32,
    /// He wanted more and there was no more.
    pub short: bool,
}

// ---------------------------------------------------------------------------------------------- where food lies

fn of(who: PersonId) -> FoodAt {
    FoodAt::Of(Party::Person(who))
}

/// Whose larder feeds him: that of the head who keeps his purse, else his own.
pub(crate) fn holder(st: &WorldState, who: PersonId) -> PersonId {
    purse_head(st, who).unwrap_or(who)
}

/// The larders food at a place comes from, in this order: his own, then that of his household. Empty = none.
fn reach(st: &WorldState, at: FoodAt) -> Vec<FoodAt> {
    match at {
        FoodAt::Of(Party::Person(p)) if st.people.contains(p) => {
            let h = holder(st, p);
            if h == p {
                vec![at]
            } else {
                vec![at, of(h)]
            }
        }
        FoodAt::Market(s) if st.sites.get(s).is_some() => vec![at],
        _ => Vec::new(),
    }
}

/// The larder food that comes to a place is laid into.
fn store(st: &WorldState, at: FoodAt) -> Option<FoodAt> {
    reach(st, at).pop()
}

fn larder_at(st: &WorldState, pool: FoodAt) -> Option<&Larder> {
    match pool {
        FoodAt::Of(Party::Person(p)) => st.people.get(p).map(|p| &p.econ.larder),
        FoodAt::Market(s) => st.sites.get(s).map(|s| &s.market.larder),
        _ => None,
    }
}

fn larder_mut(st: &mut WorldState, pool: FoodAt) -> Option<&mut Larder> {
    match pool {
        FoodAt::Of(Party::Person(p)) => st.people.get_mut(p).map(|p| &mut p.econ.larder),
        FoodAt::Market(s) => st.sites.get_mut(s).map(|s| &mut s.market.larder),
        _ => None,
    }
}

/// The settlement whose air a larder has. A head takes his purse with him.
fn site_of(st: &WorldState, pool: FoodAt) -> Option<SiteId> {
    match pool {
        FoodAt::Of(Party::Person(p)) => st.people.get(p).map(|p| p.core.site),
        FoodAt::Market(s) => Some(s),
        _ => None,
    }
}

/// The air a larder has: that of the home it stands in.
fn air_in(airs: &RoomAirs<'_>, pool: FoodAt, at: Instant) -> Option<RoomAir> {
    let home = match pool {
        FoodAt::Of(Party::Person(p)) => airs.st.people.get(p).and_then(|p| p.ext.home),
        _ => None,
    };
    airs.at(site_of(airs.st, pool)?, home, at)
}

/// `air_in` for who asks once.
fn air_of(st: &WorldState, or: &WorldOracles, pool: FoodAt, at: Instant) -> Option<RoomAir> {
    air_in(&RoomAirs::new(st, or), pool, at)
}

/// Whether somebody of the household is driven from outside: his food is worked out like the things in his hand.
fn driven(st: &WorldState, pool: FoodAt) -> bool {
    let FoodAt::Of(Party::Person(p)) = pool else {
        return false;
    };
    let h = holder(st, p);
    st.people.iter().any(|(id, x)| {
        matches!(x.control, ControlKind::External(_))
            && (id == h || x.core.head == Some(h) && purse_head(st, id) == Some(h))
    })
}

/// Lays lots into a larder; without one they lie on the ground.
fn lay(st: &mut WorldState, pool: FoodAt, lots: Vec<Lot>) {
    if larder_mut(st, pool).is_none() {
        gone(st, pool, &lots, Sink::Ground);
        return;
    }
    if let Some(l) = larder_mut(st, pool) {
        for lot in lots {
            l.put(lot);
        }
    }
}

/// Lots of a larder or a stall leave the world of food by a sink, where the larder stands.
fn gone(st: &mut WorldState, pool: FoodAt, lots: &[Lot], to: Sink) {
    let home = match pool {
        FoodAt::Of(Party::Person(p)) => st.people.get(p).and_then(|p| p.ext.home),
        _ => None,
    };
    let place = home.or_else(|| site_of(st, pool).map(|s| st.yard(s)));
    for lot in lots {
        st.gone(to, place, &lot.lump.stuff);
    }
}

// ---------------------------------------------------------------------------------------------- lots

fn ready(lot: &Lot) -> bool {
    makeup::of(lot.spec.as_str()).is_some_and(|m| m.ready) || lot.lump.has(COOKED)
}

/// \[NEW\] Who has a fire eats it as it is: it is cooked, or needs no cooking and is fresh. An egg or milk that has stood
/// goes into the pot like meat.
fn served_cold(lot: &Lot) -> bool {
    lot.lump.has(COOKED) || (ready(lot) && lot.lump.rot() == Rot::Fresh)
}

/// Not so rotten that people throw it away.
pub(crate) fn good(lot: &Lot) -> bool {
    lot.lump.rot() < market().throw_at
}

fn kcal_of(lots: &[Lot]) -> f64 {
    lots.iter().map(|l| l.lump.kcal()).sum()
}

/// \[NEW\] Milligrams in a kg (a unit).
pub(crate) const MG_PER_KG: f64 = 1e6;

/// \[NEW\] What lies on a plate, for a mouth.
fn meal_on(plate: &[Lot]) -> Meal {
    let water_kg: f64 = plate.iter().map(|l| l.lump.water_kg()).sum();
    let kg: f64 = plate.iter().map(|l| l.lump.kg()).sum();
    Meal {
        kcal: kcal_of(plate),
        water_ml: water_kg * ML_PER_KG,
        dry_kg: (kg - water_kg).max(0.0),
    }
}

/// \[NEW\] A counted good that is food: its spec and the grams of one piece, as people sell it. None for all other goods;
/// water feeds nobody and stays a counted good.
pub(crate) fn food_piece(good: &str) -> Option<(SpecKey, u32)> {
    let row = makeup::of(good).filter(|m| m.food && makeup::kcal_per_kg(good) > 0.0)?;
    let grams = grams_u32((row.unit_kg? * G_PER_KG).round());
    Some((SpecKey::new(good).ok()?, grams)).filter(|(_, g)| *g > 0)
}

fn grams_u32(g: f64) -> u32 {
    g.clamp(0.0, f64::from(u32::MAX)) as u32
}

/// The form of one piece of so many kg.
fn piece(spec: &SpecKey, kg: f64) -> Option<Shape> {
    let row = makeup::of(spec.as_str())?;
    Some(Shape::piece(kg, row.flat, row.inner_k, row.bare))
}

/// So much new food in the pieces it is sold in. The caller books where it came from.
fn fresh(spec: &SpecKey, kg: f64, at: Instant) -> Option<Lot> {
    let unit = makeup::of(spec.as_str())?.unit_kg.unwrap_or(kg);
    let mut lump = Lump::of_spec(spec.as_str(), kg, None, at)?;
    lump.shape = piece(spec, unit)?;
    Some(Lot {
        spec: spec.clone(),
        pieces: kg / unit,
        lump,
        along_h: None,
    })
}

/// A larder or a stall for a test: just this food, kg of each kind, out of the fields and booked.
#[cfg(test)]
pub(crate) fn stock(st: &mut WorldState, pool: FoodAt, food: &[(&str, f64)]) {
    let at = st.now;
    let old = larder_mut(st, pool).map(Larder::drain).unwrap_or_default();
    gone(st, pool, &old, Sink::Ground);
    for (key, kg) in food {
        let lot = SpecKey::new(*key).ok().and_then(|s| grown(st, &s, *kg, at));
        assert!(lot.is_some(), "{key} is no food");
        lay(st, pool, lot.into_iter().collect());
    }
}

/// The energy in the own larder of a person, kcal.
#[cfg(test)]
pub(crate) fn kcal_in(st: &WorldState, who: PersonId) -> f64 {
    st.people
        .get(who)
        .map_or(0.0, |p| p.econ.larder.kcal(false))
}

/// New food out of the fields and stores of the country, booked.
fn grown(st: &mut WorldState, spec: &SpecKey, kg: f64, at: Instant) -> Option<Lot> {
    let lot = fresh(spec, kg, at)?;
    st.matter_out.came(Sink::Grown, &lot.lump.stuff);
    Some(lot)
}

#[derive(Copy, Clone)]
enum By {
    Kg,
    Kcal,
}

impl By {
    fn size(self, lot: &Lot) -> f64 {
        match self {
            By::Kg => lot.lump.kg(),
            By::Kcal => lot.lump.kcal(),
        }
    }
}

/// Takes so many kg or kcal of the lots that are ok, those of first before the others, the oldest before the younger.
fn draw(
    l: &mut Larder,
    ok: &dyn Fn(&Lot) -> bool,
    first: &dyn Fn(&Lot) -> bool,
    want: f64,
    by: By,
) -> Vec<Lot> {
    let mut lots = l.drain();
    let mut order: Vec<(bool, Instant, usize)> = lots
        .iter()
        .enumerate()
        .filter(|(_, x)| ok(x))
        .map(|(i, x)| (!first(x), x.lump.born, i))
        .collect();
    order.sort();
    let mut shares: BTreeMap<usize, f64> = BTreeMap::new();
    let mut left = want;
    for (_, _, i) in order {
        let size = lots.get(i).map_or(0.0, |x| by.size(x));
        if left <= NOTHING {
            break;
        }
        if size > 0.0 {
            shares.insert(i, (left / size).min(1.0));
            left -= size;
        }
    }
    let mut out = Vec::new();
    for (i, lot) in lots.drain(..).enumerate() {
        match shares.get(&i) {
            None => l.0.push(lot),
            Some(share) if *share >= 1.0 => out.push(lot),
            Some(share) => {
                let (spec, kg) = (lot.spec.clone(), lot.lump.kg() * share);
                let mut one = Larder(vec![lot]);
                out.extend(one.take(&spec, kg));
                l.0.extend(one.drain());
            }
        }
    }
    out
}

/// draw over several larders, one after the other.
fn draw_all(
    st: &mut WorldState,
    pools: &[FoodAt],
    ok: &dyn Fn(&Lot) -> bool,
    first: &dyn Fn(&Lot) -> bool,
    want: f64,
    by: By,
) -> Vec<Lot> {
    let mut out: Vec<Lot> = Vec::new();
    for pool in pools {
        let left = want - out.iter().map(|l| by.size(l)).sum::<f64>();
        if left <= NOTHING {
            break;
        }
        if let Some(l) = larder_mut(st, *pool) {
            out.extend(draw(l, ok, first, left, by));
        }
    }
    out
}

/// The lot after a law has worked on it.
fn settle(lot: &mut Lot, fate: Fate, sink: Sink, book: &mut MatterBook) {
    book.out(sink, &fate.gained);
    lot.lump = fate.lump;
    lot.along_h = fate.along_h;
}

// ---------------------------------------------------------------------------------------------- ageing

/// Every lot of a larder (for a person: his own and that of his household) is worked out up to at: by curves, or
/// exactly by the kernel of the laws. Where no law answers a lot stays as it is, and a gap says so.
pub fn age(
    st: &mut WorldState,
    or: &WorldOracles,
    whose: FoodAt,
    at: Instant,
    exactly: bool,
) -> Vec<SimEvent> {
    let mut out = Vec::new();
    for pool in reach(st, whose) {
        age_one(st, or, pool, at, exactly, &mut out);
    }
    out
}

/// \[NEW\] The grams of a food in a larder or on a stall as it is at `at`: worked out exactly first, so that nobody names an
/// amount that is gone when he takes it.
pub fn grams_now(
    st: &mut WorldState,
    or: &WorldOracles,
    from: FoodAt,
    spec: &SpecKey,
    at: Instant,
) -> u32 {
    let _ = age(st, or, from, at, true);
    let all: f64 = reach(st, from)
        .into_iter()
        .filter_map(|p| larder_at(st, p))
        .map(|l| f64::from(l.grams(spec)))
        .sum();
    grams_u32(all)
}

fn age_one(
    st: &mut WorldState,
    or: &WorldOracles,
    pool: FoodAt,
    at: Instant,
    exactly: bool,
    out: &mut Vec<SimEvent>,
) {
    let old = |l: &Larder| l.0.iter().any(|x| x.lump.aged_to < at);
    if !larder_at(st, pool).is_some_and(old) {
        return;
    }
    let Some(site) = site_of(st, pool) else {
        return;
    };
    let mut lots = larder_mut(st, pool).map(Larder::drain).unwrap_or_default();
    let mut airs: BTreeMap<Instant, Option<Vec<(RoomAir, Span)>>> = BTreeMap::new();
    let mut wrong: Vec<(&'static str, String)> = Vec::new();
    let old = |l: &Lot| l.lump.aged_to < at;
    let rooms = RoomAirs::new(st, or);
    for lot in lots.iter().filter(|l| old(l) && or.matter.is_some()) {
        let from = lot.lump.aged_to;
        airs.entry(from)
            .or_insert_with(|| cells(&rooms, pool, from, at));
    }
    // Exactly it takes long: all lots at once, and then into the book one after the other.
    let mut fates = or.matter.as_ref().filter(|_| exactly).map(|laws| {
        let asked = lots.iter().filter(|l| old(l));
        let asked = asked.filter_map(|l| Some((l, airs.get(&l.lump.aged_to)?.as_ref()?)));
        let one = |(l, air): (&Lot, &Vec<(RoomAir, Span)>)| laws.keep_exactly(l, air);
        side_by_side(asked.collect(), 1, &one).into_iter()
    });
    for lot in lots.iter_mut().filter(|l| old(l)) {
        if let Some(laws) = &or.matter {
            match airs.get(&lot.lump.aged_to).and_then(Option::as_ref) {
                None => wrong.push(("sim.larder.no_air", format!("{site:?}"))),
                Some(air) => {
                    let kept = match fates.as_mut().and_then(Iterator::next) {
                        Some(fate) => {
                            fate.map(|fate| settle(lot, fate, Sink::Air, &mut st.matter_out))
                        }
                        None => keep_lot(laws.as_ref(), lot, air, &mut st.matter_out),
                    };
                    if let Err(e) = kept {
                        wrong.push(("sim.larder.keep", format!("{}:{e}", lot.spec)));
                    }
                }
            }
        } else {
            wrong.push(("sim.larder.no_matter", "food stands still".to_string()));
        }
        lot.lump.aged_to = at;
    }
    lots.retain(|l| l.lump.kg() > 0.0);
    lay(st, pool, lots);
    for (code, about) in wrong {
        out.extend(st.gap(code, about));
    }
}

/// Works out what the air of a larder does to one lot, by curves. Err = where no law answers it stays as it is.
fn keep_lot(
    laws: &dyn MatterOracle,
    lot: &mut Lot,
    air: &[(RoomAir, Span)],
    book: &mut MatterBook,
) -> Result<(), String> {
    for (air, long) in air {
        let fate = laws.keep(lot, air, *long)?;
        settle(lot, fate, Sink::Air, book);
    }
    Ok(())
}

/// \[NEW\] A lot of a larder as who takes it at `at` will find it: the same air and laws as `age`, on a copy; nothing is
/// stored. None = no air or no law is known there.
pub fn lot_at(
    st: &WorldState,
    or: &WorldOracles,
    pool: FoodAt,
    lot: &Lot,
    at: Instant,
) -> Option<Lot> {
    lots_at(st, or, pool, &[lot], at).pop().flatten()
}

/// \[NEW\] `lot_at` for many lots of one larder, in their order, worked out side by side.
pub fn lots_at(
    st: &WorldState,
    or: &WorldOracles,
    pool: FoodAt,
    lots: &[&Lot],
    at: Instant,
) -> Vec<Option<Lot>> {
    let Some(laws) = &or.matter else {
        return vec![None; lots.len()];
    };
    let mut airs: BTreeMap<Instant, Option<Vec<(RoomAir, Span)>>> = BTreeMap::new();
    let rooms = RoomAirs::new(st, or);
    for from in lots.iter().map(|l| l.lump.aged_to) {
        airs.entry(from)
            .or_insert_with(|| cells(&rooms, pool, from, at));
    }
    let one = |lot: &Lot| {
        let air = airs.get(&lot.lump.aged_to)?.as_ref()?;
        let fate = laws.keep_exactly(lot, air).ok()?;
        let mut seen = lot.clone();
        settle(&mut seen, fate, Sink::Air, &mut MatterBook::default());
        seen.lump.aged_to = at;
        Some(seen)
    };
    side_by_side(lots.to_vec(), 1, &one)
}

/// The air of a larder from one instant to another: a cell for each local day, taken at its middle. None = unknown.
pub fn cells(
    airs: &RoomAirs<'_>,
    pool: FoodAt,
    from: Instant,
    to: Instant,
) -> Option<Vec<(RoomAir, Span)>> {
    let st = airs.st;
    let site = st.sites.get(site_of(st, pool)?)?;
    let day = Span::minutes(i64::from(site.day_min().max(1))).as_ms();
    let all = to.since(from).as_ms();
    let n = ((all + day - 1) / day).clamp(1, CELLS);
    let edge = |k: i64| (i128::from(all) * i128::from(k) / i128::from(n)) as i64;
    (0..n)
        .map(|k| (edge(k), edge(k + 1)))
        .filter(|(a, b)| a < b)
        .map(|(a, b)| {
            let middle = from.saturating_add(Span::ms(a + (b - a) / 2));
            let air = air_in(airs, pool, middle)?;
            Some((air, Span::ms(b - a)))
        })
        .collect()
}

// ---------------------------------------------------------------------------------------------- cooking

/// What one cooking does to a kg of a new helping of a spec, for the tables nobody looks at.
#[derive(Clone, Debug)]
struct Recipe {
    way: String,
    seconds: f64,
    /// Where what goes out goes to.
    sink: Sink,
    /// The share that is left of each kind that gets less.
    left: BTreeMap<String, f64>,
    /// kg that come out of the air or the water, per kg.
    taken: Vec<(String, f64)>,
    /// What comes of all that: into the food or out of it, the kind, its share.
    made: Vec<(bool, String, f64)>,
}

impl Recipe {
    /// By a lot before and after.
    fn of(before: &Lump, after: &Fate, way: &str, seconds: f64) -> Recipe {
        let kg = before.kg();
        let mut left = BTreeMap::new();
        let mut taken = Vec::new();
        let mut made = Vec::new();
        let mut kinds: Vec<&String> = before.stuff.keys().chain(after.lump.stuff.keys()).collect();
        kinds.sort();
        kinds.dedup();
        for kind in kinds {
            let (a, b) = (before.of(kind), after.lump.of(kind));
            if b < a {
                left.insert(kind.clone(), b / a);
            } else if b > a {
                made.push((true, kind.clone(), b - a));
            }
        }
        for (kind, g) in &after.gained {
            if *g < Grain::ZERO {
                taken.push((kind.clone(), -g.kg() / kg));
            } else if *g > Grain::ZERO {
                made.push((false, kind.clone(), g.kg()));
            }
        }
        let all: f64 = made.iter().map(|m| m.2).sum();
        for m in &mut made {
            m.2 /= all;
        }
        Recipe {
            way: way.to_string(),
            seconds,
            sink: around(way),
            left,
            taken,
            made,
        }
    }

    /// The same change for a lot like it; what it was and what it is close to the grain with the book.
    fn cook(&self, lot: &mut Lot, book: &mut MatterBook) {
        if !self.made.is_empty() {
            let kg = lot.lump.kg();
            let mut sum = Grain::ZERO;
            for (kind, left) in &self.left {
                if let Some(g) = lot.lump.stuff.get_mut(kind) {
                    let lost = g.part(1.0 - left);
                    *g -= lost;
                    sum += lost;
                }
            }
            let mut taken = Stuff::new();
            for (kind, per_kg) in &self.taken {
                if let Some(g) = Grain::from_kg(per_kg * kg) {
                    taken.insert(kind.clone(), g);
                    sum += g;
                }
            }
            let mut given = Stuff::new();
            let mut rest = sum;
            for (i, (stays, kind, share)) in self.made.iter().enumerate() {
                let g = if i + 1 == self.made.len() {
                    rest
                } else {
                    sum.part(*share).min(rest)
                };
                rest -= g;
                let to = if *stays {
                    &mut lot.lump.stuff
                } else {
                    &mut given
                };
                *to.entry(kind.clone()).or_default() += g;
            }
            lot.lump.stuff.retain(|_, g| *g != Grain::ZERO);
            book.came(self.sink, &taken);
            book.out(self.sink, &given);
        }
        if let Some(shape) = piece(&lot.spec, lot.lump.kg() / lot.pieces) {
            lot.lump.shape = shape;
        }
        lot.lump.kelvin = Some(DONE_K);
        lot.along_h = None;
        done(lot);
    }
}

fn done(lot: &mut Lot) {
    lot.lump.marks.remove(UNDER);
    lot.lump.marks.insert(COOKED.to_string());
}

/// Where the matter goes that food gives off in a medium of makeup.json.
fn around(way: &str) -> Sink {
    match makeup::data().media.get(way) {
        Some(m) if m.around == "water" => Sink::Water,
        _ => Sink::Air,
    }
}

/// Nobody hangs a sack over the fire: what is more than a meal in one piece is cooked by the meal.
fn dish(lot: &mut Lot) {
    let (kg, kcal) = (lot.lump.kg(), lot.lump.kcal());
    if !(kcal > 0.0 && lot.pieces > 0.0) {
        return;
    }
    let helping = we_body::needs::plate_kcal() * kg / kcal;
    if kg / lot.pieces > helping {
        if let Some(shape) = piece(&lot.spec, helping) {
            lot.pieces = kg / helping;
            lot.lump.shape = shape;
        }
    }
}

/// The first way of the market's list that gets the food hot through here, and its seconds.
fn way_for(laws: &dyn MatterOracle, lot: &Lot, air: &RoomAir) -> Option<(String, f64)> {
    market().cook_way.iter().find_map(|way| {
        laws.seconds_to(lot, way, air, DONE_K)
            .filter(|s| s.is_finite() && *s >= 0.0)
            .map(|s| (way.clone(), s))
    })
}

type AirKey = (String, [i64; 7], bool);

/// Who asks while another works it out waits for him.
type Known = Arc<OnceLock<Option<Recipe>>>;

/// The seconds over the fire until the inside is so hot, in millikelvin, by a way the recipe does not take.
type Over = Arc<OnceLock<Option<f64>>>;

struct Recipes {
    laws: Arc<dyn MatterOracle>,
    by_air: BTreeMap<AirKey, Known>,
    by_way: BTreeMap<(AirKey, String, i64), Over>,
}

/// The recipes worked out so far, of one set of laws. Each is a function of its key alone, so neither order nor the cut
/// of a skip changes a number; it is no state and is not saved.
static RECIPES: Mutex<Option<Recipes>> = Mutex::new(None);

/// The air of a recipe: a spec and the steps of the air it is cooked in.
fn air_key(spec: &SpecKey, air: &RoomAir) -> AirKey {
    let step = |x: f64, by: f64| math::round_half_even(x / by) as i64;
    let p = air.place;
    let o2 = if p.pressure_bar > 0.0 {
        p.o2_bar / p.pressure_bar
    } else {
        0.0
    };
    (
        spec.to_string(),
        [
            step(air.kelvin, STEP_K),
            step(p.pressure_bar, STEP_BAR),
            step(air.vapour_kpa, STEP_KPA),
            step(o2, 0.01),
            step(p.gravity_ms2, 0.1),
            step(p.r_dry, 1.0),
            step(p.cp_j_kg_k, 1.0),
        ],
        air.life,
    )
}

/// What stands in the table of these laws.
fn in_table<R>(laws: &Arc<dyn MatterOracle>, find: impl FnOnce(&mut Recipes) -> R) -> R {
    let mut table = RECIPES.lock().unwrap_or_else(|e| e.into_inner());
    if !(table.as_ref()).is_some_and(|t| Arc::ptr_eq(&t.laws, laws)) {
        *table = None;
    }
    let table = table.get_or_insert_with(|| Recipes {
        laws: laws.clone(),
        by_air: BTreeMap::new(),
        by_way: BTreeMap::new(),
    });
    find(table)
}

/// The place of a recipe in the table of these laws, filled or not yet.
fn place_of(laws: &Arc<dyn MatterOracle>, key: &AirKey) -> Known {
    in_table(laws, |t| t.by_air.entry(key.clone()).or_default().clone())
}

/// \[NEW\] Whether a new helping of a food gets hot through over a fire in this way in about this air, and in how many
/// seconds: what somebody knows of it before he cooks. None = it never gets so hot, or nobody knows. Of the way people
/// cook it by this is the recipe. How long this very piece takes the laws tell who does it.
pub fn known_time(
    or: &WorldOracles,
    spec: &SpecKey,
    way: &str,
    air: &RoomAir,
    kelvin: f64,
) -> Option<f64> {
    let laws = or.matter.as_ref()?;
    let usual = recipe(or, spec, air).filter(|r| r.way == way && kelvin <= DONE_K);
    if let Some(r) = usual {
        return Some(r.seconds);
    }
    let key = air_key(spec, air);
    let there = air_at(&key, air);
    let real = laws.stands_for().unwrap_or(laws);
    let row = (key, way.to_string(), (kelvin * 1000.0).round() as i64);
    let over = in_table(real, |t| t.by_way.entry(row).or_default().clone());
    if laws.stands_for().is_some() {
        return over.get().copied().flatten();
    }
    let ask = || real.seconds_to(&helping(spec, &there)?, way, &there, kelvin);
    (*over.get_or_init(ask)).filter(|s| s.is_finite() && *s >= 0.0)
}

/// How a spec is cooked in about this air. None = no way gets it hot through, or no laws.
fn recipe(or: &WorldOracles, spec: &SpecKey, air: &RoomAir) -> Option<Recipe> {
    learn(or.matter.as_ref()?, spec, air)
}

fn learn(laws: &Arc<dyn MatterOracle>, spec: &SpecKey, air: &RoomAir) -> Option<Recipe> {
    let key = air_key(spec, air);
    if let Some(real) = laws.stands_for() {
        return place_of(real, &key).get().cloned().flatten();
    }
    let known = place_of(laws, &key);
    let recipe = known.get_or_init(|| work_out(laws.as_ref(), spec, &air_at(&key, air)));
    recipe.clone()
}

/// The air of a step of the table.
fn air_at(key: &AirKey, air: &RoomAir) -> RoomAir {
    let [k, bar, kpa, o2, g, r, cp] = key.1.map(|n| n as f64);
    let mut there = air.place;
    there.pressure_bar = bar * STEP_BAR;
    there.o2_bar = there.pressure_bar * o2 * 0.01;
    there.gravity_ms2 = g * 0.1;
    there.r_dry = r;
    there.cp_j_kg_k = cp;
    RoomAir {
        kelvin: k * STEP_K,
        vapour_kpa: kpa * STEP_KPA,
        wind: air.wind,
        place: there,
        life: air.life,
    }
}

/// \[NEW\] The recipes nobody has worked out yet that the people of a site can ask for: each food that wants
/// cooking and lies at home or on the stall or is sold there, in the air of each home and of the room each of them is in, at
/// these instants.
/// It only looks; `work_out_recipe` fills them in, on any thread and in any order. The air is that of the step of the table, so
/// the same recipe is always asked for in the same words. `who`: only what these ask for; None = all.
pub fn recipes_wanted(
    airs: &RoomAirs<'_>,
    site: SiteId,
    who: Option<&BTreeSet<PersonId>>,
    at: &[Instant],
) -> Vec<(SpecKey, RoomAir)> {
    let st = airs.st;
    let (Some(laws), Some(s)) = (&airs.or.matter, st.sites.get(site)) else {
        return Vec::new();
    };
    let meant = |id: &PersonId| who.is_none_or(|w| w.contains(id));
    let here = st
        .people
        .iter()
        .filter(|(id, p)| meant(id) && p.is_at(site));
    let here: Vec<_> = here.collect();
    let larders = here.iter().map(|(_, p)| &p.econ.larder);
    let lots = larders.chain([&s.market.larder]).flat_map(|l| l.0.iter());
    let raw = lots.filter(|l| !served_cold(l)).map(|l| &l.spec);
    let sold = market().sells.keys();
    let sold = sold.filter(|k| makeup::of(k.as_str()).is_some_and(|m| !m.ready));
    let specs: BTreeSet<&SpecKey> = raw.chain(sold).collect();
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for at in at {
        let rooms = here
            .iter()
            .flat_map(|(id, p)| [p.ext.home, crate::agents::where_at(st, *id, *at)]);
        for room in rooms.chain([None]).collect::<BTreeSet<_>>() {
            let Some(air) = airs.at(site, room, *at) else {
                continue;
            };
            for spec in &specs {
                let key = air_key(spec, &air);
                if place_of(laws, &key).get().is_none() && seen.insert(key.clone()) {
                    out.push(((*spec).clone(), air_at(&key, &air)));
                }
            }
        }
    }
    out
}

/// \[NEW\] Works a recipe out before somebody waits for it. It is a function of the laws, the food and the step of the air,
/// so who asks later finds what he would have worked out himself.
pub fn work_out_recipe(laws: &Arc<dyn MatterOracle>, spec: &SpecKey, air: &RoomAir) {
    let _ = learn(laws, spec, air);
}

/// A new piece of a food as warm as the air, cut as for a meal.
fn helping(spec: &SpecKey, air: &RoomAir) -> Option<Lot> {
    let kg = makeup::of(spec.as_str())?.unit_kg.unwrap_or(1.0);
    let mut lot = fresh(spec, kg, Instant::at_minute(0))?;
    lot.lump.kelvin = Some(air.kelvin);
    dish(&mut lot);
    Some(lot)
}

fn work_out(laws: &dyn MatterOracle, spec: &SpecKey, air: &RoomAir) -> Option<Recipe> {
    let lot = helping(spec, air)?;
    let (way, seconds) = way_for(laws, &lot, air)?;
    let fate = laws.heat(&lot, &way, air, seconds).ok()?;
    Some(Recipe::of(&lot.lump, &fate, &way, seconds))
}

/// \[NEW\] How somebody would cook this food where he is, and how many seconds it takes until it is hot through. None =
/// nobody knows, or no way does it here.
pub(crate) fn cook_time(
    st: &WorldState,
    or: &WorldOracles,
    who: PersonId,
    spec: &SpecKey,
    room: Option<PlaceId>,
    at: Instant,
) -> Option<(String, f64)> {
    let air = crate::sky::room_air(st, or, st.people.get(who)?.core.site, room, at)?;
    recipe(or, spec, &air).map(|r| (r.way, r.seconds))
}

/// Cooks one lot (`heat_all`).
fn heat(
    or: &WorldOracles,
    lot: &mut Lot,
    air: &RoomAir,
    way: Option<&str>,
    long: Option<f64>,
    book: &mut MatterBook,
) -> Result<f64, String> {
    let done = heat_all(or, std::slice::from_mut(lot), air, way, long, book);
    let done = done.into_iter().next();
    done.unwrap_or_else(|| Err("nothing to cook".to_string()))
}

/// Cooks each lot: exactly in the way named, else by the table. `long`: so many seconds in the way named, whatever comes of
/// it; None = until it is hot through. The laws work on all lots at once, and what comes of them is written down in their order.
fn heat_all(
    or: &WorldOracles,
    lots: &mut [Lot],
    air: &RoomAir,
    way: Option<&str>,
    long: Option<f64>,
    book: &mut MatterBook,
) -> Vec<Result<f64, String>> {
    let Some(laws) = or.matter.as_ref() else {
        let none = |_: &mut Lot| Err("no laws of matter".to_string());
        return lots.iter_mut().map(none).collect();
    };
    let Some(way) = way else {
        lots.iter_mut().for_each(|lot| warm_as(lot, air));
        let by_table = |lot: &mut Lot| {
            let r = recipe(or, &lot.spec, air).ok_or("no way gets it hot through")?;
            dish(lot);
            r.cook(lot, book);
            Ok(r.seconds)
        };
        return lots.iter_mut().map(by_table).collect();
    };
    heat_by(laws.as_ref(), lots, air, way, long, book)
}

/// Whose warmth was never told comes out of the room, not out of the fire.
fn warm_as(lot: &mut Lot, air: &RoomAir) {
    lot.lump.kelvin = lot.lump.kelvin.or(Some(air.kelvin));
}

/// `heat_all` in a way that is named.
fn heat_by(
    laws: &dyn MatterOracle,
    lots: &mut [Lot],
    air: &RoomAir,
    way: &str,
    long: Option<f64>,
    book: &mut MatterBook,
) -> Vec<Result<f64, String>> {
    if !makeup::data().media.contains_key(way) {
        let none = |_: &mut Lot| Err(format!("{way}: no such way"));
        return lots.iter_mut().map(none).collect();
    }
    lots.iter_mut().for_each(|lot| warm_as(lot, air));
    let before: Vec<_> = lots.iter().map(|l| (l.pieces, l.lump.shape)).collect();
    lots.iter_mut().for_each(dish);
    let over = |lot: &Lot| {
        long.or_else(|| laws.seconds_to(lot, way, air, DONE_K))
            .filter(|s| s.is_finite() && *s >= 0.0)
            .ok_or_else(|| format!("{way}: it does not get hot through"))
            .and_then(|s| laws.heat(lot, way, air, s).map(|fate| (s, fate)))
    };
    let worked = side_by_side(lots.iter().collect(), 1, &over);
    let rows = lots.iter_mut().zip(before).zip(worked);
    let write = |((lot, before), worked): ((&mut Lot, _), Result<(f64, Fate), String>)| match worked
    {
        Ok((s, fate)) => {
            // The clock of a lot is that of its larder; the time over the fire is the cook's.
            let aged_to = lot.lump.aged_to;
            settle(lot, fate, around(way), book);
            lot.lump.aged_to = aged_to;
            lot.lump.past.clear();
            // Who takes it off too early has it as raw inside as it is.
            if long.is_none() || lot.lump.kelvin.is_some_and(|k| k >= DONE_K) {
                done(lot);
            } else if !lot.lump.has(COOKED) {
                lot.lump.marks.insert(UNDER.to_string());
            }
            Ok(s)
        }
        Err(e) => {
            (lot.pieces, lot.lump.shape) = before;
            Err(e)
        }
    };
    rows.map(write).collect()
}

/// So near to the time of the table, s, the cook takes it off when it is done: that time is told in whole seconds.
const ON_TIME_S: f64 = 1.0;

/// The way a cook goes by, and how long when not until it is done. Far from the character the table tells it, when it is cooked
/// in the way and the time of the table.
fn how<'a>(
    usual: Option<&'a Recipe>,
    way: Option<&'a str>,
    seconds: Option<f64>,
    exactly: bool,
) -> (Option<&'a str>, Option<f64>) {
    let of_table = |w: &str| usual.is_some_and(|r| r.way == w);
    let long = seconds.filter(|s| {
        let on_time = |r: &Recipe| (s - r.seconds).abs() <= ON_TIME_S;
        !(way.is_none_or(of_table) && usual.is_some_and(on_time))
    });
    let way = if long.is_some() {
        way.or(usual.map(|r| r.way.as_str()))
    } else {
        way.filter(|w| exactly || !of_table(w))
    };
    (way, long)
}

/// Takes what is raw of a food out of a larder, up to what is `left` to take.
fn raw_of(l: &mut Larder, spec: &SpecKey, left: &mut f64) -> Vec<Lot> {
    let raw = |l: &Lot| l.spec == *spec && !ready(l);
    let lots = draw(l, &raw, &|x| x.suits(true), *left, By::Kg);
    *left = lots.iter().fold(*left, |left, lot| left - lot.lump.kg());
    lots
}

/// \[NEW\] Asks the laws on any thread, and before anybody waits, what they will be asked when this cooking is done at `at`: they
/// know the answers. `exactly`: if the household is driven from outside then. It stores nothing; where something comes between,
/// `cook_for` asks anew. None = nothing has to be asked.
pub fn cook_ahead(
    st: &WorldState,
    or: &WorldOracles,
    cook: &Effect,
    at: Instant,
    exactly: bool,
) -> Option<Box<dyn FnOnce() + Send>> {
    let Effect::Cook {
        by,
        spec,
        grams,
        way,
        seconds,
        ..
    } = cook
    else {
        return None;
    };
    let from = FoodAt::Of(*by);
    let laws = or.matter.clone()?;
    let rooms = RoomAirs::new(st, or);
    let air = air_in(&rooms, from, at)?;
    let mut pools = Vec::new();
    for pool in reach(st, from) {
        let lots = larder_at(st, pool).into_iter().flat_map(|l| l.0.iter());
        let raw = lots.filter(|l| l.spec == *spec && !ready(l));
        let aged = raw.map(|l| (l.clone(), cells(&rooms, pool, l.lump.aged_to, at)));
        pools.push(aged.collect::<Vec<_>>());
    }
    let (spec, way) = (spec.clone(), way.clone());
    let seconds = Some(f64::from(*seconds)).filter(|s| *s > 0.0);
    let mut left = f64::from(*grams) / 1000.0;
    Some(Box::new(move || {
        let usual = learn(&laws, &spec, &air);
        let way = Some(way.as_str()).filter(|w| !w.is_empty());
        let (Some(way), long) = how(usual.as_ref(), way, seconds, exactly) else {
            return;
        };
        let mut book = MatterBook::default();
        for lots in pools {
            let mut there = Larder::default();
            for (mut lot, cells) in lots {
                // Where no law tells it, it stays as it is.
                let _ = cells.map(|air| {
                    if exactly {
                        let fate = laws.keep_exactly(&lot, &air)?;
                        settle(&mut lot, fate, Sink::Air, &mut book);
                        return Ok(());
                    }
                    keep_lot(laws.as_ref(), &mut lot, &air, &mut book)
                });
                lot.lump.aged_to = at;
                if lot.lump.kg() > 0.0 {
                    there.put(lot);
                }
            }
            if left > NOTHING {
                let mut lots = raw_of(&mut there, &spec, &mut left);
                let _ = heat_by(laws.as_ref(), &mut lots, &air, way, long, &mut book);
            }
        }
    }))
}

/// Cooks so much food of a larder and gives the seconds of the longest lot. way names a medium and is worked out by the
/// kernel, for people nobody drives by the table when that has the same way; None = the first that does it, by the
/// table. seconds is how long the cook leaves the food over the fire: too short and it stays raw inside, too long and it
/// dries and chars, by the laws of matter alone; None = until it is hot through. Err: nothing changed for the lots that
/// could not be cooked.
#[allow(clippy::too_many_arguments)]
pub fn cook_for(
    st: &mut WorldState,
    or: &WorldOracles,
    by: Party,
    spec: &SpecKey,
    kg: f64,
    way: Option<&str>,
    seconds: Option<f64>,
    at: Instant,
) -> Result<f64, String> {
    let from = FoodAt::Of(by);
    let pools = reach(st, from);
    if pools.first().and_then(|p| site_of(st, *p)).is_none() {
        return Err("no larder".to_string());
    }
    let exactly = driven(st, from);
    if !has_fuel(st, from, kg * makeup::kcal_per_kg(spec.as_str())) {
        return Err("no wood for the fire".to_string());
    }
    // What it met is in the log of gaps already.
    let _ = age(st, or, from, at, exactly);
    let air = air_of(st, or, from, at).ok_or("the air is unknown")?;
    let usual = recipe(or, spec, &air);
    let (way, long) = how(usual.as_ref(), way, seconds, exactly);
    let mut longest: Option<f64> = None;
    let mut wrong = None;
    let mut cooked = 0.0;
    let mut left = kg;
    for pool in pools {
        if left <= NOTHING {
            break;
        }
        let mut lots = larder_mut(st, pool)
            .map(|l| raw_of(l, spec, &mut left))
            .unwrap_or_default();
        let done = heat_all(or, &mut lots, &air, way, long, &mut st.matter_out);
        for (lot, done) in lots.iter().zip(done) {
            match done {
                Ok(s) => {
                    cooked += lot.lump.kcal();
                    longest = Some(longest.map_or(s, |l: f64| l.max(s)));
                }
                Err(e) => wrong = Some(e),
            }
        }
        lay(st, pool, lots);
    }
    // The fire burns as long as the food is over it.
    let share = match (long, &usual) {
        (Some(s), Some(r)) if way == Some(r.way.as_str()) && r.seconds > 0.0 => s / r.seconds,
        _ => 1.0,
    };
    burn_for(st, from, cooked * share, at);
    longest.ok_or_else(|| wrong.unwrap_or_else(|| "nothing to cook".to_string()))
}

// ---------------------------------------------------------------------------------------------- moving

/// Whether every food of a batch is there, each effect after those before it. A gram may be missing.
pub(crate) fn check_food(st: &WorldState, fx: &[Effect]) -> Result<(), FoodNo> {
    let mut moved: BTreeMap<(FoodAt, SpecKey), f64> = BTreeMap::new();
    // kcal the cookshops used up.
    let mut served: BTreeMap<FoodAt, f64> = BTreeMap::new();
    let have = |moved: &BTreeMap<(FoodAt, SpecKey), f64>, pool: FoodAt, spec: &SpecKey| {
        larder_at(st, pool).map_or(0.0, |l| f64::from(l.grams(spec)))
            + moved.get(&(pool, spec.clone())).copied().unwrap_or(0.0)
    };
    for e in fx {
        let (from, to, spec, grams) = match e {
            Effect::Food {
                from,
                to,
                spec,
                grams,
            } => (*from, Some(*to), spec, *grams),
            Effect::Cook {
                by, spec, grams, ..
            } => (FoodAt::Of(*by), None, spec, *grams),
            _ => continue,
        };
        if makeup::of(spec.as_str()).is_none() {
            return Err(FoodNo::NoRow);
        }
        if !makeup::is_food(spec.as_str()) {
            return Err(FoodNo::NotFood);
        }
        let grams = f64::from(grams);
        if from != FoodAt::Out(Sink::Grown) {
            let pools = reach(st, from);
            if pools.is_empty() {
                return Err(FoodNo::NotThere);
            }
            let there: f64 = pools.iter().map(|p| have(&moved, *p, spec)).sum();
            if there + GRAM < grams {
                let stall = larder_at(st, from).filter(|_| cookshop(from, spec));
                let used = served.entry(from).or_default();
                let need = makeup::kcal_per_kg(spec.as_str()) * grams / G_PER_KG;
                if !stall.is_some_and(|l| l.kcal(false) - *used >= need) {
                    return Err(FoodNo::NotEnough {
                        have_g: grams_u32(there),
                    });
                }
                *used += need;
            } else if to.is_some() {
                let mut left = grams;
                for pool in pools {
                    let part = left.min(have(&moved, pool, spec)).max(0.0);
                    *moved.entry((pool, spec.clone())).or_default() -= part;
                    left -= part;
                }
            }
        }
        match to {
            None | Some(FoodAt::Out(_)) => {}
            Some(to) => {
                let pool = store(st, to).ok_or(FoodNo::NotThere)?;
                *moved.entry((pool, spec.clone())).or_default() += grams;
            }
        }
    }
    Ok(())
}

/// Whether this is the dish a cookshop makes out of what the stall has.
fn cookshop(from: FoodAt, spec: &SpecKey) -> bool {
    matches!(from, FoodAt::Market(_)) && *spec == market().cookshop
}

/// Moves food as Effect::Food says. Who eats takes what is ready first, others what is raw. A stall that has no dish
/// of the cookshop gives as much energy of what it has, cooked. Lots dry between two looks at the scales, so what is
/// there goes when it is less than was asked for; Err when there is nothing.
pub(crate) fn move_food(
    st: &mut WorldState,
    or: &WorldOracles,
    e: &Effect,
    at: Instant,
) -> Result<(), FoodNo> {
    let Effect::Food {
        from,
        to,
        spec,
        grams,
    } = e
    else {
        return Err(FoodNo::NotFood);
    };
    if makeup::of(spec.as_str()).is_none() {
        return Err(FoodNo::NoRow);
    }
    if !makeup::is_food(spec.as_str()) {
        return Err(FoodNo::NotFood);
    }
    let into = match to {
        FoodAt::Out(_) => None,
        _ => Some(store(st, *to).ok_or(FoodNo::NotThere)?),
    };
    let kg = f64::from(*grams) / G_PER_KG;
    let lots = if *from == FoodAt::Out(Sink::Grown) {
        vec![grown(st, spec, kg, at).ok_or(FoodNo::NoRow)?]
    } else {
        let pools = reach(st, *from);
        if pools.is_empty() {
            return Err(FoodNo::NotThere);
        }
        let exactly = driven(st, *from);
        let _ = age(st, or, *from, at, exactly);
        taken(st, or, *from, *to, spec, kg, at)
    };
    if lots.is_empty() {
        return Err(FoodNo::NotEnough { have_g: 0 });
    }
    match (into, to) {
        (Some(pool), _) => {
            let exactly = driven(st, pool);
            age_one(st, or, pool, at, exactly, &mut Vec::new());
            lay(st, pool, lots);
        }
        (None, FoodAt::Out(sink)) => gone(st, *from, &lots, *sink),
        (None, _) => return Err(FoodNo::NotThere),
    }
    Ok(())
}

/// \[NEW\] Food that a shift brought in comes on the stall, out of the woods, the water and the herds: booked.
pub fn bring_in(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    spec: &SpecKey,
    kg: f64,
    at: Instant,
) {
    let stall = FoodAt::Market(site);
    if kg * G_PER_KG < GRAM || larder_at(st, stall).is_none() {
        return;
    }
    age_one(st, or, stall, at, false, &mut Vec::new());
    let lot = grown(st, spec, kg, at);
    lay(st, stall, lot.into_iter().collect());
}

/// \[NEW\] Whether somebody can cook himself a meal: somebody knows how matter takes heat, and there is wood.
pub(crate) fn can_cook(st: &WorldState, or: &WorldOracles, who: PersonId) -> bool {
    let meal = st.people.get(who).map_or(0.0, meal_of);
    or.matter.is_some() && has_fuel(st, of(who), meal)
}

/// \[NEW\] Whether there is wood to cook so many kcal of a larder with: on the pile or in the store, and where somebody
/// goes for the little that is missing (`burn_for`), in the woods around. Who is driven from outside goes himself.
pub(crate) fn has_fuel(st: &WorldState, from: FoodAt, kcal: f64) -> bool {
    use crate::home_goods as home;
    let need = site_of(st, from).and_then(|s| Some((s, home::cook_fuel_kg(st, s, kcal)?)));
    let Some((site, kg)) = need else {
        return true;
    };
    let place = hearth_of(st, from).and_then(|(_, home)| home);
    let pile = place.map_or(0.0, |p| home::fuel_kg(st, p));
    let around = if place.is_some() && driven(st, from) {
        0.0
    } else {
        crate::woods::left_kg(st, site).unwrap_or(f64::INFINITY)
    };
    let sold = match from {
        FoodAt::Market(_) => crate::wares::in_store_kg(st, site, home::FIREWOOD),
        _ => 0.0,
    };
    pile + sold + around + 0.001 >= kg
}

/// The site and the home whose hearth cooks the food of a larder; for a stall there is no home.
fn hearth_of(st: &WorldState, from: FoodAt) -> Option<(SiteId, Option<PlaceId>)> {
    match from {
        FoodAt::Market(site) => Some((site, None)),
        FoodAt::Of(Party::Person(p)) => {
            let p = st.people.get(p).filter(|p| !p.on_road())?;
            Some((p.core.site, p.ext.home))
        }
        _ => None,
    }
}

/// \[NEW\] The wood that cooked so many kcal of a larder or a stall is burnt: off the pile of the home, out of the store of
/// the settlement for a cookshop. What is missing there is brushwood gathered for this meal in the woods around, as far as
/// there is any. Where no wood is burnt (gas) nothing happens; a traveller makes a fire of what he finds.
pub(crate) fn burn_for(st: &mut WorldState, from: FoodAt, kcal: f64, at: Instant) {
    use crate::home_goods as home;
    let site = match site_of(st, from) {
        Some(s) if kcal > NOTHING => s,
        _ => return,
    };
    let Some(kg) = home::cook_fuel_kg(st, site, kcal) else {
        return;
    };
    let mut left = kg;
    let hearth = hearth_of(st, from);
    let ashes = hearth.and_then(|(_, home)| home).or(Some(st.yard(site)));
    match hearth {
        Some((_, Some(place))) => {
            if let Some(lump) = home::take_fuel(st, place, kg, at) {
                left -= lump.kg();
                home::to_ash(st, Some(place), &lump.stuff);
            }
        }
        Some((site, None)) if matches!(from, FoodAt::Market(_)) => {
            if let Ok(wood) = SpecKey::new(home::FIREWOOD) {
                // It becomes matter where it is burnt.
                let sold = crate::wares::take_kg(st, site, &wood, kg);
                left = kg - sold;
                if let Some(lump) = home::grown_wood(st, sold, at) {
                    home::to_ash(st, ashes, &lump.stuff);
                }
            }
        }
        _ => {}
    }
    if left > NOTHING {
        if let Some(lump) = home::gather(st, site, left, at) {
            home::to_ash(st, ashes, &lump.stuff);
        }
    }
}

/// \[NEW\] The food of a meal before somebody who eats it: out of the larder, so nobody else takes it, and not eaten yet.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Plate {
    from: FoodAt,
    lots: Vec<Lot>,
}

impl Plate {
    fn all_kg(lots: &[Lot]) -> f64 {
        lots.iter().map(|l| l.lump.kg()).sum()
    }
    #[cfg(test)]
    pub(crate) fn kg(&self) -> f64 {
        Plate::all_kg(&self.lots)
    }
}

/// \[NEW\] Takes the food of a meal (Effect::Food into a stomach) out of the larder. None = there is none.
pub(crate) fn dish_up(
    st: &mut WorldState,
    or: &WorldOracles,
    e: &Effect,
    at: Instant,
) -> Option<Plate> {
    let Effect::Food {
        from,
        to,
        spec,
        grams,
    } = e
    else {
        return None;
    };
    let exactly = driven(st, *from);
    let _ = age(st, or, *from, at, exactly);
    let kg = f64::from(*grams) / G_PER_KG;
    let lots = taken(st, or, *from, *to, spec, kg, at);
    (!lots.is_empty()).then_some(Plate { from: *from, lots })
}

/// \[NEW\] He eats this share of his plate, 0..=1, as it was at `at`; the rest goes back into the larder. What he ate, and
/// whether it makes him ill.
pub(crate) fn eat_up(
    st: &mut WorldState,
    eater: PersonId,
    plate: Plate,
    share: f64,
    at: Instant,
) -> (Option<Effect>, Option<FoodPoisoning>) {
    let Plate { from, lots } = plate;
    let (eaten, rest) = if share >= 1.0 {
        (lots, Vec::new())
    } else {
        let kg = Plate::all_kg(&lots) * share.max(0.0);
        let mut left = Larder(lots);
        let eaten = draw(&mut left, &|_| true, &|_| true, kg, By::Kg);
        (eaten, left.drain())
    };
    let ill = sickens(st, eater, &eaten, at);
    let grams = grams_u32(math::round_half_even(Plate::all_kg(&eaten) * G_PER_KG));
    let ate = eaten.first().map(|l| Effect::Food {
        from,
        to: FoodAt::Out(Sink::Eaten),
        spec: l.spec.clone(),
        grams,
    });
    gone(st, from, &eaten, Sink::Eaten);
    if !rest.is_empty() {
        let back = store(st, from).unwrap_or(from);
        lay(st, back, rest);
    }
    (ate, ill)
}

/// Lots of an aged larder or stall that go somewhere.
fn taken(
    st: &mut WorldState,
    or: &WorldOracles,
    from: FoodAt,
    to: FoodAt,
    spec: &SpecKey,
    kg: f64,
    at: Instant,
) -> Vec<Lot> {
    let pools = reach(st, from);
    let eaten = to == FoodAt::Out(Sink::Eaten);
    let mut lots = draw_all(
        st,
        &pools,
        &|l| l.spec == *spec,
        &|l| l.suits(!eaten),
        kg,
        By::Kg,
    );
    if lots.is_empty() && cookshop(from, spec) {
        let kcal = makeup::kcal_per_kg(spec.as_str()) * kg;
        lots = draw_all(st, &pools, &good, &ready, kcal, By::Kcal);
        cook_dish(st, or, from, &mut lots, at);
    }
    lots
}

/// Food of a larder or a stall becomes things in a hand of who, else where he stands: one thing for each lot, worked out
/// exactly up to at. What is ready goes first (`raw`: what is raw). It stays the property of whose larder it was, unless both keep one house.
pub fn in_hand(
    st: &mut WorldState,
    or: &WorldOracles,
    who: PersonId,
    from: FoodAt,
    spec: &SpecKey,
    kg: f64,
    raw: bool,
    at: Instant,
) -> Result<Vec<ItemId>, FoodNo> {
    if !makeup::is_food(spec.as_str()) {
        return Err(FoodNo::NotFood);
    }
    let pools = reach(st, from);
    if pools.is_empty() {
        return Err(FoodNo::NotThere);
    }
    let me = ActorId::Person(who);
    let works = st
        .people
        .get(who)
        .and_then(|p| p.body.as_ref())
        .map(|b| b.hands_work())
        .ok_or(FoodNo::NoHands)?;
    if !works.contains(&true) {
        return Err(FoodNo::NoHands);
    }
    // What he saw when he chose has lost weight since: who asked for all there was gets all that is left.
    let all = |st: &WorldState| -> f64 {
        pools
            .iter()
            .filter_map(|p| larder_at(st, *p))
            .map(|l| f64::from(l.grams(spec)))
            .sum()
    };
    let shown = all(st);
    let _ = age(st, or, from, at, true);
    let there = all(st);
    let kg = if there < kg * G_PER_KG && kg * G_PER_KG <= shown + GRAM {
        there / G_PER_KG
    } else {
        kg
    };
    if there <= 0.0 || there + GRAM < kg * G_PER_KG {
        return Err(FoodNo::NotEnough {
            have_g: grams_u32(there),
        });
    }
    let place = crate::agents::where_at(st, who, at)
        .or_else(|| st.people.get(who).and_then(|p| p.ext.home));
    if crate::gear::hands_free(st, who, works, None) == 0 && place.is_none() {
        return Err(FoodNo::NoHands);
    }
    let owner = match from {
        FoodAt::Of(Party::Person(p)) if holder(st, p) != holder(st, who) => p,
        _ => who,
    };
    let first = |l: &Lot| l.suits(raw);
    let lots = draw_all(st, &pools, &|l| l.spec == *spec, &first, kg, By::Kg);
    let mut out = Vec::new();
    for lot in lots {
        let free = crate::gear::hands_free(st, who, works, None) > 0;
        let to = match place {
            Some(holder) if !free => ItemAt::Place {
                slot: PlaceSlot::Place,
                holder,
                pos: None,
            },
            _ => ItemAt::Person {
                slot: if free {
                    PersonSlot::Hand
                } else {
                    PersonSlot::Bag
                },
                holder: me,
            },
        };
        let mut lump = lot.lump;
        if lot.pieces > 1.0 {
            lump.shape = lump.shape.many(lot.pieces);
        } else {
            lump.shape_as(spec.as_str());
        }
        let size = ItemSize::of_largest_m(lump.shape.size_m).unwrap_or(ItemSize::Huge);
        let id = st.items.create(
            &mut st.ids,
            ItemKind::Food,
            spec.clone(),
            lump.kg(),
            size,
            to,
            Some(ActorId::Person(owner)),
        );
        if let Some(it) = st.items.get_mut(id) {
            it.set_lump(lump);
        }
        out.push(id);
    }
    Ok(out)
}

/// Lays a thing of food into a larder or on a stall. It must have no stay that is not worked out: only its owner in the
/// kernel knows the fires and the ground it lay in.
/// What the thing held falls to where it was.
pub fn put_by(
    st: &mut WorldState,
    or: &WorldOracles,
    item: ItemId,
    to: FoodAt,
    at: Instant,
) -> Result<(), FoodNo> {
    let pool = store(st, to).ok_or(FoodNo::NotThere)?;
    let it = st.items.get(item).ok_or(FoodNo::NotThere)?;
    if !makeup::is_food(it.spec.as_str()) {
        return Err(FoodNo::NotFood);
    }
    let lump = it.lump.as_ref().ok_or(FoodNo::NoRow)?;
    if !lump.past.is_empty() || lump.alight != 0.0 || !(lump.kg() > 0.0) {
        return Err(FoodNo::NotFood);
    }
    let exactly = driven(st, pool);
    let _ = age(st, or, pool, at, exactly);
    let gone = st.lift_item(item).ok_or(FoodNo::NotThere)?;
    let Some(mut lump) = gone.lump else {
        return Err(FoodNo::NoRow);
    };
    let kg = lump.kg();
    let unit = makeup::of(gone.spec.as_str())
        .and_then(|m| m.unit_kg)
        .unwrap_or(kg);
    let pieces = math::round_half_even(kg / unit).max(1.0);
    if let Some(shape) = piece(&gone.spec, kg / pieces) {
        lump.shape = shape;
    }
    lump.bed = Default::default();
    lay(
        st,
        pool,
        vec![Lot {
            spec: gone.spec,
            pieces,
            lump,
            along_h: None,
        }],
    );
    // Since its matter was last looked at it lay in the air of the same settlement.
    age_one(st, or, pool, at, true, &mut Vec::new());
    Ok(())
}

/// The whole larder of a person goes to a sink: rubble, a flood.
pub(crate) fn throw_out(st: &mut WorldState, whose: PersonId, to: Sink) {
    let lots = larder_mut(st, of(whose))
        .map(Larder::drain)
        .unwrap_or_default();
    gone(st, of(whose), &lots, to);
}

/// The larder of a person lay in a burning room for so long, from at on. What is no gas is left.
pub(crate) fn burn(
    st: &mut WorldState,
    or: &WorldOracles,
    whose: PersonId,
    long: Span,
    at: Instant,
) {
    let pool = of(whose);
    age_one(st, or, pool, at, false, &mut Vec::new());
    let place = site_of(st, pool)
        .and_then(|s| st.sites.get(s))
        .map(|s| (s.lat, s.lon))
        .and_then(|(lat, lon)| or.place(st, lat, lon, at));
    let mut lots = larder_mut(st, pool).map(Larder::drain).unwrap_or_default();
    let mut wrong: Vec<(&'static str, String)> = Vec::new();
    for lot in &mut lots {
        let (Some(laws), Some(place)) = (&or.matter, &place) else {
            wrong.push(("sim.larder.no_matter", "food stands still".to_string()));
            break;
        };
        match laws.burnt(lot, place, long) {
            Ok(fate) => {
                settle(lot, fate, Sink::Air, &mut st.matter_out);
                // It is as old as the rest of its larder; a lot does not burn on.
                lot.lump.aged_to = at;
                lot.lump.past.clear();
                lot.lump.alight = 0.0;
                lot.along_h = None;
                if let Some(shape) = piece(&lot.spec, lot.lump.kg() / lot.pieces) {
                    lot.lump.shape = shape;
                }
            }
            Err(e) => wrong.push(("sim.larder.burn", format!("{}:{e}", lot.spec))),
        }
    }
    lots.retain(|l| l.lump.kg() > 0.0);
    lay(st, pool, lots);
    for (code, about) in wrong {
        let _ = st.gap(code, about);
    }
}

// ---------------------------------------------------------------------------------------------- need and price

/// Energy a person needs for a local day of so many minutes.
pub(crate) fn need_day(p: &Person, day_min: u32) -> f64 {
    p.body.as_ref().map_or(0.0, |b| {
        let besides = b.besides_kcal_day(f64::from(day_min)) + b.needs.reserves.cold_kcal_day;
        (b.needs.reserves.bmr() * OFFSCREEN_PAL + besides) * f64::from(day_min)
            / STD_DAY_MINUTES as f64
    })
}

/// \[NEW\] The part of `need_day` that comes off a table: a child at the breast has the rest from its mother, who eats for it.
fn table_need(st: &WorldState, id: PersonId, p: &Person, day_min: u32) -> f64 {
    let milk = crate::vital::nurse_of(st, id)
        .and_then(|m| st.people.get(m)?.body.as_ref())
        .map_or(0.0, |b| b.needs.reserves.brood.milk_kcal_day);
    let milk = milk * f64::from(day_min) / STD_DAY_MINUTES as f64;
    (need_day(p, day_min) - milk).max(0.0)
}

/// \[NEW\] What a person eats at a meal now, kcal: by his stomach and his hunger (`Reserves::meal_kcal`). Whose body could
/// not be built (its gap is on record) eats the plate of a grown human.
pub(crate) fn meal_of(p: &Person) -> f64 {
    (p.body.as_ref()).map_or_else(we_body::needs::plate_kcal, |b| b.needs.reserves.meal_kcal())
}

/// The need of each household of a site for a local day, by who keeps its larder.
pub(crate) fn needs(st: &WorldState, site: SiteId) -> BTreeMap<PersonId, f64> {
    let day_min = st.sites.get(site).map_or(0, |s| s.day_min());
    let mut out: BTreeMap<PersonId, f64> = BTreeMap::new();
    for (id, p) in st.people.living() {
        if p.core.alive && p.is_at(site) {
            *out.entry(holder(st, id)).or_default() += table_need(st, id, p, day_min);
        }
    }
    out
}

/// The need of one household for a local day.
pub(crate) fn need_of(st: &WorldState, head: PersonId) -> f64 {
    let Some(h) = st.people.get(head) else {
        return 0.0;
    };
    let day_min = st.sites.get(h.core.site).map_or(0, |s| s.day_min());
    st.people
        .living()
        .filter(|(id, p)| {
            p.core.alive
                && (*id == head || p.core.head == Some(head) && purse_head(st, *id) == Some(head))
        })
        .map(|(id, p)| table_need(st, id, p, day_min))
        .sum()
}

/// \[NEW\] What each household of a site lacks in its larder until it goes shopping again, kcal.
pub(crate) fn lack_kcal(st: &WorldState, site: SiteId) -> BTreeMap<PersonId, f64> {
    let mut out = needs(st, site);
    for (head, need) in &mut out {
        let held = st
            .people
            .get(*head)
            .map_or(0.0, |p| p.econ.larder.kcal(false));
        *need = (*need * market().shop_days - held).max(0.0);
    }
    out
}

/// \[NEW\] Grams of a food in one larder or on a stall, as they were reckoned last.
pub(crate) fn grams_in(st: &WorldState, at: FoodAt, spec: &SpecKey) -> f64 {
    larder_at(st, at).map_or(0.0, |l| f64::from(l.grams(spec)))
}

/// \[NEW\] Share of the usual food the people of a site get at an instant, at every level of detail
/// (`prices::food_there`).
pub(crate) fn fed_at(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    at: Instant,
    out: &mut Vec<SimEvent>,
) -> f64 {
    crate::trade::live(st, or, site, at);
    if let Some(fed) = crate::trade::fed(st, site) {
        return fed;
    }
    let grain = crate::prices::grain_price(st, or, site, at).unwrap_or(1.0);
    match crate::prices::food_there(or, grain) {
        Ok((there, _)) => there.min(1.0),
        Err(e) => {
            out.extend(st.gap("sim.larder.elasticity", e));
            1.0
        }
    }
}

/// \[NEW\] So many kcal out of the fields and stores of the country into the mouths of those no household feeds, booked.
pub(crate) fn off_fields(st: &mut WorldState, site: SiteId, kcal: f64, at: Instant) {
    let mut food = Stuff::new();
    grow_food(st, site, kcal, at, &mut food);
    book_eaten(st, site, &food);
}

/// \[NEW\] The matter of so many kcal that the barns of a settlement do not have, out of the fields, added to `food`. The
/// caller books it (`book_eaten`).
pub(crate) fn grow_food(
    st: &mut WorldState,
    site: SiteId,
    kcal: f64,
    at: Instant,
    food: &mut Stuff,
) {
    let spec = &market().cookshop;
    let per_kg = makeup::kcal_per_kg(spec.as_str());
    let kcal = crate::trade::take_food(st, site, kcal);
    if kcal > 0.0 && per_kg > 0.0 {
        if let Some(lot) = fresh(spec, kcal / per_kg, at) {
            crate::soil::add(food, &lot.lump.stuff);
        }
    }
}

/// \[NEW\] Food that came out of the fields and was eaten in a settlement at once.
pub(crate) fn book_eaten(st: &mut WorldState, site: SiteId, food: &Stuff) {
    if food.is_empty() {
        return;
    }
    st.matter_out.came(Sink::Grown, food);
    let yard = st.yard(site);
    st.gone(Sink::Eaten, Some(yard), food);
}

/// What is offered of a ware.
struct Offer {
    spec: SpecKey,
    /// Its part in what people buy when they have the money.
    weight: f64,
    kcal: f64,
    grams: f64,
}

/// What a purse buys to get so much energy: the mix of the offer, and when the cash does not do for that the cheapest
/// energy first.
fn basket(
    mut offers: Vec<Offer>,
    kcal: f64,
    prices: SitePrices,
    cash: i64,
) -> Vec<(SpecKey, u32, Money)> {
    offers.retain(|o| {
        o.kcal > 0.0 && o.grams >= 1.0 && o.weight > 0.0 && food_price(&o.spec, 1, prices).is_ok()
    });
    let weights: f64 = offers.iter().map(|o| o.weight).sum();
    let grams = |o: &Offer, kcal: f64| {
        let all = o.grams.floor();
        grams_u32((kcal / o.kcal * o.grams).ceil().clamp(0.0, all))
    };
    let price = |spec: &SpecKey, g: u32| food_price(spec, g, prices).unwrap_or(Money(i64::MAX));
    let mixed: Vec<(SpecKey, u32, Money)> = offers
        .iter()
        .map(|o| (o, grams(o, kcal * o.weight / weights)))
        .filter(|(_, g)| *g > 0)
        .map(|(o, g)| (o.spec.clone(), g, price(&o.spec, g)))
        .collect();
    let cost = mixed.iter().fold(0i64, |sum, m| sum.saturating_add(m.2 .0));
    if cost <= cash {
        return mixed;
    }
    let per_kcal = |o: &Offer| price(&o.spec, 1000).0 as f64 / 1000.0 * o.grams / o.kcal;
    offers.sort_by(|a, b| {
        per_kcal(a)
            .total_cmp(&per_kcal(b))
            .then_with(|| a.spec.cmp(&b.spec))
    });
    let (mut left, mut cash) = (kcal, cash);
    let mut out = Vec::new();
    for o in &offers {
        if left < 1.0 || cash <= 0 {
            break;
        }
        let mut g = grams(o, left);
        // The price grows with the weight, so this ends after a few steps.
        while g > 0 && price(&o.spec, g).0 > cash {
            g = grams_u32((f64::from(g) * cash as f64 / price(&o.spec, g).0 as f64).floor())
                .min(g - 1);
        }
        if g > 0 {
            let p = price(&o.spec, g);
            left -= f64::from(g) / o.grams * o.kcal;
            cash -= p.0;
            out.push((o.spec.clone(), g, p));
        }
    }
    out
}

/// One batch out of the purse of a household. False = refused, nothing moved.
fn pay(
    st: &mut WorldState,
    or: &WorldOracles,
    payer: PersonId,
    fx: Vec<Effect>,
    at: Instant,
    out: &mut Vec<SimEvent>,
) -> bool {
    let fx = pay_from_purse(st, payer, fx);
    match apply_effects(st, or, &fx, None, at) {
        Ok(ev) => {
            out.extend(ev);
            true
        }
        Err(e) => {
            out.extend(st.gap("sim.larder.purchase", format!("{payer:?}:{e}")));
            false
        }
    }
}

/// \[NEW\] How the food of a settlement goes round.
pub(crate) struct Shares {
    /// For how many days what is offered feeds everybody whose own larder holds no more than that.
    pub(crate) days: f64,
    /// For how many days each household has food: of its own, and what it may buy.
    of: BTreeMap<PersonId, f64>,
    /// At the prices of this instant they buy: a day is paid at those it began with.
    priced: Instant,
}

/// \[NEW\] So many kcal offered at a site go round so that the emptiest larders are filled first, all to the same number of
/// days: who holds more than that by himself keeps it and buys nothing. Worked out once for a day, before the first sits
/// down: worked out anew for each, it would give the last a third of what the first got.
pub(crate) fn shares(st: &WorldState, site: SiteId, offered: f64, priced: Instant) -> Shares {
    let held = |id: &PersonId| {
        st.people
            .get(*id)
            .map_or(0.0, |p| p.econ.larder.kcal(false))
    };
    let mut rows: Vec<(PersonId, f64, f64)> = needs(st, site)
        .into_iter()
        .filter(|(_, need)| *need > 0.0)
        .map(|(id, need)| (id, need, held(&id) / need))
        .collect();
    rows.sort_by(|a, b| a.2.total_cmp(&b.2).then(a.0.cmp(&b.0)));
    let (mut days, mut need, mut food) = (f64::INFINITY, 0.0, offered.max(0.0));
    for (_, n, own) in &rows {
        if *own >= days {
            break;
        }
        need += n;
        food += n * own;
        days = food / need;
    }
    Shares {
        days,
        of: rows
            .into_iter()
            .map(|(id, _, own)| (id, own.max(days)))
            .collect(),
        priced,
    }
}

impl Shares {
    /// The most `eater` has from the table of `payer` in a day, kcal: while the settlement has less than everybody lays in,
    /// each mouth of a household gets the same part of its need.
    pub(crate) fn plate(&self, st: &WorldState, payer: PersonId, eater: PersonId) -> f64 {
        let Some(p) = st.people.get(eater).filter(|_| self.scarce()) else {
            return f64::INFINITY;
        };
        let days = self
            .of
            .get(&holder(st, payer))
            .copied()
            .unwrap_or(self.days);
        let day_min = st.sites.get(p.core.site).map_or(0, |s| s.day_min());
        table_need(st, eater, p, day_min) * days
    }

    /// Less than every household lays in when it goes shopping.
    fn scarce(&self) -> bool {
        self.days < market().shop_days * (1.0 - LAID_IN)
    }

    /// What the household of `payer` buys to have `lack` on the table, kcal: it lays in shop_days besides, in a scarce time
    /// only what is left when all have eaten for the day.
    fn shopping(&self, st: &WorldState, payer: PersonId, lack: f64) -> f64 {
        let h = holder(st, payer);
        let keep = if self.scarce() {
            (self.days - 1.0).max(0.0)
        } else {
            market().shop_days
        };
        let mine = st.people.get(h).map_or(0.0, |p| p.econ.larder.kcal(false));
        (need_of(st, h) * keep - mine).max(lack)
    }
}

/// \[NEW\] The good food on the stall of a site, kcal.
pub(crate) fn on_stall(st: &WorldState, site: SiteId) -> f64 {
    larder_at(st, FoodAt::Market(site))
        .into_iter()
        .flat_map(|l| l.0.iter())
        .filter(|l| good(l))
        .map(|l| l.lump.kcal())
        .sum()
}

/// The household of payer buys so many kcal at a stall at `at`, at the prices of `priced`, as far as that and its means go
/// (`prices::Counter`). What it bought, kcal.
pub(crate) fn shop_for(
    st: &mut WorldState,
    or: &WorldOracles,
    payer: PersonId,
    shop: SiteId,
    kcal: f64,
    (at, priced): (Instant, Instant),
    out: &mut Vec<SimEvent>,
) -> f64 {
    let stall = FoodAt::Market(shop);
    age_one(st, or, stall, at, false, out);
    let Some(counter) = crate::prices::Counter::of(st, or, shop, payer, priced) else {
        return 0.0;
    };
    let mut offers: BTreeMap<SpecKey, (f64, f64)> = BTreeMap::new();
    for lot in larder_at(st, stall).into_iter().flat_map(|l| l.0.iter()) {
        if good(lot) {
            let o = offers.entry(lot.spec.clone()).or_default();
            o.0 += lot.lump.kcal();
            o.1 += lot.lump.kg() * G_PER_KG;
        }
    }
    let per_gram: BTreeMap<SpecKey, f64> = offers
        .iter()
        .filter(|(_, o)| o.1 > 0.0)
        .map(|(spec, o)| (spec.clone(), o.0 / o.1))
        .collect();
    let offers = offers
        .into_iter()
        .map(|(spec, (kcal, grams))| Offer {
            spec,
            weight: kcal,
            kcal,
            grams,
        })
        .collect();
    let bought = basket(offers, kcal, counter.prices, counter.means());
    if bought.is_empty() {
        return 0.0;
    }
    let amounts: Vec<Money> = bought.iter().map(|b| b.2).collect();
    let (mut fx, worked) = counter.pay(st, payer, &amounts);
    let mut got = 0.0;
    for (spec, grams, _) in bought {
        got += f64::from(grams) * per_gram.get(&spec).copied().unwrap_or(0.0);
        fx.push(Effect::Food {
            from: stall,
            to: FoodAt::Of(Party::Person(payer)),
            spec,
            grams,
        });
    }
    if !pay(st, or, payer, fx, at, out) {
        return 0.0;
    }
    crate::prices::settle(st, &worked);
    got
}

/// \[NEW\] So many kcal for `eater` from the household of `helper`: out of its larder what is there beyond its own shop_days,
/// and the rest it buys for him. Nobody gives away what his own table needs.
pub(crate) fn treat(
    st: &mut WorldState,
    or: &WorldOracles,
    (helper, eater): (PersonId, PersonId),
    kcal: f64,
    (shop, shares): (SiteId, &Shares),
    at: Instant,
    out: &mut Vec<SimEvent>,
) -> Served {
    let h = holder(st, helper);
    let held = st.people.get(h).map_or(0.0, |p| p.econ.larder.kcal(false));
    let spare = (held - need_of(st, h) * market().shop_days).clamp(0.0, kcal);
    let mut give = spare;
    if kcal - spare >= 1.0 {
        give += shop_for(st, or, helper, shop, kcal - spare, (at, shares.priced), out);
    }
    let own = of(helper);
    let (served, ev) = serve(st, or, helper, eater, give.min(kcal), (own, shares), at);
    out.extend(ev);
    served
}

// ---------------------------------------------------------------------------------------------- the table

/// So many kcal for eater out of the larder of payer and his household: ready food first, then cooked, then bought and
/// cooked, then raw; what is rotten only when nothing else is there, else it is thrown away. shop is the stall he buys
/// at; Out(Grown) feeds him straight out of the stores of the country, without money. What he eats is booked, and it may
/// make him ill; the caller gives his body the energy and the water.
pub(crate) fn serve(
    st: &mut WorldState,
    or: &WorldOracles,
    payer: PersonId,
    eater: PersonId,
    kcal: f64,
    (shop, shares): (FoodAt, &Shares),
    at: Instant,
) -> (Served, Vec<SimEvent>) {
    let mut out = Vec::new();
    let mut plate: Vec<Lot> = Vec::new();
    if !(kcal >= 1.0) {
        return (Served::default(), out);
    }
    let lack = |plate: &[Lot]| kcal - kcal_of(plate);
    if shop == FoodAt::Out(Sink::Grown) {
        let spec = &market().cookshop;
        if let Some(g) = grams_for(spec, kcal) {
            plate.extend(grown(st, spec, f64::from(g) / G_PER_KG, at));
        }
    } else {
        let me = of(payer);
        let pools = reach(st, me);
        out.extend(age(st, or, me, at, false));
        // A kind that never cooked eats what grows as it grows.
        let raw = crate::action::never_cooked(st, or, eater);
        let fine = |l: &Lot| (raw || served_cold(l)) && good(l);
        let mut cooks = !raw;
        for bought in [false, true] {
            if bought {
                let FoodAt::Market(site) = shop else { break };
                let lacks = lack(&plate);
                if lacks < 1.0 {
                    break;
                }
                let kcal = shares.shopping(st, payer, lacks);
                if !(shop_for(st, or, payer, site, kcal, (at, shares.priced), &mut out) > 0.0) {
                    break;
                }
            }
            plate.extend(draw_all(st, &pools, &fine, &fine, lack(&plate), By::Kcal));
            for _ in 0..TRIES {
                if !cooks || lack(&plate) < 1.0 {
                    break;
                }
                match cook_meal(st, or, &pools, lack(&plate), payer, at) {
                    Ok(true) => {}
                    Ok(false) => break,
                    Err(e) => {
                        cooks = false;
                        out.extend(st.gap("sim.larder.cook", e));
                    }
                }
                plate.extend(draw_all(st, &pools, &fine, &fine, lack(&plate), By::Kcal));
            }
        }
        if lack(&plate) >= 1.0 {
            plate.extend(draw_all(st, &pools, &good, &ready, lack(&plate), By::Kcal));
        }
        if lack(&plate) >= 1.0 {
            plate.extend(draw_all(
                st,
                &pools,
                &|_| true,
                &ready,
                lack(&plate),
                By::Kcal,
            ));
        } else {
            for pool in &pools {
                throw_bad(st, *pool);
            }
        }
    }
    gone(st, of(eater), &plate, Sink::Eaten);
    let ate = meal_on(&plate);
    if let Some(course) = sickens(st, eater, &plate, at) {
        fall_ill(st, eater, course);
    }
    let served = Served {
        kcal: grams_u32(ate.kcal.round()),
        water_ml: grams_u32(ate.water_ml.round()),
        dry_mg: grams_u32((ate.dry_kg * MG_PER_KG).round()),
        short: ate.kcal + 1.0 < kcal,
    };
    (served, out)
}

/// The board of the country: so many kcal from the stall of a settlement, cooked like the dish of a cookshop, as far as it
/// has them. What was eaten.
pub(crate) fn board(
    st: &mut WorldState,
    or: &WorldOracles,
    shop: SiteId,
    kcal: f64,
    at: Instant,
    out: &mut Vec<SimEvent>,
) -> Meal {
    let stall = FoodAt::Market(shop);
    age_one(st, or, stall, at, false, out);
    let mut plate = draw_all(st, &[stall], &good, &ready, kcal, By::Kcal);
    cook_dish(st, or, stall, &mut plate, at);
    gone(st, stall, &plate, Sink::Eaten);
    meal_on(&plate)
}

/// Cooks what is raw of a dish that comes from a place.
fn cook_dish(st: &mut WorldState, or: &WorldOracles, from: FoodAt, dish: &mut [Lot], at: Instant) {
    let mut cooked = 0.0;
    let air = air_of(st, or, from, at).filter(|_| has_fuel(st, from, kcal_of(dish)));
    if let Some(air) = air {
        for lot in dish.iter_mut().filter(|l| !served_cold(l)) {
            // Where nothing cooks it is eaten as it is.
            if heat(or, lot, &air, None, None, &mut st.matter_out).is_ok() {
                cooked += lot.lump.kcal();
            }
        }
    }
    burn_for(st, from, cooked, at);
}

/// Cooks whole meals of what is raw and good, enough for so many kcal. Ok(false) = nothing raw; Err = it cannot be
/// cooked and lies there as it was. What `cook` took off too early he finds raw when he serves it and puts it back: it is
/// done then, and the wood of both times is burnt.
fn cook_meal(
    st: &mut WorldState,
    or: &WorldOracles,
    pools: &[FoodAt],
    kcal: f64,
    cook: PersonId,
    at: Instant,
) -> Result<bool, String> {
    let meal = we_body::needs::plate_kcal();
    let raw = |l: &Lot| !served_cold(l) && good(l);
    let mut left = (kcal / meal).ceil() * meal;
    if pools.first().is_some_and(|p| !has_fuel(st, *p, left)) {
        return Err("no wood for the fire".to_string());
    }
    let (mut any, mut wrong) = (false, None);
    let mut cooked_kcal = 0.0;
    // How long he leaves it over the fire; he is asked when there is something to cook.
    let mut looked = None;
    for pool in pools {
        if left <= NOTHING {
            break;
        }
        let mut lots = larder_mut(st, *pool)
            .map(|l| draw(l, &raw, &raw, left, By::Kcal))
            .unwrap_or_default();
        if lots.is_empty() {
            continue;
        }
        left -= kcal_of(&lots);
        let share = *looked.get_or_insert_with(|| crate::cook::at_the_table(st, or, cook, at));
        let air = air_of(st, or, *pool, at);
        for lot in &mut lots {
            let cooked = match &air {
                Some(air) if share <= 1.0 => heat(or, lot, air, None, None, &mut st.matter_out),
                Some(air) => recipe(or, &lot.spec, air)
                    .ok_or_else(|| "no way gets it hot through".to_string())
                    .and_then(|r| {
                        let long = Some(r.seconds * share);
                        heat(or, lot, air, Some(&r.way), long, &mut st.matter_out)
                    }),
                None => Err("the air is unknown".to_string()),
            };
            match cooked {
                Ok(_) => {
                    any = true;
                    cooked_kcal += lot.lump.kcal();
                }
                Err(e) => wrong = Some(format!("{}:{e}", lot.spec)),
            }
        }
        lay(st, *pool, lots);
    }
    if let Some(pool) = pools.first() {
        let times = looked.map_or(1.0, |s| if s < 1.0 { s + 1.0 } else { s });
        burn_for(st, *pool, cooked_kcal * times, at);
    }
    match wrong {
        Some(e) if !any => Err(e),
        _ => Ok(any),
    }
}

fn throw_bad(st: &mut WorldState, pool: FoodAt) {
    let bad = larder_mut(st, pool)
        .map(|l| draw(l, &|x| !good(x), &|_| true, f64::INFINITY, By::Kg))
        .unwrap_or_default();
    gone(st, pool, &bad, Sink::Ground);
}

/// Whether what is on the plate makes him ill, and how: one roll per eater and day.
fn sickens(st: &WorldState, eater: PersonId, plate: &[Lot], at: Instant) -> Option<FoodPoisoning> {
    let b = st.people.get(eater)?.body.as_ref()?;
    let germs: f64 = plate
        .iter()
        .map(|l| l.lump.germs_per_kg() * l.lump.kg())
        .sum();
    let risk = makeup::risk_permille(germs);
    let worst = plate.iter().max_by_key(|l| l.lump.rot())?;
    if risk == 0 {
        return None;
    }
    let (day, now) = (st.clock_of(eater).local(at), b.now_min());
    let midnight = now - f64::from(day.minute);
    if b.poisonings.iter().any(|c| c.from_min >= midnight) {
        return None;
    }
    let key = RollKey::new(("larder", eater, day.day));
    let dice = DiceSource::new(st.seed, DiceScope::Daily);
    let rot = worst.lump.rot();
    let c = makeup::poisoning(
        makeup::poison(),
        false,
        rot,
        risk,
        [
            dice.roll(&key.sub(":ill"), 1000),
            u32::from(dice.d100(&key.sub(":sev"))),
            u32::from(dice.d100(&key.sub(":onset"))),
        ],
    )?;
    Some(FoodPoisoning {
        from_min: now,
        onset_min: c.onset_min as f64,
        duration_min: c.duration_min as f64,
        fluid_ml: c.fluid_ml,
        severe: c.severe,
        spoiled: rot >= Rot::Spoiled,
        food: worst.spec.to_string(),
        told: false,
    })
}

/// A bad meal begins its course in a body.
pub(crate) fn fall_ill(st: &mut WorldState, eater: PersonId, course: FoodPoisoning) {
    if let Some(b) = st.people.get_mut(eater).and_then(|p| p.body.as_mut()) {
        b.eat_poison(course);
    }
}

/// \[NEW\] What a meal that Effect::Food would take from from does to its eater. Nothing moves.
pub(crate) fn ill_of(
    st: &WorldState,
    or: &WorldOracles,
    eater: PersonId,
    from: FoodAt,
    spec: &SpecKey,
    grams: u32,
    at: Instant,
) -> Option<FoodPoisoning> {
    let mut plate: Vec<Lot> = Vec::new();
    let mut left = f64::from(grams) / G_PER_KG;
    for pool in reach(st, from) {
        let mut l = larder_at(st, pool)?.clone();
        let some = draw(
            &mut l,
            &|x| x.spec == *spec,
            &|x| x.suits(false),
            left,
            By::Kg,
        );
        left -= some.iter().map(|x| x.lump.kg()).sum::<f64>();
        plate.extend(some);
        if plate.is_empty() && cookshop(from, spec) {
            let kcal = makeup::kcal_per_kg(spec.as_str()) * left;
            plate = draw(&mut l, &good, &ready, kcal, By::Kcal);
            let air = air_of(st, or, pool, at);
            for lot in plate.iter_mut().filter(|x| !served_cold(x)) {
                if let Some(air) = &air {
                    let _ = heat(or, lot, air, None, None, &mut MatterBook::default());
                }
            }
        }
        if left <= NOTHING {
            break;
        }
    }
    sickens(st, eater, &plate, at)
}

// ---------------------------------------------------------------------------------------------- the stall and the start

/// \[NEW\] What lies on a stall beyond so many kcal of a food goes into the barns of the nameless, for its price.
fn back_to_barns(st: &mut WorldState, site: SiteId, spec: &SpecKey, most: f64) {
    let stall = FoodAt::Market(site);
    let ok = |l: &Lot| l.spec == *spec && good(l);
    let held: f64 = larder_at(st, stall)
        .into_iter()
        .flat_map(|l| l.0.iter())
        .filter(|l| ok(l))
        .map(|l| l.lump.kcal())
        .sum();
    if held <= most {
        return;
    }
    let lots = larder_mut(st, stall).map_or_else(Vec::new, |l| {
        draw(l, &ok, &|_| false, held - most, By::Kcal)
    });
    gone(st, stall, &lots, Sink::Grown);
    let kg = lots.iter().map(|l| l.lump.kg()).sum();
    crate::trade::sell_food(st, site, spec, kg);
}

/// The stall of a site on a day: what is rotten goes, and the till buys food in the barns around (`crate::trade`; where
/// nobody keeps their books the country brings it) up to stall_days of the need of those
/// who live here by name, less at a high price of grain; in a scarce time no more than the need of the days gone by, so
/// it is not eaten twice. Once a day.
pub(crate) fn fill(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    day: LocalDay,
    at: Instant,
) -> Vec<SimEvent> {
    let mut out = Vec::new();
    let Some(s) = st.sites.get(site) else {
        return out;
    };
    let new = s.market == Default::default();
    if s.lod == Lod::Statistical || (!new && s.market.filled >= day) {
        return out;
    }
    let begin = s.clock(st.epoch).day_start(day);
    let days = if new {
        market().stall_days
    } else {
        ((day.0 - s.market.filled.0) as f64).min(market().stall_days)
    };
    let stall = FoodAt::Market(site);
    age_one(st, or, stall, at, false, &mut out);
    throw_bad(st, stall);
    let need: f64 = needs(st, site).values().sum();
    crate::trade::live(st, or, site, at);
    // There is so much as on the day that ends here, not as after the midnight that settles it.
    let fed = fed_at(st, or, site, begin, &mut out);
    let full = need * market().stall_days * fed;
    let rooms: Vec<(SpecKey, f64)> = market()
        .sells
        .iter()
        .map(|(spec, ware)| {
            let held: f64 = larder_at(st, stall)
                .into_iter()
                .flat_map(|l| l.0.iter())
                .filter(|l| l.spec == *spec)
                .map(|l| l.lump.kcal())
                .sum();
            (spec.clone(), (full * ware.share - held).max(0.0))
        })
        .collect();
    if crate::trade::known(st, site) {
        for (spec, _) in &rooms {
            back_to_barns(st, site, spec, 2.0 * need * market().stall_days);
        }
    }
    let room: f64 = rooms.iter().map(|r| r.1).sum();
    let share = if fed < 1.0 && room > 0.0 {
        (need * days * fed / room).min(1.0)
    } else {
        1.0
    };
    for (spec, kcal) in rooms {
        let kcal = crate::trade::buy_food(st, site, &spec, kcal * share);
        let kg = kcal / makeup::kcal_per_kg(spec.as_str());
        if kg * G_PER_KG >= GRAM {
            let lot = grown(st, &spec, kg, at);
            lay(st, stall, lot.into_iter().collect());
        }
    }
    if let Some(s) = st.sites.get_mut(site) {
        s.market.filled = day;
    }
    out
}

/// \[NEW\] At the end of a day the households of a site throw away what is rotten, when they have good food for a day
/// besides. Who is driven from outside does it himself.
pub(crate) fn tidy(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    at: Instant,
) -> Vec<SimEvent> {
    let mut out = Vec::new();
    for (head, need) in needs(st, site) {
        let pool = of(head);
        if larder_at(st, pool).is_none_or(Larder::is_empty) || driven(st, pool) {
            continue;
        }
        age_one(st, or, pool, at, false, &mut out);
        let fine: f64 = larder_at(st, pool)
            .into_iter()
            .flat_map(|l| l.0.iter())
            .filter(|l| good(l))
            .map(|l| l.lump.kcal())
            .sum();
        if fine >= need {
            throw_bad(st, pool);
        }
    }
    out
}

/// What a household has in store when the world meets it: shop_days, less what it holds already, by the mix of the
/// market, out of the stores of the country. Who came in since the last call is counted.
pub fn start(st: &mut WorldState, or: &WorldOracles, head: PersonId, at: Instant) {
    let pool = of(head);
    age_one(st, or, pool, at, false, &mut Vec::new());
    // It took part in the last harvest like the others.
    let site = st.people.get(head).map(|h| h.core.site);
    if let Some(site) = site {
        crate::trade::live(st, or, site, at);
    }
    let held = larder_at(st, pool).map_or(0.0, |l| l.kcal(false));
    let want = need_of(st, head) * market().shop_days - held;
    for (spec, ware) in &market().sells {
        let kcal = (want * ware.share).max(0.0);
        let kcal = site.map_or(kcal, |site| crate::trade::take_food(st, site, kcal));
        let kg = kcal / makeup::kcal_per_kg(spec.as_str());
        if kg * G_PER_KG >= GRAM {
            let lot = grown(st, spec, kg, at);
            lay(st, pool, lot.into_iter().collect());
        }
    }
}

/// \[NEW\] What a new house has laid by of the last harvest: its part (1 = that of the mean house) of what the barns of the
/// settlement still hold for so many heads, in grain, no more than it eats in a year. The barns have it no more. Before the
/// place graph stands a roof is told by the relation.
pub fn laid_by(st: &mut WorldState, or: &WorldOracles, head: PersonId, part: f64, at: Instant) {
    let Some(site) = st.people.get(head).map(|h| h.core.site) else {
        return;
    };
    crate::trade::live(st, or, site, at);
    let Some(s) = st.sites.get(site) else { return };
    let day_min = s.day_min();
    let barns = s.around.places.first();
    let a_head = barns.map_or(0.0, |p| p.barn / p.people.max(1.0));
    let under = |id: PersonId, p: &Person| {
        let c = &p.core;
        let roof = |r| crate::homes::lives_with_head(r, c.lives_in);
        c.alive
            && c.site == site
            && (id == head || c.head == Some(head) && c.relation.is_some_and(roof))
    };
    let house = st.people.iter().filter(|(id, p)| under(*id, p));
    let (n, need) = house.fold((0.0, 0.0), |(n, all), (id, p)| {
        (n + 1.0, all + table_need(st, id, p, day_min))
    });
    let year = MINUTES_PER_YEAR as f64 / f64::from(day_min.max(1));
    // What lies till the next harvest is the food with the least water: the wet rots in days.
    let wet = |s: &SpecKey| makeup::water_share(s.as_str());
    let Some(spec) = market()
        .sells
        .keys()
        .min_by(|a, b| wet(a).total_cmp(&wet(b)))
    else {
        return;
    };
    let kcal = (a_head * n * part.max(0.0)).min(need * year);
    let kg = crate::trade::take_food(st, site, kcal) / makeup::kcal_per_kg(spec.as_str());
    if kg * G_PER_KG >= GRAM {
        let lot = grown(st, spec, kg, at);
        lay(st, of(head), lot.into_iter().collect());
    }
}

/// Whom somebody asks who has nothing to eat: the households of his settlement that hold more than their own shop_days
/// in food or in means to buy it, kin first, then by closeness, then by id. They keep the larders; he does not ask his own.
pub(crate) fn helpers(
    st: &WorldState,
    or: &WorldOracles,
    site: SiteId,
    hungry: PersonId,
) -> Vec<PersonId> {
    let mine = holder(st, hungry);
    let days = market().shop_days;
    let now = st.moment();
    let day_min = st.sites.get(site).map_or(or.bare.day_min, |s| s.day_min());
    let rich = |id: PersonId, need: f64| {
        let Some(p) = st.people.get(id) else {
            return false;
        };
        let own = need * days;
        if p.econ.larder.kcal(false) > own {
            return true;
        }
        let Some(counter) = crate::prices::Counter::of(st, or, site, id, now) else {
            return false;
        };
        let price = main_ware()
            .and_then(|spec| Some((spec, grams_for(spec, own)?)))
            .and_then(|(spec, g)| food_price(spec, g, counter.prices).ok());
        price.is_some_and(|m| counter.means() > m.0)
    };
    let mut found: Vec<(bool, i32, PersonId)> = needs(st, site)
        .into_iter()
        .filter(|(id, need)| *id != mine && *need > 0.0 && rich(*id, *need))
        .filter(|(id, _)| {
            st.people
                .get(*id)
                .is_some_and(|p| p.core.alive && p.is_at(site))
        })
        .map(|(id, _)| {
            let bases = crate::kin::pair_bases(st, id, hungry);
            let close = st.ties.value(
                id,
                hungry,
                TieAxis::Close,
                now.minute().0,
                &bases,
                day_min,
                &or.mind.ties,
            );
            (bases.is_empty(), -i32::from(close), id)
        })
        .collect();
    found.sort();
    found.truncate(ASKED);
    found.into_iter().map(|(_, _, id)| id).collect()
}
