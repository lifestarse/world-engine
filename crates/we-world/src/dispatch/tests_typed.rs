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
    e.advance(we_core::time::Span((wait_s * 1000.0) as i64)).unwrap();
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
    let cls = e.acts.catalog.classes().find(|k| k.family.as_str() == "elements").expect("an element class").id.clone();
    let r = e.dispatch_free_in(c, who, &Frame { class: cls.clone(), roles: Default::default(), amount: None }, None);
    assert_eq!(r.verb, cls.as_str());
    assert!(gaps(&e, "world.acts.typed").iter().any(|g| g.starts_with("elements.")), "{:?}", e.st.gaps);
}

/// A frame of `class` with roles bound to items through the controller's handles.
fn frame_on(e: &mut Engine<MemStore>, c: ControllerId, class: &str, roles: &[(we_contracts::scales::Role, ItemId)]) -> Frame {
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

/// Forging iron needs 900 C. The forge of a place is not modelled, so with no fire at all and
/// with only a lit candle (300 C) in reach the act is not staged, for the same reason: a
/// candle must not turn the missing fact into a refusal. A lit thing hot enough stages it.
#[test]
fn a_lit_candle_does_not_hide_the_unmodelled_forge() {
    use we_acts_material::craft;
    use we_contracts::scales::Role;
    let mut e = bare(82, 3);
    let who = e.info().head.unwrap();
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
    let why = "craft.forge: hearths and forges of a place are not modelled";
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
/// its symbolic body deltas, which no world store takes yet, are reported, not dropped.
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
/// taken back by the world, and its symbolic rows (which no world store takes yet) are reported.
#[test]
fn play_art_faith_act_runs_the_typed_engine_and_its_outcome_is_taken() {
    let mut e = bare(78, 3);
    let who = e.info().head.unwrap();
    let c = e.attach(who, ControlMode::External).unwrap();
    let r = e.dispatch_free_in(c, who, &frame("play_art_faith.relax_muse"), None);
    assert!(r.done, "{r:?} gaps {:?}", e.st.gaps);
    assert!(gaps(&e, "world.acts.typed").is_empty(), "{:?}", e.st.gaps);
    assert!(
        gaps(&e, "world.acts.social").iter().any(|g| g.starts_with("play_art_faith.relax_muse:fx")),
        "{:?}",
        e.st.gaps
    );
    let cls = ClassId::new("play_art_faith.relax_muse").unwrap();
    let fam = e.acts.registry.social_of(&we_acts::FamilyId::new("play_art_faith").unwrap()).unwrap();
    assert!(fam.take_outcome(ActorId::Person(who), &cls).is_none(), "the outcome was taken");
    assert!(fam.staged(ActorId::Person(who), &cls).is_none());
}

/// Moods and ties of a typed social outcome reach the mind stores.
#[test]
fn social_mood_and_tie_rows_reach_the_mind() {
    use we_acts_social::common::{MoodAxis as SocMood, SocEffect, TieAxis};
    let mut e = bare(79, 3);
    let people: Vec<PersonId> = e.st.people.keys().take(2).collect();
    let (a, b) = (people[0], people[1]);
    let cls = ClassId::new("talk_society.praise").unwrap();
    let mood = |e: &Engine<MemStore>| format!("{:?}", e.st.people.get(a).unwrap().mind.mood);
    let mood0 = mood(&e);
    e.apply_soc(&cls, &SocEffect::Mood { who: TargetRef::Actor(ActorId::Person(a)), axis: SocMood::Pleasure, delta: 20 }, e.st.now);
    assert_ne!(mood(&e), mood0, "gaps {:?}", e.st.gaps);
    let tie0 = e.st.ties.get(a, b).map(|t| t.close).unwrap_or(0);
    e.apply_soc(&cls, &SocEffect::Tie { who: TargetRef::Actor(ActorId::Person(a)), toward: ActorId::Person(b), axis: TieAxis::Close, delta: 1 }, e.st.now);
    assert!(e.st.ties.get(a, b).map(|t| t.close).unwrap_or(0) > tie0, "gaps {:?}", e.st.gaps);
    // A stress mood has no contract axis: reported.
    e.apply_soc(&cls, &SocEffect::Mood { who: TargetRef::Actor(ActorId::Person(a)), axis: SocMood::Stress, delta: 1 }, e.st.now);
    assert!(gaps(&e, "world.acts.social").iter().any(|g| g == "talk_society.praise:mood"), "{:?}", e.st.gaps);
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
/// step. The rows are built by hand: an engine error (`FAILED`) is hard to provoke from a world.
#[test]
fn unrun_steps_of_an_act_are_named_in_the_gap() {
    use we_acts_material::common::MatEffect;
    use we_acts_material::typed::{DELEGATED, FAILED, REF_STEP};
    let mut e = bare(84, 3);
    let who = ActorId::Person(e.info().head.unwrap());
    let rows = [(REF_STEP, "body_care:shave_other", "tr.shave_client"), (DELEGATED, "tr.shift", "tr.shift"), (FAILED, "tempo must be > 0", "body_care.wash_hands"), ("set", "clean", "+1")]
        .into_iter()
        .map(|(what, key, delta)| residue::Row {
            owner: we_acts_material::Owner::Body,
            actor: who,
            effect: MatEffect::Symbolic { who: None, role: "actor".into(), what: what.into(), key: key.into(), delta: delta.into() },
        })
        .collect();
    e.apply_residue(rows, e.st.now);
    let seen = gaps(&e, "world.acts.residue");
    for want in ["tr.shave_client:ref:body_care:shave_other", "tr.shift:delegate:tr.shift", "body_care.wash_hands:failed:tempo must be > 0", "body:symbolic"] {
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
    // Trades class ids are the bare keys of the trades table ("mine_ore").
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
