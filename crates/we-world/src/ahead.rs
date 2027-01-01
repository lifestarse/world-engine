//! \[NEW\] What the next hours will ask of the world, worked out before anybody waits for the answer.
//!
//! Only questions whose answer is a function of the question alone are asked here: the curves by which food ages, the disasters
//! of a day, the countries of a year. They fill the tables of those who answer them. Nothing of it is stored in the state, so a
//! world that looks ahead and one that does not are the same to the last bit; the one answers sooner. Who drives a world live
//! (`we serve`) switches it on, a long run has nobody who waits.
use crate::engine::Engine;
use crate::matter::is_old;
use crate::observe::sniff;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use we_contracts::effect::{Effect, FoodAt, Party};
use we_contracts::env::PlacePhysics;
use we_contracts::keys::SpecKey;
use we_contracts::larder::{Larder, Lot};
use we_contracts::lump::Lump;
use we_contracts::makeup;
use we_core::id::{PersonId, PlaceId, SiteId};
use we_core::record::EventStore;
use we_core::sched::Lod;
use we_core::time::{Instant, Span};
use we_hazards::cataclysm::{years_of, Detail, Shelter};
use we_sim::air::RoomAirs;
use we_sim::fires::Fires;
use we_sim::oracles::{Fate, MatterOracle, RoomAir};
use we_sim::state::ControlKind;

mod rehearse;

/// How often it looks, and how far: twice as far, so that what it finds is there before it is asked for.
const EVERY: Span = Span(3_600_000);
const FAR: Span = Span(2 * 3_600_000);
/// Days on foot around a settlement for which its neighbours are asked. The question matters, not the answer: it brings the
/// countries to their year.
const NEAR_D: f64 = 1.0;

/// So many looks at the weather of a year find all its months.
const YEAR_PARTS: i64 = 24;

/// Looks at the air of the hours ahead, so many and so far apart: it is answered by steps of its warmth, and a new step asks for
/// the whole past of a food anew. Farther than `FAR`, for who skips through the hours is soon there.
const AIR_LOOKS: i64 = 8;
const AIR_EVERY: Span = Span(1_800_000);
/// How far ahead the air around the food of a driven household is looked at, how often, and when anew.
const SNIFF_FAR: Span = Span(30 * 60_000);
const SNIFF_STEP: Span = Span(60_000);
const SNIFF_AGAIN: Span = Span(15 * 60_000);
/// A dish that stands for longer is run from the hour it was laid down whenever somebody looks: so it is run beforehand for
/// every so many minutes of the next while, and a look goes on from there (`KernelMatter::run_on`).
const STAND_STEP: Span = Span(10 * 60_000);
/// Threads for the food of the driven households.
const MEAL_HANDS: usize = 3;

pub(crate) type Errand = Box<dyn FnOnce() + Send>;

/// How far a live world has looked.
#[derive(Default)]
pub(crate) struct Ahead {
    /// When it looked last; None: not yet.
    at: Option<Instant>,
    /// The end of the last local day of each settlement whose disasters were asked for.
    days: BTreeMap<SiteId, Instant>,
    /// The errands of the last look still run.
    busy: Arc<AtomicBool>,
    /// The food that was worked out for the next acts of the driven households: whose, up to when, and how it stood.
    meals: Vec<Meal>,
    /// The food at which the driven were to sniff at the last look.
    sniffs: Vec<Sniff>,
    /// The food that stands at home longer, one row for each food.
    stood: Vec<Sniff>,
    /// The cookings that go on: when each is done, and how the raw food stood.
    cookings: Vec<Meal>,
    /// The recipes asked for that are not known yet.
    recipes: Vec<(SpecKey, RoomAir)>,
    /// The fires as they stood when their next piece of time was asked for.
    fires: Fires,
    /// The end of the day that is near.
    day: Option<rehearse::Rehearsal>,
}

/// A larder, the instant of an act, and the stamp and the pieces of each lot.
type Meal = (PersonId, Instant, Vec<(Instant, f64)>);

/// Whose food, the stamp and the pieces of each lot, when it was looked how the air will be, and what airs were found.
#[derive(Clone, Debug)]
struct Sniff {
    whose: PersonId,
    of: Vec<(Instant, f64)>,
    from: Instant,
    airs: Vec<RoomAir>,
}

/// Notes what is asked of the laws of matter and answers nothing.
#[derive(Default)]
struct Noted(Mutex<Vec<(Lot, Vec<(RoomAir, Span)>)>>);

impl MatterOracle for Noted {
    fn keep(&self, _: &Lot, _: &RoomAir, _: Span) -> Result<Fate, String> {
        Err(String::new())
    }
    fn keep_exactly(&self, lot: &Lot, cells: &[(RoomAir, Span)]) -> Result<Fate, String> {
        let mut all = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        all.push((lot.clone(), cells.to_vec()));
        Err(String::new())
    }
    fn heat(&self, _: &Lot, _: &str, _: &RoomAir, _: f64) -> Result<Fate, String> {
        Err(String::new())
    }
    fn seconds_to(&self, _: &Lot, _: &str, _: &RoomAir, _: f64) -> Option<f64> {
        None
    }
    fn burnt(&self, _: &Lot, _: &PlacePhysics, _: Span) -> Result<Fate, String> {
        Err(String::new())
    }
}

impl Ahead {
    fn is_due(&self, now: Instant) -> bool {
        // After a rollback the last look lies ahead.
        let fresh = |at: Instant| at <= now && now.since(at) < EVERY;
        !self.at.is_some_and(fresh) && !self.busy.load(Ordering::Acquire)
    }
}

/// Lets go of the mark also when an errand panics.
struct Busy(Arc<AtomicBool>);

