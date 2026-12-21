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

#[test]
fn probe() {
    let mut e = bare(71, 3);
    let who = e.info().head.unwrap();
    let c = e.attach(who, ControlMode::External).unwrap();
    let bread = give(&mut e, who, ItemKind::Food, "bread", 0.8, PersonSlot::Hand);
    e.st.items.get_mut(bread).unwrap().state = ItemState::Broken;
    let n0 = e.st.acts.log.len();
    let r = e.dispatch_free_in(c, who, &frame("food.eat"), None);
    eprintln!("run {r:?}");
    for l in &e.st.acts.log[n0..] {
        eprintln!("log {l:?}");
    }
    eprintln!("item {:?}", e.st.items.get(bread));
    eprintln!("gaps {:?}", e.st.gaps);
    let p = e.st.people.get(who).unwrap();
    eprintln!("ate {} drank {}", p.ext.ate_kcal, p.ext.drank_ml);
    panic!("probe");
}
