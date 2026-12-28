//! Small worlds and their books, for the borders of we-sim and we-world.
use std::collections::{BTreeMap, BTreeSet};
use we_contracts::effect::{Effect, Party};
use we_contracts::genesis::GenesisSpec;
use we_core::canon::Hash128;
use we_core::id::{CellId, EventSeq, ItemId, PersonId, SiteId, WorldSeed};
use we_core::record::MemStore;
use we_core::time::Instant;
use we_invariants::Ledger;
use we_mind::events::{MindEvent, Transfer};
use we_mind::person::exchange::What;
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

pub fn things(st: &WorldState) -> BTreeMap<ItemId, String> {
    st.items
        .iter()
        .map(|i| (i.id, i.spec.as_str().to_string()))
        .collect()
}

/// Things that are held by somebody or something that does not exist.
pub fn lost_things(st: &WorldState) -> Vec<String> {
    use we_contracts::items::ItemAt;
    use we_core::id::ActorId;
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
                };
                Some(format!("{what}: {} > {}", kind(*from), kind(*to)))
            }
            _ => None,
        })
        .collect()
}

/// Things made by a booked act, by name.
pub fn made_things(rows: &[(Instant, SimEvent)]) -> BTreeMap<String, usize> {
    let mut out = BTreeMap::new();
    for (_, e) in rows {
        if let SimEvent::Applied { effect, .. } = e {
            if let Effect::ItemMade { spec, .. } = effect.as_ref() {
                *out.entry(spec.spec.as_str().to_string()).or_default() += 1;
            }
        }
    }
    out
}
