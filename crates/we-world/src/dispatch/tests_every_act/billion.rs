//! A thousand million cases and no two the same, and lives of some dozens of acts beside them. It is on no list of tests: one command
//! starts it, stops it and lets it go on where it was (scripts/billion.py, which keeps the count, the clock and the files; here
//! a block of cases is worked out by its number). Without an order from there it goes a few steps of its way, so that the
//! everyday run knows that it still works.
//!
//! The list: every class of act, about nothing, another person, food in the store or a thing, with a second thing in a second role,
//! by a body in every condition, in every weather, light and place, in several homes and on several grounds. A case is a number in
//! that list; the numbers are gone through in a mixed order that visits each once (`nth_of`) and not by remembering what was seen.
mod alike;
mod life;

use super::super::tests::{native_planet, people_of};
use super::millions::{condition, mixed, native, PEOPLES};
use super::*;
use std::cell::{Cell, RefCell};
use std::panic::{catch_unwind, AssertUnwindSafe};
use we_contracts::control::{Choice, Intent, OutcomeView};
use we_contracts::effect::{FoodAt, Party};
use we_contracts::env::PlacePhysics;
use we_contracts::items::Item;
use we_contracts::keys::SpecKey;
use we_contracts::larder::Lot;
use we_contracts::lump::Lump;
use we_contracts::makeup;
use we_contracts::scales::{ItemKind, ItemSize, ItemState, PlaceSlot};
use we_core::id::{EventSeq, PlaceId};
use we_core::time::{Instant, Span};
use we_sim::gear;
use we_sim::oracles::{Fate, MatterOracle, RoomAir, WeatherSample};

/// The ready balances of the borders between the layers.
#[allow(dead_code)]
#[path = "../../../../we-invariants/tests/borders/common.rs"]
mod borders;

/// Each class is asked about so many states of one home on one ground before the next home is taken, and then one life is lived there.
const STATES: u64 = 64;
/// Of the allowed acts one in so many is done.
const DONE_OF: u64 = 16;
/// Of the states one in so many is asked twice, and the world is weighed before and after.
const TWICE_OF: u64 = 8;

/// Homes differ in who lives there, what his body is like, his tongue, his trade and his house.
const HOMES: [u64; 6] = [70, 71, 72, 73, 74, 75];
/// What his body is like. Left out, for the judge gives a healthy one the same answers: hungry, sitting, kneeling.
const BODIES: [&str; 18] = [
    "healthy",
    "tired",
    "sleepless",
    "wasted",
    "thirsty",
    "parched",
    "drunk",
    "hurt_hand",
    "hurt_hands",
    "hurt_leg",
    "numb_hands",
    "lying",
    "asleep",
    "unconscious",
    "full_hands",
    "of 5 years",
    "of 78 years",
    "illiterate",
];
/// What another person is like; a child, a drunken and a lame one are to the judge as a healthy one.
const OTHERS: [&str; 3] = ["healthy", "asleep", "unconscious"];
/// Light outdoors, lx; a full moon is to the judge as a night under cloud.
const LIGHT: [f64; 2] = [10_000.0, 0.0];
const PLACES: [&str; 4] = ["home", "street", "market", "field"];
const SECOND: [Role; 3] = [Role::Instrument, Role::Material, Role::Destination];
const STATES_OF_A_THING: [ItemState; 4] = [
    ItemState::Whole,
    ItemState::Broken,
    ItemState::Wet,
    ItemState::Lit,
];
/// Where a thing is.
const AT: [&str; 3] = ["hand", "bag", "beside"];

/// Name, air in C, rain and snow in mm/h, wind in m/s; a heat of 42 C is to the judge as mild air.
const WEATHERS: [(&str, f64, f64, f64, f64); 5] = [
    ("mild", 16.0, 0.0, 0.0, 2.0),
    ("frost", -20.0, 0.0, 0.0, 2.0),
    ("rain", 12.0, 8.0, 0.0, 4.0),
    ("snow", -3.0, 3.0, 3.0, 4.0),
    ("storm", 10.0, 12.0, 0.0, 28.0),
];

/// Everything a case can be about, by name: what the world has a row for.
fn names() -> &'static [&'static str] {
    static ALL: std::sync::OnceLock<Vec<&'static str>> = std::sync::OnceLock::new();
    ALL.get_or_init(|| {
        let gear = gear::CATALOG.iter().map(|s| s.key);
        let other = gear::MASS_KG.iter().map(|(name, _)| *name);
        let vessels = we_space::items::CAPACITY_L.iter().map(|(name, _)| *name);
        let stuffs = makeup::data().specs.keys().map(String::as_str);
        let wares = we_mind::person::trades::wares().keys().map(SpecKey::as_str);
        let all = gear.chain(other).chain(vessels).chain(stuffs).chain(wares);
        let all: BTreeSet<&str> = all.map(gear::alias).collect();
        all.into_iter().collect()
    })
}

fn foods() -> &'static [&'static str] {
    static ALL: std::sync::OnceLock<Vec<&'static str>> = std::sync::OnceLock::new();
    ALL.get_or_init(|| {
        let all = makeup::data().specs.keys().map(String::as_str);
        all.filter(|s| makeup::is_food(s)).collect()
    })
}

/// A new thing of this name, his own, as the world makes it.
pub(super) fn thing(h: &mut Home, name: &str) -> ItemId {
    let row = gear::spec(name);
    let kind = match (row, name) {
        (Some(row), _) => gear::item_kind(row),
        (_, "note" | "letter" | "document" | "book" | "notebook" | "ledger") => ItemKind::Text,
        (_, "coin") => ItemKind::Money,
        _ if we_space::items::capacity_l(name).is_some() => ItemKind::Container,
        _ if makeup::is_food(name) => ItemKind::Food,
        _ => ItemKind::Misc,
    };
    let known = we_space::items::mass_of(name);
    let kg = gear::mass_kg(name).or(known.map(|k| k.0)).unwrap_or(1.0);
    let size = row.map(|s| gear::item_slot(s).1).or(known.map(|k| k.1));
    let (me, st) = (ActorId::Person(h.who), &mut h.e.st);
    let at = ItemAt::Person {
        slot: PersonSlot::Bag,
        holder: me,
    };
    let (spec, size) = (SpecKey::new(name).unwrap(), size.unwrap_or(ItemSize::Small));
    let id = st
        .items
        .create(&mut st.ids, kind, spec, kg, size, at, Some(me));
    if let Some(row) = row {
        st.items.get_mut(id).unwrap().grips = row.grips;
    }
    with_matter(&mut h.e, id);
    id
}

