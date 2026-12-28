//! Tests of what typed acts are judged on: hands, species, tools, light, weather, water; of food states after core acts, and of threshing.

use super::*;
use crate::config::EngineConfig;
use crate::control::{ControlMode, HKey};
use crate::dispatch::tests::native_model;
use std::sync::Arc;
use we_acts_material::{body_care, judge_typed, trades};
use we_acts_social::paf;
use we_contracts::control::{EntityRef, Frame, Handle};
use we_contracts::genesis::GenesisSpec;
use we_contracts::items::ItemAt;
use we_contracts::keys::{ControllerId, SpecKey, SpeciesId, StateKey};
use we_contracts::scales::{ItemSize, PersonSlot};
use we_core::id::{ItemId, WorldSeed};
use we_core::record::MemStore;

fn world(seed: u64, cfg: EngineConfig) -> (Engine<MemStore>, PersonId) {
    let mut spec: GenesisSpec = serde_json::from_str("{}").unwrap();
    spec.persons = 3;
    let e = Engine::genesis(WorldSeed(seed), &spec, cfg, MemStore::new()).unwrap();
    let who = e.info().head.unwrap();
    (e, who)
}

fn in_hand(e: &mut Engine<MemStore>, who: PersonId, kind: ItemKind, spec: &str, kg: f64) -> ItemId {
    let me = ActorId::Person(who);
    let at = ItemAt::Person {
        slot: PersonSlot::Hand,
        holder: me,
    };
    e.st.items.create(
        &mut e.st.ids,
        kind,
        SpecKey::new(spec).unwrap(),
        kg,
        ItemSize::Small,
        at,
        Some(me),
    )
}

fn state_change(item: ItemId, key: &str) -> Effect {
    Effect::EntityState {
        entity: TargetRef::Item(item),
        from: None,
        to: StateKey::new(key).unwrap(),
    }
}

fn food_now(e: &Engine<MemStore>, item: ItemId) -> FoodState {
    e.food_of(e.st.items.get(item).unwrap())
        .expect("a food of the table")
}

/// Food cooked on the core path ("heat cookable" leaves the open state `cooked`) is cooked for
/// the food engine too, with a stored food state or without one: no raw-meat risk. It stays so
/// when the next act replaces the open state key.
#[test]
fn food_cooked_on_the_core_path_is_not_raw_for_the_food_engine() {
    for next in ["cut", "cool", "coated"] {
        let (mut e, who) = world(71, EngineConfig::bare());
        let item = in_hand(&mut e, who, ItemKind::Food, "meat", 0.5);
        let left = |e: &mut Engine<MemStore>, key: &str| {
            let now = e.st.now;
            e.apply_act_contract(&[state_change(item, key)], false, now, "t.contract");
            assert_eq!(
                e.st.entity_states
                    .get(&TargetRef::Item(item))
                    .map(|k| k.as_str()),
                Some(key)
            );
        };

        let raw = food_now(&e, item);
        assert!(
            raw.has(FoodLabel::Raw) && food::food_risk_permille(&raw, 1.0) > 0,
            "{raw:?}"
        );
        left(&mut e, next);
        assert_eq!(food_now(&e, item), raw, "{next} does not cook it");

        left(&mut e, COOKED);
        let done = food_now(&e, item);
        assert!(
            done.has(FoodLabel::Cooked) && !done.has(FoodLabel::Raw) && done.cook >= 1.0,
            "{done:?}"
        );
        assert_eq!(
            (done.food.as_str(), food::food_risk_permille(&done, 1.0)),
            ("meat", 0)
        );
        left(&mut e, next);
        assert_eq!(food_now(&e, item), done, "cooked, then {next}");

        // A state the food engine stored before the heating keeps the rest of what it says.
        let mut sliced = food::new_state("meat", &[FoodLabel::Sliced, FoodLabel::Under], 0.2);
        sliced.cook = 0.6;
        e.acts_ext.food.insert(item, sliced);
        left(&mut e, COOKED);
        let done = food_now(&e, item);
        let labels: std::collections::BTreeSet<FoodLabel> =
            [FoodLabel::Sliced, FoodLabel::Cooked].into_iter().collect();
        assert_eq!((done.labels, done.spoil, done.cook), (labels, 0.2, 1.0));
    }
}

/// Cooked food that a later act or scene spoils is spoiled for the food engine too, and still
/// cooked. The kept state must not hide what the item record says.
#[test]
fn cooked_food_spoiled_later_is_spoiled_for_the_food_engine() {
    let (mut e, who) = world(74, EngineConfig::bare());
    let item = in_hand(&mut e, who, ItemKind::Food, "meat", 0.5);
    let now = e.st.now;
    e.apply_act_contract(&[state_change(item, COOKED)], false, now, "t.contract");
    let cooked = food_now(&e, item);
    assert_eq!(
        (
            food::food_level(&cooked),
            food::food_risk_permille(&cooked, 1.0)
        ),
        (food::SpoilLevel::Fresh, 0)
    );

    let spoil = Effect::ItemState {
        item,
        from: None,
        to: ItemState::Broken,
    };
    e.apply_act_contract(&[spoil], false, now, "t.contract");
    let bad = food_now(&e, item);
    assert!(
        food::food_level(&bad) >= food::SpoilLevel::Spoiled,
        "{bad:?}"
    );
    assert!(food::food_risk_permille(&bad, 1.0) > 0, "{bad:?}");
    assert_eq!(
        FoodState {
            spoil: cooked.spoil,
            ..bad
        },
        cooked,
        "only the spoilage changed"
    );

    // Food that has gone further than the record can say keeps its own spoilage.
    let rotten = food::new_state("meat", &[], spoiled_from() + 1.0);
    e.acts_ext.food.insert(item, rotten.clone());
    assert_eq!(food_now(&e, item), rotten);
}

/// Food used up on the core path takes its food state with it; the state of other food stays.
#[test]
fn food_used_up_by_a_contract_leaves_no_food_state() {
    use we_contracts::effect::ThingSpec;
    let (mut e, who) = world(75, EngineConfig::bare());
    let by = ActorId::Person(who);
    let used = in_hand(&mut e, who, ItemKind::Food, "meat", 0.5);
    let other = in_hand(&mut e, who, ItemKind::Food, "fish", 0.5);
    let now = e.st.now;
    e.apply_act_contract(
        &[state_change(used, COOKED), state_change(other, COOKED)],
        false,
        now,
        "t.contract",
    );
    assert!(e.acts_ext.food.contains_key(&used) && e.acts_ext.food.contains_key(&other));

    let spec = ThingSpec {
        spec: SpecKey::new("mixture").unwrap(),
        kind: ItemKind::Food,
        mass_kg: 0.5,
        from: vec![used],
        state: ItemState::Whole,
    };
    let at = e.st.whereabouts.place_of(by).unwrap();
    e.apply_act_contract(
        &[
            state_change(used, COOKED),
            Effect::ItemMade { spec, by, at },
        ],
        false,
        now,
        "t.contract",
    );
    assert!(e.st.items.get(used).is_none(), "used up: {:?}", e.st.gaps);
    assert_eq!(e.acts_ext.food.keys().copied().collect::<Vec<_>>(), [other]);
}

