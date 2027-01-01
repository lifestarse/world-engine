//! Small worlds and their books, for the borders of we-sim and we-world.
use std::collections::{BTreeMap, BTreeSet};
use we_contracts::config::BarePlace;
use we_contracts::effect::{Effect, Party};
use we_contracts::genesis::GenesisSpec;
use we_core::canon::Hash128;
use we_core::id::{ActorId, CellId, EventSeq, ItemId, PersonId, SiteId, WorldSeed};
use we_core::record::MemStore;
use we_core::time::Instant;
use we_invariants::apart::{Lived, Told};
use we_invariants::Ledger;
use we_mind::events::{MindEvent, Transfer};
use we_mind::person::exchange::What;
use we_sim::gear;
use we_sim::{PersonInit, SimEvent, SiteState, WorldOracles, WorldState};
use we_world::{Engine, EngineConfig};

pub type World = Engine<MemStore>;

pub fn spec(persons: u32) -> GenesisSpec {
    GenesisSpec {
        persons,
        ..GenesisSpec::default()
    }
}

pub fn made(seed: u64, persons: u32, cfg: EngineConfig) -> World {
    Engine::genesis(WorldSeed(seed), &spec(persons), cfg, MemStore::new())
        .unwrap_or_else(|e| panic!("no genesis of seed {seed}: {e}"))
}

pub fn bare(seed: u64, persons: u32) -> World {
    made(seed, persons, EngineConfig::bare())
}

/// The hash of the state. A NaN anywhere in the state is an error here.
pub fn hash(e: &World) -> Hash128 {
    let h = e
        .fingerprint()
        .unwrap_or_else(|e| panic!("the state has no hash: {e}"));
    assert_ne!(h, Hash128::ZERO);
    h
}

pub const SITE: SiteId = SiteId {
    cell: CellId(7),
    nth: 0,
};

/// One settlement of we-sim with grown persons of the given names.
pub fn hamlet(or: &WorldOracles, names: &[&str]) -> (WorldState, Vec<PersonId>) {
    let now = Instant::at_minute(10_000);
    let mut st = WorldState::new(WorldSeed(8), now);
    st.add_site(SiteState::new(SITE, 45.0, 10.0, now, 1440));
    let ids = names
        .iter()
        .map(|n| {
            let mut init = PersonInit::new(*n, SITE);
            init.age = Some(30.0);
            st.add_person(or, init).unwrap().0
        })
        .collect();
    (st, ids)
}

fn holder(p: Party) -> String {
    match p {
        Party::World => "world".to_string(),
        p => format!("{p:?}"),
    }
}

/// Money and counted goods of everybody, the dead and the world outside included.
pub fn money_and_goods(st: &WorldState) -> Ledger {
    let mut l = Ledger::new();
    for (id, p) in st.people.iter() {
        let me = holder(Party::Person(id));
        l.add("cash", &me, p.econ.wallet.cash.0.into());
        for (g, n) in &p.econ.stock.0 {
            l.add(format!("good {}", g.as_str()), &me, (*n).into());
        }
    }
    let a = &st.accounts;
    for (p, m) in &a.cash {
        l.add("cash", holder(*p), m.0.into());
    }
    for (p, s) in &a.goods {
        for (g, n) in &s.0 {
            l.add(format!("good {}", g.as_str()), holder(*p), (*n).into());
        }
    }
    l.add("cash", "world", a.world_cash.into());
    for (g, n) in &a.world_goods {
        l.add(format!("good {}", g.as_str()), "world", (*n).into());
    }
    l
}

/// Who may owe: the world outside, whose balance is what it gave, and a treasury.
pub fn may_owe(holder: &str) -> bool {
    holder == "world" || holder.starts_with("Polity")
}