/// The grounds a home stands on: that of the Earth, others (`borders::places`), and a planet with native peoples. The last of them, the
/// plantlike, is left out: the judge gives it the answers of the burrower.
fn grounds() -> usize {
    borders::places().len() + PEOPLES.len()
}

/// The things and foods of the list and what stands in a second role, each a row of names that are one to the judge.
struct Rows {
    things: Vec<Vec<usize>>,
    foods: Vec<Vec<usize>>,
    seconds: Vec<(usize, Vec<usize>)>,
}

fn rows() -> &'static Rows {
    static ALL: std::sync::OnceLock<Rows> = std::sync::OnceLock::new();
    /// The rows told, with the numbers of their names, and the names in none of them.
    fn told(rows: &[&str], of: &[&str]) -> (Vec<Vec<usize>>, Vec<usize>) {
        let nth = |name: &str| of.iter().position(|n| *n == name);
        let rows = rows
            .iter()
            .map(|r| r.split(' ').map(|n| nth(n).expect(n)).collect());
        let rows: Vec<Vec<usize>> = rows.collect();
        let rest = (0..of.len()).filter(|n| !rows.iter().flatten().any(|m| m == n));
        let rest = rest.collect();
        (rows, rest)
    }
    fn alone(rows: &[&str], of: &[&str]) -> Vec<Vec<usize>> {
        let (mut rows, rest) = told(rows, of);
        rows.extend(rest.into_iter().map(|n| vec![n]));
        rows
    }
    ALL.get_or_init(|| {
        let seconds = alike::SECONDS.iter().enumerate().flat_map(|(role, rows)| {
            let (mut rows, rest) = told(rows, names());
            rows.push(rest);
            rows.into_iter().map(move |names| (role, names))
        });
        Rows {
            things: alone(alike::THINGS, names()),
            foods: alone(alike::FOODS, foods()),
            seconds: seconds.collect(),
        }
    })
}

/// What an act is done to.
#[derive(Clone, Copy, Debug, PartialEq)]
enum What {
    Nothing,
    /// Somebody in this condition (`OTHERS`).
    Other(usize),
    /// Food in the store of the home.
    Stored(usize),
    Thing {
        name: usize,
        at: usize,
        state: usize,
    },
}

/// What stands in a second role.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Second {
    None,
    Thing(usize, usize),
    /// The other person gets it.
    Recipient,
}

/// Everything about a case but its class.
#[derive(Clone, Copy, Debug)]
struct State {
    home: usize,
    ground: usize,
    body: usize,
    light: usize,
    weather: usize,
    fire: bool,
    place: usize,
    what: What,
    second: Second,
}

/// The three parts of the list. Each block of states is of one of them, and a part is gone through by itself: the few cases
/// without a thing would be lost among the many with two.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Part {
    /// About nothing, another or food in the store.
    Bare,
    One,
    Two,
}

/// The blocks go round these.
const ROUND: [Part; 4] = [Part::Bare, Part::One, Part::Two, Part::Two];

/// Takes the lowest digit of a number in this base off.
fn digit(n: &mut u64, base: usize) -> usize {
    let base = base as u64;
    let d = *n % base;
    *n /= base;
    d as usize
}

impl Part {
    /// The sizes of what it is about and of the second role.
    fn sizes(self) -> (usize, usize) {
        let things = rows().things.len() * AT.len() * STATES_OF_A_THING.len();
        match self {
            Part::Bare => (1 + OTHERS.len() + rows().foods.len(), 1),
            Part::One => (things, 1),
            Part::Two => (things, 1 + rows().seconds.len()),
        }
    }

    /// So many states it has in one home on one ground.
    fn states(self) -> u64 {
        let (what, second) = self.sizes();
        let around = BODIES.len() * LIGHT.len() * WEATHERS.len() * 2 * PLACES.len();
        around as u64 * what as u64 * second as u64
    }

    fn state(self, home: usize, ground: usize, nth: u64) -> State {
        let n = &mut { nth };
        // Every name of a row has its turn.
        let one = |row: &[usize]| row[mixed(nth) as usize % row.len()];
        let (whats, seconds) = self.sizes();
        let (body, light) = (digit(n, BODIES.len()), digit(n, LIGHT.len()));
        let (weather, fire) = (digit(n, WEATHERS.len()), digit(n, 2) == 1);
        let place = digit(n, PLACES.len());
        let (what, second) = (digit(n, whats), digit(n, seconds));
        let what = match self {
            Part::Bare if what == 0 => What::Nothing,
            Part::Bare if what <= OTHERS.len() => What::Other(what - 1),
            Part::Bare => What::Stored(one(&rows().foods[what - 1 - OTHERS.len()])),
            _ => {
                let n = &mut { what as u64 };
                let (at, state) = (digit(n, AT.len()), digit(n, STATES_OF_A_THING.len()));
                let name = one(&rows().things[*n as usize]);
                What::Thing { name, at, state }
            }
        };
        let second = match second {
            _ if self != Part::Two => Second::None,
            0 => Second::Recipient,
            n => {
                let (role, row) = &rows().seconds[n - 1];
                Second::Thing(*role, one(row))
            }
        };
        State {
            home,
            ground,
            body,
            light,
            weather,
            fire,
            place,
            what,
            second,
        }
    }
}