/// A `heat` step is cooking only in a class that cooks, and a staged food act leaves the word to
/// the food engine. The other effects of the contract stay.
#[test]
fn only_an_unstaged_cooking_act_leaves_food_cooked() {
    let item = ItemId(1);
    let contract = [state_change(item, "coated"), state_change(item, COOKED)];
    for (cls, staged, cooked) in [
        ("cook", false, true),
        ("heat", false, true),
        ("food.boil", false, true),
        ("food.roast", false, true),
        ("food.boil", true, false),
        ("food.roast", true, false),
        ("food.thaw", false, false),
        ("food.thaw", true, false),
        ("food.melt", false, false),
    ] {
        let got = food_contract(&ClassId::new(cls).unwrap(), staged, &contract);
        let want = if cooked {
            &contract[..]
        } else {
            &contract[..1]
        };
        assert_eq!(got, want, "{cls}, staged {staged}");
    }
}

/// A person of a small world with nothing on him, and his controller.
fn bare_handed(seed: u64) -> (Engine<MemStore>, PersonId, ControllerId) {
    let (mut e, who) = world(seed, EngineConfig::bare());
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
    (e, who, c)
}

fn to_bag(e: &mut Engine<MemStore>, who: PersonId, id: ItemId) {
    e.st.items.get_mut(id).unwrap().at = ItemAt::Person {
        slot: PersonSlot::Bag,
        holder: ActorId::Person(who),
    };
}

/// The engine frame of an act on items.
fn act(cls: &str, roles: &[(Role, ItemId)]) -> ActFrame {
    ActFrame {
        cls: ClassId::new(cls).unwrap(),
        lemma: None,
        roles: roles
            .iter()
            .map(|(r, id)| (*r, RoleFill::Entity(TargetRef::Item(*id))))
            .collect(),
        unbound: Vec::new(),
        source: we_contracts::scales::FrameSource::Free,
    }
}

/// The controller's frame of an act on items, through his handles.
fn told(e: &mut Engine<MemStore>, c: ControllerId, cls: &str, roles: &[(Role, ItemId)]) -> Frame {
    let s = e.sessions.get_mut(&c).unwrap();
    Frame {
        class: ClassId::new(cls).unwrap(),
        roles: roles
            .iter()
            .map(|(r, id)| (*r, EntityRef::Thing(Handle(s.handle(HKey::Item(*id))))))
            .collect(),
        amount: None,
        topic: None,
        due_days: None,
    }
}

/// REQ-ACTS-MAT-5: a knife whetted with the core class `sharpen` works better in the craft engine
/// than the same knife before (s12 3.3.2: the mark "sharp" lifts every cap by 15 %).
#[test]
fn a_whetted_knife_has_a_sharper_edge() {
    use we_acts_material::craft;
    let (mut e, who, _) = bare_handed(77);
    let knife = in_hand(&mut e, who, ItemKind::Tool, "knife", 0.15);
    let stick = in_hand(&mut e, who, ItemKind::Misc, "stick", 1.0);
    let af = act(
        "craft.cut",
        &[(Role::Patient, stick), (Role::Instrument, knife)],
    );
    let acts = std::sync::Arc::clone(&e.acts);
    let edge = |e: &mut Engine<MemStore>| {
        let facts = e.act_facts(who, &acts.catalog);
        let Typed::Craft { frame, facts } = e.craft_typed(who, "cut", &af, &facts, None).unwrap()
        else {
            panic!("not a craft act")
        };
        let cap = facts
            .thing(&TargetRef::Item(knife))
            .unwrap()
            .cap("edge")
            .unwrap();
        (cap, craft::judge(&frame, &facts).unwrap().tool_q)
    };
    assert_eq!(edge(&mut e), (1.0, 1.0));
    let now = e.st.now;
    e.apply_act_contract(&[state_change(knife, SHARPENED)], false, now, "t.contract");
    let (cap, q) = edge(&mut e);
    assert!(
        (cap - 1.15).abs() < 1e-9 && (q - 1.15).abs() < 1e-9,
        "cap {cap}, tool quality {q}"
    );
}

/// REQ-ACTS-MAT-5: the core plan of polishing asks for no tool, so only the craft engine can tell
/// that the whetstone is broken.
#[test]
fn a_broken_whetstone_does_not_polish() {
    use we_contracts::scales::RefuseReason;
    let (mut e, who, c) = bare_handed(78);
    let stick = in_hand(&mut e, who, ItemKind::Misc, "stick", 1.0);
    let stone = in_hand(&mut e, who, ItemKind::Tool, "whetstone", 0.3);
    let polish = told(&mut e, c, "craft.polish", &[(Role::Patient, stick)]);
    e.st.items.get_mut(stone).unwrap().state = ItemState::Broken;
    assert!(!e.dispatch_free_in(c, who, &polish, None, None).done);
    let log = e.st.acts.log.last().unwrap();
    assert_eq!(
        log.refusal.as_ref().map(|r| r.reason),
        Some(RefuseReason::ThingNoTool),
        "{log:?}"
    );

    // Whole, it is let through to the roll (which may still fail).
    e.st.items.get_mut(stone).unwrap().state = ItemState::Whole;
    e.dispatch_free_in(c, who, &polish, None, None);
    let log = e.st.acts.log.last().unwrap();
    assert!(log.ok && log.refusal.is_none(), "{log:?}");
    assert!(
        !e.st
            .gaps
            .seen()
            .any(|(k, _)| k.as_str() == "world.acts.typed"),
        "staged: {:?}",
        e.st.gaps
    );
}

/// s11 8.4: the hands that hold the thing of the act are usable. A plank that fills both hands is
/// handed over by the one who holds it.
#[test]
fn a_two_handed_thing_in_the_hands_can_be_delivered() {
    let (mut e, who, c) = bare_handed(79);
    let other = e.st.people.keys().find(|p| *p != who).unwrap();
    let plank = in_hand(&mut e, who, ItemKind::Float, "plank", 6.0);
    e.st.items.get_mut(plank).unwrap().grips = 2;
    let mut deliver = told(&mut e, c, "tr.deliver", &[(Role::Patient, plank)]);
    let to = e
        .sessions
        .get_mut(&c)
        .unwrap()
        .handle(HKey::Actor(ActorId::Person(other)));
    deliver
        .roles
        .insert(Role::Recipient, EntityRef::Stranger(Handle(to)));
    let r = e.dispatch_free_in(c, who, &deliver, None, None);
    assert!(
        r.done,
        "{r:?} log {:?} gaps {:?}",
        e.st.acts.log.last(),
        e.st.gaps
    );
    assert!(
        !e.st
            .gaps
            .seen()
            .any(|(k, _)| k.as_str() == "world.acts.typed"),
        "staged: {:?}",
        e.st.gaps
    );
}

