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

pub(super) fn bare(seed: u64, persons: u32) -> Engine<MemStore> {
    let mut spec: GenesisSpec = serde_json::from_str("{}").unwrap();
    spec.persons = persons;
    let mut e = Engine::genesis(
        WorldSeed(seed),
        &spec,
        EngineConfig::bare(),
        MemStore::new(),
    )
    .unwrap();
    crate::dispatch::tests::tell_laws(&mut e);
    e
}

pub(super) fn give(
    e: &mut Engine<MemStore>,
    who: PersonId,
    kind: ItemKind,
    spec: &str,
    kg: f64,
    slot: PersonSlot,
) -> ItemId {
    let me = ActorId::Person(who);
    let id = e.st.items.create(
        &mut e.st.ids,
        kind,
        SpecKey::new(spec).unwrap(),
        kg,
        ItemSize::Small,
        ItemAt::Person { slot, holder: me },
        Some(me),
    );
    crate::dispatch::tests::with_matter(e, id);
    id
}

pub(super) fn frame(class: &str) -> Frame {
    Frame {
        class: ClassId::new(class).unwrap(),
        roles: Default::default(),
        amount: None,
        topic: None,
        due_days: None,
    }
}

/// The subjects of the gaps seen under a code.
pub(super) fn gaps(e: &Engine<MemStore>, code: &str) -> Vec<String> {
    e.st.gaps
        .seen()
        .filter(|(c, _)| c.as_str() == code)
        .map(|(_, s)| s.unwrap_or("").to_string())
        .collect()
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
    let gut = |e: &Engine<MemStore>| {
        e.st.people
            .get(who)
            .unwrap()
            .body
            .as_ref()
            .unwrap()
            .needs
            .reserves
            .gut_kcal
    };
    // Room for the whole portion, 0.8 kg x 2650 kcal = 2120 kcal: an empty store holds a day of basal need, so he
    // also owes 1000 kcal.
    e.st.people
        .get_mut(who)
        .unwrap()
        .body
        .as_mut()
        .unwrap()
        .needs
        .reserves
        .store_kcal = -1000.0;
    let kcal0 = gut(&e);
    let n0 = e.st.acts.log.len();
    let r = e.act_through(c, who, &frame("food.eat"));
    assert!(r.done, "{r:?} gaps {:?}", e.st.gaps);
    let entry = &e.st.acts.log[n0];
    assert!(entry.ok, "{entry:?}");
    let left =
        e.st.items
            .get(loaf)
            .expect("the rest of the loaf is still there")
            .mass_kg;
    assert!((left - 2.2).abs() < 1e-9, "left {left}");
    let ate = gut(&e) - kcal0;
    assert!(ate > 0.0, "the portion's energy reached the body");
    // The staged outcome's nutrition is the one eaten: no generic need without a unit.
    assert!(
        gaps(&e, "world.acts.effect")
            .iter()
            .all(|g| !g.contains("need:food")),
        "{:?}",
        e.st.gaps
    );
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
    let af = ActFrame {
        cls: ClassId::new("food.eat").unwrap(),
        lemma: None,
        roles: Default::default(),
        unbound: Vec::new(),
        source: we_contracts::scales::FrameSource::Free,
    };
    let tool_of = |e: &mut Engine<MemStore>| {
        let facts = e.act_facts(who, &acts.catalog);
        let Ok(we_acts_material::typed::Typed::Food { facts: ff, .. }) =
            e.food_typed(who, "eat", &af, &facts, None, None)
        else {
            panic!("food.eat not staged: {:?}", e.st.gaps)
        };
        ff.things
            .iter()
            .find(|t| t.id == TargetRef::Item(knife))
            .map(|t| t.tool.clone())
            .expect("the knife is seen")
    };
    let props = |e: &mut Engine<MemStore>| {
        let facts = e.act_facts(who, &acts.catalog);
        let has = |p: &str| {
            facts.entities[&TargetRef::Item(knife)]
                .props
                .iter()
                .any(|x| x.as_str() == p)
        };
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
    let cut = frame_on(
        &mut e,
        c,
        "cut",
        &[(Role::Patient, bread), (Role::Instrument, knife)],
    );

    let r = e.act_through(c, who, &cut);
    assert!(!r.done, "{r:?}");
    let log = e.st.acts.log.last().unwrap();
    assert_eq!(
        (log.class.as_str(), log.family.is_core(), log.ok),
        ("cut", true, false),
        "{log:?}"
    );
    assert_eq!(
        log.refusal.as_ref().map(|x| (x.reason, x.role)),
        Some((RefuseReason::ThingNoTool, Some(Role::Instrument)))
    );
    assert_eq!(e.st.items.get(bread), Some(&before));
    assert_eq!(e.st.entity_states.get(&TargetRef::Item(bread)), None);

    // Mended, it is let through to the roll (which may still fail).
    e.st.items.get_mut(knife).unwrap().state = ItemState::Whole;
    let n0 = e.st.acts.log.len();
    e.act_through(c, who, &cut);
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
            e.st.people
                .get(p)
                .unwrap()
                .body
                .as_ref()
                .unwrap()
                .wounds
                .iter()
                .map(|w| (w.part, w.kind))
                .collect()
        };
        let (a0, b0) = (wounds(&e, a), wounds(&e, b));

        let acts = Arc::clone(&e.acts);
        let roles = BTreeMap::from([(Role::Patient, RoleFill::Entity(patient.clone()))]);
        let facts = e.process_facts(&acts.catalog, me, &roles, None).unwrap();
        let seen = &facts.entities[&patient];
        assert_eq!(
            (seen.kind, seen.reach),
            (EntityKind::Person, true),
            "{class}"
        );
        let plan_of = |class: &str| {
            let af = ActFrame {
                cls: ClassId::new(class).unwrap(),
                lemma: None,
                roles: roles.clone(),
                unbound: Vec::new(),
                source: FrameSource::Free,
            };
            we_acts::decompose(&acts.catalog, &af).unwrap()
        };
        let cut = we_acts::judge(&acts.catalog, &plan_of("cut"), &facts);
        assert_eq!(
            (cut.ok, cut.reason, cut.role),
            (false, Some(RefuseReason::ThingUnfit), Some(Role::Patient)),
            "{class}"
        );
        let plan = plan_of(class);
        let ruling = we_acts::judge(&acts.catalog, &plan, &facts);
        assert!(ruling.ok, "{class}: {ruling:?}");
        let ctx = we_acts::OutcomeCtx {
            cat: &acts.catalog,
            actor: me,
            facts: &facts,
            ruling: Some(&ruling),
            place: facts.place.id,
            n: 1,
        };
        let fumble = we_acts::outcome(&ctx, &plan, Some(Degree::Fumble), 1.0);
        let contract = we_acts::lower(&fumble.effects, &facts);
        let now = e.st.now;
        e.apply_act_contract(&contract, now, "t.contract");

        assert!(
            gaps(&e, "t.contract").is_empty(),
            "{class}: {:?}",
            e.st.gaps
        );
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
    crate::dispatch::tests::grow_germs(&mut e, bread, 1e-4);
    let kg = e.st.items.get(bread).unwrap().mass_kg;
    let r = e.act_through(c, who, &frame("food.sniff"));
    assert!(r.done, "{r:?} gaps {:?}", e.st.gaps);
    let fact = fact_key(&format!(
        "acts.smell.{}",
        TargetRef::Item(bread).fact_word()
    ))
    .unwrap();
    assert!(
        e.st.knowledge
            .ever_learned(ActorId::Person(who), &fact, e.st.now),
        "beliefs {:?} gaps {:?}",
        e.st.knowledge.beliefs(ActorId::Person(who), e.st.now),
        e.st.gaps
    );
    assert!(e.st.items.get(bread).is_some_and(|it| it.mass_kg == kg));
}