/// The number at place `at` of a mixed order of 0..`size` that has each of them once: a network of four rounds on the next power of
/// four, gone through again while it leaves the range.
fn nth_of(at: u64, size: u64, key: u64) -> u64 {
    assert!(at < size, "{at} of {size}");
    let half = (64 - (size - 1).leading_zeros()).div_ceil(2).max(1);
    let low = (1_u64 << half) - 1;
    let mut n = at;
    loop {
        let (mut l, mut r) = (n >> half, n & low);
        for round in 0..4 {
            (l, r) = (r, l ^ (mixed(r ^ mixed(key ^ (round << 56))) & low));
        }
        n = (l << half) | r;
        if n < size {
            return n;
        }
    }
}

/// So many blocks go before every home has stood on every ground in every part.
fn lands() -> u64 {
    (HOMES.len() * grounds()) as u64
}

/// The states of a block, in their order.
fn block(nth: u64) -> impl Iterator<Item = State> {
    let round = ROUND.len() as u64;
    let part = ROUND[(nth % round) as usize];
    // The how-manyeth block of its part this is.
    let same = |to: u64| ROUND[..to as usize].iter().filter(|p| **p == part).count() as u64;
    let of_part = nth / round * same(round) + same(nth % round);
    let (land, first) = (of_part % lands(), of_part / lands() * STATES);
    let (home, ground) = (land as usize % HOMES.len(), land as usize / HOMES.len());
    (first..first + STATES).map(move |at| {
        let key = mixed(land * round + ROUND.iter().position(|p| *p == part).unwrap() as u64);
        part.state(home, ground, nth_of(at, part.states(), key))
    })
}

impl State {
    fn words(&self) -> String {
        let what = match self.what {
            What::Nothing => "nothing".to_string(),
            What::Other(how) => format!("somebody {}", OTHERS[how]),
            What::Stored(food) => format!("{} in the store", foods()[food]),
            What::Thing { name, at, state } => {
                format!(
                    "{:?} {} ({})",
                    STATES_OF_A_THING[state],
                    names()[name],
                    AT[at]
                )
            }
        };
        let second = match self.second {
            Second::None => String::new(),
            Second::Recipient => ", recipient the other".to_string(),
            Second::Thing(role, name) => format!(", {:?} {}", SECOND[role], names()[name]),
        };
        let fire = if self.fire { ", a fire" } else { "" };
        format!(
            "{what}{second}; {} at {} by {} lx in {}{fire}; home {} on {}",
            BODIES[self.body],
            PLACES[self.place],
            LIGHT[self.light],
            WEATHERS[self.weather].0,
            HOMES[self.home],
            ground_name(self.ground),
        )
    }
}

fn ground_name(ground: usize) -> String {
    let others = borders::places();
    match ground {
        0 => "the Earth".to_string(),
        n if n <= others.len() => others[n - 1].0.to_string(),
        n => format!("a planet of the {}", PEOPLES[n - 1 - others.len()].1),
    }
}

/// A home on its ground, and how it was before anything was done there.
struct Bench {
    h: Home,
    store: MemStore,
    st: we_sim::WorldState,
    sessions: BTreeMap<ControllerId, crate::control::Session>,
    acts_ext: crate::dispatch::ActsExt,
    cfg: crate::config::EngineConfig,
    /// Without the classes that nothing in the world can carry out: their answer hangs on nothing.
    classes: Vec<ClassId>,
    /// The body and the birth of who is of so many years.
    bodies: BTreeMap<&'static str, (we_body::body::Body, Instant)>,
    places: Vec<PlaceId>,
    ground: usize,
    laws: Laws,
    /// The lightest and the darkest hour where the sky makes the light.
    hours: Option<[Instant; 2]>,
}

/// What an act at work hangs on (`Bench::stands`), and the last row of the log then.
struct Stands {
    flames: [bool; 2],
    light: bool,
    awake: bool,
    row: EventSeq,
}

/// What the judge is asked about.
struct Asked {
    people: Vec<ActorId>,
    things: Vec<ItemId>,
    roles: Vec<(Role, TargetRef)>,
    stored: Option<(FoodAt, SpecKey)>,
}

impl Asked {
    fn frame(&self, cls: &ClassId) -> ActFrame {
        let fills = self.roles.iter();
        ActFrame {
            cls: cls.clone(),
            lemma: None,
            roles: fills
                .map(|(r, t)| (*r, RoleFill::Entity(t.clone())))
                .collect(),
            unbound: Vec::new(),
            source: FrameSource::Menu,
        }
    }

    fn keys(&self) -> Vec<(Role, HKey)> {
        if let Some((at, food)) = &self.stored {
            let no = makeup::spec_no(food.as_str()).unwrap();
            return vec![(Role::Patient, HKey::Lot { at: *at, no })];
        }
        let key = |t: &TargetRef| match t {
            TargetRef::Actor(a) => HKey::Actor(*a),
            TargetRef::Item(i) => HKey::Item(*i),
            other => panic!("{other:?}"),
        };
        self.roles.iter().map(|(r, t)| (*r, key(t))).collect()
    }
}

impl Bench {
    fn new(home: usize, ground: usize) -> Bench {
        let mut cfg = crate::config::EngineConfig::bare();
        let others = borders::places();
        if let Some((_, place, _)) = ground.checked_sub(1).and_then(|n| others.get(n)) {
            cfg.bare_place = *place;
        }
        let mut h = home_on(HOMES[home], cfg);
        let people = ground.checked_sub(1 + others.len());
        let hours = people.map(|n| native(&mut h, PEOPLES[n].1, planet()));
        let laws = laws_of(ground, own_laws(ground, &mut h.e));
        h.e.or.matter = Some(laws.clone());
        // What was told so far is written down: a life that is saved and opened begins with it.
        h.e.close().unwrap();
        let g = &h.e.graphs[&h.e.st.people.get(h.who).unwrap().core.site];
        let mut aged = h.e.st.clone();
        let bodies = [("of 5 years", 5.0), ("of 78 years", 78.0)].map(|(name, years)| {
            let site = aged.people.get(h.who).unwrap().core.site;
            let mut init = we_sim::PersonInit::new(name, site);
            init.age = Some(years);
            let (id, _) = aged.add_person(&h.e.or, init).unwrap();
            let p = aged.people.get(id).unwrap();
            let mut body = p.body.clone().unwrap();
            body.id = ActorId::Person(h.who);
            (name, (body, p.core.born))
        });
        let place = |key: &&str| match *key {
            "home" => g.home_of[&h.who],
            key => g.keys[key],
        };
        Bench {
            places: PLACES.iter().map(place).collect(),
            store: h.e.record.store().clone(),
            st: h.e.st.clone(),
            sessions: h.e.sessions.clone(),
            acts_ext: h.e.acts_ext.clone(),
            cfg: h.e.cfg.clone(),
            classes: h.e.acts.classes.clone(),
            bodies: bodies.into_iter().collect(),
            ground,
            laws,
            hours,
            h,
        }
    }