/// The body-care and trades engines get the hands usable for the act: a held two-handed thing
/// fills both unless the act is done with it.
#[test]
fn hands_that_hold_the_thing_of_the_act_are_usable() {
    let (mut e, who, _) = bare_handed(80);
    let rope = in_hand(&mut e, who, ItemKind::Rope, "rope", 2.0);
    e.st.items.get_mut(rope).unwrap().grips = 2;
    let acts = std::sync::Arc::clone(&e.acts);
    let facts = e.act_facts(who, &acts.catalog);
    for (roles, hands) in [(vec![], 0), (vec![(Role::Instrument, rope)], 2)] {
        let af = act("body_care.sit_down", &roles);
        let Typed::BodyCare { facts: x, .. } = e
            .body_care_typed(who, "sit_down", &af, &facts, None)
            .unwrap()
        else {
            panic!("not a body-care act")
        };
        assert_eq!(x.hands_free, Some(hands), "body care, {roles:?}");
        let af = act("tr.deliver", &roles);
        let Typed::Trades { facts: x, .. } = e
            .trades_typed(who, "tr.deliver", &af, &facts, None, None)
            .unwrap()
        else {
            panic!("not a trades act")
        };
        assert_eq!(x.hands_free, Some(hands), "trades, {roles:?}");
    }
}

/// The food engine counts both hands on a held plank as usable when it kneads on it, and none
/// when they hold something else.
#[test]
fn dough_is_kneaded_on_the_plank_in_both_hands() {
    let (mut e, who, _) = bare_handed(81);
    let dough = in_hand(&mut e, who, ItemKind::Food, "dough", 0.5);
    to_bag(&mut e, who, dough);
    let plank = in_hand(&mut e, who, ItemKind::Float, "plank", 6.0);
    e.st.items.get_mut(plank).unwrap().grips = 2;
    let af = act(
        "food.knead",
        &[(Role::Patient, dough), (Role::Instrument, plank)],
    );
    let acts = std::sync::Arc::clone(&e.acts);
    let judged = |e: &mut Engine<MemStore>| {
        let facts = e.act_facts(who, &acts.catalog);
        let typed = e.food_typed(who, "knead", &af, &facts, None, None).unwrap();
        we_acts_material::judge_typed(&typed, None)
            .map(|_| ())
            .map_err(|r| r.code)
    };
    assert_eq!(judged(&mut e), Ok(()));

    to_bag(&mut e, who, plank);
    let rope = in_hand(&mut e, who, ItemKind::Rope, "rope", 2.0);
    e.st.items.get_mut(rope).unwrap().grips = 2;
    assert_eq!(judged(&mut e), Err("hands_busy".to_string()));
}

/// s11 3.3, test 11: a name that resolves to nothing is refused as not seen. The family engine does
/// not take another thing in its place, be it the food or the tool.
#[test]
fn a_vanished_thing_is_not_replaced_by_another() {
    use we_contracts::scales::RefuseReason;
    let (mut e, who, c) = bare_handed(82);
    let refused = |e: &Engine<MemStore>| {
        e.st.acts
            .log
            .last()
            .unwrap()
            .refusal
            .as_ref()
            .map(|r| r.reason)
    };
    let gone = in_hand(&mut e, who, ItemKind::Food, "bread", 0.5);
    let bread = in_hand(&mut e, who, ItemKind::Food, "bread", 0.5);
    let eat = told(&mut e, c, "food.eat", &[(Role::Patient, gone)]);
    e.st.remove_item(gone).unwrap();
    let before = e.st.items.get(bread).unwrap().clone();
    assert!(!e.dispatch_free_in(c, who, &eat, None, None).done);
    assert_eq!(
        refused(&e),
        Some(RefuseReason::ThingNotSeen),
        "{:?}",
        e.st.acts.log.last()
    );
    assert_eq!(e.st.items.get(bread), Some(&before));

    let lost = in_hand(&mut e, who, ItemKind::Tool, "knife", 0.15);
    let cut = told(
        &mut e,
        c,
        "food.cut",
        &[(Role::Patient, bread), (Role::Instrument, lost)],
    );
    e.st.remove_item(lost).unwrap();
    in_hand(&mut e, who, ItemKind::Tool, "knife", 0.15);
    // One hand is free for a knife.
    to_bag(&mut e, who, bread);
    let before = e.st.items.get(bread).unwrap().clone();
    assert!(!e.dispatch_free_in(c, who, &cut, None, None).done);
    assert_eq!(
        refused(&e),
        Some(RefuseReason::ThingNotSeen),
        "{:?}",
        e.st.acts.log.last()
    );
    assert_eq!(e.st.items.get(bread), Some(&before));
}

/// A bare-handed person on a field of his site (the street of the derived graph, made a field)
/// with his controller, and the plot of the field.
fn on_field(seed: u64) -> (Engine<MemStore>, PersonId, ControllerId, TargetRef) {
    let (mut e, who, c) = bare_handed(seed);
    let site = e.st.people.get(who).unwrap().core.site;
    let g = e.graphs.get_mut(&site).unwrap();
    let field = g.street;
    g.graph
        .places
        .iter_mut()
        .find(|p| p.id == field)
        .unwrap()
        .kind = PlaceKind::Field;
    assert!(crate::engine::put(&mut e.st, ActorId::Person(who), field));
    (e, who, c, TargetRef::Place(field))
}

/// The land frame and facts the world builds for an act, staged by its full class id.
fn land_facts(
    e: &mut Engine<MemStore>,
    who: PersonId,
    af: &ActFrame,
) -> Result<
    (
        we_acts_material::land::LaFrame,
        we_acts_material::land::LaFacts,
    ),
    NotStaged,
> {
    let acts = std::sync::Arc::clone(&e.acts);
    let facts = e.act_facts(who, &acts.catalog);
    // Threshing reads the lots of the land store, which the dispatch loads before the staging.
    acts.load_states(&e.st.acts);
    let typed = e.material_typed(we_acts_material::common::LAND, who, af, &facts, None, None);
    acts.release_states();
    match typed? {
        Typed::Land { frame, facts, .. } => Ok((frame, facts)),
        other => panic!("not a land act: {other:?}"),
    }
}

/// The grip of the species reaches the land engine (s12 3.6.2 body gate, s11 3.4): plowing asks for a
/// grip of 0.5, so a species with a weaker one is refused, and one as strong as a human's is not.
#[test]
fn land_acts_are_judged_by_the_grip_of_the_species() {
    use we_acts_material::land::{self, LandStore};
    let (mut e, who, _, _) = on_field(85);
    in_hand(&mut e, who, ItemKind::Tool, "spade", 2.0);
    let acts = Arc::clone(&e.acts);
    let mut facts = e.act_facts(who, &acts.catalog);
    assert_eq!(facts.species, we_acts::human_caps());
    for (grip, want) in [(1.0, Ok(())), (0.4, Err("species_cannot".to_string()))] {
        facts.species.grip = grip;
        let Typed::Land {
            frame, facts: seen, ..
        } = e
            .land_typed(who, "plow", &act("land.plow", &[]), &facts, None)
            .unwrap()
        else {
            panic!("not a land act");
        };
        assert_eq!(
            land::judge(&frame, &seen, &LandStore::default())
                .map(|_| ())
                .map_err(|r| r.code),
            want,
            "grip {grip}"
        );
    }
}

