//! \[NEW\] The food of households and of the stall of a settlement as matter: lots that move, age, are cooked, eaten,
//! burnt and thrown away. Nothing here makes food: it comes out of the fields and stores of the country (Sink::Grown)
//! and leaves for a stomach, the ground, the air or the water, and the book of matter (WorldState::matter_out) has
//! every grain. What becomes of a lot is told by the laws of matter behind oracles::MatterOracle, never here.
//!
//! The larder of a household is that of who keeps its purse (household::purse_head), as the cash is.
use crate::daily::OFFSCREEN_PAL;
use crate::effects::apply_effects;
use crate::events::SimEvent;
use crate::household::{pay_from_purse, pooled_econ, purse_head};
use crate::oracles::{Fate, MatterOracle, RoomAir, WorldOracles};
use crate::state::{ControlKind, Person, WorldState};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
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
use we_core::id::{ActorId, ItemId, PersonId, SiteId};
use we_core::math;
use we_core::sched::Lod;
use we_core::time::{Instant, LocalDay, Span, STD_DAY_MINUTES};
use we_core::units::Money;
use we_mind::person::money::{food_price, grams_for, main_ware, SitePrices, FOOD_GRAIN_SHARE};
use we_mind::person::ties::TieAxis;

/// Marks of a lump.
const COOKED: &str = "cooked";
const UNDER: &str = "under";
/// So hot inside, K, food is cooked through \[unverified\].
const DONE_K: f64 = 353.15;
/// What is asked for may be missing by so much: weights are told in whole grams.
const GRAM: f64 = 1.0;
/// kg or kcal that are nothing.
const NOTHING: f64 = 1e-9;
/// A lot that lay long is worked out by the air of so many moments at most.
const CELLS: i64 = 32;
/// So many households are asked for food \[unverified\].
const ASKED: usize = 4;
/// Batches cooked for one eater in a row, and rounds of shopping for what was thrown away.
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
    /// He wanted more and there was no more.
    pub short: bool,
}

// ---------------------------------------------------------------------------------------------- where food lies

fn of(who: PersonId) -> FoodAt {
    FoodAt::Of(Party::Person(who))
}

/// Whose larder feeds him: that of the head who keeps his purse, else his own.
fn holder(st: &WorldState, who: PersonId) -> PersonId {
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
        gone(&mut st.matter_out, &lots, Sink::Ground);
        return;
    }
    if let Some(l) = larder_mut(st, pool) {
        for lot in lots {
            l.put(lot);
        }
    }
}

fn gone(book: &mut MatterBook, lots: &[Lot], to: Sink) {
    for lot in lots {
        book.out(to, &lot.lump.stuff);
    }
}

// ---------------------------------------------------------------------------------------------- lots

fn ready(lot: &Lot) -> bool {
    makeup::of(lot.spec.as_str()).is_some_and(|m| m.ready) || lot.lump.has(COOKED)
}

/// Not so rotten that people throw it away.
fn good(lot: &Lot) -> bool {
    lot.lump.rot() < market().throw_at
}