    /// Everything is as it was before anything was done.
    fn anew(&mut self) {
        let e = &mut self.h.e;
        e.st = self.st.clone();
        e.sessions = self.sessions.clone();
        e.acts_ext = self.acts_ext.clone();
        e.cfg = self.cfg.clone();
        e.record.clear_pending();
        *e.seen.lock().unwrap() = Default::default();
    }

    /// The world as it was saved after it was made, with laws that nobody has asked yet: what comes of a life hangs on its number alone.
    fn opened(&mut self) {
        let model = self.h.e.or.model.take();
        self.h.e = Engine::open(self.store.clone(), None).unwrap();
        self.h.e.or.model = model;
        self.h.e.or.matter = Some(own_laws(self.ground, &mut self.h.e));
    }

    /// A life went on in it, and its log has rows of that now.
    fn reopened(&mut self) {
        self.opened();
        self.h.e.or.matter = Some(self.laws.clone());
        self.anew();
    }

    /// Brings the home into this state.
    fn set(&mut self, s: &State) -> Asked {
        self.anew();
        let (_, air_c, precip_mm_h, snow_mm_h, wind_m_s) = WEATHERS[s.weather];
        let w = WeatherSample {
            air_c,
            rh: 0.6,
            wind_m_s,
            cloud: 0.4,
            precip_mm_h,
            snow_mm_h,
            fog: false,
        };
        let h = &mut self.h;
        h.e.cfg.bare_weather = Some(w);
        h.e.or.weather = Some(Arc::new(crate::genesis::ConstWeather(w)));
        h.e.cfg.bare_lux = Some(LIGHT[s.light]);
        h.e.or.bare_lux = h.e.cfg.bare_lux;
        if let Some([day, night]) = self.hours {
            h.e.st.now = if s.light == 0 { day } else { night };
        }
        let here = self.places[s.place];
        for who in [h.who, h.other] {
            assert!(crate::engine::put(&mut h.e.st, ActorId::Person(who), here));
        }
        if s.fire {
            put_fire(&mut h.e, h.who, here, true);
        }
        let (me, other) = (h.who, h.other);
        match self.bodies.get(BODIES[s.body]) {
            Some((body, born)) => {
                let p = h.e.st.people.get_mut(me).unwrap();
                (p.body, p.core.born) = (Some(body.clone()), *born);
            }
            None => condition(h, me, BODIES[s.body]),
        }
        let mut asked = Asked {
            people: Vec::new(),
            things: Vec::new(),
            roles: Vec::new(),
            stored: None,
        };
        match s.what {
            What::Nothing => {}
            What::Other(how) => {
                condition(h, other, OTHERS[how]);
                let other = ActorId::Person(other);
                asked.people.push(other);
                asked.roles.push((Role::Patient, TargetRef::Actor(other)));
            }
            What::Stored(food) => {
                let food = SpecKey::new(foods()[food]).unwrap();
                let purse = we_sim::household::purse_head(&h.e.st, me).unwrap_or(me);
                let now = h.e.st.now;
                let larder = &mut h.e.st.people.get_mut(purse).unwrap().econ.larder;
                if !larder.0.iter().any(|lot| lot.spec == food) {
                    larder.put(Lot {
                        lump: Lump::of_spec(food.as_str(), 2.0, None, now).unwrap(),
                        spec: food.clone(),
                        pieces: 2.0,
                        along_h: None,
                    });
                }
                asked.stored = Some((FoodAt::Of(Party::Person(purse)), food));
            }
            What::Thing { name, at, state } => {
                let id = thing(h, names()[name]);
                let now = h.e.st.now;
                let it: &mut Item = h.e.st.items.get_mut(id).unwrap();
                it.state = STATES_OF_A_THING[state];
                match it.state {
                    ItemState::Wet => it.soak = Some(0.2 * it.mass_kg),
                    ItemState::Lit => it.lit_since = Some(now),
                    _ => {}
                }
                match AT[at] {
                    "hand" => put(&mut h.e, id, me, PersonSlot::Hand),
                    "bag" => {}
                    _ => {
                        it.at = ItemAt::Place {
                            slot: PlaceSlot::Place,
                            holder: here,
                            pos: None,
                        }
                    }
                }
                asked.things.push(id);
                asked.roles.push((Role::Patient, TargetRef::Item(id)));
            }
        }
        match s.second {
            Second::None => {}
            Second::Recipient => {
                let other = ActorId::Person(other);
                asked.people.push(other);
                asked.roles.push((Role::Recipient, TargetRef::Actor(other)));
            }
            Second::Thing(role, name) => {
                let id = thing(h, names()[name]);
                asked.things.push(id);
                asked.roles.push((SECOND[role], TargetRef::Item(id)));
            }
        }
        asked
    }

    /// What the judge of a menu says to the classes of these numbers, one after another.
    fn judge(
        &mut self,
        asked: &Asked,
        from: usize,
        end: usize,
        mut each: impl FnMut(usize, &ClassId, Result<f64, RefuseReason>),
    ) {
        let classes = self.classes[from..end].to_vec();
        self.judge_of(asked, classes.iter(), |n, cls, may| {
            each(from + n, cls, may)
        });
    }