/// The books of a state: every commodity adds up to zero, for what anybody has the world gave, and nobody but a
/// treasury has less than nothing.
pub fn faults_of_books(st: &WorldState) -> Vec<String> {
    let l = money_and_goods(st);
    let mut out = Ledger::new().unbalanced(&l, 0);
    out.extend(l.overdrawn(may_owe));
    out
}

/// Amounts that are never below zero, as keys of a serialized state.
pub const AMOUNTS: [&str; 8] = [
    "kg",
    "fat_kg",
    "lean_kg",
    "gut_kcal",
    "gut_ml",
    "water_def_ml",
    "lost_l",
    "mass_kg",
];

/// Other ground than the Earth, each with the temperature of its air, C.
pub fn places() -> Vec<(&'static str, BarePlace, f64)> {
    let earth = BarePlace::default();
    let with = |g: f64, bar: f64, o2: f64, day_min: u32, year_d: f64| {
        let mut p = earth;
        (
            p.physics.gravity_ms2,
            p.physics.pressure_bar,
            p.physics.o2_bar,
        ) = (g, bar, o2);
        (p.day_min, p.year_s) = (day_min, year_d * 86_400.0);
        // Spring begins after a quarter of the year.
        p.spring_equinox_day = (p.year_s / (f64::from(day_min) * 60.0) / 4.0).floor();
        p
    };
    vec![
        ("light, thin air", with(3.7, 0.4, 0.15, 1477, 687.0), -5.0),
        ("heavy, thick air", with(20.0, 4.0, 0.4, 600, 90.0), 30.0),
        ("no air", with(1.6, 0.0, 0.0, 1440, 365.0), -60.0),
        ("a day of 40 days", with(9.0, 1.0, 0.2, 57_600, 200.0), 15.0),
        ("a year of 10 days", with(9.0, 1.0, 0.2, 1440, 10.0), 15.0),
    ]
}

/// All matter of a state, as its JSON, to the grain: what lies in lumps by where in the state they are, and the book of what left
/// them. Together it weighs the same for ever. What fell on the ground and the gas of a fire are in the book already.
pub fn matter(state: &serde_json::Value) -> Ledger {
    use serde_json::Value;
    fn stuff(v: &Value) -> i128 {
        let grains = v.as_object().unwrap().values();
        grains
            .map(|g| g.as_str().unwrap().parse::<i128>().unwrap())
            .sum()
    }
    fn lumps(v: &Value) -> i128 {
        match v {
            Value::Array(a) => a.iter().map(lumps).sum(),
            Value::Object(m) => {
                let rows = m.iter().filter(|(k, _)| *k != "space");
                rows.map(|(k, x)| match k.as_str() {
                    "stuff" if x.is_object() => stuff(x),
                    _ => lumps(x),
                })
                .sum()
            }
            _ => 0,
        }
    }
    let mut l = Ledger::new();
    for (place, v) in state.as_object().unwrap() {
        let grains = match place.as_str() {
            "laid" => continue,
            "matter_out" => v.as_object().unwrap().values().map(stuff).sum(),
            _ => lumps(v),
        };
        l.add("matter", place, grains);
    }
    l
}

pub fn things(st: &WorldState) -> BTreeMap<ItemId, String> {
    st.items
        .iter()
        .map(|i| (i.id, i.spec.as_str().to_string()))
        .collect()
}

/// Things that are held by somebody or something that does not exist.
pub fn lost_things(st: &WorldState) -> Vec<String> {
    use we_contracts::items::ItemAt;
    st.items
        .iter()
        .filter_map(|i| match &i.at {
            ItemAt::Person {
                holder: ActorId::Person(p),
                ..
            } if !st.people.contains(*p) => Some(format!("{} on nobody {p:?}", i.spec.as_str())),
            _ if !(i.mass_kg > 0.0 && i.mass_kg.is_finite()) => {
                Some(format!("{} of {} kg", i.spec.as_str(), i.mass_kg))
            }
            _ => None,
        })
        .collect()
}

