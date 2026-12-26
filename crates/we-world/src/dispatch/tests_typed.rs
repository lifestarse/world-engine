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

pub(super) fn bare(seed: u64, persons: u32) -> Engine<MemStore> {
    let mut spec: GenesisSpec = serde_json::from_str("{}").unwrap();
    spec.persons = persons;
    Engine::genesis(WorldSeed(seed), &spec, EngineConfig::bare(), MemStore::new()).unwrap()
}

pub(super) fn give(e: &mut Engine<MemStore>, who: PersonId, kind: ItemKind, spec: &str, kg: f64, slot: PersonSlot) -> ItemId {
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

pub(super) fn frame(class: &str) -> Frame {
    Frame { class: ClassId::new(class).unwrap(), roles: Default::default(), amount: None }
}

/// The subjects of the gaps seen under a code.
pub(super) fn gaps(e: &Engine<MemStore>, code: &str) -> Vec<String> {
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
    let gut = |e: &Engine<MemStore>| e.st.people.get(who).unwrap().body.as_ref().unwrap().needs.reserves.gut_kcal;
    let kcal0 = gut(&e);
    let n0 = e.st.acts.log.len();
    let r = e.dispatch_free_in(c, who, &frame("food.eat"), None);
    assert!(r.done, "{r:?} gaps {:?}", e.st.gaps);
    let entry = &e.st.acts.log[n0];
    assert!(entry.ok, "{entry:?}");
    let left = e.st.items.get(loaf).expect("the rest of the loaf is still there").mass_kg;
    assert!((left - 2.2).abs() < 1e-9, "left {left}");
    let ate = gut(&e) - kcal0;
    assert!(ate > 0.0, "the portion's energy reached the body");
    // The staged outcome's nutrition is the one eaten: no generic need without a unit.
    assert!(gaps(&e, "world.acts.effect").iter().all(|g| !g.contains("need:food")), "{:?}", e.st.gaps);
}

/// REQ-ACTS-MAT-5: a broken knife is no tool, neither in the typed food facts nor in the generic
/// entity facts (DECISIONS 40: it loses the prop "sharp").
#[test]
fn a_broken_knife_is_no_food_tool() {
    let mut e = bare(73, 3);
    let who = e.info().head.unwrap();
    let knife = give(&mut e, who, ItemKind::Tool, "knife", 0.15, PersonSlot::Hand);
    give(&mut e, who, ItemKind::Food, "bread", 1.0, PersonSlot::Hand);
    let acts = Arc::clone(&e.acts);
    let af = ActFrame { cls: ClassId::new("food.eat").unwrap(), lemma: None, roles: Default::default(), unbound: Vec::new(), source: we_contracts::scales::FrameSource::Free };
    let tool_of = |e: &mut Engine<MemStore>| {
        let facts = e.act_facts(who, &acts.catalog);
        let Ok(we_acts_material::typed::Typed::Food { facts: ff, .. }) = e.food_typed(who, "eat", &af, &facts, None) else { panic!("food.eat not staged: {:?}", e.st.gaps) };
        ff.things.iter().find(|t| t.id == TargetRef::Item(knife)).map(|t| t.tool.clone()).expect("the knife is seen")
    };
    let props = |e: &mut Engine<MemStore>| {
        let facts = e.act_facts(who, &acts.catalog);
        let has = |p: &str| facts.entities[&TargetRef::Item(knife)].props.iter().any(|x| x.as_str() == p);
        (has("sharp"), has("grabbable"))
    };
    assert_eq!(tool_of(&mut e), Some("knife".to_string()));
    assert_eq!(props(&mut e), (true, true));
    e.st.items.get_mut(knife).unwrap().state = ItemState::Broken;
    assert_eq!(tool_of(&mut e), None);
    assert_eq!(props(&mut e), (false, true));
}

/// REQ-ACTS-MAT-5 on the generic path (DECISIONS 40): the core class `cut` is not staged and knows
/// its tool only by the props of the facts. A broken knife named as its instrument is refused as no
/// tool and the bread stays as it was; the same knife whole is a tool.
#[test]
fn a_broken_knife_does_not_cut_on_the_generic_path() {
    use we_contracts::scales::{RefuseReason, Role};
    let mut e = bare(70, 2);
    let who = e.info().head.unwrap();
    let c = e.attach(who, ControlMode::External).unwrap();
    empty_hands(&mut e, who);
    let bread = give(&mut e, who, ItemKind::Food, "bread", 0.5, PersonSlot::Hand);
    let knife = give(&mut e, who, ItemKind::Tool, "knife", 0.15, PersonSlot::Hand);
    e.st.items.get_mut(knife).unwrap().state = ItemState::Broken;
    let before = e.st.items.get(bread).unwrap().clone();
    let cut = frame_on(&mut e, c, "cut", &[(Role::Patient, bread), (Role::Instrument, knife)]);

    let r = e.dispatch_free_in(c, who, &cut, None);
    assert!(!r.done, "{r:?}");
    let log = e.st.acts.log.last().unwrap();
    assert_eq!((log.class.as_str(), log.family.is_core(), log.ok), ("cut", true, false), "{log:?}");
    assert_eq!(log.refusal.as_ref().map(|x| (x.reason, x.role)), Some((RefuseReason::ThingNoTool, Some(Role::Instrument))));
    assert_eq!(e.st.items.get(bread), Some(&before));
    assert_eq!(e.st.entity_states.get(&TargetRef::Item(bread)), None);

    // Mended, it is let through to the roll (which may still fail).
    e.st.items.get_mut(knife).unwrap().state = ItemState::Whole;
    let n0 = e.st.acts.log.len();
    e.dispatch_free_in(c, who, &cut, None);
    assert_eq!(e.st.acts.log.len(), n0 + 1);
    let log = e.st.acts.log.last().unwrap();
    assert!(log.ok && log.refusal.is_none(), "{log:?}");
}

/// spec-acts ACTS-2 (DECISIONS 39) down to the bodies: when the tool or the heat slips on a living
/// patient, the wound lands on the chest of the patient, and the actor has none. The dice of the
/// engine cannot be fixed, so the act starts from its outcome at a fumble; the facts, the ruling, the
/// lowering and the applying are the world's own. The judge lets a sewing and a heating of a person
/// through and refuses to cut him.
#[test]
fn a_mishap_on_a_living_patient_wounds_the_patients_body() {
    use we_contracts::scales::{FrameSource, RefuseReason, Role, WoundKind};
    use we_core::scale::{BodyPart, Degree};
    for (class, kind) in [("sew", WoundKind::Cut), ("heat", WoundKind::Burn)] {
        let mut e = bare(90, 3);
        let a = e.info().head.unwrap();
        empty_hands(&mut e, a);
        if class == "heat" {
            let torch = give(&mut e, a, ItemKind::Light, "torch", 0.5, PersonSlot::Hand);
            e.st.items.get_mut(torch).unwrap().state = ItemState::Lit;
        }
        let b = e.st.people.keys().find(|p| *p != a).unwrap();
        let (me, patient) = (ActorId::Person(a), TargetRef::Actor(ActorId::Person(b)));
        let wounds = |e: &Engine<MemStore>, p: PersonId| -> Vec<(BodyPart, WoundKind)> {
            e.st.people.get(p).unwrap().body.as_ref().unwrap().wounds.iter().map(|w| (w.part, w.kind)).collect()
        };
        let (a0, b0) = (wounds(&e, a), wounds(&e, b));

        let acts = Arc::clone(&e.acts);
        let roles = BTreeMap::from([(Role::Patient, RoleFill::Entity(patient.clone()))]);
        let facts = e.process_facts(&acts.catalog, me, &roles, None).unwrap();
        let seen = &facts.entities[&patient];
        assert_eq!((seen.kind, seen.reach), (EntityKind::Person, true), "{class}");
        let plan_of = |class: &str| {
            let af = ActFrame { cls: ClassId::new(class).unwrap(), lemma: None, roles: roles.clone(), unbound: Vec::new(), source: FrameSource::Free };
            we_acts::decompose(&acts.catalog, &af).unwrap()
        };
        let cut = we_acts::judge(&acts.catalog, &plan_of("cut"), &facts);
        assert_eq!((cut.ok, cut.reason, cut.role), (false, Some(RefuseReason::ThingUnfit), Some(Role::Patient)), "{class}");
        let plan = plan_of(class);
        let ruling = we_acts::judge(&acts.catalog, &plan, &facts);
        assert!(ruling.ok, "{class}: {ruling:?}");
        let ctx = we_acts::OutcomeCtx { cat: &acts.catalog, actor: me, facts: &facts, ruling: Some(&ruling), place: facts.place.id, n: 1 };
        let fumble = we_acts::outcome(&ctx, &plan, Some(Degree::Fumble), 1.0);
        let contract = we_acts::lower(&fumble.effects, &facts);
        let now = e.st.now;
        e.apply_act_contract(&contract, false, now, "t.contract");

        assert!(gaps(&e, "t.contract").is_empty(), "{class}: {:?}", e.st.gaps);
        assert_eq!(wounds(&e, a), a0, "{class}: the actor is not hurt");
        let mut hurt = b0;
        hurt.push((BodyPart::Chest, kind));
        assert_eq!(wounds(&e, b), hurt, "{class}: one new wound of the patient");
    }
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
    e.load_snapshot(crate::engine::Snapshot::decode(&bytes).unwrap()).unwrap();
    assert_eq!(e.acts_ext, ext);
    e.detach(c).unwrap();
    let wait_s = due - clock_s(e.st.now) + 120.0;
    e.advance(we_core::time::Span((wait_s * 1000.0) as i64)).unwrap();
    assert_eq!(e.acts_ext.router.pending(), 0, "the process has landed");
    let state = e.acts_ext.food.get(&bread).expect("the world keeps the food state");
    assert!(state.labels.contains(&FoodLabel::Chilled), "{state:?}");
}

/// An act that hangs on a fact the world lacks takes the generic path, and says which: at home nobody
/// knows whether the hearth burns that a scene would derive for the room.
#[test]
fn an_act_without_its_facts_is_reported() {
    let mut e = bare(74, 3);
    let who = e.info().head.unwrap();
    let c = e.attach(who, ControlMode::External).unwrap();
    let site = e.st.people.get(who).unwrap().core.site;
    let home = e.graphs[&site].home_of[&who];
    assert!(crate::engine::put(&mut e.st, ActorId::Person(who), home));
    let r = e.dispatch_free_in(c, who, &frame("el.warm_self"), None);
    assert_eq!(r.verb, "el.warm_self");
    assert_eq!(gaps(&e, "world.acts.typed"), [format!("elements.warm_self: {}", super::typed::NO_HEARTH)]);
}

/// ACTS-1: the families and the land classes whose facts the world does not hold are not staged, and
/// each act of theirs records one gap that names its family, its class and the facts that are lacking.
#[test]
fn an_unstaged_family_or_land_class_is_reported() {
    for (class, subject, lacks) in [
        ("violence.ambush", "violence.ambush", "body sheets, armour and weapons"),
        ("motion.approach", "motion.approach", "geometry, footing and obstacles"),
        ("knowledge.copy_text", "knowledge.copy_text", "beliefs and literacy"),
        ("things_exchange.appropriate", "things_exchange.appropriate", "doors, keys, containers and goods"),
        ("talk_society.accept", "talk_society.accept", "ties, language and pending offers"),
        ("land.fell", "land_animals.fell", "trees, forage, grass"),
    ] {
        let mut e = bare(74, 3);
        let who = e.info().head.unwrap();
        let c = e.attach(who, ControlMode::External).unwrap();
        e.dispatch_free_in(c, who, &frame(class), None);
        let seen = gaps(&e, "world.acts.typed");
        assert_eq!(seen.len(), 1, "{class}: {seen:?}");
        assert!(seen[0].starts_with(&format!("{subject}: ")) && seen[0].contains(lacks), "{class}: {seen:?}");
    }
}

/// A frame of `class` with roles bound to items through the controller's handles.
pub(super) fn frame_on(e: &mut Engine<MemStore>, c: ControllerId, class: &str, roles: &[(we_contracts::scales::Role, ItemId)]) -> Frame {
    let mut f = frame(class);
    for (r, id) in roles {
        let h = e.sessions.get_mut(&c).unwrap().handle(HKey::Item(*id));
        f.roles.insert(*r, we_contracts::control::EntityRef::Thing(we_contracts::control::Handle(h)));
    }
    f
}

/// Cutting a stick with a knife runs the craft engine: the stick loses the cut-off part (the
/// craft table's split, 0.49 of a 1 kg stick stays) and the part is a new item where the maker
/// stands. The generic path changes no mass and makes nothing.
#[test]
fn cut_stick_with_knife_runs_the_craft_engine() {
    use we_contracts::scales::Role;
    let mut e = bare(75, 3);
    let who = e.info().head.unwrap();
    let c = e.attach(who, ControlMode::External).unwrap();
    let knife = give(&mut e, who, ItemKind::Tool, "knife", 0.15, PersonSlot::Hand);
    let stick = give(&mut e, who, ItemKind::Misc, "stick", 1.0, PersonSlot::Bag);
    let sticks0 = e.st.items.iter().filter(|it| it.spec.as_str() == "stick").count();
    let f = frame_on(&mut e, c, "craft.cut", &[(Role::Patient, stick), (Role::Instrument, knife)]);
    // The craft roll may fail (a failed cut changes nothing); the dice of each attempt differ.
    let mut tries = 0;
    loop {
        let before = e.st.items.get(stick).map(|it| it.mass_kg);
        let r = e.dispatch_free_in(c, who, &f, None);
        assert!(gaps(&e, "world.acts.typed").is_empty(), "{:?}", e.st.gaps);
        if r.done {
            break;
        }
        assert_eq!(e.st.items.get(stick).map(|it| it.mass_kg), before, "a failed cut leaves the stick");
        tries += 1;
        assert!(tries < 20, "no cut succeeded: log {:?}", e.st.acts.log.last());
    }
    let left = e.st.items.get(stick).expect("the stick is still there").mass_kg;
    assert!((left - 0.49).abs() < 1e-9, "left {left}");
    let sticks = e.st.items.iter().filter(|it| it.spec.as_str() == "stick").count();
    assert_eq!(sticks, sticks0 + 1, "the cut-off part is a new stick: gaps {:?}", e.st.gaps);
}

/// Forging iron needs 900 C. The forge of a building is not modelled, so at home with no fire at all
/// and with only a lit candle (300 C) in reach the act is not staged, for the same reason: a
/// candle must not turn the missing fact into a refusal. A lit thing hot enough stages it.
#[test]
fn a_lit_candle_does_not_hide_the_unmodelled_forge() {
    use we_acts_material::craft;
    use we_contracts::scales::Role;
    let mut e = bare(82, 3);
    let who = e.info().head.unwrap();
    let home = e.graphs[&e.st.people.get(who).unwrap().core.site].home_of[&who];
    assert!(crate::engine::put(&mut e.st, ActorId::Person(who), home));
    let hammer = give(&mut e, who, ItemKind::Tool, "hammer", 1.5, PersonSlot::Hand);
    give(&mut e, who, ItemKind::Tool, "anvil", 50.0, PersonSlot::Bag);
    // Enough iron for every forge recipe, so that the anvil is never taken as material.
    let iron = give(&mut e, who, ItemKind::Misc, "iron", 1.2, PersonSlot::Bag);
    let af = ActFrame {
        cls: ClassId::new("craft.forge").unwrap(),
        lemma: None,
        roles: [(Role::Patient, iron), (Role::Instrument, hammer)]
            .into_iter()
            .map(|(r, i)| (r, RoleFill::Entity(TargetRef::Item(i))))
            .collect(),
        unbound: Vec::new(),
        source: we_contracts::scales::FrameSource::Free,
    };
    let staged = |e: &mut Engine<MemStore>| {
        let acts = std::sync::Arc::clone(&e.acts);
        let facts = e.act_facts(who, &acts.catalog);
        e.craft_typed(who, "forge", &af, &facts)
    };
    let why = format!("craft.forge: {}", super::typed::NO_HEARTH);
    assert_eq!(staged(&mut e).unwrap_err(), why, "no fire in reach");

    let candle = give(&mut e, who, ItemKind::Light, "candle", 0.1, PersonSlot::Belt);
    e.st.items.get_mut(candle).unwrap().state = ItemState::Lit;
    assert_eq!(staged(&mut e).unwrap_err(), why, "a lit candle in reach");

    let forge = give(&mut e, who, ItemKind::Misc, "forge", 0.5, PersonSlot::Bag);
    e.st.items.get_mut(forge).unwrap().state = ItemState::Lit;
    match staged(&mut e).unwrap() {
        we_acts_material::Typed::Craft { frame, facts } => {
            assert_eq!(facts.place.heat_c, craft::CraftPlace::heat_of("forge"));
            assert!(craft::judge(&frame, &facts).is_ok(), "{:?}", craft::judge(&frame, &facts));
        }
        other => panic!("{other:?}"),
    }
}

/// A body-care act is staged with the body facts of the world and runs the body-care engine:
/// its symbolic body states, which no world store takes yet, are reported, not dropped.
#[test]
fn body_care_act_runs_the_body_care_engine() {
    let mut e = bare(76, 3);
    let who = e.info().head.unwrap();
    let c = e.attach(who, ControlMode::External).unwrap();
    let r = e.dispatch_free_in(c, who, &frame("body_care.sit_down"), None);
    assert!(r.done, "{r:?} gaps {:?}", e.st.gaps);
    assert!(gaps(&e, "world.acts.typed").is_empty(), "{:?}", e.st.gaps);
    // The time of the act is the body-care engine's price, not the class table's.
    let acts = std::sync::Arc::clone(&e.acts);
    let typed = {
        let facts = e.act_facts(who, &acts.catalog);
        let af = ActFrame {
            cls: ClassId::new("body_care.sit_down").unwrap(),
            lemma: None,
            roles: Default::default(),
            unbound: Vec::new(),
            source: we_contracts::scales::FrameSource::Free,
        };
        e.body_care_typed(who, "sit_down", &af, &facts, None).unwrap()
    };
    let priced = we_acts_material::judge_typed(&typed, None).unwrap().seconds.unwrap();
    assert!((e.st.acts.log.last().unwrap().seconds - priced).abs() < 1e-6, "log {:?}", e.st.acts.log.last());
    // Nothing of the staging is left on the engine's family.
    let fam = e.acts.registry.material_of(&we_acts::FamilyId::new("body_care").unwrap()).unwrap();
    assert!(fam.staged(&ClassId::new("body_care.sit_down").unwrap(), ActorId::Person(who)).is_none());
    assert!(fam.drain_residue().is_empty());
}

/// Food dries in the sun only under a dry sky: neither rain nor snowfall counts as sunlit.
#[test]
fn a_place_under_falling_snow_is_not_sunlit() {
    let sun = |air_c: f64, precip_mm_h: f64, snow_mm_h: f64| {
        let mut cfg = EngineConfig::bare();
        let w = cfg.bare_weather.as_mut().unwrap();
        (w.air_c, w.precip_mm_h, w.snow_mm_h) = (air_c, precip_mm_h, snow_mm_h);
        cfg.bare_lux = Some(super::typed::SUN_LUX);
        let mut spec: GenesisSpec = serde_json::from_str("{}").unwrap();
        spec.persons = 3;
        let mut e = Engine::genesis(WorldSeed(78), &spec, cfg, MemStore::new()).unwrap();
        let who = e.info().head.unwrap();
        let site = e.st.people.get(who).unwrap().core.site;
        let street = e.graphs[&site].street;
        assert!(crate::engine::put(&mut e.st, ActorId::Person(who), street));
        let acts = std::sync::Arc::clone(&e.acts);
        let facts = e.act_facts(who, &acts.catalog);
        let af = ActFrame {
            cls: ClassId::new("food.eat").unwrap(),
            lemma: None,
            roles: Default::default(),
            unbound: Vec::new(),
            source: we_contracts::scales::FrameSource::Free,
        };
        match e.food_typed(who, "eat", &af, &facts, None).unwrap() {
            we_acts_material::Typed::Food { facts, .. } => facts.place.sun,
            other => panic!("{other:?}"),
        }
    };
    assert!(sun(10.0, 0.0, 0.0));
    assert!(!sun(10.0, 2.0, 0.0), "rain");
    assert!(!sun(-10.0, 2.0, 2.0), "snow");
    assert!(!sun(-10.0, 2.0, 0.0), "snow of a sample without a split");
}

/// The body-care facts are the world's own: the body flags (alive, awake, conscious), the free
/// hands and what the act sees. A sleeping actor is staged as not awake.
#[test]
fn body_care_reads_the_body_flags_of_the_world() {
    let mut e = bare(77, 3);
    let who = e.info().head.unwrap();
    let staged = |e: &mut Engine<MemStore>| {
        let acts = std::sync::Arc::clone(&e.acts);
        let facts = e.act_facts(who, &acts.catalog);
        let af = ActFrame {
            cls: ClassId::new("body_care.sit_down").unwrap(),
            lemma: None,
            roles: Default::default(),
            unbound: Vec::new(),
            source: we_contracts::scales::FrameSource::Free,
        };
        match e.body_care_typed(who, "sit_down", &af, &facts, None).unwrap() {
            we_acts_material::Typed::BodyCare { facts, .. } => facts,
            other => panic!("{other:?}"),
        }
    };
    let x = staged(&mut e);
    assert_eq!(x.flags.get("awake"), Some(&true));
    assert_eq!(x.flags.get("alive"), Some(&true));
    assert!(x.hands_free.is_some() && x.visible.is_some());
    let ctx = e.st.step_ctx(who, e.st.now);
    let mut ev = Vec::new();
    e.st.people.get_mut(who).unwrap().body.as_mut().unwrap().fall_asleep(Some(60.0), None, &ctx, &mut ev);
    assert_eq!(staged(&mut e).flags.get("awake"), Some(&false));
}

/// A play/art/faith act is staged on the social family: the typed engine runs, the outcome is
/// taken back by the world, and its symbolic mood rows reach the mind as one memory of the act.
#[test]
fn play_art_faith_act_runs_the_typed_engine_and_its_outcome_is_taken() {
    let mut e = bare(78, 3);
    let who = e.info().head.unwrap();
    let c = e.attach(who, ControlMode::External).unwrap();
    let r = e.dispatch_free_in(c, who, &frame("play_art_faith.relax_muse"), None);
    assert!(r.done, "{r:?} gaps {:?}", e.st.gaps);
    assert!(gaps(&e, "world.acts.typed").is_empty(), "{:?}", e.st.gaps);
    assert!(gaps(&e, "world.acts.social").is_empty(), "{:?}", e.st.gaps);
    let mind = &e.st.people.get(who).unwrap().mind;
    assert_eq!(mind.events.iter().filter(|m| m.kind.as_str() == "play_art_faith.relax_muse").count(), 1);
    let cls = ClassId::new("play_art_faith.relax_muse").unwrap();
    let fam = e.acts.registry.social_of(&we_acts::FamilyId::new("play_art_faith").unwrap()).unwrap();
    assert!(fam.take_outcome(ActorId::Person(who), &cls).is_none(), "the outcome was taken");
    assert!(fam.staged(ActorId::Person(who), &cls).is_none());
}

/// DECISIONS 64: the pipeline refuses a staged act nobody timed, and the world reports its gap when it
/// takes the act back.
#[test]
fn an_untimed_staged_act_leaves_its_gap() {
    use we_acts::{ActLogEntry, ActObservation, AttemptReport};
    use we_acts_social::common::RollCtx;
    use we_acts_social::family::THINGS;
    use we_acts_social::staging::Staged;
    use we_acts_social::things::{XCls, XDoor, XEnt, XFacts, XFrame};
    use we_contracts::keys::DoorId;
    use we_contracts::scales::{CostClass, DoorState, Feel};
    use we_core::scale::Difficulty;
    let mut e = bare(82, 3);
    let me = ActorId::Person(e.info().head.unwrap());
    let fam = SocialFamily::things().unwrap();
    let mut x = XFacts::new(me);
    x.doors.insert(DoorId(1), XDoor { state: DoorState::Closed, inside: false, lockable: true, owner: None });
    assert!(x.timing.is_empty());
    let f = XFrame::new(XCls::Open, me).p(XEnt::Door(DoorId(1)));
    let cls = fam.stage(Staged::Things { f, x, roll: RollCtx::new(THINGS, "open", me, None, 1000, 7) }).unwrap();
    let now = e.st.now;
    let refused = AttemptReport {
        observation: ActObservation { done: false, feel: Feel::Refused, refused: None, duration: CostClass::Instant, going: false },
        ledger: ActLogEntry { n: 0, at: now, actor: me, class: cls.clone(), family: we_acts::FamilyId::new(THINGS).unwrap(), ok: false, refusal: None, skill: None, difficulty: Difficulty::Average, degree: None, seconds: 0.0, met: None, effects: vec![], quals: vec![], process: None },
        effects: vec![],
        contract: vec![],
        events: vec![],
        noticed: vec![],
        process: None,
    };
    e.settle_social(&fam, me, None, &cls, &refused, now);
    let told = gaps(&e, "world.acts.social");
    assert!(told.iter().any(|g| g == "things_exchange.open:gap:timing"), "{told:?}");
    assert!(fam.staged(me, &cls).is_none());
}

/// Moods and ties of a typed social outcome reach the mind stores.
#[test]
fn social_mood_and_tie_rows_reach_the_mind() {
    use we_acts_social::common::{MoodAxis, SocEffect, TieAxis};
    let mut e = bare(79, 3);
    let people: Vec<PersonId> = e.st.people.keys().take(2).collect();
    let (a, b) = (people[0], people[1]);
    let cls = ClassId::new("talk_society.praise").unwrap();
    let mood = |e: &Engine<MemStore>| format!("{:?}", e.st.people.get(a).unwrap().mind.mood);
    let mood0 = mood(&e);
    e.apply_soc(&cls, &[SocEffect::Mood { who: TargetRef::Actor(ActorId::Person(a)), axis: MoodAxis::Pleasure, delta: 20 }], None, e.st.now);
    assert_ne!(mood(&e), mood0, "gaps {:?}", e.st.gaps);
    let tie0 = e.st.ties.get(a, b).map(|t| t.close).unwrap_or(0);
    e.apply_soc(&cls, &[SocEffect::Tie { who: TargetRef::Actor(ActorId::Person(a)), toward: ActorId::Person(b), axis: TieAxis::Close, delta: 1 }], None, e.st.now);
    assert!(e.st.ties.get(a, b).map(|t| t.close).unwrap_or(0) > tie0, "gaps {:?}", e.st.gaps);
    // REQ-ACTS-2: a thing given up with no new owner loses its owner on the item record.
    let me = ActorId::Person(a);
    let place = e.st.whereabouts.place_of(me).unwrap();
    let floor = we_contracts::items::ItemAt::Place { slot: we_contracts::scales::PlaceSlot::Place, holder: place, pos: None };
    let spec = we_contracts::keys::SpecKey::new("bread").unwrap();
    let id = e.st.items.create(&mut e.st.ids, we_contracts::scales::ItemKind::Food, spec, 0.5, we_contracts::scales::ItemSize::Small, floor, Some(me));
    e.apply_soc(&cls, &[SocEffect::Owner { item: TargetRef::Item(id), to: None }], None, e.st.now);
    assert_eq!(e.st.items.get(id).map(|i| i.owner), Some(None), "gaps {:?}", e.st.gaps);
    // spec-mind-perc:F1: a stress mood reaches mood.stress_add (it used to be a gap).
    let now = e.st.now;
    let stress0 = e.st.people.get(a).unwrap().mind.stress_at(now.minute().0, &e.or.mind.mood);
    e.apply_soc(&cls, &[SocEffect::Mood { who: TargetRef::Actor(ActorId::Person(a)), axis: MoodAxis::Stress, delta: 200 }], None, now);
    assert!(!gaps(&e, "world.acts.social").iter().any(|g| g == "talk_society.praise:mood"), "{:?}", e.st.gaps);
    assert!(e.st.people.get(a).unwrap().mind.stress_at(now.minute().0, &e.or.mind.mood) > stress0, "gaps {:?}", e.st.gaps);
}

/// A state row the pipeline carries is no gap; one with values (who stole it, when) has no place in
/// a `StateChange` and is reported.
#[test]
fn a_social_state_with_values_is_a_gap() {
    use we_acts_social::common::{vals, SocEffect, Val, Vals};
    let mut e = bare(83, 3);
    let who = e.info().head.unwrap();
    let bread = give(&mut e, who, ItemKind::Food, "bread", 0.8, PersonSlot::Hand);
    let cls = ClassId::new("things_exchange.steal").unwrap();
    let row = |vals: Vals| SocEffect::State { who: TargetRef::Item(bread), key: "stolen".into(), on: true, vals };
    let now = e.st.now;
    e.apply_soc(&cls, &[row(Vals::new())], None, now);
    assert!(gaps(&e, "world.acts.social").is_empty(), "{:?}", e.st.gaps);
    e.apply_soc(&cls, &[row(vals(vec![("minute", Val::Int(5))]))], None, now);
    assert_eq!(gaps(&e, "world.acts.social"), ["things_exchange.steal:state"]);
}

/// s13 6.3.7: a thing handed over is in the other's hand. It becomes his only by a gift of what was
/// the giver's; a loan, a hand-over and a thing of a third person keep the owner.
#[test]
fn only_a_gift_of_an_own_thing_changes_its_owner() {
    use we_contracts::control::{EntityRef, Handle};
    use we_contracts::scales::Role;
    let mut e = bare(82, 3);
    let who = e.info().head.unwrap();
    let c = e.attach(who, ControlMode::External).unwrap();
    let me = ActorId::Person(who);
    let others: Vec<ActorId> = e.st.people.keys().filter(|p| *p != who).map(ActorId::Person).collect();
    let (to, third) = (others[0], others[1]);
    for (class, owner, after) in [
        ("things_exchange.gift", me, to),
        ("things_exchange.gift", third, third),
        ("things_exchange.lend", me, me),
        ("things_exchange.give", me, me),
        ("things_exchange.give", third, third),
    ] {
        let bread = give(&mut e, who, ItemKind::Food, "bread", 0.8, PersonSlot::Hand);
        e.st.items.get_mut(bread).unwrap().owner = Some(owner);
        let mut f = frame_on(&mut e, c, class, &[(Role::Patient, bread)]);
        let h = e.sessions.get_mut(&c).unwrap().handle(HKey::Actor(to));
        f.roles.insert(Role::Recipient, EntityRef::Stranger(Handle(h)));
        let r = e.dispatch_free_in(c, who, &f, None);
        assert!(r.done, "{class}: {r:?} gaps {:?}", e.st.gaps);
        let it = e.st.items.get(bread).unwrap();
        assert_eq!(it.at, ItemAt::Person { slot: PersonSlot::Hand, holder: to }, "{class}");
        assert_eq!(it.owner, Some(after), "{class}: owner before {owner:?}");
    }
}

/// Moves everything a person carries into his bag, so that his hands are free.
pub(super) fn empty_hands(e: &mut Engine<MemStore>, who: PersonId) {
    let me = ActorId::Person(who);
    let carried: Vec<ItemId> = e.st.items.on(me).iter().map(|it| it.id).collect();
    for id in carried {
        e.st.items.get_mut(id).unwrap().at = ItemAt::Person { slot: PersonSlot::Bag, holder: me };
    }
}

/// s13 8.3.5: the stake of a game goes into the winner's hand and is his; the stake of a third
/// person, who does not play, changes hands and keeps its owner (DECISIONS.md 27).
#[test]
fn the_stake_of_a_game_goes_to_the_winner() {
    use we_contracts::control::{EntityRef, Handle};
    use we_contracts::scales::Role;
    let mut e = bare(86, 3);
    let who = e.info().head.unwrap();
    let c = e.attach(who, ControlMode::External).unwrap();
    let me = ActorId::Person(who);
    let others: Vec<ActorId> = e.st.people.keys().filter(|p| *p != who).map(ActorId::Person).collect();
    let (to, third) = (others[0], others[1]);
    let dice = give(&mut e, who, ItemKind::Misc, "dice", 0.02, PersonSlot::Bag);
    // Of the actor's own stake and of the third person's: a game won and a game lost each.
    for owner in [me, third] {
        let (mut won, mut lost) = (false, false);
        for _ in 0..60 {
            if won && lost {
                break;
            }
            empty_hands(&mut e, who);
            e.st.items.get_mut(dice).unwrap().at = ItemAt::Person { slot: PersonSlot::Bag, holder: me };
            let stake = give(&mut e, who, ItemKind::Misc, "ring", 0.01, PersonSlot::Bag);
            e.st.items.get_mut(stake).unwrap().owner = Some(owner);
            let mut f = frame_on(&mut e, c, "play_art_faith.dice", &[(Role::Patient, dice), (Role::Instrument, dice), (Role::Material, stake)]);
            let h = e.sessions.get_mut(&c).unwrap().handle(HKey::Actor(to));
            f.roles.insert(Role::Recipient, EntityRef::Stranger(Handle(h)));
            let r = e.dispatch_free_in(c, who, &f, None);
            assert!(e.st.acts.log.last().is_some_and(|l| l.ok), "the game was played: {r:?} log {:?} gaps {:?}", e.st.acts.log.last(), e.st.gaps);
            *(if r.done { &mut won } else { &mut lost }) = true;
            let winner = if r.done { me } else { to };
            let it = e.st.items.get(stake).unwrap();
            assert_eq!(it.at, ItemAt::Person { slot: PersonSlot::Hand, holder: winner }, "gaps {:?}", e.st.gaps);
            assert_eq!(it.owner, Some(if owner == me { winner } else { third }), "won {}", r.done);
        }
        assert!(won && lost, "60 games: won {won}, lost {lost}");
    }
    let left = gaps(&e, "world.acts.social");
    assert!(!left.iter().any(|g| g.ends_with(":item") || g.ends_with(":owner")), "{left:?}");
}

/// s13 6.3.3: a bought thing comes into the buyer's hand and is his; s13 7: an agreement over a thing
/// moves nothing.
#[test]
fn buying_brings_the_thing_and_negotiating_does_not() {
    use we_contracts::control::{EntityRef, Handle};
    use we_contracts::scales::{PlaceSlot, Role};
    let mut e = bare(87, 3);
    let who = e.info().head.unwrap();
    let c = e.attach(who, ControlMode::External).unwrap();
    empty_hands(&mut e, who);
    let me = ActorId::Person(who);
    let seller = e.st.people.keys().find(|p| *p != who).map(ActorId::Person).unwrap();
    let place = e.st.whereabouts.place_of(me).unwrap();
    // On the seller's stall.
    let stall = ItemAt::Place { slot: PlaceSlot::Place, holder: place, pos: None };
    let bread = give(&mut e, who, ItemKind::Food, "bread", 0.8, PersonSlot::Hand);
    let it = e.st.items.get_mut(bread).unwrap();
    (it.at, it.owner) = (stall.clone(), Some(seller));
    let h = e.sessions.get_mut(&c).unwrap().handle(HKey::Actor(seller));
    // The skill roll may fail; a failed act changes nothing.
    let run = |e: &mut Engine<MemStore>, class: &str| {
        let mut f = frame_on(e, c, class, &[(Role::Patient, bread)]);
        f.roles.insert(Role::Recipient, EntityRef::Stranger(Handle(h)));
        for _ in 0..40 {
            let r = e.dispatch_free_in(c, who, &f, None);
            let it = e.st.items.get(bread).unwrap();
            let now = (it.at.clone(), it.owner);
            if r.done {
                return now;
            }
            assert_eq!(now, (stall.clone(), Some(seller)), "{class} failed");
        }
        panic!("no {class} succeeded: log {:?} gaps {:?}", e.st.acts.log.last(), e.st.gaps);
    };
    assert_eq!(run(&mut e, "talk_society.negotiate"), (stall.clone(), Some(seller)));
    assert_eq!(run(&mut e, "things_exchange.buy"), (ItemAt::Person { slot: PersonSlot::Hand, holder: me }, Some(me)));
}

/// s13 6.3.1 (`source_here`, `seller_has`): without a person who sells his own thing there is no
/// purchase. It is refused with the reason, and the thing stays where and whose it was.
#[test]
fn a_purchase_from_nobody_is_refused() {
    use we_contracts::control::{EntityRef, Handle};
    use we_contracts::scales::{PlaceSlot, RefuseReason, Role};
    let mut e = bare(88, 3);
    let who = e.info().head.unwrap();
    let c = e.attach(who, ControlMode::External).unwrap();
    empty_hands(&mut e, who);
    let me = ActorId::Person(who);
    let others: Vec<ActorId> = e.st.people.keys().filter(|p| *p != who).map(ActorId::Person).collect();
    let (seller, third) = (others[0], others[1]);
    let place = e.st.whereabouts.place_of(me).unwrap();
    let stall = ItemAt::Place { slot: PlaceSlot::Place, holder: place, pos: None };
    let bread = give(&mut e, who, ItemKind::Food, "bread", 0.8, PersonSlot::Hand);
    let s = e.sessions.get_mut(&c).unwrap();
    let by_seller = (Role::Recipient, EntityRef::Stranger(Handle(s.handle(HKey::Actor(seller)))));
    let at_shop = (Role::Source, EntityRef::Place(Handle(s.handle(HKey::Place(place)))));
    for (owner, from, lacks) in [
        // The seller offers what is a third person's.
        (third, Some(by_seller), Role::Patient),
        // Nobody sells it: no seller is named, or only the place.
        (seller, None, Role::Recipient),
        (seller, Some(at_shop), Role::Recipient),
    ] {
        let it = e.st.items.get_mut(bread).unwrap();
        (it.at, it.owner) = (stall.clone(), Some(owner));
        let mut f = frame_on(&mut e, c, "things_exchange.buy", &[(Role::Patient, bread)]);
        f.roles.extend(from);
        let r = e.dispatch_free_in(c, who, &f, None);
        assert!(!r.done, "{lacks:?}: {r:?}");
        let it = e.st.items.get(bread).unwrap();
        assert_eq!((&it.at, it.owner), (&stall, Some(owner)), "{lacks:?}");
        let log = e.st.acts.log.last().unwrap();
        assert!(!log.ok, "{log:?}");
        assert_eq!(log.refusal.as_ref().map(|x| (x.reason, x.role)), Some((RefuseReason::ThingNone, Some(lacks))));
    }
}

/// s13 6.3.5: who sells a thing of a third person hands it over all the same (society never forbids),
/// and the theft from its owner reaches the law. The sale of an own thing is no offence.
#[test]
fn selling_a_thing_of_a_third_person_is_a_theft_from_him() {
    use we_contracts::control::{EntityRef, Handle};
    use we_contracts::effect::OffenceKind;
    use we_contracts::scales::Role;
    let mut e = bare(89, 3);
    let who = e.info().head.unwrap();
    let c = e.attach(who, ControlMode::External).unwrap();
    let me = ActorId::Person(who);
    let others: Vec<PersonId> = e.st.people.keys().filter(|p| *p != who).collect();
    let (buyer, third) = (ActorId::Person(others[0]), others[1]);
    let thefts = |e: &Engine<MemStore>| -> Vec<Option<PersonId>> {
        e.st.society.raw.iter().filter(|r| r.kind == OffenceKind::Stole && r.actor == who).map(|r| r.victim).collect()
    };
    // The skill roll may fail; each try is on a new thing. His own first: it leaves no case.
    for owner in [me, ActorId::Person(third)] {
        let mut sold = false;
        for _ in 0..40 {
            empty_hands(&mut e, who);
            let bread = give(&mut e, who, ItemKind::Food, "bread", 0.8, PersonSlot::Hand);
            e.st.items.get_mut(bread).unwrap().owner = Some(owner);
            let mut f = frame_on(&mut e, c, "things_exchange.sell", &[(Role::Patient, bread)]);
            let h = e.sessions.get_mut(&c).unwrap().handle(HKey::Actor(buyer));
            f.roles.insert(Role::Recipient, EntityRef::Stranger(Handle(h)));
            if e.dispatch_free_in(c, who, &f, None).done {
                let it = e.st.items.get(bread).unwrap();
                assert_eq!((&it.at, it.owner), (&ItemAt::Person { slot: PersonSlot::Hand, holder: buyer }, Some(buyer)));
                sold = true;
                break;
            }
        }
        assert!(sold, "no sale succeeded: log {:?} gaps {:?}", e.st.acts.log.last(), e.st.gaps);
        if owner == me {
            assert_eq!(thefts(&e), vec![]);
        }
    }
    let cases = thefts(&e);
    assert!(!cases.is_empty() && cases.iter().all(|v| *v == Some(third)), "{cases:?}");
}

/// DECISIONS.md 68: who hands a thing to its owner steals nothing from him, by whatever act he does it. In
/// the hands of anybody else the same thing is a theft from the owner.
#[test]
fn handing_a_thing_to_its_owner_is_no_theft() {
    use we_contracts::control::{EntityRef, Handle};
    use we_contracts::effect::OffenceKind;
    use we_contracts::scales::Role;
    for class in ["transfer_possession", "things_exchange.return", "things_exchange.give"] {
        let mut e = bare(89, 3);
        let who = e.info().head.unwrap();
        let c = e.attach(who, ControlMode::External).unwrap();
        let others: Vec<PersonId> = e.st.people.keys().filter(|p| *p != who).collect();
        let (owner, stranger) = (others[0], others[1]);
        let here = e.st.whereabouts.place_of(ActorId::Person(who)).unwrap();
        for p in [owner, stranger] {
            assert!(crate::engine::put(&mut e.st, ActorId::Person(p), here));
            empty_hands(&mut e, p);
        }
        for (to, want) in [(owner, None), (stranger, Some(owner))] {
            // A roll may fail; each try is on a new thing.
            let done = (0..40).any(|_| {
                empty_hands(&mut e, who);
                let bread = give(&mut e, who, ItemKind::Food, "bread", 0.8, PersonSlot::Hand);
                e.st.items.get_mut(bread).unwrap().owner = Some(ActorId::Person(owner));
                let mut f = frame_on(&mut e, c, class, &[(Role::Patient, bread)]);
                let h = e.sessions.get_mut(&c).unwrap().handle(HKey::Actor(ActorId::Person(to)));
                f.roles.insert(Role::Recipient, EntityRef::Stranger(Handle(h)));
                let done = e.dispatch_free_in(c, who, &f, None).done;
                let taken = ItemAt::Person { slot: PersonSlot::Hand, holder: ActorId::Person(to) };
                assert!(!done || e.st.items.get(bread).unwrap().at == taken, "{class}: {:?}", e.st.gaps);
                done
            });
            assert!(done, "{class}: log {:?} gaps {:?}", e.st.acts.log.last(), e.st.gaps);
            let robbed: Vec<Option<PersonId>> =
                e.st.society.raw.iter().filter(|r| r.kind == OffenceKind::Stole && r.actor == who).map(|r| r.victim).collect();
            assert!(robbed.iter().all(|v| *v == want) && robbed.is_empty() == want.is_none(), "{class} to {to:?}: {robbed:?}");
        }
    }
}

/// A broken rope mended by the craft engine is whole. The core steps of the act say "attached" and
/// "made of the rope" first; its thing is made by the residue, so the rope is not used up and its
/// new state must stand, for an act done at once and for the late contract of a long one.
#[test]
fn a_mended_thing_is_whole() {
    use we_contracts::effect::{Effect, ThingSpec};
    use we_contracts::keys::StateKey;
    use we_contracts::scales::Role;
    let mut e = bare(84, 3);
    let who = e.info().head.unwrap();
    let me = ActorId::Person(who);
    let c = e.attach(who, ControlMode::External).unwrap();
    let bag = ItemAt::Person { slot: PersonSlot::Bag, holder: me };
    let carried: Vec<ItemId> = e.st.items.on(me).iter().map(|it| it.id).collect();
    for id in carried {
        e.st.items.get_mut(id).unwrap().at = bag.clone();
    }
    // The grasp step of the class takes an instrument; mending a rope needs none itself.
    let knife = give(&mut e, who, ItemKind::Tool, "knife", 0.15, PersonSlot::Bag);
    let broken = |e: &mut Engine<MemStore>| {
        let rope = give(e, who, ItemKind::Rope, "rope", 0.5, PersonSlot::Bag);
        e.st.items.get_mut(rope).unwrap().state = ItemState::Broken;
        rope
    };
    // The craft roll may fail; each attempt is on a new rope with new dice.
    let mut tries = 0;
    let rope = loop {
        let rope = broken(&mut e);
        let f = frame_on(&mut e, c, "craft.repair", &[(Role::Patient, rope), (Role::Instrument, knife)]);
        let r = e.dispatch_free_in(c, who, &f, None);
        assert!(gaps(&e, "world.acts.typed").is_empty(), "{:?}", e.st.gaps);
        if r.done {
            break rope;
        }
        // The grasp may have left the knife in the hand, and the work needs both.
        e.st.items.get_mut(knife).unwrap().at = bag.clone();
        tries += 1;
        assert!(tries < 40, "no repair succeeded: log {:?}", e.st.acts.log.last());
    };
    let whole = |e: &Engine<MemStore>, rope: ItemId| {
        assert_eq!(e.st.items.get(rope).map(|it| it.state), Some(ItemState::Whole), "gaps {:?}", e.st.gaps);
        assert_eq!(e.st.entity_states.get(&TargetRef::Item(rope)), None);
        assert!(!e.st.attached.contains(&rope), "what mended it is part of it");
    };
    whole(&e, rope);

    let rope = broken(&mut e);
    let at = e.st.whereabouts.place_of(me).unwrap();
    let spec = ThingSpec { spec: SpecKey::new("thing").unwrap(), kind: ItemKind::Misc, mass_kg: 0.5, from: vec![rope], state: ItemState::Whole };
    let contract = [
        Effect::EntityState { entity: TargetRef::Item(rope), from: None, to: StateKey::new("attached").unwrap() },
        Effect::ItemState { item: rope, from: None, to: ItemState::Whole },
        Effect::ItemMade { spec, by: me, at },
    ];
    let now = e.st.now;
    e.apply_late_contract(&contract, true, now, "t.contract");
    whole(&e, rope);
    assert!(gaps(&e, "t.contract").is_empty(), "{:?}", e.st.gaps);
}

/// Indoors, the air of an act is the dwelling's own; a world without weather has none, and the
/// act is not staged on outdoor air.
#[test]
fn indoor_air_is_the_dwelling_air() {
    let mut e = bare(80, 3);
    let who = e.info().head.unwrap();
    e.act_air(who, false).expect("bare weather outside");
    let inside = e.act_air(who, true).expect("the dwelling air of the bare weather");
    let site = e.st.people.get(who).unwrap().core.site;
    let room = we_sim::sky::sheltered_env(&e.st, &e.or, site, e.st.now).unwrap();
    assert_eq!(Some(inside.0), room.air_c);
    assert_eq!(Some(inside.1 / 100.0), room.rh.map(|h| h.clamp(0.0, 1.0)));
    e.or.weather = None;
    assert!(e.act_air(who, true).is_err());
}

/// A chained trades act, dispatched on a client, leaves the steps the trades engine did not run as
/// named gaps: through the staging, the attempt, `settle_act` and the residue router. A botched act
/// owes no step.
#[test]
fn a_dispatched_trades_chain_names_its_unrun_steps_in_the_gap() {
    use we_contracts::control::Handle;
    use we_contracts::scales::Role;
    let mut e = bare(85, 3);
    let who = e.info().head.unwrap();
    let client = e.st.people.keys().find(|p| *p != who).expect("a second person");
    let c = e.attach(who, ControlMode::External).unwrap();
    let h = Handle(e.sessions.get_mut(&c).unwrap().handle(HKey::Actor(ActorId::Person(client))));
    let mut f = frame("tr.shave_client");
    f.roles.insert(Role::Patient, EntityRef::Stranger(h));
    f.roles.insert(Role::Recipient, EntityRef::Stranger(h));
    // The craft roll may fail; the dice of each attempt differ.
    let mut tries = 0;
    loop {
        let r = e.dispatch_free_in(c, who, &f, None);
        assert!(e.st.acts.log.last().is_some_and(|row| row.ok), "refused: {:?}", e.st.acts.log.last());
        for code in ["world.acts.typed", "world.acts.stage"] {
            assert!(gaps(&e, code).is_empty(), "{:?}", e.st.gaps);
        }
        if r.done {
            break;
        }
        assert!(gaps(&e, "world.acts.residue").iter().all(|g| !g.contains(":ref:")), "a botched shave owes no step: {:?}", e.st.gaps);
        tries += 1;
        assert!(tries < 40, "no shave succeeded: log {:?}", e.st.acts.log.last());
    }
    let seen = gaps(&e, "world.acts.residue");
    for want in ["tr.shave_client:ref:body_care:shave_other", "tr.shave_client:ref:tr.take_payment"] {
        assert!(seen.iter().any(|g| g == want), "{want}: {seen:?}");
    }
}

/// A shift, which the trades engine delegates whole, is a named gap of the dispatched act.
#[test]
fn a_dispatched_shift_is_named_as_delegated_in_the_gap() {
    let mut e = bare(86, 3);
    let who = e.info().head.unwrap();
    let c = e.attach(who, ControlMode::External).unwrap();
    let r = e.dispatch_free_in(c, who, &frame("tr.shift"), None);
    assert!(r.done, "{r:?} log {:?} gaps {:?}", e.st.acts.log.last(), e.st.gaps);
    let seen = gaps(&e, "world.acts.residue");
    assert!(seen.iter().any(|g| g == "tr.shift:delegate:tr.shift"), "{seen:?}");
}

/// Every kind of row a family engine leaves undone is a gap that names the class and the missing
/// step. The rows are built by hand, one of each kind. (An engine error is `world.acts.unresolved`.)
#[test]
fn unrun_steps_of_an_act_are_named_in_the_gap() {
    use we_acts_material::common::MatEffect;
    use we_acts_material::typed::{DELEGATED, REF_STEP};
    let mut e = bare(84, 3);
    let who = ActorId::Person(e.info().head.unwrap());
    let rows = [(REF_STEP, "body_care:shave_other", "tr.shave_client"), (DELEGATED, "tr.shift", "tr.shift"), ("set", "clean", "+1")]
        .into_iter()
        .map(|(what, key, delta)| residue::Row {
            owner: we_acts_material::Owner::Body,
            seq: 1,
            class: we_contracts::keys::ClassId::new("tr.shave_client").unwrap(),
            actor: who,
            held: false,
            effect: MatEffect::Symbolic { who: None, role: "actor".into(), what: what.into(), key: key.into(), delta: delta.into() },
        })
        .collect();
    e.apply_residue(rows, e.st.now);
    let seen = gaps(&e, "world.acts.residue");
    for want in ["tr.shave_client:ref:body_care:shave_other", "tr.shift:delegate:tr.shift", "body:symbolic"] {
        assert!(seen.iter().any(|g| g == want), "{want}: {seen:?}");
    }
}

/// A trades act is staged with the world's body flags and the people at the place, and its
/// time is the trades engine's own price.
#[test]
fn trades_act_runs_the_trades_engine() {
    let mut e = bare(81, 3);
    let who = e.info().head.unwrap();
    let c = e.attach(who, ControlMode::External).unwrap();
    let acts = std::sync::Arc::clone(&e.acts);
    let cls = acts.catalog.classes().find(|k| k.family.as_str() == "trades").expect("a trades class").id.clone();
    // Trades class ids are the "tr."-prefixed keys of the trades table ("tr.mine_ore"), so class_key
    // returns them unchanged.
    let key = super::typed::class_key(&cls, "trades").to_string();
    let typed = {
        let facts = e.act_facts(who, &acts.catalog);
        let af = ActFrame { cls: cls.clone(), lemma: None, roles: Default::default(), unbound: Vec::new(), source: we_contracts::scales::FrameSource::Free };
        e.trades_typed(who, &key, &af, &facts, None).unwrap()
    };
    let we_acts_material::Typed::Trades { facts: x, .. } = &typed else { panic!("{typed:?}") };
    assert_eq!(x.flags.get("awake"), Some(&true));
    assert!(x.people.is_some(), "the people at the place are known");
    let r = e.dispatch_free_in(c, who, &Frame { class: cls.clone(), roles: Default::default(), amount: None }, None);
    assert!(gaps(&e, "world.acts.typed").is_empty(), "{r:?} {:?}", e.st.gaps);
    if let Ok(v) = we_acts_material::judge_typed(&typed, None) {
        if let (Some(s), Some(row)) = (v.seconds, e.st.acts.log.last()) {
            if row.ok && row.process.is_none() {
                assert!((row.seconds - s).abs() < 1e-6, "log {row:?} typed {s}");
            }
        }
    }
}

/// A person with nothing on him, at the place of his site under `key` ("street", "field") or, for
/// "home", at his home.
pub(super) fn with_nothing_at(seed: u64, key: &str) -> (Engine<MemStore>, ControllerId, PersonId, PlaceId) {
    let mut e = bare(seed, 3);
    let who = e.info().head.unwrap();
    let c = e.attach(who, ControlMode::External).unwrap();
    let me = ActorId::Person(who);
    let carried: Vec<ItemId> = e.st.items.on(me).iter().map(|it| it.id).collect();
    for id in carried {
        e.st.remove_item(id).unwrap();
    }
    let g = &e.graphs[&e.st.people.get(who).unwrap().core.site];
    let at = if key == "home" { g.home_of[&who] } else { g.keys[key] };
    assert!(crate::engine::put(&mut e.st, me, at));
    (e, c, who, at)
}

/// The typed facts the world gives an elements act with these roles.
pub(super) fn elements_facts(
    e: &mut Engine<MemStore>,
    who: PersonId,
    class: &str,
    roles: &[(we_contracts::scales::Role, TargetRef)],
) -> Result<(we_acts_material::elements::ElFrame, we_acts_material::elements::ElFacts), String> {
    let acts = Arc::clone(&e.acts);
    let facts = e.act_facts(who, &acts.catalog);
    let af = ActFrame {
        cls: ClassId::new(class).unwrap(),
        lemma: None,
        roles: roles.iter().map(|(r, id)| (*r, RoleFill::Entity(id.clone()))).collect(),
        unbound: Vec::new(),
        source: we_contracts::scales::FrameSource::Free,
    };
    match e.elements_typed(who, class, &af, &facts, None)? {
        we_acts_material::Typed::Elements { frame, facts } => Ok((frame, facts)),
        other => panic!("{other:?}"),
    }
}

/// Why the elements engine refuses the act on the facts of the world; None = it allows it.
pub(super) fn elements_refusal(e: &mut Engine<MemStore>, who: PersonId, class: &str) -> Option<String> {
    let (frame, facts) = elements_facts(e, who, class, &[]).unwrap_or_else(|why| panic!("{class} not staged: {why}"));
    we_acts_material::elements::judge(&frame, &facts).err().map(|r| r.code)
}

/// A fire of 5 kg of dry wood that an act of `who` left at `place`.
pub(super) fn put_fire(e: &mut Engine<MemStore>, who: PersonId, place: PlaceId, lit: bool) {
    use we_environ::fire::sources::SourceKind;
    let source = we_links::fire::acts::new_source(SourceKind::Campfire, 5.0, 15.0, lit);
    e.acts_ext.elements.fires.insert(place, ActFire { source, smoulder: !lit, by: ActorId::Person(who) });
}

/// REQ-ACTS-MAT-ELEM: kindling with firewood and a flint in the hands runs on the facts of the world and
/// leaves a burning fire at the place.
#[test]
fn kindling_with_firewood_and_flint_lights_a_fire() {
    let (mut e, c, who, street) = with_nothing_at(91, "street");
    let me = ActorId::Person(who);
    let mut tries = 0;
    let wood = loop {
        empty_hands(&mut e, who);
        give(&mut e, who, ItemKind::Tool, "flint_steel", 0.1, PersonSlot::Hand);
        let wood = give(&mut e, who, ItemKind::Misc, "firewood", 2.0, PersonSlot::Hand);
        let r = e.dispatch_free_in(c, who, &frame("el.kindle"), None);
        for code in ["world.acts.typed", "world.acts.stage", "world.acts.port"] {
            assert!(gaps(&e, code).is_empty(), "{r:?} {:?}", e.st.gaps);
        }
        let log = e.st.acts.log.last().unwrap();
        assert!(log.refusal.is_none(), "{log:?}");
        if e.acts_ext.elements.fires.get(&street).is_some_and(|f| f.source.lit) {
            assert!(r.done, "{r:?}");
            break wood;
        }
        // The roll may fail, and a fumble burns the hand; each attempt has new wood and new dice.
        e.st.people.get_mut(who).unwrap().body.as_mut().unwrap().wounds.clear();
        tries += 1;
        assert!(tries < 40, "no fire was lit: log {:?} gaps {:?}", e.st.acts.log.last(), e.st.gaps);
    };
    let fire = &e.acts_ext.elements.fires[&street];
    assert!(fire.burning() && fire.by == me, "{fire:?}");
    assert!(e.st.items.get(wood).is_none(), "the wood is on the fire");
}

/// Without a flame, a flint or dry branches at the place there is nothing to light a fire with: the act is
/// staged, since the world knows all of that, and refused.
#[test]
fn kindling_without_a_flame_source_is_refused() {
    let (mut e, c, who, _) = with_nothing_at(92, "street");
    let wood = give(&mut e, who, ItemKind::Misc, "firewood", 2.0, PersonSlot::Hand);
    assert_eq!(elements_refusal(&mut e, who, "el.kindle").as_deref(), Some("no_flame"));
    let r = e.dispatch_free_in(c, who, &frame("el.kindle"), None);
    assert!(!r.done, "{r:?}");
    let log = e.st.acts.log.last().unwrap();
    assert!(!log.ok && log.refusal.is_some(), "{log:?}");
    assert!(gaps(&e, "world.acts.typed").is_empty(), "{:?}", e.st.gaps);
    assert!(e.acts_ext.elements.is_empty());
    assert_eq!(e.st.items.get(wood).map(|it| it.mass_kg), Some(2.0));

    // At home a scene may derive a hearth to take the flame from: there nobody knows.
    let (mut e, _, who, _) = with_nothing_at(92, "home");
    give(&mut e, who, ItemKind::Misc, "firewood", 2.0, PersonSlot::Hand);
    let why = elements_facts(&mut e, who, "el.kindle", &[]).unwrap_err();
    assert!(why.contains(super::typed::NO_HEARTH), "{why}");
}

/// Frozen ground, ice, standing water, mud and lying snow are not in the world: an act that hangs on one is
/// not staged, and the gap names the class and the fact. An act that is refused whatever they are is staged.
#[test]
fn an_elements_act_names_the_fact_the_world_lacks() {
    let (mut e, c, who, field) = with_nothing_at(93, "field");
    give(&mut e, who, ItemKind::Tool, "pick", 2.0, PersonSlot::Hand);
    for (class, lacks) in [
        ("el.dig_ditch", "frozen ground"),
        ("el.dig_pit", "frozen ground"),
        ("el.break_ice", "ice and its thickness"),
        ("el.drain", "standing water"),
        ("el.wallow", "mud and snow"),
        ("el.shelter", "cover"),
    ] {
        let why = elements_facts(&mut e, who, class, &[]).unwrap_err();
        assert!(why.starts_with(&format!("elements.{}: ", &class[3..])) && why.contains(lacks), "{why}");
    }
    e.dispatch_free_in(c, who, &frame("el.dig_ditch"), None);
    assert_eq!(gaps(&e, "world.acts.typed"), ["elements.dig_ditch: frozen ground is not modelled"]);

    // Snow to melt is unknown only when there is a fire and a pot to melt it in.
    assert_eq!(elements_refusal(&mut e, who, "el.melt_snow").as_deref(), Some("no_fireproof"));
    give(&mut e, who, ItemKind::Container, "pot", 1.0, PersonSlot::Hand);
    put_fire(&mut e, who, field, true);
    let why = elements_facts(&mut e, who, "el.melt_snow", &[]).unwrap_err();
    assert!(why.contains("lying snow"), "{why}");

    // A paved street is not dug, frozen or not.
    let (mut e, _, who, _) = with_nothing_at(93, "street");
    assert_eq!(elements_refusal(&mut e, who, "el.dig_ditch").as_deref(), Some("not_diggable"));
    e.or.weather = None;
    let why = elements_facts(&mut e, who, "el.dig_ditch", &[]).unwrap_err();
    assert!(why.contains("weather"), "{why}");
}

/// Snow that falls now lies on the ground, and rain falls on the open ground and not under a roof.
#[test]
fn the_weather_reaches_the_elements_facts_out_of_doors_only() {
    for (air_c, snow_mm_h, surface, footing) in [(-5.0, 2.0, "snow", "poor"), (8.0, 0.0, "mud", "poor")] {
        for (key, indoors) in [("field", false), ("home", true)] {
            let (mut e, _, who, _) = with_nothing_at(94, key);
            let mut w = EngineConfig::bare().bare_weather.unwrap();
            (w.air_c, w.precip_mm_h, w.snow_mm_h, w.wind_m_s) = (air_c, 2.0, snow_mm_h, 7.0);
            e.or.weather = Some(Arc::new(crate::genesis::ConstWeather(w)));
            // The rain of three hours is more than the owner's threshold (s01 3.9).
            e.or.cfg.mud_rain_mm = Some(5.0);
            let (_, f) = elements_facts(&mut e, who, "el.flee_fire", &[]).unwrap();
            let got = (f.env.surface.as_deref(), f.env.footing.as_deref(), f.env.rain_mm, f.env.snow_mm, f.env.wind_ms);
            let want = if indoors { (Some("dry"), Some("good"), 0.0, 0.0, 0.0) } else { (Some(surface), Some(footing), 2.0 - snow_mm_h, snow_mm_h, 7.0) };
            assert_eq!(got, want, "{key} at {air_c} C");
            assert_eq!(f.materials.contains(surface), !indoors, "{key} at {air_c} C: {:?}", f.materials);
        }
    }
}

/// The fire an act lit is the fire of its place: feeding it binds it, and the wood goes on it. Indoors the
/// act is not staged without one; outdoors it is refused, for no scene derives a hearth there.
#[test]
fn a_place_fire_is_seen_by_feed() {
    let (mut e, c, who, home) = with_nothing_at(95, "home");
    let wood = give(&mut e, who, ItemKind::Misc, "firewood", 1.0, PersonSlot::Hand);
    let why = elements_facts(&mut e, who, "el.feed", &[]).unwrap_err();
    assert_eq!(why, format!("elements.feed: {}", super::typed::NO_HEARTH));
    // Embers can be fanned, but there is no flame to lay wood on.
    put_fire(&mut e, who, home, false);
    assert_eq!(elements_refusal(&mut e, who, "el.fan"), None);
    assert!(elements_facts(&mut e, who, "el.feed", &[]).is_err());

    put_fire(&mut e, who, home, true);
    let (named, facts) = elements_facts(&mut e, who, "el.feed", &[]).unwrap();
    let bound = we_acts_material::elements::bind(&named, &facts);
    assert_eq!(bound.roles.get("destination"), Some(&TargetRef::Place(home)));
    assert_eq!(bound.roles.get("material"), Some(&TargetRef::Item(wood)));
    let r = e.dispatch_free_in(c, who, &frame("el.feed"), None);
    assert!(r.done, "{r:?} log {:?} gaps {:?}", e.st.acts.log.last(), e.st.gaps);
    assert!(gaps(&e, "world.acts.typed").is_empty(), "{:?}", e.st.gaps);
    let kg = e.acts_ext.elements.fires[&home].source.fuel_kg;
    assert!((kg - 6.0).abs() < 1e-9, "{kg} kg on the fire, gaps {:?}", e.st.gaps);
    assert!(e.st.items.get(wood).is_none());

    let (mut e, _, who, street) = with_nothing_at(95, "street");
    give(&mut e, who, ItemKind::Misc, "firewood", 1.0, PersonSlot::Hand);
    assert_eq!(elements_refusal(&mut e, who, "el.feed").as_deref(), Some("no_fire_lit"));
    // The fire of another place is not the one here.
    let site = e.st.people.get(who).unwrap().core.site;
    let other = e.graphs[&site].home_of[&who];
    assert_ne!(other, street);
    let there = [(we_contracts::scales::Role::Destination, TargetRef::Place(other))];
    let why = elements_facts(&mut e, who, "el.feed", &there).unwrap_err();
    assert!(why.contains("destination is not where the actor is"), "{why}");
}

/// The fire of the place cooks: a food act that needs heat is staged at it and done, where it was left to
/// the generic path without one. Craft work has its heat too.
#[test]
fn a_place_fire_gives_heat_to_food_and_craft_acts() {
    use we_acts_material::craft::CraftPlace;
    use we_acts_material::Typed;
    use we_contracts::scales::Role;
    let (mut e, c, who, home) = with_nothing_at(96, "home");
    let me = ActorId::Person(who);
    let meat = give(&mut e, who, ItemKind::Food, "meat", 0.5, PersonSlot::Hand);
    let acts = Arc::clone(&e.acts);
    let af = |class: &str| ActFrame {
        cls: ClassId::new(class).unwrap(),
        lemma: None,
        roles: BTreeMap::from([(Role::Patient, RoleFill::Entity(TargetRef::Item(meat)))]),
        unbound: Vec::new(),
        source: we_contracts::scales::FrameSource::Free,
    };
    let craft_heat = |e: &mut Engine<MemStore>| {
        let facts = e.act_facts(who, &acts.catalog);
        match e.craft_typed(who, "cut", &af("craft.cut"), &facts).unwrap() {
            Typed::Craft { facts, .. } => facts.place.heat_c,
            other => panic!("{other:?}"),
        }
    };
    let facts = e.act_facts(who, &acts.catalog);
    let why = e.food_typed(who, "roast", &af("food.roast"), &facts, None).unwrap_err();
    assert_eq!(why, format!("food.roast: {}", super::typed::NO_HEARTH));
    assert_eq!(craft_heat(&mut e), None);

    put_fire(&mut e, who, home, true);
    match e.food_typed(who, "roast", &af("food.roast"), &facts, None).unwrap() {
        Typed::Food { facts, .. } => assert!(facts.heat_modes().contains(&("roast".to_string(), "campfire".to_string())), "{:?}", facts.place.heat),
        other => panic!("{other:?}"),
    }
    assert_eq!(craft_heat(&mut e), CraftPlace::heat_of("campfire"));

    // The heating step has a roll; the dice of each attempt differ.
    let thaw = frame_on(&mut e, c, "food.thaw", &[(Role::Patient, meat)]);
    let mut tries = 0;
    while !e.dispatch_free_in(c, who, &thaw, None).done {
        tries += 1;
        assert!(tries < 40, "nothing thawed: log {:?} gaps {:?}", e.st.acts.log.last(), e.st.gaps);
        e.st.items.get_mut(meat).unwrap().at = ItemAt::Person { slot: PersonSlot::Hand, holder: me };
        e.st.people.get_mut(who).unwrap().body.as_mut().unwrap().wounds.clear();
    }
    assert!(gaps(&e, "world.acts.typed").is_empty(), "{:?}", e.st.gaps);

    // Out of doors no scene derives a hearth: the act is staged and has no heat.
    let (mut e, _, who, _) = with_nothing_at(96, "street");
    let facts = e.act_facts(who, &acts.catalog);
    match e.food_typed(who, "roast", &af("food.roast"), &facts, None).unwrap() {
        Typed::Food { facts, .. } => assert!(facts.place.heat.is_empty()),
        other => panic!("{other:?}"),
    }
}

/// The vessels of the elements facts come from the item records and the water store; a broken pot is no
/// vessel, and broken firewood still burns. Wet wood is wet fuel.
#[test]
fn the_elements_facts_have_the_things_as_they_are() {
    let (mut e, _, who, _) = with_nothing_at(97, "street");
    let pot = give(&mut e, who, ItemKind::Container, "pot", 1.0, PersonSlot::Hand);
    let wood = give(&mut e, who, ItemKind::Misc, "firewood", 2.0, PersonSlot::Bag);
    give(&mut e, who, ItemKind::Tool, "flint_steel", 0.1, PersonSlot::Hand);
    e.acts_ext.elements.water.insert(pot, HeldWater { kg: 1.2, temp_c: 15.0, boiled: false });
    let (_, f) = elements_facts(&mut e, who, "el.carry_water", &[]).unwrap();
    let held = f.held.iter().find(|i| i.id == TargetRef::Item(pot)).unwrap();
    assert!(held.has("fireproof") && held.in_hand, "{held:?}");
    assert_eq!((held.cap_kg, held.fill_water_kg), (we_space::items::capacity_l("pot"), Some(1.2)));
    assert!(f.load_ok && !f.hands_bound);
    assert_eq!(elements_refusal(&mut e, who, "el.carry_water"), None);

    for id in [pot, wood] {
        e.st.items.get_mut(id).unwrap().state = ItemState::Broken;
    }
    let (_, f) = elements_facts(&mut e, who, "el.kindle", &[]).unwrap();
    let held = f.held.iter().find(|i| i.id == TargetRef::Item(pot)).unwrap();
    assert!(!held.has("container") && !held.has("fireproof"), "{held:?}");
    assert_eq!((held.cap_kg, held.fill_water_kg), (None, None));
    assert!(f.near.iter().any(|i| i.id == TargetRef::Item(wood) && i.has("fuel")), "{:?}", f.near);
    assert!(!f.fuel_wet);
    assert_eq!(elements_refusal(&mut e, who, "el.carry_water").as_deref(), Some("no_water_in_hand"));

    e.st.items.get_mut(wood).unwrap().state = ItemState::Wet;
    assert!(elements_facts(&mut e, who, "el.kindle", &[]).unwrap().1.fuel_wet);
}