impl Drop for Busy {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

/// The instants at which the air is looked at, from now on.
fn looks(now: Instant) -> impl Iterator<Item = Instant> {
    (0..=AIR_LOOKS).map(move |k| now + Span::ms(AIR_EVERY.as_ms() * k))
}

/// Runs errands on so many threads.
pub(crate) fn run_errands(errands: Vec<Errand>, hands: usize) {
    let next = Mutex::new(errands.into_iter());
    let turn = || loop {
        let errand = next.lock().unwrap_or_else(PoisonError::into_inner).next();
        match errand {
            Some(errand) => errand(),
            None => return,
        }
    };
    std::thread::scope(|s| {
        for _ in 1..hands {
            s.spawn(turn);
        }
        turn();
    });
}

/// Runs errands on threads of their own, then `done`. Without a thread the world works it out when it is asked.
fn send(errands: Vec<Errand>, hands: usize, done: impl FnOnce() + Send + 'static) {
    if errands.is_empty() {
        return done();
    }
    let run = move || {
        run_errands(errands, hands);
        done();
    };
    drop(std::thread::Builder::new().name("ahead".into()).spawn(run));
}

/// The lot of each food in a store that is looked at and dealt with first.
fn at_hand(larder: &Larder) -> impl Iterator<Item = &Lot> {
    let specs: BTreeSet<_> = larder.0.iter().map(|l| &l.spec).collect();
    specs.into_iter().filter_map(|s| larder.first(s, false))
}

fn recipe_errand(laws: &Arc<dyn MatterOracle>, (spec, air): (SpecKey, RoomAir)) -> Errand {
    let laws = laws.clone();
    Box::new(move || we_sim::larder::work_out_recipe(&laws, &spec, &air))
}

/// A new helping of the same food, raw or cooked.
fn helping(lot: &Lot, cooked: bool, kelvin: f64, at: Instant) -> Option<Lot> {
    let kg = makeup::of(lot.spec.as_str())?.unit_kg?;
    let mut lump = Lump::of_spec(lot.spec.as_str(), kg, Some(kelvin), at)?;
    if cooked {
        lump.marks.insert(crate::matter::COOKED.to_string());
    }
    Some(Lot {
        spec: lot.spec.clone(),
        pieces: 1.0,
        lump,
        along_h: None,
    })
}

impl<S: EventStore> Engine<S> {
    /// From now on the world looks ahead (`look_ahead`), and it has looked once when this returns.
    pub fn go_live(&mut self) {
        let mut ahead = Ahead::default();
        let (now, cores) = (self.st.now, cores());
        let mut errands = self.recipes_ahead(now);
        errands.extend(self.food_ahead(now));
        errands.extend(self.days_ahead(now, &mut ahead.days));
        run_errands(errands, cores);
        self.ask_countries();
        self.ask_year();
        ahead.at = Some(now);
        self.ahead = Some(ahead);
    }

    /// Asks beforehand what the next hours will need, on threads of its own. Costs nothing between two looks, or when nobody
    /// drives the world live.
    pub fn look_ahead(&mut self) {
        if let Some(mut ahead) = self.ahead.take() {
            // First what is asked for soonest: a fire at its next mark, a recipe at any look.
            let mut errands = self.fires_ahead(&mut ahead.fires);
            let airs = self.room_airs();
            errands.extend(self.recipes_near(&airs, &mut ahead.recipes));
            errands.extend(self.sniffs_ahead(&airs, &mut ahead.sniffs));
            let stood = self.stood_ahead(&airs, &mut ahead.stood);
            errands.extend(self.meals_ahead(&mut ahead.meals));
            errands.extend(stood);
            errands.extend(self.cookings_ahead(&mut ahead.cookings));
            send(errands, MEAL_HANDS, || ());
            // A dish whose recipe is on the way would not be cooked there.
            if ahead.recipes.is_empty() {
                self.rehearse(&mut ahead.day);
            }
            self.ahead = Some(ahead);
        }
        let now = self.st.now;
        let Some(mut ahead) = self.ahead.take_if(|a| a.is_due(now)) else {
            return;
        };
        let mut errands = self.recipes_ahead(now);
        errands.extend(self.food_ahead(now));
        errands.extend(self.days_ahead(now, &mut ahead.days));
        ahead.at = Some(now);
        self.ask_countries();
        let busy = Busy(ahead.busy.clone());
        busy.0.store(true, Ordering::Release);
        self.ahead = Some(ahead);
        // Half of the cores stay with who draws the world.
        let hands = (cores() / 2).max(1);
        send(errands, hands, move || drop(busy));
    }