pub fn sim_rows(e: &World) -> Vec<(Instant, SimEvent)> {
    let rows = e.god().events(EventSeq(1), EventSeq(u64::MAX)).unwrap();
    rows.iter()
        .filter_map(|(_, ev)| Some((ev.at, ev.decode::<SimEvent>().unwrap()?)))
        .collect()
}

/// The world as it stands and every row of its log. Sessions and scenes are not seen from outside (we-world): that they are not
/// the same is told by the fingerprint alone.
pub fn lived(e: &World) -> Lived {
    let rows = e.god().events(EventSeq(1), EventSeq(u64::MAX)).unwrap();
    Lived {
        state: serde_json::json!({
            "fingerprint": hash(e).hex(),
            "state": we_core::canon::to_value(e.god().state()).unwrap(),
        }),
        rows: rows
            .into_iter()
            .map(|(_, ev)| Told::new(ev.at, &ev.kind, ev.body))
            .collect(),
    }
}

pub fn living(st: &WorldState) -> BTreeSet<PersonId> {
    st.people
        .iter()
        .filter(|(_, p)| p.core.alive)
        .map(|(id, _)| id)
        .collect()
}

/// People who came and went by the log.
#[derive(Default, Debug)]
pub struct Roll {
    pub born: BTreeSet<PersonId>,
    pub came: BTreeSet<PersonId>,
    pub died: BTreeSet<PersonId>,
    pub faults: Vec<String>,
}

pub fn roll(rows: &[(Instant, SimEvent)]) -> Roll {
    let mut r = Roll::default();
    for (_, e) in rows {
        let (set, who, what) = match e {
            SimEvent::PersonBorn { who, .. } => (&mut r.born, who, "is born"),
            SimEvent::Materialised { who, .. } => (&mut r.came, who, "comes"),
            SimEvent::PersonDied { who, .. } => (&mut r.died, who, "dies"),
            _ => continue,
        };
        if !set.insert(*who) {
            r.faults.push(format!("{who:?} {what} twice"));
        }
    }
    r
}

/// The people of a state against the log since its beginning with `first`: each has one row for coming and the dead
/// have one for going, and nobody vanishes.
pub fn faults_of_people(first: &BTreeSet<PersonId>, st: &WorldState, r: &Roll) -> Vec<String> {
    let mut out = r.faults.clone();
    for id in st.people.keys() {
        let ways = [
            first.contains(&id),
            r.born.contains(&id),
            r.came.contains(&id),
        ];
        let ways = ways.iter().filter(|x| **x).count();
        if ways != 1 {
            out.push(format!("{id:?} came into the world {ways} times"));
        }
    }
    for id in first.iter().chain(&r.born).chain(&r.came) {
        let there = st.people.get(*id);
        match (there.map(|p| p.core.alive), r.died.contains(id)) {
            (None, _) => out.push(format!("{id:?} is nowhere")),
            (Some(true), true) => out.push(format!("{id:?} died and lives")),
            (Some(false), false) => out.push(format!("{id:?} is dead without a row")),
            _ => {}
        }
    }
    out
}

/// Every flow from or to the world outside that the log tells, as in `we_invariants::known`.
pub fn outside_flows(rows: &[(Instant, SimEvent)]) -> BTreeSet<String> {
    let kind = |p: Party| match p {
        Party::Person(_) => "person",
        Party::Group(_) => "group",
        Party::Polity(_) => "polity",
        Party::Place(_) => "place",
        Party::World => "world",
    };
    rows.iter()
        .filter_map(|(_, e)| match e {
            SimEvent::Mind(MindEvent::Transfer(Transfer { from, to, what, .. }))
                if *from == Party::World || *to == Party::World =>
            {
                let what = match what {
                    What::Cash => "cash".to_string(),
                    What::Good(g) => format!("good {}", g.as_str()),
                    What::Food { spec, .. } => format!("food {spec}"),
                };
                Some(format!("{what}: {} > {}", kind(*from), kind(*to)))
            }
            _ => None,
        })
        .collect()
}