/// DECISIONS 40 for the land family: a broken spade named as the tool does not plow, and the whole
/// stick in the other hand does not take its place. Not named, it is passed over for the stick.
#[test]
fn a_named_broken_spade_does_not_plow() {
    use we_acts_material::land::{self, LandStore};
    let (mut e, who, c, _) = on_field(83);
    let spade = in_hand(&mut e, who, ItemKind::Tool, "spade", 2.0);
    let stick = in_hand(&mut e, who, ItemKind::Misc, "stick", 0.8);
    let judged = |e: &mut Engine<MemStore>, roles: &[(Role, ItemId)]| {
        let (frame, facts) = land_facts(e, who, &act("land.plow", roles)).unwrap();
        land::judge(&frame, &facts, &LandStore::default())
            .map(|r| r.tool.and_then(|t| t.item))
            .map_err(|r| r.code)
    };
    let named = [(Role::Instrument, spade)];
    assert_eq!(judged(&mut e, &named), Ok(Some(TargetRef::Item(spade))));
    e.st.items.get_mut(spade).unwrap().state = ItemState::Broken;
    assert_eq!(judged(&mut e, &named), Err("no_tool".to_string()));
    assert_eq!(judged(&mut e, &[]), Ok(Some(TargetRef::Item(stick))));

    // In the world the act is not done and leaves no plot behind.
    let plow = told(&mut e, c, "land.plow", &named);
    let r = e.dispatch_free_in(c, who, &plow, None, None);
    assert!(!r.done, "{r:?}");
    assert!(
        !e.st.acts.log.last().unwrap().ok,
        "{:?}",
        e.st.acts.log.last()
    );
    let land = FamilyId::new(we_acts_material::common::LAND).unwrap();
    assert_eq!(
        e.st.acts.family_state.get(&land),
        None,
        "the plot is unchanged"
    );
    assert!(
        !e.st
            .gaps
            .seen()
            .any(|(k, _)| k.as_str() == "world.acts.typed"),
        "staged: {:?}",
        e.st.gaps
    );

    // In reach but not in the hand it is known as broken too.
    to_bag(&mut e, who, spade);
    let (_, facts) = land_facts(&mut e, who, &act("land.plow", &[])).unwrap();
    let broken = |items: &[land::LaItem]| {
        items
            .iter()
            .map(|i| (i.id.clone(), i.broken))
            .collect::<Vec<_>>()
    };
    assert_eq!(broken(&facts.near), [(TargetRef::Item(spade), true)]);
    assert_eq!(broken(&facts.held), [(TargetRef::Item(stick), false)]);
}

/// s11 8.4 for the land family: the hand that holds a thing of the act is usable, the hand that
/// holds another thing is not. With a spade in one hand and a rope in the other he plows with the
/// spade; with seed and a rope he sows the seed he names, and has no hand to sow with otherwise.
#[test]
fn land_acts_have_the_hands_that_hold_their_things() {
    use we_acts_material::land::{self, LandStore};
    let (mut e, who, _, plot) = on_field(84);
    let rope = in_hand(&mut e, who, ItemKind::Rope, "rope", 1.0);
    let spade = in_hand(&mut e, who, ItemKind::Tool, "spade", 2.0);
    let seed = in_hand(&mut e, who, ItemKind::Misc, "wheat", 1.0);
    for id in [rope, spade, seed] {
        e.st.items.get_mut(id).unwrap().grips = 1;
    }
    let judged =
        |e: &mut Engine<MemStore>, cls: &str, roles: &[(Role, ItemId)], store: &LandStore| {
            let (frame, facts) = land_facts(e, who, &act(cls, roles)).unwrap();
            (
                facts.actor.free_hands,
                land::judge(&frame, &facts, store)
                    .map(|_| ())
                    .map_err(|r| r.code),
            )
        };

    to_bag(&mut e, who, seed);
    let wild = LandStore::default();
    assert_eq!(
        judged(&mut e, "land.plow", &[(Role::Instrument, spade)], &wild),
        (1, Ok(()))
    );
    assert_eq!(judged(&mut e, "land.plow", &[], &wild).0, 0);

    to_bag(&mut e, who, spade);
    e.st.items.get_mut(seed).unwrap().at = ItemAt::Person {
        slot: PersonSlot::Hand,
        holder: ActorId::Person(who),
    };
    let mut tilled = LandStore::default();
    tilled.plot(&plot).tilled = 1.0;
    assert_eq!(
        judged(&mut e, "land.sow", &[(Role::Material, seed)], &tilled),
        (1, Ok(()))
    );
    assert_eq!(
        judged(&mut e, "land.sow", &[], &tilled),
        (0, Err("no_tool".to_string()))
    );
}

/// A plot class works the ground the actor stands on. Another thing named as its patient is not
/// replaced by the plot: the act is not staged.
#[test]
fn a_named_patient_is_not_replaced_by_the_plot() {
    let (mut e, who, _, plot) = on_field(85);
    let spade = in_hand(&mut e, who, ItemKind::Tool, "spade", 2.0);
    let bread = in_hand(&mut e, who, ItemKind::Food, "bread", 0.5);
    let mut af = act(
        "land.plow",
        &[(Role::Instrument, spade), (Role::Patient, bread)],
    );
    let why = land_facts(&mut e, who, &af).unwrap_err();
    assert!(why.contains("not the plot"), "{why}");
    af.roles
        .insert(Role::Patient, RoleFill::Entity(plot.clone()));
    let (frame, _) = land_facts(&mut e, who, &af).unwrap();
    assert_eq!(
        frame.patient,
        Some(we_acts_material::land::LaRef::Plot(plot))
    );
}

/// The land family has the air and the rain of the place of the actor: rain falls on the field,
/// not on a threshing floor under a roof, where the air is that of the dwelling.
#[test]
fn rain_does_not_fall_on_a_threshing_floor_indoors() {
    let mut cfg = EngineConfig::bare();
    cfg.bare_weather.as_mut().unwrap().precip_mm_h = 2.0;
    let (mut e, who) = world(86, cfg);
    let site = e.st.people.get(who).unwrap().core.site;
    let (home, open) = (e.graphs[&site].home_of[&who], e.graphs[&site].street);
    for (at, indoors, rain) in [(open, false, 2.0), (home, true, 0.0)] {
        assert!(crate::engine::put(&mut e.st, ActorId::Person(who), at));
        let (_, facts) = land_facts(&mut e, who, &act("land.thresh", &[])).unwrap();
        assert_eq!(
            (facts.place.rain_mm, facts.place.snow_mm),
            (rain, 0.0),
            "indoors {indoors}"
        );
        assert_eq!(
            facts.place.t_c,
            e.act_air(who, indoors).unwrap().0,
            "indoors {indoors}"
        );
    }
}