    /// The food of a driven household is worked out lot by lot, not by curves. When its people act next is known, and what of
    /// it they will find then is worked out before. `done`: what the last look asked for.
    fn meals_ahead(&mut self, done: &mut Vec<Meal>) -> Vec<Errand> {
        let Some(laws) = self.or.matter.clone() else {
            return Vec::new();
        };
        let (now, st) = (self.st.now, &self.st);
        let head = |id| we_sim::household::purse_head(st, id).unwrap_or(id);
        let driven = st.people.iter();
        let driven = driven.filter(|(_, p)| matches!(p.control, ControlKind::External(_)));
        let heads: BTreeSet<PersonId> = driven.map(|(id, _)| head(id)).collect();
        if heads.is_empty() {
            return Vec::new();
        }
        let mut meals = Vec::new();
        for of in heads {
            let members = st.people.iter().filter(|(id, _)| head(*id) == of);
            let members: Vec<_> = members.collect();
            let acts = members
                .iter()
                .map(|(_, p)| Instant::at_minute(p.plan.busy_until));
            let near = |t: &Instant| *t > now && *t <= now + FAR;
            let next = acts.filter(near).min();
            // At the end of the local day all food at home is gone through.
            let site = members.first().and_then(|(_, p)| st.sites.get(p.core.site));
            let end = site.and_then(|s| s.clock(st.epoch).days_between(now, now + FAR).next());
            let ends = next.into_iter().chain(end.map(|(_, t)| t).filter(near));
            for next in ends.collect::<BTreeSet<_>>() {
                for (id, p) in &members {
                    let old = p.econ.larder.0.iter().filter(|l| l.lump.aged_to < next);
                    let old: Vec<_> = old.map(|l| (l.lump.aged_to, l.pieces)).collect();
                    if !old.is_empty() {
                        meals.push((*id, next, old));
                    }
                }
            }
        }
        if meals == *done {
            return Vec::new();
        }
        // The simulation itself says what it will ask: here it asks one who only notes it.
        let noted = Arc::new(Noted::default());
        self.or.matter = Some(noted.clone());
        for (id, next, _) in &meals {
            let at = FoodAt::Of(Party::Person(*id));
            let lots = self.st.people.get(*id).map(|p| &p.econ.larder.0);
            for lot in lots
                .into_iter()
                .flatten()
                .filter(|l| l.lump.aged_to < *next)
            {
                let _ = we_sim::larder::lot_at(&self.st, &self.or, at, lot, *next);
            }
        }
        self.or.matter = Some(laws.clone());
        *done = meals;
        let asked = std::mem::take(&mut *noted.0.lock().unwrap_or_else(PoisonError::into_inner));
        let one = |(lot, cells): (Lot, Vec<(RoomAir, Span)>)| -> Errand {
            let laws = laws.clone();
            Box::new(move || drop(laws.keep_exactly(&lot, &cells)))
        };
        asked.into_iter().map(one).collect()
    }

    /// What is over a fire is laid into the larder when the cook is done: that minute is known
    /// from the start (`WorldState::doings`), and so is the dish. `done`: as in `meals_ahead`.
    fn cookings_ahead(&self, done: &mut Vec<Meal>) -> Vec<Errand> {
        let st = &self.st;
        let looked_at = self.looked_at();
        let mut cookings = Vec::new();
        let mut out = Vec::new();
        for (end, cook) in st.doings.cookings() {
            let by = match cook {
                Effect::Cook {
                    by: Party::Person(id),
                    ..
                } => *id,
                _ => continue,
            };
            let head = we_sim::household::purse_head(st, by).unwrap_or(by);
            let Some(p) = st.people.get(head) else {
                continue;
            };
            let lots = p.econ.larder.0.iter();
            let row = (by, end, lots.map(|l| (l.lump.aged_to, l.pieces)).collect());
            if !done.contains(&row) {
                // Nobody knows who drives the household of a session when the cook is done.
                let ways: &[bool] = if looked_at.contains(&head) {
                    &[true, false]
                } else {
                    &[false]
                };
                let ask = |x: &bool| we_sim::larder::cook_ahead(st, &self.or, cook, end, *x);
                out.extend(ways.iter().filter_map(ask));
            }
            cookings.push(row);
        }
        *done = cookings;
        out
    }

    /// Whose larders the driven look into: also who follows his habits for a while is looked at by his driver.
    fn looked_at(&self) -> BTreeSet<PersonId> {
        let head = |id| we_sim::household::purse_head(&self.st, id).unwrap_or(id);
        self.sessions.values().map(|s| head(s.person)).collect()
    }

    /// Who drives a person soon looks at what he has at home, and smells it: a dish still hot takes the laws long. Only food
    /// that is looked at as it lies; what stands far back is worked out for the very instant first. The air of a store goes by
    /// steps, so all its steps of the next while are asked for. `done`: as in `meals_ahead`.
    fn sniffs_ahead(&self, airs: &RoomAirs<'_>, done: &mut Vec<Sniff>) -> Vec<Errand> {
        let Some(laws) = &self.or.matter else {
            return Vec::new();
        };
        let now = self.st.now;
        let mut sniffs = Vec::new();
        let mut out: Vec<Errand> = Vec::new();
        for id in self.looked_at() {
            let Some(p) = self.st.people.get(id) else {
                continue;
            };
            let lots = at_hand(&p.econ.larder);
            let near: Vec<&Lot> = lots.filter(|l| !is_old(&l.lump, now)).collect();
            if near.is_empty() {
                continue;
            }
            let air = |at| airs.at(p.core.site, None, at);
            let of = (near.iter().map(|l| (l.lump.aged_to, l.pieces))).collect::<Vec<_>>();
            let same = done.iter().find(|s| s.whose == id && s.of == of);
            // A new air that was not foreseen (somebody came in, a fire went out) is looked at anew.
            let still = same.filter(|s| s.from <= now && now < s.from + SNIFF_AGAIN);
            if let Some(s) = still.filter(|s| air(now).is_some_and(|a| s.airs.contains(&a))) {
                sniffs.push(s.clone());
                continue;
            }
            let mut airs: Vec<RoomAir> = Vec::new();
            for k in 0..=SNIFF_FAR.as_ms() / SNIFF_STEP.as_ms() {
                airs.extend(air(now + SNIFF_STEP * k).filter(|a| !airs.contains(a)));
            }
            // What was asked for already is not asked again.
            let new = |a: &&RoomAir| !same.is_some_and(|s| s.airs.contains(a));
            for air in airs.iter().filter(new).copied() {
                for lot in near.iter().copied().cloned() {
                    let laws = laws.clone();
                    out.push(Box::new(move || {
                        // Who really looks finds the answer with the laws.
                        let _ = sniff(laws.as_ref(), &lot, &air);
                    }));
                }
            }
            sniffs.push(Sniff {
                whose: id,
                of,
                from: now,
                airs,
            });
        }
        *done = sniffs;
        out
    }

