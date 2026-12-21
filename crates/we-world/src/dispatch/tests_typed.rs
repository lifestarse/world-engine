//! Family acts in a world run their typed engines (spec-acts ACTS-1).
use super::*;
use crate::config::EngineConfig;
use crate::control::ControlMode;
use we_contracts::control::Frame;
use we_contracts::genesis::GenesisSpec;
use we_contracts::items::ItemAt;
use we_contracts::keys::SpecKey;
use we_contracts::scales::{ItemKind, ItemSize, ItemState, PersonSlot};
use we_core::id::{ItemId, WorldSeed};
use we_core::record::MemStore;
use we_acts_material::food::FoodLabel;

fn bare(seed: u64, persons: u32) -> Engine<MemStore> {
    let mut spec: GenesisSpec = serde_json::from_str("{}").unwrap();
    spec.persons = persons;
    Engine::genesis(WorldSeed(seed), &spec, EngineConfig::bare(), MemStore::new()).unwrap()
}

fn give(e: &mut Engine<MemStore>, who: PersonId, kind: ItemKind, spec: &str, kg: f64, slot: PersonSlot) -> ItemId {
    let me = ActorId::Person(who);
    e.st.items.create(
        &mut e.st.ids,
        kind,
        SpecKey::new(spec).unwrap(),
        kg,
        ItemSize::Small,
        ItemAt::Person { slot, holder: me },
        Some(me),
    )
}

fn frame(class: &str) -> Frame {
    Frame { class: ClassId::new(class).unwrap(), roles: Default::default(), amount: None }
}

/// The subjects of the gaps seen under a code.
fn gaps(e: &Engine<MemStore>, code: &str) -> Vec<String> {
    e.st.gaps.seen().filter(|(c, _)| c.as_str() == code).map(|(_, s)| s.unwrap_or("").to_string()).collect()
}

/// Eating a loaf bigger than one portion runs the food engine: one portion (the food table's
/// `unit_kg` of bread, 0.8 kg) is taken off the loaf and its energy reaches the body. The generic
/// path knows neither portions nor the energy of a food.
#[test]
fn eat_takes_one_portion_through_the_food_engine() {
    let mut e = bare(71, 3);
    let who = e.info().head.unwrap();
    let c = e.attach(who, ControlMode::External).unwrap();
    let loaf = give(&mut e, who, ItemKind::Food, "bread", 3.0, PersonSlot::Hand);
    let kcal0 = e.st.people.get(who).unwrap().ext.ate_kcal;
    let n0 = e.st.acts.log.len();
    let r = e.dispatch_free_in(c, who, &frame("food.eat"), None);
    assert!(r.done, "{r:?} gaps {:?}", e.st.gaps);
    let entry = &e.st.acts.log[n0];
    assert!(entry.ok, "{entry:?}");
    let left = e.st.items.get(loaf).expect("the rest of the loaf is still there").mass_kg;
    assert!((left - 2.2).abs() < 1e-9, "left {left}");
    let ate = e.st.people.get(who).unwrap().ext.ate_kcal - kcal0;
    assert!(ate > 0, "the portion's energy reached the body");
    // The staged outcome's nutrition is the one eaten: no generic need without a unit.
    assert!(gaps(&e, "world.acts.effect").iter().all(|g| !g.contains("need:food")), "{:?}", e.st.gaps);
}

/// Sniffing spoiled food tells the actor how far it has gone (a perceived tag, lowered to a
/// learned fact in the knowledge store); nothing is taken away.
#[test]
fn sniff_spoiled_food_is_learned() {
    let mut e = bare(72, 3);
    let who = e.info().head.unwrap();
    let c = e.attach(who, ControlMode::External).unwrap();
    let bread = give(&mut e, who, ItemKind::Food, "bread", 0.8, PersonSlot::Hand);
    e.st.items.get_mut(bread).unwrap().state = ItemState::Broken;
    let r = e.dispatch_free_in(c, who, &frame("food.sniff"), None);
    assert!(r.done, "{r:?} gaps {:?}", e.st.gaps);
    let fact = fact_key("smell:spoiled").unwrap();
    assert!(
        e.st.knowledge.ever_learned(ActorId::Person(who), &fact, e.st.now),
        "beliefs {:?} gaps {:?}",
        e.st.knowledge.beliefs(ActorId::Person(who), e.st.now),
        e.st.gaps
    );
    assert!(e.st.items.get(bread).is_some_and(|it| it.mass_kg == 0.8));
}

/// Chilling food is a passive process: the family's later effect (the chilled food state) waits
/// in the world's residue queue, which the snapshot keeps, and lands when its time has come.
#[test]
fn chilled_food_lands_when_its_process_is_due() {
    let mut cfg = EngineConfig::bare();
    // A day colder than the food table's chill line (`food_spoil.json` chill.cold_c, 4 C).
    if let Some(w) = cfg.bare_weather.as_mut() {
        w.air_c = 1.0;
    }
    let mut spec: GenesisSpec = serde_json::from_str("{}").unwrap();
    spec.persons = 3;
    let mut e = Engine::genesis(WorldSeed(73), &spec, cfg, MemStore::new()).unwrap();
    let who = e.info().head.unwrap();
    let c = e.attach(who, ControlMode::External).unwrap();
    // Out of doors: a dwelling never gets colder than its hearth keeps it.
    let site = e.st.people.get(who).unwrap().core.site;
    let g = e.graphs.get(&site).unwrap();
    let out = g.graph.places.iter().find(|p| !g.indoors(p.id) && p.medium != we_contracts::scales::PlaceMedium::Water).unwrap().id;
    assert!(crate::engine::put(&mut e.st, ActorId::Person(who), out));
    let bread = give(&mut e, who, ItemKind::Food, "bread", 0.8, PersonSlot::Hand);
    let r = e.dispatch_free_in(c, who, &frame("food.chill"), None);
    assert!(r.done, "{r:?} log {:?} gaps {:?}", e.st.acts.log.last(), e.st.gaps);
    let due = e.acts_ext.router.next_due().expect("the chilling waits in the queue");
    assert!(due > clock_s(e.st.now));
    assert!(!e.acts_ext.food.get(&bread).is_some_and(|s| s.labels.contains(&FoodLabel::Chilled)));
    // The pending process survives a snapshot.
    let ext = e.acts_ext.clone();
    let bytes = e.snapshot_bytes().unwrap();
    e.acts_ext = ActsExt::default();
    e.load_snapshot(&bytes).unwrap();
    assert_eq!(e.acts_ext, ext);
    e.detach(c).unwrap();
    let wait_s = due - clock_s(e.st.now) + 120.0;
    e.advance(we_core::time::Span((wait_s * 1000.0) as i64));
    assert_eq!(e.acts_ext.router.pending(), 0, "the process has landed");
    let state = e.acts_ext.food.get(&bread).expect("the world keeps the food state");
    assert!(state.labels.contains(&FoodLabel::Chilled), "{state:?}");
}

/// A family the world cannot build typed facts for yet takes the generic path, and says so.
#[test]
fn unstaged_family_is_reported() {
    let mut e = bare(74, 3);
    let who = e.info().head.unwrap();
    let c = e.attach(who, ControlMode::External).unwrap();
    let r = e.dispatch_free_in(c, who, &frame("craft.saw"), None);
    assert_eq!(r.verb, "craft.saw");
    assert!(gaps(&e, "world.acts.typed").iter().any(|g| g.starts_with("craft")), "{:?}", e.st.gaps);
}