/// The land acts have the ground the weather of the hour makes (s12 3.6.2 `surface_not`): no weeding
/// in falling snow, no threshing on open ground in the rain. Rain makes no mud of a pavement, and snow
/// is not counted as rain too.
#[test]
fn falling_snow_and_rain_make_the_ground_of_land_acts() {
    use we_acts_material::land::{self, LandStore};
    let (mut e, who, _, plot) = on_field(87);
    // The rain of three hours is more than the owner's threshold (s01 3.9).
    e.or.cfg.mud_rain_mm = Some(5.0);
    let site = e.st.people.get(who).unwrap().core.site;
    let (home, field) = (e.graphs[&site].home_of[&who], e.graphs[&site].street);
    let weather = |e: &mut Engine<MemStore>, air_c: f64, snow_mm_h: f64| {
        let mut w = EngineConfig::bare().bare_weather.unwrap();
        (w.air_c, w.precip_mm_h, w.snow_mm_h) = (air_c, 2.0, snow_mm_h);
        e.or.weather = Some(std::sync::Arc::new(crate::genesis::ConstWeather(w)));
    };
    let code = |e: &mut Engine<MemStore>, cls: &str, store: &LandStore| {
        let (mut frame, mut facts) = land_facts(e, who, &act(cls, &[])).unwrap();
        if cls == "land.thresh" {
            frame.patient = store.lots.keys().next().map(|k| land::LaRef::Lot(*k));
            // The sheaves of the lot.
            facts.near.push(land::LaItem::new(
                TargetRef::Item(ItemId(u64::MAX)),
                SHEAVES,
                11.5,
            ));
        }
        land::judge(&frame, &facts, store)
            .map(|_| ())
            .map_err(|r| r.code)
    };
    let ground = |e: &mut Engine<MemStore>| {
        let p = land_facts(e, who, &act("land.thresh", &[]))
            .unwrap()
            .1
            .place;
        (p.surface, p.rain_mm, p.snow_mm)
    };
    let mut store = LandStore::default();
    store.plot(&plot).weeds = 0.5;
    store.lots.insert(
        1,
        land::Lot {
            crop: "wheat".into(),
            grain_kg: 5.0,
            place: plot.clone(),
            owner: None,
        },
    );
    assert_eq!(code(&mut e, "land.weed", &store), Ok(()));
    assert_eq!(code(&mut e, "land.thresh", &store), Ok(()));

    // The sample splits the snow off, or leaves it to the frost.
    for snow_mm_h in [2.0, 0.0] {
        weather(&mut e, -5.0, snow_mm_h);
        assert_eq!(ground(&mut e), (Some("snow".into()), 0.0, 2.0));
        assert_eq!(
            code(&mut e, "land.weed", &store),
            Err("frozen_ground".to_string())
        );
    }
    weather(&mut e, 8.0, 0.0);
    assert_eq!(ground(&mut e), (Some("mud".into()), 2.0, 0.0));
    assert_eq!(
        code(&mut e, "land.thresh", &store),
        Err("bad_surface".to_string())
    );
    assert_eq!(
        code(&mut e, "land.weed", &store),
        Ok(()),
        "wet soil can be weeded"
    );

    assert!(crate::engine::put(&mut e.st, ActorId::Person(who), home));
    assert_eq!(ground(&mut e), (None, 0.0, 0.0));
    assert!(crate::engine::put(&mut e.st, ActorId::Person(who), field));
    e.graphs
        .get_mut(&site)
        .unwrap()
        .graph
        .places
        .iter_mut()
        .find(|p| p.id == field)
        .unwrap()
        .kind = PlaceKind::Street;
    assert_eq!(ground(&mut e), (None, 2.0, 0.0));
}

/// s01 3.9: without the owner's threshold rain makes no mud for an act either, and the act on open
/// earth records the gap; one on a pavement or in dry weather does not.
#[test]
fn an_act_on_open_earth_records_the_undecided_mud() {
    let told_mud = |rain_mm_h: f64, mud_rain_mm: Option<f64>, paved: bool| {
        let (mut e, who, c, _) = on_field(88);
        e.or.cfg.mud_rain_mm = mud_rain_mm;
        let mut w = EngineConfig::bare().bare_weather.unwrap();
        (w.air_c, w.precip_mm_h) = (8.0, rain_mm_h);
        e.or.weather = Some(std::sync::Arc::new(crate::genesis::ConstWeather(w)));
        if paved {
            let site = e.st.people.get(who).unwrap().core.site;
            let g = e.graphs.get_mut(&site).unwrap();
            let here = g.street;
            g.graph
                .places
                .iter_mut()
                .find(|p| p.id == here)
                .unwrap()
                .kind = PlaceKind::Street;
        }
        let (_, facts) = land_facts(&mut e, who, &act("land.thresh", &[])).unwrap();
        let muddy = facts.place.surface.as_deref() == Some("mud");
        let thresh = told(&mut e, c, "land.thresh", &[]);
        e.dispatch_free_in(c, who, &thresh, None, None);
        let gap =
            e.st.gaps.seen().any(|(k, about)| {
                k.as_str() == we_sim::sky::MUD_GAP && about == Some(ACT_MUD_ABOUT)
            });
        (muddy, gap)
    };
    assert_eq!(told_mud(2.0, None, false), (false, true));
    assert_eq!(
        told_mud(2.0, Some(5.0), false),
        (true, false),
        "a decided threshold"
    );
    assert_eq!(told_mud(2.0, None, true), (false, false), "a pavement");
    assert_eq!(told_mud(0.0, None, false), (false, false), "no rain");
}

/// The mass of the things of a spec in the world, kg.
fn kg_of(e: &Engine<MemStore>, spec: &str) -> f64 {
    e.st.items
        .iter()
        .filter(|it| it.spec.as_str() == spec)
        .map(|it| it.mass_kg)
        .sum()
}

/// A field with one lot of reaped wheat and its sheaves lying there, reaped by the actor in the world.
fn reaped(seed: u64) -> (Engine<MemStore>, PersonId, ControllerId, ItemId) {
    use we_acts_material::land::LandStore;
    let (mut e, who, c, plot) = on_field(seed);
    let sickle = in_hand(&mut e, who, ItemKind::Tool, "sickle", 0.5);
    let mut store = LandStore::default();
    let p = store.plot(&plot);
    (p.crop, p.tilled, p.sown, p.density, p.ripe) =
        (Some("wheat".to_string()), 1.0, 1.0, 1.0, true);
    let ripe = we_contracts::simple::SimpleValue::of(&store).unwrap();
    let id = FamilyId::new(we_acts_material::common::LAND).unwrap();
    let reap = told(&mut e, c, "land.reap", &[]);
    for _ in 0..60 {
        // A fumble cuts the hand, and a hurt hand reaps nothing more.
        e.st.people
            .get_mut(who)
            .unwrap()
            .body
            .as_mut()
            .unwrap()
            .wounds
            .clear();
        e.st.acts.family_state.insert(id.clone(), ripe.clone());
        e.dispatch_free_in(c, who, &reap, None, None);
        let made: Vec<ItemId> =
            e.st.items
                .iter()
                .filter(|it| it.spec.as_str() == SHEAVES)
                .map(|it| it.id)
                .collect();
        if let [sheaves] = made[..] {
            assert!(
                !e.st
                    .gaps
                    .seen()
                    .any(|(k, _)| k.as_str() == "world.acts.made_lost"),
                "the sheaves are made: {:?}",
                e.st.gaps
            );
            to_bag(&mut e, who, sickle);
            return (e, who, c, sheaves);
        }
    }
    panic!(
        "nothing reaped: log {:?} gaps {:?}",
        e.st.acts.log.last(),
        e.st.gaps
    );
}