    /// What stands at home far back and will be looked at is run up to the minutes of the next while, in every air they have.
    /// `done`: as in `meals_ahead`.
    fn stood_ahead(&self, rooms: &RoomAirs<'_>, done: &mut Vec<Sniff>) -> Vec<Errand> {
        let Some(laws) = &self.or.matter else {
            return Vec::new();
        };
        let (st, now) = (&self.st, self.st.now);
        let mut stood = Vec::new();
        let mut out: Vec<Errand> = Vec::new();
        for id in self.looked_at() {
            let Some(p) = st.people.get(id) else {
                continue;
            };
            let pool = FoodAt::Of(Party::Person(id));
            for lot in at_hand(&p.econ.larder) {
                let laid = lot.lump.aged_to;
                // A look at so much of its time in this air. More than a day has more than one.
                let look = |at: Instant| {
                    let cells = we_sim::larder::cells(rooms, pool, laid, at)?;
                    <[(RoomAir, Span); 1]>::try_from(cells)
                        .ok()
                        .map(|[one]| one)
                };
                let whiles = 0..=SNIFF_FAR.as_ms() / STAND_STEP.as_ms();
                let whiles = whiles.map(|k| now + Span::ms(STAND_STEP.as_ms() * k));
                let old: Vec<Instant> = whiles.filter(|at| is_old(&lot.lump, *at)).collect();
                if old.is_empty() {
                    continue;
                }
                let of = vec![(laid, lot.pieces), (laid, lot.lump.kg())];
                let same = done.iter().find(|s| s.whose == id && s.of == of);
                let still = same.filter(|s| s.from <= now && now < s.from + SNIFF_AGAIN);
                let known = |s: &&Sniff| look(now).is_none_or(|(air, _)| s.airs.contains(&air));
                if let Some(s) = still.filter(known) {
                    stood.push(s.clone());
                    continue;
                }
                let mut airs: Vec<RoomAir> = Vec::new();
                for k in 0..=SNIFF_FAR.as_ms() / SNIFF_STEP.as_ms() {
                    let seen = look(now + Span::ms(SNIFF_STEP.as_ms() * k));
                    airs.extend(seen.map(|s| s.0).filter(|a| !airs.contains(a)));
                }
                stood.push(Sniff {
                    whose: id,
                    of,
                    from: now,
                    airs: airs.clone(),
                });
                let (laws, lot) = (laws.clone(), lot.clone());
                out.push(Box::new(move || {
                    for air in airs {
                        for at in &old {
                            // Who really looks finds how far it was run with the laws.
                            let _ = laws.keep_exactly(&lot, &[(air, at.since(laid))]);
                        }
                    }
                }));
            }
        }
        *done = stood;
        out
    }

    /// The air of the rooms while somebody looks.
    fn room_airs(&self) -> RoomAirs<'_> {
        RoomAirs::new(&self.st, &self.or)
    }

    /// The settlements that are lived in day by day.
    fn lived_in(&self) -> BTreeSet<SiteId> {
        let sites = self.st.sites.iter();
        let lived = sites.filter(|(_, s)| s.lod != Lod::Statistical);
        lived.map(|(id, _)| id).collect()
    }

    /// The recipes of those who drive a person, in the air as it is and as it will be in the next while: it changes when somebody
    /// lights a fire or comes in, and a menu tells how long each food cooks. Near the end of the day those of all people then, for
    /// all sit down. `asked`: those on the way.
    fn recipes_near(
        &self,
        airs: &RoomAirs<'_>,
        asked: &mut Vec<(SpecKey, RoomAir)>,
    ) -> Vec<Errand> {
        let Some(laws) = &self.or.matter else {
            return Vec::new();
        };
        let (st, now) = (&self.st, self.st.now);
        let who: BTreeSet<PersonId> = self.sessions.values().map(|s| s.person).collect();
        let sites = who.iter().filter_map(|id| st.people.get(*id));
        let sites: BTreeSet<SiteId> = sites.map(|p| p.core.site).collect();
        let soon = [now, now + STAND_STEP, now + SNIFF_FAR];
        let wanted =
            |site, who, at: &[Instant]| we_sim::larder::recipes_wanted(airs, site, who, at);
        let near = sites.into_iter().flat_map(|s| wanted(s, Some(&who), &soon));
        let mut all: Vec<(SpecKey, RoomAir)> = near.collect();
        if let Some(end) = self.day_ends() {
            all.extend(
                self.lived_in()
                    .into_iter()
                    .flat_map(|s| wanted(s, None, &[end])),
            );
        }
        let was = std::mem::replace(asked, all);
        let new = asked.iter().enumerate();
        let new = new.filter(|(i, r)| !was.contains(r) && !asked[..*i].contains(r));
        let new = new.map(|(_, r)| r.clone());
        new.map(|r| recipe_errand(laws, r)).collect()
    }

    /// How the food of each settlement is cooked in the air of the next hours.
    fn recipes_ahead(&self, now: Instant) -> Vec<Errand> {
        let Some(laws) = &self.or.matter else {
            return Vec::new();
        };
        let looks: Vec<Instant> = looks(now).collect();
        let sites = self.lived_in().into_iter();
        let airs = self.room_airs();
        let wanted = sites.flat_map(|s| we_sim::larder::recipes_wanted(&airs, s, None, &looks));
        wanted.map(|r| recipe_errand(laws, r)).collect()
    }