    /// What an act at work hangs on besides what it is about, as it is now: looked up in the world itself and not asked of the judge.
    /// A flame and a burning thing where he is, light enough for his eyes, and that he is awake.
    fn stands(&self) -> Stands {
        let (e, who) = (&self.h.e, self.h.who);
        let here = we_sim::agents::where_at(&e.st, who, e.st.now);
        let fire = here.and_then(|here| we_sim::fires::fire_at(&e.st, here));
        let beside = here.into_iter().flat_map(|here| e.st.items.at_place(here));
        let mut near = beside.chain(e.st.items.on(ActorId::Person(who)));
        let body = e.st.people.get(who).and_then(|p| p.body.as_ref());
        Stands {
            flames: [
                fire.is_some_and(|f| f.lit()),
                near.any(|i| i.state == ItemState::Lit),
            ],
            light: e.light_enough(who, e.act_lux(who)),
            awake: body.is_some_and(|b| b.vit.conscious() && !b.asleep()),
            row: e.head(),
        }
    }

    /// Whether it was the world that broke off an act he had begun, when all stood as it `stood`: what it was about is no more, by the
    /// hand of another or because he died, or the very thing it is said to lack was there and is gone. Whatever else an act is
    /// broken off for he could have known before. An act uses a thing up when it begins or when it is done: what is used up in
    /// between another took.
    fn stopped_by_the_world(&self, asked: &Asked, stood: &Stands, told: &OutcomeView) -> bool {
        if told.feel != Feel::Stopped {
            return false;
        }
        let (e, now) = (&self.h.e, self.stands());
        let dead = |a: &ActorId| {
            let p = a.person().and_then(|p| e.st.people.get(p));
            p.is_some_and(|p| !p.core.alive)
        };
        let gone = |i: &&ItemId| e.st.items.get(**i).is_none();
        if asked.people.iter().any(dead) {
            return true;
        }
        if let Some(thing) = asked.things.iter().find(gone) {
            let rows = e.god().events(EventSeq(stood.row.0 + 1), now.row).unwrap();
            let mut rows = rows.iter().filter_map(|(_, ev)| ev.decode().unwrap());
            return rows.any(|row| used_up(&row).contains(thing));
        }
        match told.refusal {
            Some(RefuseReason::PlaceNoFire) => {
                (stood.flames.iter().zip(now.flames)).any(|(was, is)| *was && !is)
            }
            Some(RefuseReason::PlaceDark) => stood.light && !now.light,
            Some(RefuseReason::BodyDown) => stood.awake && !now.awake,
            _ => false,
        }
    }

    fn judge_of<'a>(
        &mut self,
        asked: &Asked,
        classes: impl Iterator<Item = &'a ClassId>,
        mut each: impl FnMut(usize, &ClassId, Result<f64, RefuseReason>),
    ) {
        let (e, who) = (&mut self.h.e, self.h.who);
        let classes = classes.enumerate();
        if let Some((at, food)) = &asked.stored {
            for (n, cls) in classes {
                let may = e.judge_stored(who, cls, *at, food);
                each(n, cls, may.map(|m| m.seconds()));
            }
            return;
        }
        let look = e.look_about(who, &asked.people, &asked.things, None);
        let look = look.unwrap();
        for (n, cls) in classes {
            let may = e.judge_free(who, &look, &asked.frame(cls));
            each(n, cls, may.map(|m| m.seconds()));
        }
    }
}

/// The things a row of the log uses up.
fn used_up(row: &we_sim::SimEvent) -> Vec<ItemId> {
    use we_contracts::effect::Effect;
    let we_sim::SimEvent::Applied { effect, .. } = row else {
        return Vec::new();
    };
    match effect.as_ref() {
        Effect::ConsumeItem { item, .. } => vec![*item],
        Effect::ItemMade { spec, .. } => spec.from.clone(),
        _ => Vec::new(),
    }
}

type Laws = Arc<dyn MatterOracle>;

/// The laws of matter where nobody knows how long a food cooks. To find that out in air so thin that water boils hardly hotter than food is
/// done takes the laws more than ten minutes for one food, and the whole list would wait for it.
struct NoTimes(Laws);

impl MatterOracle for NoTimes {
    fn keep(&self, lot: &Lot, air: &RoomAir, long: Span) -> Result<Fate, String> {
        self.0.keep(lot, air, long)
    }
    fn keep_exactly(&self, lot: &Lot, cells: &[(RoomAir, Span)]) -> Result<Fate, String> {
        self.0.keep_exactly(lot, cells)
    }
    fn heat(&self, lot: &Lot, way: &str, air: &RoomAir, seconds: f64) -> Result<Fate, String> {
        self.0.heat(lot, way, air, seconds)
    }
    fn seconds_to(&self, _: &Lot, _: &str, _: &RoomAir, _: f64) -> Option<f64> {
        None
    }
    fn burnt(&self, lot: &Lot, place: &PlacePhysics, long: Span) -> Result<Fate, String> {
        self.0.burnt(lot, place, long)
    }
}

/// The ground with that air, by its number among `lands`.
fn no_times(ground: usize) -> bool {
    let place = ground.checked_sub(1);
    place.and_then(|n| borders::places().get(n).map(|p| p.0)) == Some("light, thin air")
}

/// Its own laws for a home on this ground.
fn own_laws(ground: usize, e: &mut Engine<MemStore>) -> Laws {
    let own = e.or.matter.take().unwrap();
    if no_times(ground) {
        return Arc::new(NoTimes(own));
    }
    own
}

/// The laws of matter of a ground, one book for all homes on it: what somebody knows of cooking is thrown away when other laws are
/// asked, though they be the same. Homes on unlike grounds have a book each, for a book keeps what it worked out in one air for the
/// airs near it.
fn laws_of(ground: usize, own: Laws) -> Laws {
    static ALL: std::sync::Mutex<BTreeMap<usize, Laws>> = std::sync::Mutex::new(BTreeMap::new());
    let mut all = ALL.lock().unwrap_or_else(|e| e.into_inner());
    all.entry(ground).or_insert(own).clone()
}