fn kcal_of(lots: &[Lot]) -> f64 {
    lots.iter().map(|l| l.lump.kcal()).sum()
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
    for lot in lots.iter_mut().filter(|l| l.lump.aged_to < at) {
        let from = lot.lump.aged_to;
        if let Some(laws) = &or.matter {
            let air = airs
                .entry(from)
                .or_insert_with(|| cells(st, or, site, from, at));
            match air {
                None => wrong.push(("sim.larder.no_air", format!("{site:?}"))),
                Some(air) if exactly => match laws.keep_exactly(lot, air) {
                    Ok(fate) => settle(lot, fate, Sink::Air, &mut st.matter_out),
                    Err(e) => wrong.push(("sim.larder.keep", format!("{}:{e}", lot.spec))),
                },
                Some(air) => {
                    for (air, long) in air.iter() {
                        match laws.keep(lot, air, *long) {
                            Ok(fate) => settle(lot, fate, Sink::Air, &mut st.matter_out),
                            Err(e) => {
                                wrong.push(("sim.larder.keep", format!("{}:{e}", lot.spec)));
                                break;
                            }
                        }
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

/// The air of a site from one instant to another: a cell for each local day, taken at its middle. None = unknown.
fn cells(
    st: &WorldState,
    or: &WorldOracles,
    site: SiteId,
    from: Instant,
    to: Instant,
) -> Option<Vec<(RoomAir, Span)>> {
    let day = Span::minutes(i64::from(st.sites.get(site)?.day_min().max(1))).as_ms();
    let all = to.since(from).as_ms();
    let n = ((all + day - 1) / day).clamp(1, CELLS);
    let edge = |k: i64| (i128::from(all) * i128::from(k) / i128::from(n)) as i64;
    (0..n)
        .map(|k| (edge(k), edge(k + 1)))
        .filter(|(a, b)| a < b)
        .map(|(a, b)| {
            let middle = from.saturating_add(Span::ms(a + (b - a) / 2));
            let air = crate::sky::room_air(st, or, site, middle)?;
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
    let helping = market().meal_kcal * kg / kcal;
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

struct Recipes {
    laws: Arc<dyn MatterOracle>,
    by_air: BTreeMap<AirKey, Option<Recipe>>,
}

/// The recipes worked out so far, of one set of laws. Each is a function of its key alone, so neither order nor the cut
/// of a skip changes a number; it is no state and is not saved.
static RECIPES: Mutex<Option<Recipes>> = Mutex::new(None);

/// How a spec is cooked in about this air. None = no way gets it hot through, or no laws.
fn recipe(or: &WorldOracles, spec: &SpecKey, air: &RoomAir) -> Option<Recipe> {
    let laws = or.matter.as_ref()?;
    let step = |x: f64, by: f64| math::round_half_even(x / by) as i64;
    let p = air.place;
    let o2 = if p.pressure_bar > 0.0 {
        p.o2_bar / p.pressure_bar
    } else {
        0.0
    };
    let key: AirKey = (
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
    );
    {
        let mut table = RECIPES.lock().unwrap_or_else(|e| e.into_inner());
        match table.as_ref() {
            Some(t) if Arc::ptr_eq(&t.laws, laws) => {
                if let Some(known) = t.by_air.get(&key) {
                    return known.clone();
                }
            }
            _ => {
                *table = Some(Recipes {
                    laws: laws.clone(),
                    by_air: BTreeMap::new(),
                })
            }
        }
    }
    let [k, bar, kpa, o2, g, r, cp] = key.1.map(|n| n as f64);
    let mut there = p;
    there.pressure_bar = bar * STEP_BAR;
    there.o2_bar = there.pressure_bar * o2 * 0.01;
    there.gravity_ms2 = g * 0.1;
    there.r_dry = r;
    there.cp_j_kg_k = cp;
    let air = RoomAir {
        kelvin: k * STEP_K,
        vapour_kpa: kpa * STEP_KPA,
        wind: air.wind,
        place: there,
        life: air.life,
    };
    let worked = work_out(laws.as_ref(), spec, &air);
    let mut table = RECIPES.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(t) = table.as_mut().filter(|t| Arc::ptr_eq(&t.laws, laws)) {
        t.by_air.insert(key, worked.clone());
    }
    worked
}

fn work_out(laws: &dyn MatterOracle, spec: &SpecKey, air: &RoomAir) -> Option<Recipe> {
    let kg = makeup::of(spec.as_str())?.unit_kg.unwrap_or(1.0);
    let mut lot = fresh(spec, kg, Instant::at_minute(0))?;
    lot.lump.kelvin = Some(air.kelvin);
    dish(&mut lot);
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
    at: Instant,
) -> Option<(String, f64)> {
    let air = crate::sky::room_air(st, or, st.people.get(who)?.core.site, at)?;
    recipe(or, spec, &air).map(|r| (r.way, r.seconds))
}

/// Cooks one lot: exactly in the way named, else by the table. `long`: so many seconds in the way named, whatever comes of
/// it; None = until it is hot through.
fn heat(
    or: &WorldOracles,
    lot: &mut Lot,
    air: &RoomAir,
    way: Option<&str>,
    long: Option<f64>,
    book: &mut MatterBook,
) -> Result<f64, String> {
    let laws = or.matter.as_ref().ok_or("no laws of matter")?;
    // Never told: it comes out of the room, not out of the fire.
    lot.lump.kelvin = lot.lump.kelvin.or(Some(air.kelvin));
    let Some(way) = way else {
        let r = recipe(or, &lot.spec, air).ok_or("no way gets it hot through")?;
        dish(lot);
        r.cook(lot, book);
        return Ok(r.seconds);
    };
    if !makeup::data().media.contains_key(way) {
        return Err(format!("{way}: no such way"));
    }
    let before = (lot.pieces, lot.lump.shape);
    dish(lot);
    let worked = long
        .or_else(|| laws.seconds_to(lot, way, air, DONE_K))
        .filter(|s| s.is_finite() && *s >= 0.0)
        .ok_or_else(|| format!("{way}: it does not get hot through"))
        .and_then(|s| laws.heat(lot, way, air, s).map(|fate| (s, fate)));
    match worked {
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
    }
}

/// Cooks so much food of a larder until it is hot through, and gives the seconds of the longest lot. way names a medium
/// and is worked out by the kernel, for people nobody drives by the table when that has the same way; None = the first that does it, by the table. Err: nothing changed for the lots that
/// could not be cooked.
pub fn cook_lot(
    st: &mut WorldState,
    or: &WorldOracles,
    by: Party,
    spec: &SpecKey,
    kg: f64,
    way: Option<&str>,
    at: Instant,
) -> Result<f64, String> {
    cook_for(st, or, by, spec, kg, way, None, at)
}

/// So near to the time of the table, s, the cook takes it off when it is done: that time is told in whole seconds.
const ON_TIME_S: f64 = 1.0;

/// \[NEW\] `cook_lot` by a cook who leaves the food over the fire for so many seconds: too short and it stays raw inside,
/// too long and it dries and chars, by the laws of matter alone. None = until it is hot through.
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
    let Some(home) = pools.first().and_then(|p| site_of(st, *p)) else {
        return Err("no larder".to_string());
    };
    let exactly = driven(st, from);
    // What it met is in the log of gaps already.
    let _ = age(st, or, from, at, exactly);
    let air = crate::sky::room_air(st, or, home, at).ok_or("the air is unknown")?;
    let usual = recipe(or, spec, &air);
    let of_table = |w: &str| usual.as_ref().is_some_and(|r| r.way == w);
    let long = seconds.filter(|s| {
        let on_time = |r: &Recipe| (s - r.seconds).abs() <= ON_TIME_S;
        !(way.is_none_or(of_table) && usual.as_ref().is_some_and(on_time))
    });
    // Far from the character the table tells it, when it is cooked in the way and the time of the table.
    let way = if long.is_some() {
        way.or(usual.as_ref().map(|r| r.way.as_str()))
    } else {
        way.filter(|w| exactly || !of_table(*w))
    };
    let mut longest: Option<f64> = None;
    let mut wrong = None;
    let mut left = kg;
    for pool in pools {
        if left <= NOTHING {
            break;
        }
        let raw = |l: &Lot| l.spec == *spec && !ready(l);
        let mut lots = larder_mut(st, pool)
            .map(|l| draw(l, &raw, &|x| x.suits(true), left, By::Kg))
            .unwrap_or_default();
        for lot in &mut lots {
            left -= lot.lump.kg();
            match heat(or, lot, &air, way, long, &mut st.matter_out) {
                Ok(s) => longest = Some(longest.map_or(s, |l: f64| l.max(s))),
                Err(e) => wrong = Some(e),
            }
        }
        lay(st, pool, lots);
    }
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
        (None, FoodAt::Out(sink)) => gone(&mut st.matter_out, &lots, *sink),
        (None, _) => return Err(FoodNo::NotThere),
    }
    Ok(())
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
    let _ = age(st, or, from, at, true);
    let there: f64 = pools
        .iter()
        .filter_map(|p| larder_at(st, *p))
        .map(|l| f64::from(l.grams(spec)))
        .sum();
    if there <= 0.0 || there + GRAM < kg * G_PER_KG {
        return Err(FoodNo::NotEnough {
            have_g: grams_u32(there),
        });
    }
    let place = st
        .whereabouts
        .place_of(me)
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
    gone(&mut st.matter_out, &lots, to);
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
fn need_day(p: &Person, day_min: u32) -> f64 {
    p.body.as_ref().map_or(0.0, |b| {
        (b.needs.reserves.bmr() * OFFSCREEN_PAL + b.extra_kcal_day) * f64::from(day_min)
            / STD_DAY_MINUTES as f64
    })
}

/// The need of each household of a site for a local day, by who keeps its larder.
fn needs(st: &WorldState, site: SiteId) -> BTreeMap<PersonId, f64> {
    let day_min = st.sites.get(site).map_or(0, |s| s.day_min());
    let mut out: BTreeMap<PersonId, f64> = BTreeMap::new();
    for (id, p) in st.people.iter() {
        if p.core.alive && p.is_at(site) {
            *out.entry(holder(st, id)).or_default() += need_day(p, day_min);
        }
    }
    out
}

/// The need of one household for a local day.
fn need_of(st: &WorldState, head: PersonId) -> f64 {
    let Some(h) = st.people.get(head) else {
        return 0.0;
    };
    let day_min = st.sites.get(h.core.site).map_or(0, |s| s.day_min());
    st.people
        .iter()
        .filter(|(id, p)| {
            p.core.alive
                && (*id == head || p.core.head == Some(head) && purse_head(st, *id) == Some(head))
        })
        .map(|(_, p)| need_day(p, day_min))
        .sum()
}

/// Share of the usual food people get at a price of grain: at that price they buy so much less grain because there is so
/// much less. Only the part of the food that follows grain gets less, the same part by which its price follows that of
/// grain (`SitePrices::food_factor`): one harvest is not told in two ways.
fn fed(st: &mut WorldState, or: &WorldOracles, grain: f64, out: &mut Vec<SimEvent>) -> f64 {
    let e = match we_hazards::local::HazardParams::from_config(&or.cfg.hazards) {
        Ok(p) => p.grain_elasticity,
        Err(e) => {
            out.extend(st.gap("sim.larder.elasticity", e));
            return 1.0;
        }
    };
    if grain > 0.0 {
        let of_grain = math::powf(grain, e).clamp(0.0, 1.0);
        1.0 - FOOD_GRAIN_SHARE * (1.0 - of_grain)
    } else {
        1.0
    }
}

/// \[NEW\] Share of the usual food the people of a site get at an instant, at every level of detail.
pub(crate) fn fed_at(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    at: Instant,
    out: &mut Vec<SimEvent>,
) -> f64 {
    let grain = crate::prices::grain_price(st, or, site, at).unwrap_or(1.0);
    fed(st, or, grain, out)
}

/// \[NEW\] So many kcal out of the fields and stores of the country into the mouths of those no household feeds, booked.
pub(crate) fn off_fields(st: &mut WorldState, kcal: f64, at: Instant) {
    let spec = &market().cookshop;
    let per_kg = makeup::kcal_per_kg(spec.as_str());
    if kcal > 0.0 && per_kg > 0.0 {
        if let Some(lot) = grown(st, spec, kcal / per_kg, at) {
            gone(&mut st.matter_out, &[lot], Sink::Eaten);
        }
    }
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

fn cash_of(st: &WorldState, payer: PersonId) -> i64 {
    pooled_econ(st, payer).map_or(0, |e| e.wallet.cash.0.max(0))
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

/// The household of payer buys for shop_days, at least what lacks on the table now. When the stall and all larders of
/// the settlement hold less than that for everybody, nobody fills his larder beyond the common share. Whether anything
/// was bought.
fn shop_for(
    st: &mut WorldState,
    or: &WorldOracles,
    payer: PersonId,
    shop: SiteId,
    lack: f64,
    at: Instant,
    out: &mut Vec<SimEvent>,
) -> bool {
    let stall = FoodAt::Market(shop);
    age_one(st, or, stall, at, false, out);
    let Some(prices) = crate::prices::site_prices(st, or, shop, at) else {
        return false;
    };
    let mut offers: BTreeMap<SpecKey, (f64, f64)> = BTreeMap::new();
    for lot in larder_at(st, stall).into_iter().flat_map(|l| l.0.iter()) {
        if good(lot) {
            let o = offers.entry(lot.spec.clone()).or_default();
            o.0 += lot.lump.kcal();
            o.1 += lot.lump.kg() * G_PER_KG;
        }
    }
    let offered: f64 = offers.values().map(|o| o.0).sum();
    if !(offered > 0.0) {
        return false;
    }
    let h = holder(st, payer);
    let needs = needs(st, shop);
    let all: f64 = needs.values().sum();
    let held: f64 = needs
        .keys()
        .filter_map(|id| st.people.get(*id))
        .map(|p| p.econ.larder.kcal(false))
        .sum();
    let days = if all > 0.0 {
        (offered + held) / all
    } else {
        f64::INFINITY
    };
    let plenty = market().shop_days;
    let goal = need_of(st, h) * plenty.min(days);
    let mine = st.people.get(h).map_or(0.0, |p| p.econ.larder.kcal(false));
    let now = if days >= 1.0 { lack } else { lack.min(goal) };
    let offers = offers
        .into_iter()
        .map(|(spec, (kcal, grams))| Offer {
            spec,
            weight: kcal,
            kcal,
            grams,
        })
        .collect();
    let bought = basket(offers, (goal - mine).max(now), prices, cash_of(st, payer));
    if bought.is_empty() {
        return false;
    }
    let me = Party::Person(payer);
    let mut fx = Vec::new();
    for (spec, grams, amount) in bought {
        fx.push(Effect::Money {
            from: me,
            to: Party::World,
            amount,
        });
        fx.push(Effect::Food {
            from: stall,
            to: FoodAt::Of(me),
            spec,
            grams,
        });
    }
    pay(st, or, payer, fx, at, out)
}

// ---------------------------------------------------------------------------------------------- the table

/// So many kcal for eater out of the larder of payer and his household: ready food first, then cooked, then bought and
/// cooked, then raw; what is rotten only when nothing else is there, else it is thrown away. shop is the stall he buys
/// at; Out(Grown) feeds him straight out of the stores of the country, without money. What he eats is booked, and it may
/// make him ill; the caller gives his body the energy and the water.
pub fn serve(
    st: &mut WorldState,
    or: &WorldOracles,
    payer: PersonId,
    eater: PersonId,
    kcal: f64,
    shop: FoodAt,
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
        let fine = |l: &Lot| ready(l) && good(l);
        let mut cooks = true;
        for bought in [false, true] {
            if bought {
                let FoodAt::Market(site) = shop else { break };
                let lacks = lack(&plate);
                if lacks < 1.0 || !shop_for(st, or, payer, site, lacks, at, &mut out) {
                    break;
                }
            }
            plate.extend(draw_all(st, &pools, &fine, &fine, lack(&plate), By::Kcal));
            for _ in 0..TRIES {
                if !cooks || lack(&plate) < 1.0 {
                    break;
                }
                match cook_meal(st, or, &pools, lack(&plate), at) {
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
    gone(&mut st.matter_out, &plate, Sink::Eaten);
    let got = kcal_of(&plate);
    let water: f64 = plate.iter().map(|l| l.lump.water_kg()).sum();
    if let Some(course) = sickens(st, eater, &plate, at) {
        fall_ill(st, eater, course);
    }
    let served = Served {
        kcal: grams_u32(got.round()),
        water_ml: grams_u32((water * ML_PER_KG).round()),
        short: got + 1.0 < kcal,
    };
    (served, out)
}

/// The board of the country: so many kcal from the stall of a settlement, cooked like the dish of a cookshop, as far as it
/// has them. The energy and the water, ml, that were eaten.
pub(crate) fn board(
    st: &mut WorldState,
    or: &WorldOracles,
    shop: SiteId,
    kcal: f64,
    at: Instant,
    out: &mut Vec<SimEvent>,
) -> (f64, f64) {
    let stall = FoodAt::Market(shop);
    age_one(st, or, stall, at, false, out);
    let mut plate = draw_all(st, &[stall], &good, &ready, kcal, By::Kcal);
    cook_dish(st, or, stall, &mut plate, at);
    gone(&mut st.matter_out, &plate, Sink::Eaten);
    let water: f64 = plate.iter().map(|l| l.lump.water_kg()).sum();
    (kcal_of(&plate), water * ML_PER_KG)
}

/// Cooks what is raw of a dish that comes from a place.
fn cook_dish(st: &mut WorldState, or: &WorldOracles, from: FoodAt, dish: &mut [Lot], at: Instant) {
    let air = site_of(st, from).and_then(|s| crate::sky::room_air(st, or, s, at));
    if let Some(air) = air {
        for lot in dish.iter_mut().filter(|l| !ready(l)) {
            // Where nothing cooks it is eaten as it is.
            let _ = heat(or, lot, &air, None, None, &mut st.matter_out);
        }
    }
}

/// Cooks whole meals of what is raw and good, enough for so many kcal. Ok(false) = nothing raw; Err = it cannot be
/// cooked and lies there as it was.
fn cook_meal(
    st: &mut WorldState,
    or: &WorldOracles,
    pools: &[FoodAt],
    kcal: f64,
    at: Instant,
) -> Result<bool, String> {
    let meal = market().meal_kcal;
    let raw = |l: &Lot| !ready(l) && good(l);
    let mut left = (kcal / meal).ceil() * meal;
    let (mut any, mut wrong) = (false, None);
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
        let air = site_of(st, *pool).and_then(|s| crate::sky::room_air(st, or, s, at));
        for lot in &mut lots {
            let cooked = match &air {
                Some(air) => heat(or, lot, air, None, None, &mut st.matter_out),
                None => Err("the air is unknown".to_string()),
            };
            match cooked {
                Ok(_) => any = true,
                Err(e) => wrong = Some(format!("{}:{e}", lot.spec)),
            }
        }
        lay(st, *pool, lots);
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
    gone(&mut st.matter_out, &bad, Sink::Ground);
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
            let air = crate::sky::room_air(st, or, site_of(st, pool)?, at);
            for lot in plate.iter_mut().filter(|x| !ready(x)) {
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

/// The stall of a site on a day: what is rotten goes, and the country brings food up to stall_days of the need of those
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
    let days = if new {
        market().stall_days
    } else {
        ((day.0 - s.market.filled.0) as f64).min(market().stall_days)
    };
    let stall = FoodAt::Market(site);
    age_one(st, or, stall, at, false, &mut out);
    throw_bad(st, stall);
    let need: f64 = needs(st, site).values().sum();
    let fed = fed_at(st, or, site, at, &mut out);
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
    let room: f64 = rooms.iter().map(|r| r.1).sum();
    let share = if fed < 1.0 && room > 0.0 {
        (need * days * fed / room).min(1.0)
    } else {
        1.0
    };
    for (spec, kcal) in rooms {
        let kg = kcal * share / makeup::kcal_per_kg(spec.as_str());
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
    let held = larder_at(st, pool).map_or(0.0, |l| l.kcal(false));
    let want = need_of(st, head) * market().shop_days - held;
    for (spec, ware) in &market().sells {
        let kg = want * ware.share / makeup::kcal_per_kg(spec.as_str());
        if kg * G_PER_KG >= GRAM {
            let lot = grown(st, spec, kg, at);
            lay(st, pool, lot.into_iter().collect());
        }
    }
}

/// Whom somebody asks who has nothing to eat: the households of his settlement that hold more than their own shop_days
/// in food or in cash, kin first, then by closeness, then by id. They keep the larders; he does not ask his own.
pub(crate) fn helpers(
    st: &WorldState,
    or: &WorldOracles,
    site: SiteId,
    hungry: PersonId,
) -> Vec<PersonId> {
    let mine = holder(st, hungry);
    let days = market().shop_days;
    let now = st
        .now
        .max(st.people.get(hungry).map_or(st.now, |p| p.cursor));
    let prices = crate::prices::site_prices(st, or, site, now);
    let day_min = st.sites.get(site).map_or(or.bare.day_min, |s| s.day_min());
    let rich = |id: PersonId, need: f64| {
        let Some(p) = st.people.get(id) else {
            return false;
        };
        let own = need * days;
        let price = main_ware()
            .and_then(|spec| Some((spec, grams_for(spec, own)?)))
            .and_then(|(spec, g)| food_price(spec, g, prices?).ok());
        p.econ.larder.kcal(false) > own || price.is_some_and(|m| p.econ.wallet.cash > m)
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

// ---------------------------------------------------------------------------------------------- a month at once

/// The food of a household for a block of days nobody lives one by one: what is left of the block before is eaten first;
/// then one round of shopping stands for all, bought on its first day and eaten evenly over shop_days, and what rots in
/// that time is thrown away and bought again. The rest of the last round stays in the larder. Nobody falls ill: it is
/// cooked and eaten on the same day.
pub(crate) fn month_round(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    head: PersonId,
    from: Instant,
    to: Instant,
    kcal: f64,
) -> (Served, Vec<SimEvent>) {
    let mut out = Vec::new();
    if !(kcal >= 1.0) || to <= from {
        return (Served::default(), out);
    }
    let head = holder(st, head);
    let pool = of(head);
    age_one(st, or, pool, from, false, &mut out);
    throw_bad(st, pool);
    let day = Span::minutes(i64::from(
        st.sites
            .get(site)
            .map_or(or.bare.day_min, |s| s.day_min())
            .max(1),
    ));
    let days = (to.since(from).as_seconds_f64() / day.as_seconds_f64()).max(1.0);
    let middle = from.saturating_add(Span::ms(to.since(from).as_ms() / 2));
    let air = crate::sky::room_air(st, or, site, middle);
    if air.is_none() {
        out.extend(st.gap("sim.larder.no_air", format!("{site:?}")));
    }
    if or.matter.is_none() {
        out.extend(st.gap("sim.larder.no_matter", "food stands still"));
    }
    // The market of the years, or the open shocks of these days when they are dearer: a drought starves here as on days
    // that are lived one by one.
    let shock = |t: Instant| crate::prices::grain_price(st, or, site, t).unwrap_or(1.0);
    let dear = 0.5 * (shock(from) + shock(to));
    let prices = crate::prices::mean_prices(st, or, site, from, to).map(|p| SitePrices {
        grain: p.grain.max(dear),
        ..p
    });
    let fed = fed(st, or, prices.map_or(1.0, |p| p.grain), &mut out);
    let (mut got, mut water) = (0.0, 0.0);
    let mut eat = |st: &mut WorldState, mut lots: Vec<Lot>| -> f64 {
        if let Some(air) = &air {
            for lot in lots.iter_mut().filter(|l| !ready(l)) {
                // Where nothing cooks it is eaten as it is.
                let _ = heat(or, lot, air, None, None, &mut st.matter_out);
            }
        }
        gone(&mut st.matter_out, &lots, Sink::Eaten);
        water += lots.iter().map(|l| l.lump.water_kg()).sum::<f64>();
        kcal_of(&lots)
    };
    let old = draw_all(st, &[pool], &|_| true, &ready, kcal, By::Kcal);
    got += eat(st, old);
    // What the price of the year leaves to buy, and the food for the days after the last round.
    let buys = kcal * fed;
    let slots = market().shop_days.ceil().max(1.0) as i64;
    let ahead = kcal / days * (slots - 1) as f64 * fed;
    for round in 0..TRIES {
        let lacks = buys - got;
        let (Some(prices), true) = (prices, lacks >= 1.0) else {
            break;
        };
        let want = if round == 0 { lacks + ahead } else { lacks };
        let offers = market()
            .sells
            .iter()
            .map(|(spec, ware)| Offer {
                spec: spec.clone(),
                weight: ware.share,
                kcal: want,
                grams: want / makeup::kcal_per_kg(spec.as_str()) * G_PER_KG + 1.0,
            })
            .collect();
        let bought = basket(offers, want, prices, cash_of(st, head));
        if bought.is_empty() {
            break;
        }
        let cost = bought
            .iter()
            .fold(0i64, |sum, b| sum.saturating_add(b.2 .0));
        let fx = vec![Effect::Money {
            from: Party::Person(head),
            to: Party::World,
            amount: Money(cost),
        }];
        // The payments of such a block are no rows of the log.
        let mut told = Vec::new();
        if !pay(st, or, head, fx, to, &mut told) {
            out.extend(told);
            break;
        }
        let mut store = Larder::default();
        for (spec, grams, _) in &bought {
            if let Some(lot) = grown(st, spec, f64::from(*grams) / G_PER_KG, from) {
                store.put(lot);
            }
        }
        // First what lies on for the next block, then a part for each day of the round.
        let spare = (store.kcal(false) - lacks).max(0.0);
        let any = |_: &Lot| true;
        if round == 0 && spare >= 1.0 {
            let mut rest = split(&mut store, spare);
            keep_all(st, or, &mut rest, air.as_ref(), day, &mut out);
            for lot in &mut rest {
                lot.lump.born = to.saturating_add(Span::ms(-day.as_ms())).max(from);
                lot.lump.aged_to = to;
            }
            lay(st, pool, rest);
        }
        let parts = if round == 0 { slots } else { 1 };
        for k in 0..parts {
            let share = store.kcal(false) / (parts - k) as f64;
            let mut lots = if k + 1 == parts {
                store.drain()
            } else {
                draw(&mut store, &any, &any, share, By::Kcal)
            };
            if k > 0 {
                let long = Span::ms(day.as_ms().saturating_mul(k));
                keep_all(st, or, &mut lots, air.as_ref(), long, &mut out);
            }
            let (fine, bad): (Vec<Lot>, Vec<Lot>) = lots.into_iter().partition(good);
            gone(&mut st.matter_out, &bad, Sink::Ground);
            got += eat(st, fine);
        }
    }
    let served = Served {
        kcal: grams_u32(got.round()),
        water_ml: grams_u32((water * ML_PER_KG).round()),
        short: got + 1.0 < kcal,
    };
    (served, out)
}

/// So many kcal out of a store, of each lot the same share.
fn split(store: &mut Larder, kcal: f64) -> Vec<Lot> {
    let share = (kcal / store.kcal(false)).min(1.0);
    let mut out = Vec::new();
    for lot in store.drain() {
        let (spec, kg) = (lot.spec.clone(), lot.lump.kg() * share);
        let mut one = Larder(vec![lot]);
        out.extend(one.take(&spec, kg));
        store.0.extend(one.drain());
    }
    out
}

/// Lots lie so long in one air, by the curves. Without laws or air they stay as they are.
fn keep_all(
    st: &mut WorldState,
    or: &WorldOracles,
    lots: &mut Vec<Lot>,
    air: Option<&RoomAir>,
    long: Span,
    out: &mut Vec<SimEvent>,
) {
    let (Some(laws), Some(air)) = (&or.matter, air) else {
        return;
    };
    let mut wrong = Vec::new();
    for lot in lots.iter_mut() {
        match laws.keep(lot, air, long) {
            Ok(fate) => settle(lot, fate, Sink::Air, &mut st.matter_out),
            Err(e) => wrong.push(format!("{}:{e}", lot.spec)),
        }
    }
    lots.retain(|l| l.lump.kg() > 0.0);
    for e in wrong {
        out.extend(st.gap("sim.larder.keep", e));
    }
}