/// Cold needs no effect of its own: bread that is put out of doors on a cold day has the cold of the place a few hours later.
/// Nothing waits in the queue for it.
#[test]
fn food_put_in_the_cold_gets_as_cold_as_its_place() {
    let mut cfg = EngineConfig::bare();
    // A day colder than the food table's chill line (`food_spoil.json` chill.cold_c, 4 C).
    if let Some(w) = cfg.bare_weather.as_mut() {
        w.air_c = 1.0;
    }
    let mut spec: GenesisSpec = serde_json::from_str("{}").unwrap();
    spec.persons = 3;
    let mut e = Engine::genesis(WorldSeed(73), &spec, cfg, MemStore::new()).unwrap();
    crate::dispatch::tests::tell_laws(&mut e);
    let who = e.info().head.unwrap();
    let c = e.attach(who, ControlMode::External).unwrap();
    // Out of doors: a dwelling never gets colder than its hearth keeps it.
    let site = e.st.people.get(who).unwrap().core.site;
    let g = e.graphs.get(&site).unwrap();
    let out = g
        .graph
        .places
        .iter()
        .find(|p| !g.indoors(p.id) && p.medium != we_contracts::scales::PlaceMedium::Water)
        .unwrap()
        .id;
    assert!(crate::engine::put(&mut e.st, ActorId::Person(who), out));
    let bread = give(&mut e, who, ItemKind::Food, "bread", 0.8, PersonSlot::Hand);
    let it = e.st.items.get_mut(bread).unwrap();
    let mut warm = it.lump.clone().unwrap();
    warm.kelvin = Some(293.15);
    it.set_lump(warm);
    let r = e.act_through(c, who, &frame("food.chill"));
    assert!(
        r.done,
        "{r:?} log {:?} gaps {:?}",
        e.st.acts.log.last(),
        e.st.gaps
    );
    assert_eq!(e.acts_ext.router.pending(), 0, "{:?}", e.acts_ext.router);
    e.st.items.get_mut(bread).unwrap().at = ItemAt::Place {
        slot: we_contracts::scales::PlaceSlot::Place,
        holder: out,
        pos: None,
    };
    let at = e.st.now + we_core::time::Span::minutes(600);
    e.st.now = at;
    e.bring_item(bread, at);
    let kelvin = e.st.items.get(bread).unwrap().lump.as_ref().unwrap().kelvin;
    assert!(
        kelvin.is_some_and(|k| (270.0..276.0).contains(&k)),
        "{kelvin:?} gaps {:?}",
        e.st.gaps
    );
}