fn planet() -> &'static Arc<we_cosmos::PlanetModel> {
    static ONE: std::sync::OnceLock<Arc<we_cosmos::PlanetModel>> = std::sync::OnceLock::new();
    ONE.get_or_init(|| {
        let all = PEOPLES.iter().map(|(id, plan)| people_of(*id, plan));
        native_planet(all.collect())
    })
}

thread_local! {
    /// Where the last panic of this thread was and what it said.
    static PANIC: RefCell<String> = const { RefCell::new(String::new()) };
}

/// A panic is a fault like any other here: it is noted and not printed.
fn note_panics() {
    std::panic::set_hook(Box::new(|info| {
        PANIC.with(|p| *p.borrow_mut() = info.to_string().replace('\n', " "));
    }));
}

/// What the block came to, in numbers and faults; a fault is counted by its cause, and the first of each tells where it was.
#[derive(Default, serde::Serialize)]
struct Found {
    block: u64,
    cases: u64,
    allowed: u64,
    done: u64,
    /// Steps of lives.
    steps: u64,
    faults: Vec<Fault>,
}

#[derive(serde::Serialize)]
struct Fault {
    /// The act, the code and the position: what makes two faults one.
    cause: [String; 3],
    times: u64,
    /// The number that brings it again, `case N` or `life N`.
    again: String,
    words: String,
}

impl Found {
    fn fault(&mut self, cause: [String; 3], again: String, words: String) {
        match self.faults.iter_mut().find(|f| f.cause == cause) {
            Some(f) => f.times += 1,
            None => self.faults.push(Fault {
                cause,
                times: 1,
                again,
                words,
            }),
        }
    }
}

/// How the thing and the body are, for the cause of a fault.
fn position(s: &State) -> String {
    let what = match s.what {
        What::Nothing => "nothing",
        What::Other(_) => "somebody",
        What::Stored(_) => "in the store",
        What::Thing { at, .. } => AT[at],
    };
    let second = match s.second {
        Second::None => "",
        Second::Recipient => " for the other",
        Second::Thing(..) => " with a second thing",
    };
    format!("{what}{second}")
}

/// The homes this thread has made.
#[derive(Default)]
struct Benches(BTreeMap<(usize, usize), Bench>);

impl Benches {
    fn of(&mut self, s: &State) -> &mut Bench {
        let make = || Bench::new(s.home, s.ground);
        self.0.entry((s.home, s.ground)).or_insert_with(make)
    }

    /// A home where something broke is made anew.
    fn broken(&mut self, s: &State) {
        self.0.remove(&(s.home, s.ground));
    }
}

/// All classes in one state from number `first` on. `only`: the one case that is wanted, and its act is done.
fn through(b: &mut Benches, s: &State, first: u64, only: Option<usize>, out: &mut Found) {
    let mut from = only.unwrap_or(0);
    let classes = b.of(s).classes.clone();
    let end = only.map_or(classes.len(), |n| n + 1);
    while from < end {
        // The class that is worked out, and whether it is being done.
        let now = Cell::new((from, false));
        let run = catch_unwind(AssertUnwindSafe(|| {
            whole_state(b.of(s), s, first, from, end, &now, only.is_some(), out);
        }));
        let Err(_) = run else { break };
        b.broken(s);
        let (n, doing) = now.get();
        let said = PANIC.with(|p| p.borrow().clone());
        let code = format!("panic {}: {said}", if doing { "doing" } else { "judging" });
        let cause = [classes[n].as_str().to_string(), code, position(s)];
        out.fault(cause, format!("case {}", first + n as u64), s.words());
        // The questions before it are counted and not asked again.
        out.cases += 1;
        from = n + 1;
    }
}

#[allow(clippy::too_many_arguments)]
fn whole_state(
    b: &mut Bench,
    s: &State,
    first: u64,
    from: usize,
    end: usize,
    now: &Cell<(usize, bool)>,
    always: bool,
    out: &mut Found,
) {
    let asked = b.set(s);
    let twice = always || mixed(first).is_multiple_of(TWICE_OF);
    let before = twice.then(|| b.h.e.fingerprint().unwrap());
    let mut answers = Vec::new();
    let mut wrong = Vec::new();
    b.judge(&asked, from, end, |n, _, may| {
        now.set((n, false));
        answers.push((n, may));
        out.cases += 1;
    });
    if twice {
        let mut again = answers.iter();
        b.judge(&asked, from, end, |n, _, may| {
            now.set((n, false));
            if again.next().is_some_and(|(_, one)| *one != may) {
                wrong.push((n, "another answer when asked again"));
            }
        });
        if b.h.e.fingerprint().unwrap() != before.unwrap() {
            wrong.push((from, "the world changed by looking"));
        }
    }
    for (n, may) in &answers {
        let Ok(seconds) = may else { continue };
        out.allowed += 1;
        if !(seconds.is_finite() && *seconds >= 0.0) {
            wrong.push((*n, "a time that is none"));
        }
        if BODIES[s.body] == "unconscious" {
            wrong.push((*n, "allowed to the senseless"));
        }
    }
    let note = |out: &mut Found, b: &Bench, n: usize, code: String| {
        let cause = [b.classes[n].as_str().to_string(), code, position(s)];
        out.fault(cause, format!("case {}", first + n as u64), s.words());
    };
    for (n, code) in wrong {
        note(out, b, n, code.to_string());
    }
    let about = asked.keys();
    let stood = b.h.e.st.clone();
    for (n, may) in &answers {
        if may.is_err() || !(always || mixed(first + *n as u64).is_multiple_of(DONE_OF)) {
            continue;
        }
        now.set((*n, true));
        let cls = b.classes[*n].clone();
        out.done += 1;
        if let Some(why) = refusal(&mut b.h, &cls, &about) {
            note(out, b, *n, format!("refused: {}", code_of(why)));
        }
        b.anew();
        b.h.e.st = stood.clone();
    }
}

fn code_of(why: RefuseReason) -> String {
    serde_json::to_value(why)
        .unwrap()
        .as_str()
        .unwrap()
        .to_string()
}

