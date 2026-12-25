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

/// DECISIONS 35: the pipeline refuses a staged act nobody timed, and the world reports its gap when it
/// takes the act back.
#[test]
fn an_untimed_staged_act_leaves_its_gap() {
    use we_acts_social::common::RollCtx;
    use we_acts_social::family::THINGS;
    use we_acts_social::staging::Staged;
    use we_acts_social::things::{XCls, XDoor, XEnt, XFacts, XFrame};
    use we_contracts::keys::DoorId;
    use we_contracts::scales::DoorState;
    let mut e = bare(82, 3);
    let me = ActorId::Person(e.info().head.unwrap());
    let fam = SocialFamily::things().unwrap();
    let mut x = XFacts::new(me);
    x.doors.insert(DoorId(1), XDoor { state: DoorState::Closed, inside: false, lockable: true, owner: None });
    assert!(x.timing.is_empty());
    let f = XFrame::new(XCls::Open, me).p(XEnt::Door(DoorId(1)));
    let cls = fam.stage(Staged::Things { f, x, roll: RollCtx::new(THINGS, "open", me, None, 1000, 7) }).unwrap();
    let now = e.st.now;
    e.settle_social(&fam, me, &cls, false, now);
    let told = gaps(&e, "world.acts.social");
    assert!(told.iter().any(|g| g == "things_exchange.open:gap:timing"), "{told:?}");
    assert!(fam.staged(me, &cls).is_none());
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
    let out = e.act_air(who, false).expect("bare weather outside");
    let inside = e.act_air(who, true).expect("the dwelling air of the bare weather");
    let site = e.st.people.get(who).unwrap().core.site;
    let room = we_sim::sky::sheltered_env(&e.st, &e.or, site, e.st.now).unwrap();
    assert_eq!(Some(inside.0), room.air_c);
    assert_eq!(Some(inside.1 / 100.0), room.rh.map(|h| h.clamp(0.0, 1.0)));
    let _ = out;
    e.or.weather = None;
    assert!(e.act_air(who, true).is_err());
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