/// Dough set to ferment is a passive process: its later effect (the word that it has fermented) waits in the world's residue
/// queue, which the snapshot keeps, and lands when its time has come.
#[test]
fn fermented_food_lands_when_its_process_is_due() {
    let mut e = bare(73, 3);
    let who = e.info().head.unwrap();
    let c = e.attach(who, ControlMode::External).unwrap();
    let carried: Vec<ItemId> =
        e.st.items
            .on(ActorId::Person(who))
            .iter()
            .map(|it| it.id)
            .collect();
    for id in carried {
        e.st.remove_item(id).unwrap();
    }
    give(
        &mut e,
        who,
        ItemKind::Container,
        "bowl",
        0.4,
        PersonSlot::Bag,
    );
    let now = e.st.now.minute().0;
    let mind = &mut e.st.people.get_mut(who).unwrap().mind;
    mind.set_level(we_core::scale::SkillId::CRAFT, 90, now);
    // The roll may fail, and a failure leaves no fermented dough: each try is on a new one.
    let mut tries = 0;
    let (dough, due) = loop {
        let dough = give(&mut e, who, ItemKind::Food, "dough", 0.5, PersonSlot::Hand);
        let r = e.act_through(c, who, &frame("food.ferment"));
        if let Some(due) = e.acts_ext.router.next_due().filter(|_| r.done) {
            break (dough, due);
        }
        e.st.remove_item(dough).unwrap();
        tries += 1;
        assert!(
            tries < 20,
            "{r:?} log {:?} gaps {:?}",
            e.st.acts.log.last(),
            e.st.gaps
        );
    };
    assert!(due > clock_s(e.st.now));
    let has = |e: &Engine<MemStore>, mark: &str| {
        let it = e.st.items.get(dough).unwrap();
        it.lump.as_ref().unwrap().has(mark)
    };
    assert!(has(&e, "fermenting") && !has(&e, "fermented"));
    // The pending process survives a snapshot.
    let ext = e.acts_ext.clone();
    let bytes = e.snapshot_bytes().unwrap();
    e.acts_ext = ActsExt::default();
    e.load_snapshot(crate::engine::Snapshot::decode(&bytes).unwrap())
        .unwrap();
    assert_eq!(e.acts_ext, ext);
    e.detach(c).unwrap();
    let wait_s = due - clock_s(e.st.now) + 120.0;
    e.advance(we_core::time::Span((wait_s * 1000.0) as i64))
        .unwrap();
    assert_eq!(e.acts_ext.router.pending(), 0, "the process has landed");
    assert!(has(&e, "fermented") && !has(&e, "fermenting"));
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
    let r = e.act_through(c, who, &frame("el.warm_self"));
    assert_eq!(r.verb, "el.warm_self");
    assert_eq!(
        gaps(&e, "world.acts.typed"),
        [format!("elements.warm_self: {}", super::typed::NO_HEARTH)]
    );
}