fn stored_land(e: &Engine<MemStore>) -> we_acts_material::land::LandStore {
    let id = FamilyId::new(we_acts_material::common::LAND).unwrap();
    serde_json::from_value(e.st.acts.family_state[&id].get().clone()).unwrap()
}

/// What a hazard does to a field, it does to the sheaves lying there and to the grain of their lot; those
/// carried away before are spared.
#[test]
fn a_struck_field_loses_the_sheaves_that_lie_on_it() {
    use we_acts_material::land;
    use we_contracts::env::GroundHarm;
    let grain = |e: &Engine<MemStore>| {
        stored_land(e)
            .lots
            .values()
            .map(|l| l.grain_kg)
            .sum::<f64>()
    };
    let flood = GroundHarm::Flooded {
        depth_m: land::data().crops.flood.stook_m / 2.0,
    };
    for (harm, carried, left) in [
        (GroundHarm::Burnt, false, 0.0),
        (GroundHarm::Burnt, true, 1.0),
        (flood, false, 0.5),
    ] {
        let (mut e, who, _, sheaves) = reaped(88);
        let field = e.st.whereabouts.place_of(ActorId::Person(who)).unwrap();
        if carried {
            to_bag(&mut e, who, sheaves);
        }
        let (kg, lot) = (kg_of(&e, SHEAVES), grain(&e));
        assert!(kg > 0.0 && lot > 0.0);
        let case = format!("{harm:?}, carried {carried}");
        let at = e.st.now;
        e.st.ground_struck.push(we_sim::state::GroundStrike {
            place: field,
            at,
            harm,
        });
        e.ground_struck();
        assert!(
            (kg_of(&e, SHEAVES) - kg * left).abs() < 1e-9,
            "{case}: gaps {:?}",
            e.st.gaps
        );
        assert!(
            (grain(&e) - lot * left).abs() < 1e-9,
            "{case}: {} kg of grain",
            grain(&e)
        );
        assert!(e.st.ground_struck.is_empty(), "{case}");
    }
}

/// s12 3.6.2: threshing uses up the sheaves it makes grain and straw of. They lie on the field, named by
/// nobody, and the mass they lose is the mass of what is made.
#[test]
fn threshing_uses_up_the_sheaves() {
    let (mut e, who, c, _) = reaped(88);
    let thresh = told(&mut e, c, "land.thresh", &[]);
    let all = |e: &Engine<MemStore>| (kg_of(e, SHEAVES), kg_of(e, "wheat"), kg_of(e, "straw"));
    let grain = |e: &Engine<MemStore>| {
        stored_land(e)
            .lots
            .values()
            .map(|l| l.grain_kg)
            .sum::<f64>()
    };
    let (before, lot) = (all(&e), grain(&e));
    let mut tries = 0;
    while kg_of(&e, "wheat") <= before.1 {
        tries += 1;
        assert!(
            tries < 60,
            "nothing threshed: log {:?} gaps {:?}",
            e.st.acts.log.last(),
            e.st.gaps
        );
        e.st.people
            .get_mut(who)
            .unwrap()
            .body
            .as_mut()
            .unwrap()
            .wounds
            .clear();
        e.dispatch_free_in(c, who, &thresh, None, None);
    }
    let after = all(&e);
    let (lost, wheat, straw) = (before.0 - after.0, after.1 - before.1, after.2 - before.2);
    assert!(
        lost > 0.0 && (lost - wheat - straw).abs() < 1e-6,
        "lost {lost}, wheat {wheat}, straw {straw}"
    );
    assert!(
        (lot - grain(&e) - wheat).abs() < 1e-6,
        "the lot has the grain left in the sheaves"
    );
    assert!(
        !e.st
            .gaps
            .seen()
            .any(|(k, _)| k.as_str() == "world.acts.typed"),
        "staged: {:?}",
        e.st.gaps
    );
    assert!(
        !e.st
            .gaps
            .seen()
            .any(|(k, _)| k.as_str() == "world.acts.made_lost"),
        "grain and straw are made: {:?}",
        e.st.gaps
    );
}

/// Threshing takes the sheaves named and nothing else: a loaf is not replaced by the lot of the place,
/// and a lot whose sheaves are gone gives no grain.
#[test]
fn threshing_needs_the_sheaves_themselves() {
    use we_acts_material::land::LaRef;
    let (mut e, who, c, sheaves) = reaped(89);
    let lot = *stored_land(&e).lots.keys().next().unwrap();
    let mine = TargetRef::Item(sheaves);
    let (frame, facts) = land_facts(
        &mut e,
        who,
        &act("land.thresh", &[(Role::Patient, sheaves)]),
    )
    .unwrap();
    assert_eq!(frame.patient, Some(LaRef::Lot(lot)));
    assert_eq!(
        facts.near.iter().filter(|i| i.id == mine).count(),
        1,
        "{:?}",
        facts.near
    );

    // Carried to another place they are still that wheat.
    let site = e.st.people.get(who).unwrap().core.site;
    let (home, field) = (e.graphs[&site].home_of[&who], e.graphs[&site].street);
    let lying = e.st.items.get(sheaves).unwrap().at.clone();
    to_bag(&mut e, who, sheaves);
    assert!(crate::engine::put(&mut e.st, ActorId::Person(who), home));
    let (frame, _) = land_facts(&mut e, who, &act("land.thresh", &[])).unwrap();
    assert_eq!(frame.patient, Some(LaRef::Lot(lot)));
    e.st.items.get_mut(sheaves).unwrap().at = lying;
    assert!(crate::engine::put(&mut e.st, ActorId::Person(who), field));

    let bread = in_hand(&mut e, who, ItemKind::Food, "bread", 0.5);
    to_bag(&mut e, who, bread);
    let why = land_facts(&mut e, who, &act("land.thresh", &[(Role::Patient, bread)])).unwrap_err();
    assert!(why.contains("no sheaves"), "{why}");
    let (land, wheat, kg) = (stored_land(&e), kg_of(&e, "wheat"), kg_of(&e, SHEAVES));
    let named = told(&mut e, c, "land.thresh", &[(Role::Patient, bread)]);
    e.dispatch_free_in(c, who, &named, None, None);
    assert_eq!(
        (stored_land(&e).lots, kg_of(&e, "wheat"), kg_of(&e, SHEAVES)),
        (land.lots.clone(), wheat, kg)
    );

    e.st.remove_item(sheaves).unwrap();
    let why = land_facts(&mut e, who, &act("land.thresh", &[])).unwrap_err();
    assert!(why.contains("are gone"), "{why}");
    let thresh = told(&mut e, c, "land.thresh", &[]);
    for _ in 0..5 {
        e.dispatch_free_in(c, who, &thresh, None, None);
    }
    assert_eq!(
        (stored_land(&e).lots, kg_of(&e, "wheat")),
        (land.lots, wheat)
    );
}