/// A block: its cases, and a life in the first of its homes.
fn through_block(
    b: &mut Benches,
    nth: u64,
    states: usize,
    steps: Option<usize>,
    tell: bool,
) -> Found {
    let mut out = Found {
        block: nth,
        ..Found::default()
    };
    for (k, s) in block(nth).take(states).enumerate() {
        let classes = b.of(&s).classes.len() as u64;
        let first = (nth * STATES + k as u64) * classes;
        if tell {
            println!("case {first} and on: {}", s.words());
        }
        through(b, &s, first, None, &mut out);
    }
    let mut say = |said| println!("{said}");
    let say: Option<&mut dyn FnMut(String)> = if tell { Some(&mut say) } else { None };
    life::live(b, nth, steps, say, &mut out);
    out
}

/// What the script orders: `blocks` (their numbers come in, a line of JSON goes out for each), one `case N`, `life N` or `block N`
/// told in words, or `measure N`: what the dimensions do in state
/// N.
fn ordered(order: &str) {
    let mut b = Benches::default();
    let (what, n) = order.split_once(' ').unwrap_or((order, "0"));
    let n: u64 = n.parse().unwrap();
    let mut out = Found::default();
    match what {
        "blocks" => {
            note_panics();
            for line in std::io::stdin().lines() {
                let found = through_block(
                    &mut b,
                    line.unwrap().trim().parse().unwrap(),
                    usize::MAX,
                    None,
                    false,
                );
                println!("\n@{}", serde_json::to_string(&found).unwrap());
            }
            return;
        }
        "case" => {
            let classes = Bench::new(0, 0).classes.len() as u64;
            let (states, cls) = (n / classes, (n % classes) as usize);
            let s = block(states / STATES)
                .nth((states % STATES) as usize)
                .unwrap();
            let bench = b.of(&s);
            let asked = bench.set(&s);
            println!(
                "case {n}: {} about {}",
                bench.classes[cls].as_str(),
                s.words()
            );
            bench.judge(&asked, cls, cls + 1, |_, _, may| {
                println!("the judge says {may:?}")
            });
            note_panics();
            through(&mut b, &s, states * classes, Some(cls), &mut out);
        }
        "block" => {
            note_panics();
            out = through_block(&mut b, n, usize::MAX, None, true);
            println!(
                "{} cases, {} allowed, {} done",
                out.cases, out.allowed, out.done
            );
        }
        "life" => {
            note_panics();
            life::live(
                &mut b,
                n,
                None,
                Some(&mut |said| println!("{said}")),
                &mut out,
            );
        }
        "measure" => {
            let (dimensions, classes) = measured(&mut b, n);
            println!(
                "\n@{}",
                serde_json::json!({ "dimensions": dimensions, "classes": classes })
            );
            return;
        }
        _ => panic!("no such order: {order}"),
    }
    match out.faults.is_empty() {
        true => println!("no fault"),
        false => println!("{}", serde_json::to_string_pretty(&out.faults).unwrap()),
    }
}

/// What one dimension of the list does to the answers in one state: it goes through all its values while the rest stands still.
#[derive(serde::Serialize)]
struct Dimension {
    name: &'static str,
    values: Vec<String>,
    /// A hash of the answers to all classes, for each value: where two values have the same in every state, one of them is idle.
    answers: Vec<String>,
    /// How many different answers each class gave.
    kinds: Vec<usize>,
}

/// The dimensions in the state of this number, and the answers each class gave at all.
fn measured(b: &mut Benches, k: u64) -> (Vec<Dimension>, Vec<BTreeSet<String>>) {
    type Change = fn(&mut State, usize);
    fn all(names: &[&str]) -> Vec<String> {
        names.iter().map(|n| n.to_string()).collect()
    }
    let seconds = (0..SECOND.len() * names().len()).map(|n| {
        let (role, name) = (SECOND[n % SECOND.len()], names()[n / SECOND.len()]);
        format!("{role:?} {name}")
    });
    let seconds = ["none", "Recipient"]
        .map(String::from)
        .into_iter()
        .chain(seconds);
    let thing_is = (0..AT.len() * STATES_OF_A_THING.len())
        .map(|v| format!("{} {:?}", AT[v % AT.len()], STATES_OF_A_THING[v / AT.len()]));
    let dimensions: [(&str, Vec<String>, Change); 12] = [
        (
            "home",
            HOMES.iter().map(u64::to_string).collect(),
            |s, v| s.home = v,
        ),
        (
            "ground",
            (0..grounds()).map(ground_name).collect(),
            |s, v| s.ground = v,
        ),
        ("body", all(&BODIES), |s, v| s.body = v),
        (
            "light",
            LIGHT.iter().map(f64::to_string).collect(),
            |s, v| s.light = v,
        ),
        (
            "weather",
            WEATHERS.iter().map(|w| w.0.to_string()).collect(),
            |s, v| s.weather = v,
        ),
        ("fire", all(&["no", "yes"]), |s, v| s.fire = v == 1),
        ("place", all(&PLACES), |s, v| s.place = v),
        ("another is", all(&OTHERS), |s, v| s.what = What::Other(v)),
        ("food in store", all(foods()), |s, v| {
            s.what = What::Stored(v)
        }),
        ("thing", all(names()), |s, v| {
            if let What::Thing { name, .. } = &mut s.what {
                *name = v;
            }
        }),
        ("thing is", thing_is.collect(), |s, v| {
            if let What::Thing { at, state, .. } = &mut s.what {
                (*at, *state) = (v % AT.len(), v / AT.len());
            }
        }),
        ("second", seconds.collect(), |s, v| {
            s.second = match v {
                0 => Second::None,
                1 => Second::Recipient,
                n => Second::Thing((n - 2) % SECOND.len(), (n - 2) / SECOND.len()),
            }
        }),
    ];
    let round = ROUND.len() as u64;
    let mut of_class = Vec::new();
    let mut out = Vec::new();
    for (name, values, change) in dimensions {
        let part = match name {
            "another is" | "food in store" => Part::Bare,
            "second" => Part::One,
            _ => ROUND[1 + k as usize % 2],
        };
        let of = ROUND.iter().position(|p| *p == part).unwrap() as u64;
        let mut s = block(of + round * (97 * k + 13)).next().unwrap();
        let mut told: Vec<Vec<String>> = Vec::new();
        for v in 0..values.len() {
            change(&mut s, v);
            let bench = b.of(&s);
            let asked = bench.set(&s);
            let mut said = Vec::new();
            let end = bench.classes.len();
            bench.judge(&asked, 0, end, |_, _, may| said.push(format!("{may:?}")));
            told.push(said);
        }
        let classes = told[0].len();
        of_class.resize_with(classes, BTreeSet::new);
        let of = |cls: usize| told.iter().map(|t| t[cls].clone()).collect::<BTreeSet<_>>();
        out.push(Dimension {
            name,
            answers: told
                .iter()
                .map(|t| we_core::canon::hash128(t.join(";").as_bytes()).hex())
                .collect(),
            kinds: (0..classes).map(|cls| of(cls).len()).collect(),
            values,
        });
        for (cls, all) in of_class.iter_mut().enumerate() {
            all.extend(of(cls));
        }
    }
    (out, of_class)
}