/// ACTS-1: a land class whose facts the world does not hold is not staged, and records one gap that names its
/// family, its class and the facts that are lacking. An act of a social family that goes another way than its
/// typed engine is no such gap: it is refused with its reason, or its core result is real.
#[test]
fn an_unstaged_land_class_is_reported_and_a_social_one_has_its_way() {
    use we_contracts::scales::RefuseReason;
    let run = |class: &str| {
        let mut e = bare(74, 3);
        let who = e.info().head.unwrap();
        let c = e.attach(who, ControlMode::External).unwrap();
        let r = e.act_through(c, who, &frame(class));
        (r, gaps(&e, "world.acts.typed"))
    };
    let (_, seen) = run("land.water");
    assert_eq!(seen, ["land_animals.water: not staged by the world"]);
    for (class, why) in [
        // Beasts are in the world, so milking has its facts; here is none to milk.
        ("land.milk", None),
        ("violence.ambush", Some(RefuseReason::NoOutcome)),
        ("talk_society.accept", Some(RefuseReason::ThingNone)),
        ("motion.approach", None),
        ("knowledge.copy_text", None),
        ("things_exchange.appropriate", None),
    ] {
        let (r, seen) = run(class);
        assert!(seen.is_empty(), "{class}: {seen:?}");
        if why.is_some() {
            assert_eq!((r.done, r.refusal), (false, why), "{class}: {r:?}");
        }
    }
}