/// The food engine knows no water in a vessel yet. A drink from it, or a boiling that would use it, is a gap
/// that says so and no certain refusal; without any water the boiling is refused for the lack of it.
#[test]
fn the_water_in_a_vessel_is_a_gap_of_the_food_acts() {
    use super::super::elements::HeldWater;
    let (mut e, who, _, place) = on_field(90);
    let TargetRef::Place(place) = place else {
        panic!("no place")
    };
    super::super::tests_typed::put_fire(&mut e, who, place, true);
    let pot = in_hand(&mut e, who, ItemKind::Container, "small_pot", 0.8);
    let meat = in_hand(&mut e, who, ItemKind::Food, "meat", 0.5);
    to_bag(&mut e, who, meat);
    let acts = std::sync::Arc::clone(&e.acts);
    let stage = |e: &mut Engine<MemStore>, cls: &str, roles: &[(Role, ItemId)]| {
        let facts = e.act_facts(who, &acts.catalog);
        e.food_typed(
            who,
            cls,
            &act(&format!("food.{cls}"), roles),
            &facts,
            None,
            None,
        )
    };
    let boil = [(Role::Patient, meat), (Role::Instrument, pot)];
    let Typed::Food { frame, facts } = stage(&mut e, "boil", &boil).unwrap() else {
        panic!("not a food act")
    };
    assert_eq!(
        food::judge(&frame, &facts).err().map(|r| r.code),
        Some("no_water".to_string())
    );

    e.acts_ext.elements.water.insert(
        pot,
        HeldWater {
            kg: 1.5,
            temp_c: 15.0,
            boiled: false,
        },
    );
    let cases: [(&str, &[(Role, ItemId)]); 3] = [
        ("boil", &boil),
        ("drink", &[(Role::Patient, pot)]),
        ("drink", &[]),
    ];
    for (cls, roles) in cases {
        let why = stage(&mut e, cls, roles).unwrap_err();
        assert!(
            why.contains("the water in a vessel is not a food"),
            "{cls} {roles:?}: {why}"
        );
    }
    // An act that needs no water is not held up by it.
    assert!(stage(&mut e, "eat", &[(Role::Patient, meat)]).is_ok());
}

/// Raw meat thawed over a lit torch is still raw, with the risk of raw meat.
#[test]
fn thawed_meat_is_still_raw() {
    let (mut e, who) = world(72, EngineConfig::bare());
    let me = ActorId::Person(who);
    let c = e.attach(who, ControlMode::External).unwrap();
    // Free hands: whatever genesis put in them goes to the bag.
    let carried: Vec<ItemId> = e.st.items.on(me).iter().map(|it| it.id).collect();
    for id in carried {
        e.st.items.get_mut(id).unwrap().at = ItemAt::Person {
            slot: PersonSlot::Bag,
            holder: me,
        };
    }
    let torch = in_hand(&mut e, who, ItemKind::Light, "torch", 0.5);
    e.st.items.get_mut(torch).unwrap().state = ItemState::Lit;
    let meat = in_hand(&mut e, who, ItemKind::Food, "meat", 0.5);
    let raw = food_now(&e, meat);
    let h = e.sessions.get_mut(&c).unwrap().handle(HKey::Item(meat));
    let thaw = Frame {
        class: ClassId::new("food.thaw").unwrap(),
        roles: [(Role::Patient, EntityRef::Thing(Handle(h)))]
            .into_iter()
            .collect(),
        amount: None,
        topic: None,
        due_days: None,
    };
    // The heating step has a roll; the dice of each attempt differ.
    let mut tries = 0;
    while !e.dispatch_free_in(c, who, &thaw, None, None).done {
        tries += 1;
        assert!(
            tries < 20,
            "no thawing succeeded: log {:?} gaps {:?}",
            e.st.acts.log.last(),
            e.st.gaps
        );
        e.st.items.get_mut(meat).unwrap().at = ItemAt::Person {
            slot: PersonSlot::Hand,
            holder: me,
        };
    }
    assert!(
        !e.st
            .gaps
            .seen()
            .any(|(k, _)| k.as_str() == "world.acts.typed"),
        "staged: {:?}",
        e.st.gaps
    );
    let state = food_now(&e, meat);
    assert!(
        state.has(FoodLabel::Raw) && !state.has(FoodLabel::Cooked),
        "{state:?}"
    );
    assert_eq!(
        food::food_risk_permille(&state, 1.0),
        food::food_risk_permille(&raw, 1.0)
    );
    assert_ne!(
        e.st.entity_states
            .get(&TargetRef::Item(meat))
            .map(|k| k.as_str()),
        Some(COOKED)
    );
}

/// Acts have the light the observation and the scene have: the daylight factor of the light
/// class of the room, the sky share under a canopy, the open sky else. A home is a room with a
/// window (s09 `LIGHT_OF`), light enough for hand work on a dull day (3 000 lx outside).
#[test]
fn acts_have_the_light_of_their_place() {
    use crate::surround::{DF_INNER, DF_WINDOW};
    use we_contracts::scales::Light;
    let mut cfg = EngineConfig::bare();
    cfg.bare_lux = Some(3_000.0);
    let (mut e, who) = world(73, cfg);
    let site = e.st.people.get(who).unwrap().core.site;
    let (home, open) = (e.graphs[&site].home_of[&who], e.graphs[&site].street);
    let acts = std::sync::Arc::clone(&e.acts);
    let seen = |e: &mut Engine<MemStore>, at: PlaceId| {
        assert!(crate::engine::put(&mut e.st, ActorId::Person(who), at));
        (
            e.act_lux(who).unwrap(),
            e.act_facts(who, &acts.catalog).place.lux_ok,
        )
    };
    let (lux, ok) = seen(&mut e, home);
    assert!(
        (lux - 3_000.0 * DF_WINDOW).abs() < 1e-9 && ok,
        "a home is a windowed room: {lux}"
    );
    assert_eq!(seen(&mut e, open), (3_000.0, true));
    let g = e.graphs.get_mut(&site).unwrap();
    g.graph
        .places
        .iter_mut()
        .find(|p| p.id == home)
        .unwrap()
        .light = Light::Indoor;
    g.graph
        .places
        .iter_mut()
        .find(|p| p.id == open)
        .unwrap()
        .sky_light = Some(0.002);
    let (lux, ok) = seen(&mut e, home);
    assert!(
        (lux - 3_000.0 * DF_INNER).abs() < 1e-9 && !ok,
        "an inner room: {lux}"
    );
    let (lux, ok) = seen(&mut e, open);
    assert!((lux - 6.0).abs() < 1e-9 && !ok, "{lux}");
}