/// Things made by a booked act, by name, and the dead, who are things from then on.
pub fn made_things(rows: &[(Instant, SimEvent)]) -> BTreeMap<String, usize> {
    let mut out = BTreeMap::new();
    for (_, e) in rows {
        if let SimEvent::Remains {
            who: Some(_),
            item: Some(_),
            ..
        } = e
        {
            *out.entry("body".to_string()).or_default() += 1;
        }
        if let SimEvent::Applied { effect, .. } = e {
            if let Effect::ItemMade { spec, .. } = effect.as_ref() {
                *out.entry(spec.spec.as_str().to_string()).or_default() += 1;
            }
        }
    }
    out
}

/// What the world outside gave or took on the whole between two states. The balance tells it, so it is seen also where
/// the log tells no payments, as on the folded days of a skip.
pub fn net_of_outside(was: &Ledger, is: &Ledger) -> BTreeSet<String> {
    is.kinds(was)
        .into_iter()
        .filter_map(|what| {
            let gave = was.of(what, "world") - is.of(what, "world");
            let what = match what.strip_prefix("good ") {
                Some(name) if gear::spec(name).is_some() => format!("tool {name}"),
                _ => what.clone(),
            };
            match gave {
                0 => None,
                n if n > 0 => Some(format!("{what}: world > person")),
                _ => Some(format!("{what}: person > world")),
            }
        })
        .collect()
}

fn ware(name: &str) -> bool {
    we_mind::person::trades::ware(name).is_some()
}

/// Whether a line of `changed_things` is about a thing of the catalogue: those are counted as goods, and there the
/// books see them.
pub fn is_tool_flow(flow: &str) -> bool {
    let name = flow
        .strip_prefix("thing ")
        .and_then(|f| f.split(':').next());
    name.is_some_and(|n| gear::spec(n).is_some())
}

/// Things of the catalogue that the living carry and that their goods do not count, or the other way round.
pub fn uncounted_tools(st: &WorldState) -> Vec<String> {
    let mut out = Vec::new();
    for (id, p) in st.people.iter().filter(|(_, p)| p.core.alive) {
        let mut n: BTreeMap<&str, i64> = BTreeMap::new();
        for (good, count) in &p.econ.stock.0 {
            if let Some(s) = gear::spec(good.as_str()) {
                *n.entry(s.key).or_default() += i64::from(*count);
            }
        }
        for it in st.items.carried(ActorId::Person(id)) {
            if let Some(s) = gear::spec(it.spec.as_str()) {
                *n.entry(s.key).or_default() -= 1;
            }
        }
        let odd = n.into_iter().filter(|(_, n)| *n != 0);
        out.extend(odd.map(|(key, n)| format!("{id:?}: {n:+} {key} counted and not carried")));
    }
    out
}

/// Things that are there now and were not made by a booked act, and things that are gone. A ware comes out of the store of the
/// settlement, where it is weight and no thing yet (`we_sim::wares`), so it goes by a name of its own.
pub fn changed_things<K: Ord>(
    was: &BTreeMap<K, String>,
    is: &BTreeMap<K, String>,
    mut made: BTreeMap<String, usize>,
) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for (_, name) in is.iter().filter(|(i, _)| !was.contains_key(i)) {
        match made.get_mut(name) {
            Some(n) if *n > 0 => *n -= 1,
            _ => {
                out.insert(match ware(name) {
                    true => format!("ware {name}: out of the store"),
                    false => format!("thing {name}: appears"),
                });
            }
        }
    }
    for (_, name) in was.iter().filter(|(i, _)| !is.contains_key(i)) {
        out.insert(match ware(name) {
            true => format!("ware {name}: is used up"),
            false => format!("thing {name}: is used up"),
        });
    }
    out
}