/// A frame of `class` with roles bound to items through the controller's handles.
pub(super) fn frame_on(
    e: &mut Engine<MemStore>,
    c: ControllerId,
    class: &str,
    roles: &[(we_contracts::scales::Role, ItemId)],
) -> Frame {
    let mut f = frame(class);
    for (r, id) in roles {
        let h = e.sessions.get_mut(&c).unwrap().handle(HKey::Item(*id));
        f.roles.insert(
            *r,
            we_contracts::control::EntityRef::Thing(we_contracts::control::Handle(h)),
        );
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
    let sticks0 =
        e.st.items
            .iter()
            .filter(|it| it.spec.as_str() == "stick")
            .count();
    let f = frame_on(
        &mut e,
        c,
        "craft.cut",
        &[(Role::Patient, stick), (Role::Instrument, knife)],
    );
    // The craft roll may fail (a failed cut changes nothing); the dice of each attempt differ.
    let mut tries = 0;
    loop {
        let before = e.st.items.get(stick).map(|it| it.mass_kg);
        let r = e.act_through(c, who, &f);
        assert!(gaps(&e, "world.acts.typed").is_empty(), "{:?}", e.st.gaps);
        if r.done {
            break;
        }
        assert_eq!(
            e.st.items.get(stick).map(|it| it.mass_kg),
            before,
            "a failed cut leaves the stick"
        );
        tries += 1;
        assert!(
            tries < 20,
            "no cut succeeded: log {:?}",
            e.st.acts.log.last()
        );
    }
    let left =
        e.st.items
            .get(stick)
            .expect("the stick is still there")
            .mass_kg;
    assert!((left - 0.49).abs() < 1e-9, "left {left}");
    let sticks =
        e.st.items
            .iter()
            .filter(|it| it.spec.as_str() == "stick")
            .count();
    assert_eq!(
        sticks,
        sticks0 + 1,
        "the cut-off part is a new stick: gaps {:?}",
        e.st.gaps
    );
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
        e.craft_typed(who, "forge", &af, &facts, None)
    };
    let why = format!("craft.forge: {}", super::typed::NO_HEARTH);
    assert_eq!(staged(&mut e).unwrap_err(), why, "no fire in reach");

    let candle = give(
        &mut e,
        who,
        ItemKind::Light,
        "candle",
        0.1,
        PersonSlot::Belt,
    );
    e.st.items.get_mut(candle).unwrap().state = ItemState::Lit;
    assert_eq!(staged(&mut e).unwrap_err(), why, "a lit candle in reach");

    let forge = give(&mut e, who, ItemKind::Misc, "forge", 0.5, PersonSlot::Bag);
    e.st.items.get_mut(forge).unwrap().state = ItemState::Lit;
    match staged(&mut e).unwrap() {
        we_acts_material::Typed::Craft { frame, facts } => {
            assert_eq!(facts.place.heat_c, craft::CraftPlace::heat_of("forge"));
            assert!(
                craft::judge(&frame, &facts).is_ok(),
                "{:?}",
                craft::judge(&frame, &facts)
            );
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
    let comb = give(&mut e, who, ItemKind::Misc, "comb", 0.03, PersonSlot::Hand);
    let with = [(we_contracts::scales::Role::Instrument, comb)];
    let f = frame_on(&mut e, c, "body_care.comb_hair", &with);
    let r = e.act_through(c, who, &f);
    assert!(r.done, "{r:?} gaps {:?}", e.st.gaps);
    assert!(gaps(&e, "world.acts.typed").is_empty(), "{:?}", e.st.gaps);
    // The time of the act is the body-care engine's price, not the class table's.
    let acts = std::sync::Arc::clone(&e.acts);
    let typed = {
        let facts = e.act_facts(who, &acts.catalog);
        let af = ActFrame {
            cls: ClassId::new("body_care.comb_hair").unwrap(),
            lemma: None,
            roles: with
                .map(|(r, i)| (r, RoleFill::Entity(TargetRef::Item(i))))
                .into_iter()
                .collect(),
            unbound: Vec::new(),
            source: we_contracts::scales::FrameSource::Free,
        };
        e.body_care_typed(who, "comb_hair", &af, &facts, None)
            .unwrap()
    };
    let priced = we_acts_material::judge_typed(&typed, None)
        .unwrap()
        .seconds
        .unwrap();
    assert!(
        (e.st.acts.log.last().unwrap().seconds - priced).abs() < 1e-6,
        "log {:?}",
        e.st.acts.log.last()
    );
    // Nothing of the staging is left on the engine's family.
    let fam = e
        .acts
        .registry
        .material_of(&we_acts::FamilyId::new("body_care").unwrap())
        .unwrap();
    assert!(fam
        .staged(
            &ClassId::new("body_care.comb_hair").unwrap(),
            ActorId::Person(who)
        )
        .is_none());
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
        match e.food_typed(who, "eat", &af, &facts, None, None).unwrap() {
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
        match e
            .body_care_typed(who, "sit_down", &af, &facts, None)
            .unwrap()
        {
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
    e.st.people
        .get_mut(who)
        .unwrap()
        .body
        .as_mut()
        .unwrap()
        .fall_asleep(Some(60.0), None, &ctx, &mut ev);
    assert_eq!(staged(&mut e).flags.get("awake"), Some(&false));
}

/// A play/art/faith act is staged on the social family: the typed engine runs, the outcome is
/// taken back by the world, and its symbolic mood rows reach the mind as one memory of the act.
#[test]
fn play_art_faith_act_runs_the_typed_engine_and_its_outcome_is_taken() {
    // It has a roll, so the first of a few worlds in which it is won.
    let won = (78..90).find_map(|seed| {
        let mut e = bare(seed, 3);
        let who = e.info().head.unwrap();
        let c = e.attach(who, ControlMode::External).unwrap();
        let r = e.act_through(c, who, &frame("play_art_faith.relax_muse"));
        assert_eq!(r.refusal, None, "{r:?} gaps {:?}", e.st.gaps);
        r.done.then_some((e, who))
    });
    let (e, who) = won.expect("one of twelve wins the roll");
    assert!(gaps(&e, "world.acts.typed").is_empty(), "{:?}", e.st.gaps);
    assert!(gaps(&e, "world.acts.social").is_empty(), "{:?}", e.st.gaps);
    let mind = &e.st.people.get(who).unwrap().mind;
    assert_eq!(
        mind.events
            .iter()
            .filter(|m| m.kind.as_str() == "play_art_faith.relax_muse")
            .count(),
        1
    );
    let cls = ClassId::new("play_art_faith.relax_muse").unwrap();
    let fam = e
        .acts
        .registry
        .social_of(&we_acts::FamilyId::new("play_art_faith").unwrap())
        .unwrap();
    assert!(
        fam.take_outcome(ActorId::Person(who), &cls).is_none(),
        "the outcome was taken"
    );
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
    x.doors.insert(
        DoorId(1),
        XDoor {
            state: DoorState::Closed,
            inside: false,
            lockable: true,
            owner: None,
        },
    );
    assert!(x.timing.is_empty());
    let f = XFrame::new(XCls::Open, me).p(XEnt::Door(DoorId(1)));
    let cls = fam
        .stage(Staged::Things {
            f,
            x,
            roll: RollCtx::new(THINGS, "open", me, None, 1000, 7),
        })
        .unwrap();
    let now = e.st.now;
    let refused = AttemptReport {
        observation: ActObservation {
            done: false,
            feel: Feel::Refused,
            refused: None,
            duration: CostClass::Instant,
            going: false,
        },
        ledger: ActLogEntry {
            n: 0,
            at: now,
            actor: me,
            class: cls.clone(),
            family: we_acts::FamilyId::new(THINGS).unwrap(),
            ok: false,
            refusal: None,
            skill: None,
            difficulty: Difficulty::Average,
            degree: None,
            seconds: 0.0,
            met: None,
            effects: vec![],
            quals: vec![],
            process: None,
        },
        effects: vec![],
        contract: vec![],
        events: vec![],
        noticed: vec![],
        process: None,
        owned: false,
    };
    e.settle_social(&fam, me, None, (None, None), &cls, &refused, now);
    let told = gaps(&e, "world.acts.social");
    assert!(
        told.iter().any(|g| g == "things_exchange.open:gap:timing"),
        "{told:?}"
    );
    assert!(fam.staged(me, &cls).is_none());
}

/// An amount says how much of the loaf is eaten: half of it, or 200 g (one loaf is 0.8 kg).
#[test]
fn a_part_of_a_loaf_is_eaten() {
    use we_contracts::control::{AmountUnit, Quantity};
    for (n, unit, left) in [
        (500, AmountUnit::Permille, 0.4),
        (200, AmountUnit::Gram, 0.6),
    ] {
        let mut e = bare(71, 3);
        let who = e.info().head.unwrap();
        let c = e.attach(who, ControlMode::External).unwrap();
        e.st.people
            .get_mut(who)
            .unwrap()
            .body
            .as_mut()
            .unwrap()
            .needs
            .reserves
            .store_kcal = 0.0;
        empty_hands(&mut e, who);
        let loaf = give(&mut e, who, ItemKind::Food, "bread", 0.8, PersonSlot::Hand);
        let part = Frame {
            amount: Some(Quantity {
                n,
                unit,
                good: None,
            }),
            ..frame("food.eat")
        };
        let r = e.act_through(c, who, &part);
        assert!(r.done, "{r:?} gaps {:?}", e.st.gaps);
        let kg =
            e.st.items
                .get(loaf)
                .expect("the rest is still there")
                .mass_kg;
        assert!((kg - left).abs() < 1e-9, "{unit:?}: {kg} kg left");
    }
}

/// An amount an act has no use for is not passed over: the act is refused as unclear and nothing of it happens.
#[test]
fn an_amount_that_says_nothing_is_refused() {
    use we_contracts::control::{AmountUnit, Quantity};
    use we_contracts::scales::RefuseReason;
    let mut e = bare(71, 3);
    let who = e.info().head.unwrap();
    let c = e.attach(who, ControlMode::External).unwrap();
    let state = |e: &Engine<MemStore>| {
        let kg: Vec<(ItemId, f64)> = e.st.items.iter().map(|it| (it.id, it.mass_kg)).collect();
        (e.st.people.get(who).unwrap().ext.last_wash, kg)
    };
    let before = state(&e);
    let wash = Frame {
        amount: Some(Quantity {
            n: 1,
            unit: AmountUnit::Count,
            good: None,
        }),
        ..frame("body_care.wash_self")
    };
    let r = e.act_through(c, who, &wash);
    assert_eq!(
        (r.done, r.refusal),
        (false, Some(RefuseReason::Unclear)),
        "{r:?}"
    );
    assert_eq!(state(&e), before);
}

/// The clock gives an act whole minutes: 90 s at 4 MET and the 30 s left at rest are 65 tenths of a MET-minute.
#[test]
fn the_effort_of_an_act_fills_its_minutes() {
    use super::free_acts::effort_of;
    use we_core::time::Span;
    assert_eq!(effort_of(4.0, Span::seconds(90)), 65);
    assert_eq!(effort_of(6.0, Span::minutes(60)), 3600);
}

/// A piece of food is one thing in every table: the make-up row, the gear and the item table weigh it alike.
#[test]
fn a_piece_of_food_weighs_the_same_in_every_table() {
    let mut told = 0;
    for spec in we_acts_material::food::data().foods.keys() {
        // A carcass has the matter of the beast it was, and no row of its own.
        let Some(row) = we_contracts::makeup::of(spec) else {
            assert_eq!(spec, "carcass", "no make-up");
            continue;
        };
        let kg = row.unit_kg;
        for (table, has) in [
            ("gear", we_sim::gear::mass_kg(spec)),
            ("items", we_space::items::mass_of(spec).map(|(m, _)| m)),
        ] {
            if has.is_some() {
                told += 1;
                assert_eq!(has, kg, "{spec}: {table}");
            }
        }
    }
    assert!(told > 0);
}

mod social_outcomes;
pub(super) use social_outcomes::*;

mod trades_and_elements;
pub(super) use trades_and_elements::*;