/// Each number of the list is gone through once, whatever the size, and a block is worked out as it is in the long run: with the
/// order of the script in WE_BILLION this is the long run.
#[test]
fn a_block_of_the_billion_is_worked_out_by_its_number() {
    if let Ok(order) = std::env::var("WE_BILLION") {
        return ordered(&order);
    }
    for size in [1, 2, 5, 64, 1_000, 4_097] {
        let all: BTreeSet<u64> = (0..size).map(|at| nth_of(at, size, 7)).collect();
        assert_eq!((all.len() as u64, all.last().unwrap() + 1), (size, size));
    }
    let mut b = Benches::default();
    for nth in 0..ROUND.len() as u64 {
        let found = through_block(&mut b, nth, 2, Some(4), false);
        let classes = b.0.values().next().unwrap().classes.len();
        assert_eq!(found.cases, 2 * classes as u64);
        assert!(found.steps > 0);
    }
}

/// What the judge let him begin goes on to its end, unless the world breaks it off: every act that takes more than a minute, by the
/// fire of the place, beside a burning thing that he does not name and about such a thing; and all that can be done with food. What
/// comes of it, peelings too, comes of other matter.
#[test]
fn an_act_that_was_let_begin_is_broken_off_by_the_world_alone() {
    let mut b = Bench::new(0, 0);
    let no = |name: &str| names().iter().position(|n| *n == name).unwrap();
    let thing = |name: &str, at: &str, state: ItemState| What::Thing {
        name: no(name),
        at: AT.iter().position(|a| *a == at).unwrap(),
        state: STATES_OF_A_THING.iter().position(|s| *s == state).unwrap(),
    };
    let burning = |name: &str| thing(name, "beside", ItemState::Lit);
    let turnip = thing("turnip", "hand", ItemState::Whole);
    let (mut ended, mut cut, mut wrong) = (0, 0, Vec::new());
    let second = |name: &str| Second::Thing(0, no(name));
    // The last is what he names: the first thing, the second or nothing.
    for (place, fire, what, second, about) in [
        ("home", false, burning("torch"), Second::None, Some(0)),
        ("home", true, burning("plank"), Second::None, Some(0)),
        ("field", true, burning("knife"), Second::None, None),
        ("home", true, turnip, second("knife"), Some(0)),
        ("home", false, burning("plank"), second("turnip"), Some(1)),
    ] {
        let s = State {
            home: 0,
            ground: 0,
            body: 0,
            light: 0,
            weather: 0,
            fire,
            place: PLACES.iter().position(|p| *p == place).unwrap(),
            what,
            second,
        };
        let ask = |b: &mut Bench| {
            let mut asked = b.set(&s);
            let named = about.map(|n| asked.things[n]);
            asked.things = named.into_iter().collect();
            let patient = |id: ItemId| (Role::Patient, TargetRef::Item(id));
            asked.roles = named.map(patient).into_iter().collect();
            asked
        };
        let asked = ask(&mut b);
        let mut long = Vec::new();
        b.judge(&asked, 0, b.classes.len(), |_, cls, may| {
            let food = second != Second::None && cls.as_str().starts_with("food.");
            if may.is_ok_and(|s| food || s > 60.0) {
                long.push(cls.clone());
            }
        });
        for cls in long {
            let asked = ask(&mut b);
            let (c, frame) = (b.h.c, frame_of(&mut b.h, &cls, &asked.keys()));
            let mut books = life::Books::default();
            books.look(&b.h.e);
            let had = borders::things(&b.h.e.st);
            let intent = Intent {
                choice: Choice::Free(frame),
                ..Intent::wait()
            };
            assert_eq!(b.h.e.submit(c, intent).unwrap(), []);
            let stood = b.stands();
            b.h.e.run_until_decision(Span::hours(1)).unwrap();
            let mut amiss = Vec::new();
            for x in b.h.e.sessions[&c].inbox.results.clone() {
                let Some(why) = x.refusal else {
                    ended += usize::from(x.feel != Feel::Stopped);
                    continue;
                };
                if !lost_to_another(&cls, false, why) && !b.stopped_by_the_world(&asked, &stood, &x)
                {
                    amiss.push(code_of(why));
                }
            }
            let books = books.look(&b.h.e).into_iter();
            amiss.extend(books.map(|(code, said)| format!("{code}: {said}")));
            let is = borders::things(&b.h.e.st);
            cut += is
                .iter()
                .filter(|(id, n)| *n == "peelings" && !had.contains_key(id))
                .count();
            wrong.extend(
                amiss
                    .iter()
                    .map(|a| format!("{}: {a} ({})", cls.as_str(), s.words())),
            );
        }
    }
    assert!(ended > 100, "{ended} came to their end");
    assert!(cut > 0, "nobody peeled anything");
    assert!(wrong.is_empty(), "{}:\n{}", wrong.len(), wrong.join("\n"));
}