/// REQ-ACTS-MAT-5: a broken needle neither sews nor mends a torn shirt, and broken bellows do
/// not blow a fire up. The whole ones do.
#[test]
fn a_broken_craft_tool_does_not_work() {
    use we_acts_material::craft;
    let (mut e, who) = world(76, EngineConfig::bare());
    let me = ActorId::Person(who);
    let shirt = in_hand(&mut e, who, ItemKind::Clothing, "shirt", 0.3);
    let needle = in_hand(&mut e, who, ItemKind::Tool, "needle", 0.005);
    in_hand(&mut e, who, ItemKind::Misc, "thread", 0.05);
    let bellows = in_hand(&mut e, who, ItemKind::Tool, "bellows", 2.0);
    e.st.items.get_mut(shirt).unwrap().state = ItemState::Broken;
    // Both hands free, everything within reach.
    let carried: Vec<ItemId> = e.st.items.on(me).iter().map(|it| it.id).collect();
    for id in carried {
        e.st.items.get_mut(id).unwrap().at = ItemAt::Person {
            slot: PersonSlot::Bag,
            holder: me,
        };
    }
    let acts = std::sync::Arc::clone(&e.acts);
    let staged = |e: &mut Engine<MemStore>, cls: &str| {
        let af = ActFrame {
            cls: ClassId::new(format!("craft.{cls}")).unwrap(),
            lemma: None,
            roles: [(Role::Patient, shirt), (Role::Instrument, needle)]
                .into_iter()
                .map(|(r, id)| (r, RoleFill::Entity(TargetRef::Item(id))))
                .collect(),
            unbound: Vec::new(),
            source: we_contracts::scales::FrameSource::Free,
        };
        let facts = e.act_facts(who, &acts.catalog);
        match e.craft_typed(who, cls, &af, &facts, None).unwrap() {
            Typed::Craft { frame, facts } => (craft::judge(&frame, &facts), facts.place.bellows),
            other => panic!("{other:?}"),
        }
    };
    for cls in ["sew", "repair"] {
        for id in [needle, bellows] {
            e.st.items.get_mut(id).unwrap().state = ItemState::Whole;
        }
        let (ruling, blown) = staged(&mut e, cls);
        assert_eq!(ruling.unwrap().tool, Some(TargetRef::Item(needle)), "{cls}");
        assert!(blown, "{cls}");
        for id in [needle, bellows] {
            e.st.items.get_mut(id).unwrap().state = ItemState::Broken;
        }
        let (ruling, blown) = staged(&mut e, cls);
        assert_eq!(ruling.unwrap_err().code, "things.no_tool", "{cls}");
        assert!(!blown, "{cls}");
    }
}

/// Passing the human card on changes nothing for a human: every class of the three tables
/// has the species verdict it has with unknown abilities.
#[test]
fn the_human_card_has_every_ability_the_tables_grant_a_human() {
    let human = abilities(&we_acts::human_caps());
    for (k, c) in &body_care::data().classes {
        assert_eq!(
            body_care::species_ok(&c.species, Some(&human)),
            body_care::species_ok(&c.species, None),
            "body_care.{k}: {}",
            c.species
        );
    }
    for (k, c) in &trades::data().classes {
        assert!(human.contains(&c.species), "trades.{k}: {}", c.species);
    }
    for c in paf::Caps::ALL {
        assert!(human.contains(c.key()), "play_art_faith: {}", c.key());
    }
}

/// The hands of a person's species reach the typed judges of body care and trades. Standing
/// guard is work for a species with hands (s12 3.4.1) that names no free hand in its needs, so only
/// the species card can refuse it: a body that cannot grip is refused, a human is not.
#[test]
fn body_care_and_trades_judge_a_native_by_its_own_hands() {
    use we_contracts::scales::RefuseReason;
    let model = native_model(&[(78, 0.4), (79, 0.12)]);
    let mut spec: GenesisSpec = serde_json::from_str("{}").unwrap();
    spec.persons = 3;
    for (species, can) in [
        (None, true),
        (Some(SpeciesId(78)), true),
        (Some(SpeciesId(79)), false),
    ] {
        let mut e =
            Engine::genesis(WorldSeed(82), &spec, EngineConfig::bare(), MemStore::new()).unwrap();
        e.or.model = Some(Arc::clone(&model));
        let who = e.info().head.unwrap();
        e.st.people.get_mut(who).unwrap().core.species = species;
        // Washing the hands needs hands, sitting down needs none.
        let acts = Arc::clone(&e.acts);
        let facts = e.act_facts(who, &acts.catalog);
        let refused = |cls: &str| {
            let af = ActFrame {
                cls: ClassId::new(format!("body_care.{cls}").as_str()).unwrap(),
                lemma: None,
                roles: Default::default(),
                unbound: Vec::new(),
                source: we_contracts::scales::FrameSource::Free,
            };
            let typed = e.body_care_typed(who, cls, &af, &facts, None).unwrap();
            judge_typed(&typed, None).err().map(|r| r.reason())
        };
        assert_eq!(
            refused("wash_hands") == Some(RefuseReason::SpeciesCannot),
            !can,
            "{species:?} washes the hands"
        );
        assert_eq!(refused("sit_down"), None, "{species:?} sits down");
        // The same through the whole act pipeline.
        let c = e.attach(who, ControlMode::External).unwrap();
        let guard = Frame {
            class: ClassId::new("tr.stand_guard").unwrap(),
            roles: Default::default(),
            amount: None,
            topic: None,
            due_days: None,
        };
        e.dispatch_free_in(c, who, &guard, None, None);
        let row = e.st.acts.log.last().unwrap();
        assert_eq!(
            (row.class.as_str(), row.family.as_str()),
            ("tr.stand_guard", "trades")
        );
        let want = (!can).then_some(RefuseReason::SpeciesCannot);
        assert_eq!(
            row.refusal.as_ref().map(|r| r.reason),
            want,
            "{species:?} stands guard: gaps {:?}",
            e.st.gaps
        );
    }
}

/// A people that talks by scent has words and no voice: what needs a voice is beyond it.
#[test]
fn a_voice_act_needs_a_voice() {
    use crate::dispatch::species_caps;
    use we_contracts::scales::Signal;
    use we_contracts::world::SpeciesProfile;
    for (signal, voice) in [
        (Signal::Scent, false),
        (Signal::Gesture, false),
        (Signal::Whistle, true),
        (Signal::Speech, true),
    ] {
        let kind = SpeciesProfile {
            signals: vec![signal],
            ..we_cosmos::life::species::human_profile()
        };
        let can = abilities(&species_caps(&kind));
        assert!(can.contains("speech"), "{signal:?}");
        assert_eq!(can.contains("voice"), voice, "{signal:?}");
    }
}