    /// All food in larders and on stalls ages up to now and up to each look ahead, and so does a new helping of it, raw and
    /// cooked, in the same air.
    fn food_ahead(&self, now: Instant) -> Vec<Errand> {
        let Some(laws) = &self.or.matter else {
            return Vec::new();
        };
        let lived = self.lived_in();
        let stalls = self.st.sites.iter();
        let stalls = stalls.map(|(id, s)| (id, None, &s.market.larder));
        let homes = self.st.people.iter();
        let homes = homes.map(|(_, p)| (p.core.site, p.ext.home, &p.econ.larder));
        let rooms = self.room_airs();
        let mut airs: BTreeMap<(SiteId, Option<PlaceId>, Instant), _> = BTreeMap::new();
        let mut out: Vec<Errand> = Vec::new();
        for (site, home, larder) in stalls.chain(homes) {
            if larder.is_empty() || !lived.contains(&site) {
                continue;
            }
            let mut air = |at: Instant| {
                *airs
                    .entry((site, home, at))
                    .or_insert_with(|| rooms.at(site, home, at))
            };
            let mut lots = Vec::new();
            for lot in &larder.0 {
                let from = lot.lump.aged_to;
                let middle = from + Span::ms(now.since(from).as_ms() / 2);
                if let Some(air) = air(middle).filter(|_| from < now) {
                    lots.push((lot.clone(), air, now.since(from)));
                }
            }
            for end in looks(now).skip(1) {
                let Some(air) = air(end) else { continue };
                let mut kinds = BTreeSet::new();
                for lot in &larder.0 {
                    let from = lot.lump.aged_to;
                    if from < end {
                        lots.push((lot.clone(), air, end.since(from)));
                    }
                    if kinds.insert(&lot.spec) {
                        let new = [false, true].map(|c| helping(lot, c, air.kelvin, now));
                        let long = end.since(now);
                        lots.extend(new.into_iter().flatten().map(|l| (l, air, long)));
                    }
                }
            }
            let laws = laws.clone();
            out.push(Box::new(move || {
                for (lot, air, long) in &lots {
                    // Who really asks tells what is wrong.
                    laws.get_ready(lot, air, *long);
                }
            }));
        }
        out
    }

    /// The disasters of the local day that runs in each settlement: they are settled at its end. `asked`: the days asked for
    /// already.
    fn days_ahead(&self, now: Instant, asked: &mut BTreeMap<SiteId, Instant>) -> Vec<Errand> {
        let Some(schedule) = &self.or.cataclysm else {
            return Vec::new();
        };
        let epoch = self.st.epoch;
        let mut out: Vec<Errand> = Vec::new();
        for id in self.lived_in() {
            let Some(s) = self.st.sites.get(id) else {
                continue;
            };
            let len = s.local_day.len;
            let Some((_, end)) = s.clock(epoch).days_between(now, now + len + EVERY).next() else {
                continue;
            };
            let Some(ground) = s.hazard_site.as_ref().map(|h| h.query_site()) else {
                continue;
            };
            if asked.insert(id, end) == Some(end) {
                continue;
            }
            let (schedule, lat, lon) = (schedule.clone(), s.lat, s.lon);
            let from = years_of(&epoch, end - len).max(0.0);
            let to = years_of(&epoch, end);
            out.push(Box::new(move || {
                let open = Shelter::default();
                let _ = schedule.day_at(lat, lon, from, to, Detail::Near, &open, ground);
            }));
        }
        out
    }

    /// The weather of a year where fields are: the harvests of the people around are told by it on the first day of trade.
    /// On this thread, for the weather is not made for several.
    fn ask_year(&self) {
        let Some(weather) = &self.or.weather else {
            return;
        };
        let model = self.or.model.as_ref();
        let year_s = model.map_or(self.or.bare.year_s, |m| m.sky.year_s());
        let part = Span::ms((year_s * 1000.0 / YEAR_PARTS as f64) as i64);
        for site in self.lived_in() {
            let site = self.st.sites.get(site);
            for s in site
                .into_iter()
                .filter(|s| s.ground.contains(&we_society::geo::Ground::Field))
            {
                // The year that runs began at most a year ago.
                for i in -YEAR_PARTS..YEAR_PARTS {
                    let _ = weather.at(s.lat, s.lon, self.st.now + part * i);
                }
            }
        }
    }

    /// Brings the countries to the running year. The local day that runs may have begun in the year before, and its end asks
    /// for that one: a run of the countries goes only forward, so it is asked first.
    fn ask_countries(&self) {
        let Some(polity) = &self.or.polity else {
            return;
        };
        polity.hear(&self.st.society.outside);
        let now = self.st.now;
        let sites = self.lived_in();
        let day = sites.iter().filter_map(|s| self.st.sites.get(*s));
        let day = day.map(|s| s.local_day.len).max().unwrap_or(Span::ZERO);
        // Who really asks tells what is wrong.
        for year in BTreeSet::from([(now - day).year(), now.year()]) {
            for site in &sites {
                let _ = polity.site_people(*site, year);
                let _ = polity.site_grain(*site, year);
                if let Ok(Some(of)) = polity.site_polity(*site, year) {
                    let _ = polity.facts(of, year);
                }
            }
        }
        if let Some(site) = sites.first() {
            let _ = polity.near(*site, now.year(), NEAR_D);
        }
    }
}

pub(crate) fn cores() -> usize {
    std::thread::available_parallelism().map_or(1, |n| n.get())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::control::ControlMode;
    use crate::dispatch::tests::tell_laws;
    use we_contracts::keys::SpecKey;
    use we_contracts::lump::Lump;
    use we_contracts::makeup;
    use we_core::id::PolityId;
    use we_core::record::MemStore;
    use we_sim::oracles::{PolityFacts, PolityOracle, PolityUnavailable};

    /// Two people with food at home, one of them driven, under the shipped laws of matter.
    fn home(live: bool) -> Engine<MemStore> {
        let mut spec: we_contracts::genesis::GenesisSpec = serde_json::from_str("{}").unwrap();
        spec.persons = 2;
        let bare = crate::config::EngineConfig::bare();
        let seed = we_core::id::WorldSeed(7);
        let mut e = Engine::genesis(seed, &spec, bare, MemStore::new()).unwrap();
        tell_laws(&mut e);
        let who: Vec<PersonId> = e.st.people.iter().map(|(id, _)| id).collect();
        let now = e.st.now;
        for id in &who {
            we_sim::larder::start(&mut e.st, &e.or, *id, now);
        }
        assert!(e.st.people.iter().any(|(_, p)| !p.econ.larder.0.is_empty()));
        if live {
            e.go_live();
        }
        e.attach(who[0], ControlMode::External).unwrap();
        e
    }

    /// `RoomAirs` works the air of an hour out once: every room has in it what it has for who asks for it alone.
    #[test]
    fn rooms_asked_together_have_the_air_of_each_alone() {
        struct Turning(we_sim::oracles::WeatherSample);
        impl we_sim::oracles::WeatherOracle for Turning {
            fn at(&self, _: f64, _: f64, at: Instant) -> Option<we_sim::oracles::WeatherSample> {
                let mut now = self.0;
                now.air_c += (at.minute().0.div_euclid(60) % 7) as f64;
                Some(now)
            }
        }
        let mut e = home(false);
        let calm = (e.or.weather.as_ref()).and_then(|w| w.at(0.0, 0.0, e.st.now));
        e.or.weather = Some(Arc::new(Turning(calm.unwrap())));
        let rooms: BTreeSet<_> = (e.st.people.iter())
            .flat_map(|(_, p)| [(p.core.site, p.ext.home), (p.core.site, None)])
            .collect();
        let airs = e.room_airs();
        let mut kinds = BTreeSet::new();
        for minutes in (0..3000).step_by(25) {
            let at = e.st.now + Span::minutes(minutes);
            for (site, room) in &rooms {
                let alone = we_sim::sky::room_air(&e.st, &e.or, *site, *room, at);
                assert_eq!(airs.at(*site, *room, at), alone, "{room:?} {minutes}");
                kinds.extend(alone.map(|a| a.kelvin.to_bits()));
            }
        }
        assert!(kinds.len() > 10, "{}", kinds.len());
    }

    #[test]
    fn who_looks_ahead_lives_the_same_world() {
        let lived = |live| {
            let mut e = home(live);
            for _ in 0..90 {
                e.advance(Span::minutes(2)).unwrap();
                e.look_ahead();
            }
            assert_eq!(e.ahead.is_some(), live);
            e.fingerprint().unwrap()
        };
        assert_eq!(lived(true), lived(false));
    }

    #[test]
    fn a_lot_over_the_fire_beside_the_search_for_its_time_comes_out_the_same() {
        let e = home(false);
        let site = e.st.sites.iter().next().unwrap().0;
        let air = we_sim::sky::room_air(&e.st, &e.or, site, None, e.st.now).unwrap();
        let mut cooked = 0;
        for (spec, kg, pieces) in [
            ("groceries", 1.5, 3.0),
            ("groceries", 0.5, 1.0),
            ("grain", 60.0, 150.0),
        ] {
            let unit = makeup::of(spec).and_then(|m| m.unit_kg).unwrap_or(1.0);
            let one = Lump::of_spec(spec, unit, None, e.st.now).unwrap();
            let mut lump = Lump::of_spec(spec, kg, Some(air.kelvin), e.st.now).unwrap();
            lump.shape = one.shape;
            let lot = Lot {
                spec: SpecKey::new(spec).unwrap(),
                pieces,
                lump,
                along_h: None,
            };
            for way in makeup::data().media.keys() {
                let (port, other) = (e.matter_port().unwrap(), e.matter_port().unwrap());
                let Some(s) = port.seconds_to(&lot, way, &air, 345.0).filter(|s| *s > 0.0) else {
                    continue;
                };
                let beside = port.heat(&lot, way, &air, s).unwrap();
                assert_eq!(
                    beside,
                    other.heat(&lot, way, &air, s).unwrap(),
                    "{spec} {way}"
                );
                // Asked again, and for another time.
                assert_eq!(
                    beside,
                    port.heat(&lot, way, &air, s).unwrap(),
                    "{spec} {way}"
                );
                assert_eq!(port.seconds_to(&lot, way, &air, 345.0), Some(s));
                let short = port.heat(&lot, way, &air, 0.5 * s).unwrap();
                assert_eq!(
                    short,
                    other.heat(&lot, way, &air, 0.5 * s).unwrap(),
                    "{spec} {way}"
                );
                cooked += 1;
            }
        }
        assert!(cooked >= 3, "{cooked}");
    }

    #[test]
    fn what_the_driven_smells_at_home_was_sniffed_at_before_he_looks() {
        let mut e = home(false);
        let noted = Arc::new(Noted::default());
        e.or.matter = Some(noted.clone());
        let mut done = Vec::new();
        run_errands(e.sniffs_ahead(&e.room_airs(), &mut done), 1);
        let take = || std::mem::take(&mut *noted.0.lock().unwrap());
        let before = take();
        assert!(!before.is_empty());
        assert!(
            e.sniffs_ahead(&e.room_airs(), &mut done).is_empty(),
            "asked twice"
        );
        e.observe(we_contracts::keys::ControllerId(1)).unwrap();
        let sniffed = take();
        let at_food = sniffed.iter().filter(|q| before.iter().any(|b| b.0 == q.0));
        let at_food: Vec<_> = at_food.collect();
        assert!(!at_food.is_empty());
        for q in at_food {
            assert!(before.contains(q), "{q:?}");
        }
    }

    /// Passes on what is asked of the laws and notes it.
    pub(crate) struct Heard(
        pub(crate) Arc<dyn MatterOracle>,
        pub(crate) Mutex<BTreeSet<String>>,
    );

    impl Heard {
        fn note(&self, of: String) {
            self.1.lock().unwrap().insert(of);
        }
        pub(crate) fn take(&self) -> BTreeSet<String> {
            std::mem::take(&mut *self.1.lock().unwrap())
        }
    }

    impl MatterOracle for Heard {
        fn keep(&self, lot: &Lot, air: &RoomAir, long: Span) -> Result<Fate, String> {
            self.0.keep(lot, air, long)
        }
        fn keep_exactly(&self, lot: &Lot, cells: &[(RoomAir, Span)]) -> Result<Fate, String> {
            self.note(format!("keep {lot:?} {cells:?}"));
            self.0.keep_exactly(lot, cells)
        }
        fn heat(&self, lot: &Lot, way: &str, air: &RoomAir, s: f64) -> Result<Fate, String> {
            self.note(format!("heat {lot:?} {way} {air:?} {s}"));
            self.0.heat(lot, way, air, s)
        }
        fn seconds_to(&self, lot: &Lot, way: &str, air: &RoomAir, kelvin: f64) -> Option<f64> {
            self.note(format!("hot {lot:?} {way} {air:?} {kelvin}"));
            self.0.seconds_to(lot, way, air, kelvin)
        }
        fn burnt(&self, lot: &Lot, place: &PlacePhysics, long: Span) -> Result<Fate, String> {
            self.0.burnt(lot, place, long)
        }
    }

    /// The cook of the driven household lays the dish down at the end: the laws were asked all of it while it stood on the fire.
    #[test]
    fn what_will_be_cooked_was_asked_before_it_is_done() {
        let mut e = home(false);
        let who = e.sessions.values().next().unwrap().person;
        let now = e.st.now;
        let heard = Arc::new(Heard(e.or.matter.clone().unwrap(), Mutex::default()));
        e.or.matter = Some(heard.clone());
        let raw = Lump::of_spec("groceries", 1.5, Some(285.0), now).unwrap();
        e.st.people.get_mut(who).unwrap().econ.larder.put(Lot {
            spec: SpecKey::new("groceries").unwrap(),
            pieces: 3.0,
            lump: raw,
            along_h: None,
        });
        let spec = SpecKey::new("groceries").unwrap();
        let end = now + Span::minutes(50);
        let cook = Effect::Cook {
            who,
            by: Party::Person(who),
            spec: spec.clone(),
            grams: 800,
            way: "boil".into(),
            seconds: 0,
        };
        we_sim::larder::cook_ahead(&e.st, &e.or, &cook, end, true).unwrap()();
        let before = heard.take();
        let (by, way) = (Party::Person(who), Some("boil"));
        we_sim::larder::cook_for(&mut e.st, &e.or, by, &spec, 0.8, way, None, end).unwrap();
        let asked = heard.take();
        let of_it = |q: &&String| q.starts_with("hot") || q.starts_with("heat");
        assert!(asked.iter().filter(of_it).count() >= 2, "{asked:?}");
        for q in asked.iter().filter(of_it) {
            assert!(before.contains(q), "{q}");
        }
    }

    /// Who looks at a dish that has stood for hours goes on from a run that was made for him, and not from the fire.
    #[test]
    fn what_stands_at_home_was_run_up_to_the_minutes_of_the_next_looks() {
        let mut e = home(false);
        let noted = Arc::new(Noted::default());
        e.or.matter = Some(noted.clone());
        e.st.now = e.st.now + Span::minutes(200);
        let mut done = Vec::new();
        run_errands(e.stood_ahead(&e.room_airs(), &mut done), 1);
        let take = || std::mem::take(&mut *noted.0.lock().unwrap());
        let before = take();
        assert!(!before.is_empty());
        assert!(
            e.stood_ahead(&e.room_airs(), &mut done).is_empty(),
            "asked twice"
        );
        for minute in [0, 7, 29] {
            let who = e.looked_at().into_iter().next().unwrap();
            let pool = FoodAt::Of(Party::Person(who));
            let at = e.st.now + Span::minutes(minute);
            for lot in at_hand(&e.st.people.get(who).unwrap().econ.larder) {
                let _ = we_sim::larder::lot_at(&e.st, &e.or, pool, lot, at);
            }
            let looks = take();
            assert!(!looks.is_empty());
            for (lot, cells) in looks {
                let [(air, long)] = cells[..] else {
                    panic!("one air")
                };
                let goes_on = |(l, c): &(Lot, Vec<(RoomAir, Span)>)| {
                    *l == lot && c[0].0 == air && c[0].1 <= long && long < c[0].1 + STAND_STEP
                };
                assert!(before.iter().any(goes_on), "{minute}: {lot:?}");
            }
        }
    }

    #[test]
    fn a_look_that_goes_on_from_another_finds_the_same() {
        let e = home(false);
        let site = e.st.sites.iter().next().unwrap().0;
        let air = we_sim::sky::room_air(&e.st, &e.or, site, None, e.st.now).unwrap();
        let larders = e.st.people.iter().map(|(_, p)| &p.econ.larder);
        let raw = larders.flat_map(|l| l.0.iter()).next().unwrap();
        let hot = helping(raw, true, 350.0, e.st.now).unwrap();
        let port = e.matter_port().unwrap();
        for minute in [75, 76, 90, 140, 100, 300] {
            let cells = [(air, Span::minutes(minute))];
            let alone = e.matter_port().unwrap();
            assert_eq!(
                port.keep_exactly(&hot, &cells),
                alone.keep_exactly(&hot, &cells),
                "{minute}"
            );
        }
    }

    #[test]
    fn many_lots_worked_out_at_once_are_as_one_after_another() {
        let mut e = home(false);
        let (id, p) = (e.st.people.iter())
            .find(|(_, p)| !p.econ.larder.0.is_empty())
            .unwrap();
        let (now, at) = (e.st.now, FoodAt::Of(Party::Person(id)));
        let hot = |k| helping(&p.econ.larder.0[0], true, 300.0 + 10.0 * f64::from(k), now);
        let mut lots = p.econ.larder.0.clone();
        lots.extend((0..4).filter_map(hot));
        let to = now + Span::minutes(150);
        let lots: Vec<&Lot> = lots.iter().collect();
        let together = we_sim::larder::lots_at(&e.st, &e.or, at, &lots, to);
        assert!(lots.len() > 4 && together.iter().all(Option::is_some));
        tell_laws(&mut e);
        let alone = lots
            .iter()
            .map(|l| we_sim::larder::lot_at(&e.st, &e.or, at, l, to));
        assert_eq!(together, alone.collect::<Vec<_>>());
    }

    #[test]
    fn who_looks_ahead_knows_the_recipes_of_the_next_hours() {
        let wanted = |live| {
            let e = home(live);
            let looks: Vec<Instant> = looks(e.st.now).collect();
            let site = *e.lived_in().first().unwrap();
            we_sim::larder::recipes_wanted(&e.room_airs(), site, None, &looks).len()
        };
        assert!(wanted(false) > 0);
        assert_eq!(wanted(true), 0);
    }

    /// Notes the air in which food is to age.
    #[derive(Default)]
    struct Airs(Mutex<Vec<RoomAir>>);

    impl MatterOracle for Airs {
        fn keep(&self, _: &Lot, air: &RoomAir, _: Span) -> Result<Fate, String> {
            self.0.lock().unwrap().push(*air);
            Err(String::new())
        }
        fn keep_exactly(&self, _: &Lot, _: &[(RoomAir, Span)]) -> Result<Fate, String> {
            Err(String::new())
        }
        fn heat(&self, _: &Lot, _: &str, _: &RoomAir, _: f64) -> Result<Fate, String> {
            Err(String::new())
        }
        fn seconds_to(&self, _: &Lot, _: &str, _: &RoomAir, _: f64) -> Option<f64> {
            None
        }
        fn burnt(&self, _: &Lot, _: &PlacePhysics, _: Span) -> Result<Fate, String> {
            Err(String::new())
        }
    }

    #[test]
    fn food_is_asked_for_in_the_air_of_each_look() {
        let mut e = home(false);
        let airs = Arc::new(Airs::default());
        e.or.matter = Some(airs.clone());
        let now = e.st.now;
        run_errands(e.food_ahead(now), 1);
        let asked = airs.0.lock().unwrap();
        let (_, p) =
            e.st.people
                .iter()
                .find(|(_, p)| !p.econ.larder.0.is_empty())
                .unwrap();
        for at in looks(now).skip(1) {
            let air = we_sim::sky::room_air(&e.st, &e.or, p.core.site, p.ext.home, at).unwrap();
            assert!(asked.contains(&air), "{at:?}");
        }
    }

    /// Notes the years for which it is asked.
    #[derive(Default)]
    struct Years(std::cell::RefCell<Vec<i64>>);

    impl PolityOracle for Years {
        fn facts(&self, _: PolityId, _: i64) -> Result<PolityFacts, PolityUnavailable> {
            unreachable!("no country is told")
        }
        fn site_guard(&self, _: SiteId, _: i64) -> Result<u64, PolityUnavailable> {
            Ok(0)
        }
        fn site_people(&self, _: SiteId, year: i64) -> Result<Option<u64>, PolityUnavailable> {
            self.0.borrow_mut().push(year);
            Ok(None)
        }
    }

    #[test]
    fn at_a_new_year_the_countries_are_asked_for_the_old_one_first() {
        let mut e = home(false);
        let years = Arc::new(Years::default());
        e.or.polity = Some(years.clone());
        let old = e.st.now.year();
        while e.st.now.year() == old {
            e.st.now = e.st.now + Span::minutes(60);
        }
        e.ask_countries();
        assert_eq!(*years.0.borrow(), [old, old + 1]);
    }

    #[test]
    fn an_exact_answer_is_the_same_whoever_asked_first() {
        let e = home(false);
        let site = e.st.sites.iter().next().unwrap().0;
        let air = we_sim::sky::room_air(&e.st, &e.or, site, None, e.st.now).unwrap();
        let lots = e.st.people.iter().flat_map(|(_, p)| p.econ.larder.0.iter());
        let (port, other) = (e.matter_port().unwrap(), e.matter_port().unwrap());
        for lot in lots.take(4) {
            let cells = [(air, Span::minutes(50))];
            let asked = std::thread::scope(|s| {
                let runs = [0, 1].map(|_| s.spawn(|| port.keep_exactly(lot, &cells)));
                runs.map(|r| r.join().unwrap().unwrap())
            });
            let alone = other.keep_exactly(lot, &cells).unwrap();
            assert_eq!(asked, [alone.clone(), alone]);
        }
    }
}
