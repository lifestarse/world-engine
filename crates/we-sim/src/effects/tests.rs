//! Tests of effects on the states, joins and places of things, on late and stopped acts, and on the clocks of meals and drinks.

use super::*;
use crate::state::{PersonInit, SiteState};
use we_contracts::effect::{ProcessOp, ThingSpec};
use we_contracts::keys::{ClassId, SpecKey};
use we_contracts::scales::{ItemKind, ItemSize, PlaceSlot};
use we_core::id::{CellId, ProcessId, SiteId, WorldSeed};
use we_core::scale::SkillId;

const PLACE: PlaceId = PlaceId(77);

fn key(k: &str) -> StateKey {
    StateKey::new(k).expect("key")
}

/// One person and one whole loaf at `PLACE`.
fn world(or: &WorldOracles) -> (WorldState, PersonId, ItemId) {
    let now = Instant::at_minute(10_000);
    let site = SiteId {
        cell: CellId(7),
        nth: 0,
    };
    let mut st = WorldState::new(WorldSeed(6), now);
    st.add_site(SiteState::new(site, 45.0, 10.0, now, 1440));
    let mut init = PersonInit::new("p0".to_string(), site);
    init.age = Some(30.0);
    let who = st.add_person(or, init).expect("person").0;
    let at = ItemAt::Place {
        slot: PlaceSlot::Place,
        holder: PLACE,
        pos: None,
    };
    let loaf = st.items.create(
        &mut st.ids,
        ItemKind::Food,
        SpecKey::new("bread").expect("key"),
        0.5,
        ItemSize::Small,
        at,
        None,
    );
    (st, who, loaf)
}

fn open(item: ItemId, from: Option<&str>, to: &str) -> Effect {
    Effect::EntityState {
        entity: EntityId::Item(item),
        from: from.map(key),
        to: key(to),
    }
}

/// Only what is taken in sets the clock of the last meal and drink: what an act spends, or a row of nothing,
/// leaves the person as hungry and thirsty as he was, and so does a meal a full stomach leaves on the plate.
#[test]
fn a_need_that_is_spent_is_no_meal_and_no_drink() {
    let or = WorldOracles::bare();
    let (mut st, who, _) = world(&or);
    let at = st.now;
    let (now, then) = (at.minute().0, at.minute().0 - 480);
    for (delta, taken) in [(0, false), (-300, false), (300, true)] {
        for need in [NeedKey::Hunger, NeedKey::Thirst] {
            hungry(&mut st, who, 600.0);
            let ext = &mut st.people.get_mut(who).expect("person").ext;
            (ext.last_meal, ext.last_drink) = (then, then);
            apply_effects(&mut st, &or, &[Effect::Need { who, need, delta }], None, at)
                .expect("applied");
            let ext = &st.people.get(who).expect("person").ext;
            let want = match need {
                NeedKey::Hunger if taken => (now, then),
                NeedKey::Thirst if taken => (then, now),
                _ => (then, then),
            };
            assert_eq!((ext.last_meal, ext.last_drink), want, "{need:?} {delta}");
        }
    }
    // Sated: nothing is eaten.
    hungry(&mut st, who, 0.0);
    st.people.get_mut(who).expect("person").ext.last_meal = then;
    let before = reserves(&st, who);
    apply_effects(
        &mut st,
        &or,
        &[Effect::Need {
            who,
            need: NeedKey::Hunger,
            delta: 300,
        }],
        None,
        at,
    )
    .expect("applied");
    assert_eq!(
        (
            reserves(&st, who),
            st.person(who).expect("person").ext.last_meal
        ),
        (before, then)
    );
}

/// Leaves room for so many kcal in the short-term store; the gut is empty.
fn hungry(st: &mut WorldState, who: PersonId, room_kcal: f64) {
    let or = WorldOracles::bare();
    let day_min = st.step_ctx(who, st.now).day_min;
    let r = &mut st
        .people
        .get_mut(who)
        .and_then(|p| p.body.as_mut())
        .expect("a body")
        .needs
        .reserves;
    r.gut_kcal = 0.0;
    r.store_kcal = r.food_cap(day_min, &or.body) - room_kcal;
}

/// What is in the gut of a person: kcal and ml.
fn reserves(st: &WorldState, who: PersonId) -> (f64, f64) {
    let r = &st
        .person(who)
        .ok()
        .and_then(|p| p.body.as_ref())
        .expect("a body")
        .needs
        .reserves;
    (r.gut_kcal, r.gut_ml)
}

/// A meal ends when he is sated, and brings the water of its food. What is drunk is no meal.
#[test]
fn a_meal_is_as_large_as_the_hunger_and_brings_water() {
    let or = WorldOracles::bare();
    let (mut st, who, _) = world(&or);
    let (at, now) = (st.now, st.now.minute().0);
    let near = |a: f64, b: f64| (a - b).abs() < 1e-6;
    for (room, eaten) in [(2000.0, 700.0), (350.0, 350.0)] {
        hungry(&mut st, who, room);
        assert!(meal_room_kcal(&st, &or, who, at).is_some_and(|x| near(x, room)));
        let (_, ml) = reserves(&st, who);
        apply_effects(
            &mut st,
            &or,
            &[Effect::Need {
                who,
                need: NeedKey::Hunger,
                delta: 700,
            }],
            None,
            at,
        )
        .expect("eats");
        let got = reserves(&st, who);
        assert!(
            near(got.0, eaten) && near(got.1 - ml, we_body::book::Meal::cooked(eaten).water_ml),
            "{got:?}"
        );
    }
    // A thing is taken in as it is: the caller has weighed it.
    hungry(&mut st, who, 0.0);
    let ext = &mut st.people.get_mut(who).expect("person").ext;
    (ext.last_meal, ext.last_drink) = (now - 480, now - 480);
    let (_, ml) = reserves(&st, who);
    take_in(
        &mut st,
        &or,
        who,
        Intake {
            kcal: 100.0,
            water_ml: 220.0,
            drink: true,
            ..Intake::default()
        },
        at,
    );
    let got = reserves(&st, who);
    assert!(near(got.0, 100.0) && near(got.1 - ml, 220.0), "{got:?}");
    let ext = &st.person(who).expect("person").ext;
    assert_eq!((ext.last_meal, ext.last_drink), (now - 480, now));
    take_in(
        &mut st,
        &or,
        who,
        Intake {
            kcal: 50.0,
            water_ml: 10.0,
            ..Intake::default()
        },
        at,
    );
    let got = reserves(&st, who);
    assert!(near(got.0, 150.0) && near(got.1 - ml, 230.0), "{got:?}");
    assert_eq!(st.person(who).expect("person").ext.last_meal, now);
}

fn state_of(st: &WorldState, item: ItemId) -> Option<&str> {
    st.entity_states
        .get(&EntityId::Item(item))
        .map(|k| k.as_str())
}

/// A going long act of `who`, half worked, that found the loaf `cut` and will leave it cooked.
fn cooking(st: &mut WorldState, who: PersonId, loaf: ItemId) -> ProcessId {
    let me = ActorId::Person(who);
    let frame = we_contracts::acts::ActFrame {
        cls: ClassId::new("cook").expect("key"),
        lemma: None,
        roles: BTreeMap::new(),
        unbound: vec![],
        source: we_contracts::scales::FrameSource::Free,
    };
    let effects = vec![
        we_acts::ActEffect::StateChange {
            entity: EntityId::Item(loaf),
            from: Some(key("cut")),
            to: key("cooked"),
        },
        we_acts::ActEffect::SkillUsed {
            who: me,
            skill: SkillId::CRAFT,
        },
    ];
    let at = st.now;
    let id = st.acts.start_process(
        &mut st.ids,
        me,
        we_acts::Plan {
            frame,
            steps: vec![],
        },
        90.0,
        Some(PLACE),
        effects,
        we_acts::FamilyId::core(),
        we_contracts::simple::SimpleValue::NULL,
        at,
    );
    st.acts.processes.get_mut(&id).expect("going").done_s = 45.0;
    id
}

/// Stops a going long act the way the world does: the acts store stops it, and its contract is
/// resolved against the world of now and applied. Returns the effects left out.
fn stop(st: &mut WorldState, or: &WorldOracles, id: ProcessId) -> Vec<Effect> {
    let at = st.now;
    let rep = st.acts.interrupt(id, at, None).expect("going");
    let (kept, left_out) = settle_late(st, &rep.contract);
    apply_effects(st, or, &kept, None, at).expect("applicable");
    left_out
}

fn marked(st: &WorldState, who: PersonId) -> bool {
    st.people
        .get(who)
        .is_some_and(|p| p.mind.today.contains_key(&SkillId::CRAFT))
}

#[test]
fn a_going_long_act_is_not_stopped_by_an_effect() {
    let or = WorldOracles::bare();
    let (mut st, who, loaf) = world(&or);
    let at = st.now;
    apply_effects(&mut st, &or, &[open(loaf, None, "cut")], None, at).expect("cut");
    let id = cooking(&mut st, who, loaf);
    let why = we_contracts::actions::CodeKey::new("t.stop").expect("key");
    let op = Effect::Process {
        op: ProcessOp::Interrupt { id, why },
    };
    assert!(apply_effects(&mut st, &or, std::slice::from_ref(&op), None, at).is_err());
    assert_eq!(
        st.acts.processes.get(&id).map(|p| p.state),
        Some(we_acts::ProcState::Going)
    );
    assert_eq!(
        (state_of(&st, loaf), marked(&st, who)),
        (Some("cut"), false),
        "a refused batch writes nothing"
    );
    // Once the acts store has stopped it, the op is its report and changes nothing by itself.
    st.acts.interrupt(id, at, None).expect("going");
    let ev = apply_effects(&mut st, &or, std::slice::from_ref(&op), None, at).expect("report");
    assert_eq!(
        ev,
        vec![SimEvent::Applied {
            owner: "acts".to_string(),
            effect: Box::new(op)
        }]
    );
    assert_eq!(
        (state_of(&st, loaf), marked(&st, who)),
        (Some("cut"), false)
    );
}

#[test]
fn two_open_states_of_one_thing_in_one_batch_are_judged_in_order() {
    let or = WorldOracles::bare();
    let (mut st, _, loaf) = world(&or);
    let at = st.now;
    apply_effects(&mut st, &or, &[open(loaf, None, "cut")], None, at).expect("cut");
    // The second change of a batch expects what the first one left, not what was stored.
    assert!(apply_effects(
        &mut st,
        &or,
        &[
            open(loaf, Some("cut"), "cooked"),
            open(loaf, Some("cut"), "coated")
        ],
        None,
        at
    )
    .is_err());
    assert_eq!(
        state_of(&st, loaf),
        Some("cut"),
        "a refused batch writes nothing"
    );
    apply_effects(
        &mut st,
        &or,
        &[
            open(loaf, Some("cut"), "cooked"),
            open(loaf, Some("cooked"), "coated"),
        ],
        None,
        at,
    )
    .expect("cooked, then coated");
    assert_eq!(state_of(&st, loaf), Some("coated"));
}

#[test]
fn a_long_act_stopped_after_its_thing_changed_keeps_its_skill_mark() {
    let or = WorldOracles::bare();
    let (mut st, who, loaf) = world(&or);
    let at = st.now;
    apply_effects(&mut st, &or, &[open(loaf, None, "cut")], None, at).expect("cut");
    let id = cooking(&mut st, who, loaf);
    // Another wets the loaf meanwhile: it is no longer in the state the cook found it in.
    apply_effects(
        &mut st,
        &or,
        &[Effect::ItemState {
            item: loaf,
            from: None,
            to: ItemState::Wet,
        }],
        None,
        at,
    )
    .expect("wet");
    assert_eq!(state_of(&st, loaf), None);
    assert!(!marked(&st, who));
    assert_eq!(stop(&mut st, &or, id), vec![]);
    assert_eq!(state_of(&st, loaf), Some("half"));
    assert_eq!(
        st.items.get(loaf).map(|i| i.state),
        Some(ItemState::Wet),
        "an open state does not dry the thing"
    );
    assert!(marked(&st, who));
}

/// A state effect does not say how much water there is: an old amount does not come back with `Wet`, and
/// more water on a wet thing makes it unknown. Effects of another kind leave the amount as it is.
#[test]
fn a_state_effect_ends_the_known_amount_of_water() {
    let or = WorldOracles::bare();
    let (mut st, _, loaf) = world(&or);
    let at = st.now;
    let record = |to| Effect::ItemState {
        item: loaf,
        from: None,
        to,
    };
    let water = |st: &WorldState| st.items.get(loaf).map(|i| (i.state, i.soak));
    let wet_with = |st: &mut WorldState, kg: f64| {
        let it = st.items.get_mut(loaf).expect("loaf");
        (it.state, it.soak) = (ItemState::Wet, Some(kg));
    };
    wet_with(&mut st, 0.3);
    apply_effects(
        &mut st,
        &or,
        &[
            Effect::ItemHidden {
                item: loaf,
                hidden: true,
            },
            open(loaf, None, "cut"),
        ],
        None,
        at,
    )
    .expect("hidden, cut");
    assert_eq!(water(&st), Some((ItemState::Wet, Some(0.3))));
    apply_effects(&mut st, &or, &[record(ItemState::Whole)], None, at).expect("dry");
    assert_eq!(water(&st), Some((ItemState::Whole, None)));
    apply_effects(&mut st, &or, &[record(ItemState::Wet)], None, at).expect("wet");
    assert_eq!(water(&st), Some((ItemState::Wet, None)));
    wet_with(&mut st, 0.3);
    apply_effects(&mut st, &or, &[record(ItemState::Wet)], None, at).expect("wet again");
    assert_eq!(water(&st), Some((ItemState::Wet, None)));
}

#[test]
fn a_long_act_stopped_after_its_thing_is_gone_loses_only_that_change() {
    let or = WorldOracles::bare();
    let (mut st, who, loaf) = world(&or);
    let id = cooking(&mut st, who, loaf);
    st.remove_item(loaf);
    assert_eq!(
        stop(&mut st, &or, id),
        vec![open(loaf, Some("cut"), "half")],
        "the lost change is reported"
    );
    assert_eq!(state_of(&st, loaf), None);
    assert!(marked(&st, who));
}

#[test]
fn late_effects_expect_the_states_of_now() {
    let or = WorldOracles::bare();
    let (mut st, _, loaf) = world(&or);
    let at = st.now;
    let record = |from, to| Effect::ItemState {
        item: loaf,
        from,
        to,
    };
    let hearth = |from: Option<&str>, to: &str| Effect::PlaceState {
        place: PLACE,
        from: from.map(key),
        to: key(to),
    };
    apply_effects(&mut st, &or, &[hearth(None, "swept")], None, at).expect("swept");
    // Every `from` is stale; the chain inside the batch is kept, and the result is applicable.
    let late = [
        open(loaf, Some("cut"), "cooked"),
        open(loaf, Some("cooked"), "coated"),
        record(Some(ItemState::Lit), ItemState::Wet),
        open(loaf, Some("coated"), "half"),
        hearth(Some("dirty"), "half"),
    ];
    let (kept, left_out) = settle_late(&st, &late);
    assert_eq!(
        kept,
        vec![
            open(loaf, None, "cooked"),
            open(loaf, Some("cooked"), "coated"),
            record(Some(ItemState::Whole), ItemState::Wet),
            open(loaf, None, "half"),
            hearth(Some("swept"), "half")
        ]
    );
    assert_eq!(left_out, vec![]);
    apply_effects(&mut st, &or, &kept, None, at).expect("applicable");
    // Of a thing used up, only what was to happen to it is left out.
    st.remove_item(loaf);
    let late = [
        record(None, ItemState::Broken),
        hearth(Some("dirty"), "swept"),
    ];
    let (kept, left_out) = settle_late(&st, &late);
    assert_eq!(
        (kept, left_out),
        (
            vec![hearth(Some("half"), "swept")],
            vec![record(None, ItemState::Broken)]
        )
    );
}

#[test]
fn a_thing_used_up_by_one_late_act_makes_no_second_product() {
    let or = WorldOracles::bare();
    let (mut st, who, loaf) = world(&or);
    let at = st.now;
    let by = ActorId::Person(who);
    let thing = |spec: &str, from: Vec<ItemId>| Effect::ItemMade {
        spec: ThingSpec {
            spec: SpecKey::new(spec).expect("key"),
            kind: ItemKind::Misc,
            mass_kg: 0.5,
            from,
            state: ItemState::Whole,
        },
        by,
        at: PLACE,
    };
    apply_effects(&mut st, &or, &[thing("rag", vec![])], None, at).expect("rag");
    let rag = st
        .items
        .at_place(PLACE)
        .iter()
        .map(|i| i.id)
        .find(|i| *i != loaf)
        .expect("rag");
    let kg = |st: &WorldState| {
        st.items
            .at_place(PLACE)
            .iter()
            .map(|i| i.mass_kg)
            .sum::<f64>()
    };
    assert_eq!(kg(&st), 1.0);
    // Two acts planned a product of the same loaf; both contracts were lowered while it was there.
    let (first, second) = (thing("rag", vec![loaf]), thing("rag", vec![loaf, rag]));
    let (kept, left_out) = settle_late(&st, std::slice::from_ref(&first));
    assert_eq!((&kept, left_out), (&vec![first.clone()], vec![]));
    apply_effects(&mut st, &or, &kept, None, at).expect("first");
    // The second still changes the rag it did not use up; only the product is left out.
    let coat = open(rag, None, "coated");
    let (kept, left_out) = settle_late(&st, &[second.clone(), coat.clone()]);
    assert_eq!((&kept, left_out), (&vec![coat], vec![second]));
    apply_effects(&mut st, &or, &kept, None, at).expect("second");
    assert_eq!(kg(&st), 1.0, "nothing is made of nothing");
    // The same inside one batch: the rag is still in the store, only the first product uses it up.
    let one = thing("rag", vec![rag]);
    assert_eq!(
        settle_late(&st, &[one.clone(), one.clone()]),
        (vec![one.clone()], vec![one])
    );
}

/// A late taking needs the thing at hand: what is left out takes everything else that was to happen to
/// the thing with it, and the rest of the act stays.
#[test]
fn a_late_act_takes_nothing_from_another_place() {
    let or = WorldOracles::bare();
    let (mut st, who, cloak) = world(&or);
    let site = SiteId {
        cell: CellId(7),
        nth: 0,
    };
    let mut init = PersonInit::new("p1".to_string(), site);
    init.age = Some(30.0);
    let other = ActorId::Person(st.add_person(&or, init).expect("person").0);
    let me = ActorId::Person(who);
    let away = PlaceId(78);
    let put = |st: &mut WorldState, a: ActorId, place: PlaceId| {
        st.whereabouts.remove(a);
        st.whereabouts.place(a, place, None, None).expect("place");
    };
    let hand = |holder| ItemAt::Person {
        slot: PersonSlot::Hand,
        holder,
    };
    let lying = |holder| ItemAt::Place {
        slot: PlaceSlot::Place,
        holder,
        pos: None,
    };
    let take = Effect::ItemMoved {
        item: cloak,
        to: hand(me),
    };
    let owned = Effect::ItemOwner {
        item: cloak,
        to: Some(me),
    };
    let mark = Effect::Skill {
        who,
        skill: SkillId::CRAFT,
        mark: true,
    };
    let late = [
        take.clone(),
        open(cloak, None, "worn"),
        mark.clone(),
        owned.clone(),
    ];
    put(&mut st, me, PLACE);
    for (other_at, at, taken) in [
        (PLACE, hand(other), true),
        (away, hand(other), false),
        (away, lying(PLACE), true),
        (PLACE, lying(away), false),
        // He has it already, wherever the others are.
        (away, hand(me), true),
    ] {
        put(&mut st, other, other_at);
        st.items.get_mut(cloak).expect("cloak").at = at.clone();
        let (kept, left_out) = settle_late(&st, &late);
        if taken {
            assert_eq!((kept, left_out), (late.to_vec(), vec![]), "{at:?}");
        } else {
            assert_eq!(
                (kept, left_out),
                (
                    vec![mark.clone()],
                    vec![take.clone(), open(cloak, None, "worn"), owned.clone()]
                ),
                "{at:?}"
            );
        }
    }
    // Where the batch itself takes him counts; whoever is nowhere has nothing at hand.
    st.items.get_mut(cloak).expect("cloak").at = lying(away);
    let go = Effect::Move {
        who: me,
        to: we_contracts::effect::Location {
            place: away,
            pos: None,
        },
    };
    assert_eq!(
        settle_late(&st, &[go.clone(), take.clone()]),
        (vec![go, take.clone()], vec![])
    );
    st.items.get_mut(cloak).expect("cloak").at = hand(other);
    st.whereabouts.remove(me);
    st.whereabouts.remove(other);
    assert_eq!(
        settle_late(&st, std::slice::from_ref(&take)),
        (vec![], vec![take])
    );
}

#[test]
fn an_attached_thing_stays_attached_until_it_is_detached() {
    let or = WorldOracles::bare();
    let (mut st, _, rope) = world(&or);
    let at = st.now;
    let record = |to| Effect::ItemState {
        item: rope,
        from: None,
        to,
    };
    apply_effects(&mut st, &or, &[open(rope, None, "attached")], None, at).expect("attach");
    assert!(st.attached.contains(&rope));
    // Its condition changes on its own, through the open keys and through the record.
    apply_effects(
        &mut st,
        &or,
        &[
            open(rope, None, "cut"),
            record(ItemState::Wet),
            record(ItemState::Whole),
            open(rope, None, "moved"),
        ],
        None,
        at,
    )
    .expect("cut, wet, dry, pulled");
    assert!(st.attached.contains(&rope));
    // A plan names the join as the state its earlier step left.
    assert!(apply_effects(
        &mut st,
        &or,
        &[open(rope, Some("detached"), "cut")],
        None,
        at
    )
    .is_err());
    apply_effects(
        &mut st,
        &or,
        &[
            open(rope, Some("moved"), "detached"),
            open(rope, Some("detached"), "cut"),
        ],
        None,
        at,
    )
    .expect("detach");
    assert!(!st.attached.contains(&rope));
    assert_eq!(state_of(&st, rope), Some("cut"));
    // What is attached to mend a broken thing is part of the mended thing.
    apply_effects(
        &mut st,
        &or,
        &[
            record(ItemState::Broken),
            open(rope, None, "attached"),
            record(ItemState::Whole),
        ],
        None,
        at,
    )
    .expect("mend");
    assert!(!st.attached.contains(&rope));
}

#[test]
fn worn_is_the_slot_of_the_item() {
    let or = WorldOracles::bare();
    let (mut st, who, cloak) = world(&or);
    let at = st.now;
    let me = ActorId::Person(who);
    let on = |slot| ItemAt::Person { slot, holder: me };
    let at_of = |st: &WorldState| st.items.get(cloak).map(|i| i.at.clone());
    let (wear, undress) = (open(cloak, None, "worn"), open(cloak, None, "off"));
    // Nobody has it: it cannot be put on, and a late act leaves that out.
    assert!(apply_effects(&mut st, &or, std::slice::from_ref(&wear), None, at).is_err());
    assert_eq!(
        settle_late(&st, std::slice::from_ref(&wear)),
        (vec![], vec![wear.clone()])
    );
    // Taken in hand and put on in one batch, then wetted and dried: still worn.
    let take = Effect::ItemMoved {
        item: cloak,
        to: on(PersonSlot::Hand),
    };
    apply_effects(
        &mut st,
        &or,
        &[take, wear.clone(), open(cloak, Some("worn"), "coated")],
        None,
        at,
    )
    .expect("wear");
    assert_eq!(
        (at_of(&st), state_of(&st, cloak)),
        (Some(on(PersonSlot::Worn)), Some("coated"))
    );
    for to in [ItemState::Wet, ItemState::Whole] {
        apply_effects(
            &mut st,
            &or,
            &[Effect::ItemState {
                item: cloak,
                from: None,
                to,
            }],
            None,
            at,
        )
        .expect("wet, dry");
    }
    assert_eq!(
        (at_of(&st), state_of(&st, cloak)),
        (Some(on(PersonSlot::Worn)), None)
    );
    apply_effects(&mut st, &or, std::slice::from_ref(&undress), None, at).expect("undress");
    assert_eq!(
        (at_of(&st), state_of(&st, cloak)),
        (Some(on(PersonSlot::Hand)), None)
    );
    // Put on again and laid down: nothing says it is worn any more.
    let floor = ItemAt::Place {
        slot: PlaceSlot::Place,
        holder: PLACE,
        pos: None,
    };
    apply_effects(
        &mut st,
        &or,
        &[
            wear,
            Effect::ItemMoved {
                item: cloak,
                to: floor.clone(),
            },
        ],
        None,
        at,
    )
    .expect("wear, drop");
    assert!(apply_effects(&mut st, &or, &[open(cloak, Some("worn"), "cut")], None, at).is_err());
    assert_eq!((at_of(&st), state_of(&st, cloak)), (Some(floor), None));
}
/// Water of a foul well makes some of those ill who drink it; treated water nobody.
#[test]
fn a_foul_well() {
    use we_contracts::genesis::TechTier;
    let mut or = crate::tests::oracles(true);
    or.body
        .illnesses
        .values_mut()
        .for_each(|s| s.herd_leap = 1.0);
    let fallen = |beasts: f64, tech: TechTier| {
        let mut n = 0;
        for seed in 1..=5 {
            let (mut st, ids) = crate::tests::world(seed, &or);
            for s in [crate::tests::site_a(), crate::tests::site_b()] {
                let site = st.sites.get_mut(s).expect("site");
                (site.tech, site.sick.beasts) = (tech, beasts);
                let at = site.clock(st.epoch).local(st.now).day;
                let at = st.site(s).expect("site").clock(st.epoch).day_start(at);
                crate::illness::take_ill(&mut st, &or, s, at, &mut Vec::new());
            }
            let at = st.now;
            for who in ids {
                let ev = apply_effects(
                    &mut st,
                    &or,
                    &[Effect::Need {
                        who,
                        need: NeedKey::Thirst,
                        delta: 500,
                    }],
                    None,
                    at,
                )
                .expect("drinks");
                n += ev.iter().filter(|e| matches!(e, SimEvent::FellIll { who: w, illness } if *w == who && illness == "dysentery")).count();
            }
        }
        n
    };
    let ill = fallen(1e4, TechTier::DEFAULT);
    assert!(ill > 0 && ill < 40, "{ill}");
    assert_eq!(
        (
            fallen(1e4, TechTier::Modern),
            fallen(0.0, TechTier::DEFAULT)
        ),
        (0, 0)
    );
}

/// A lock is no condition of the chest: it holds beside it, until it is opened or the chest breaks.
#[test]
fn a_lock_holds_until_it_is_opened_or_broken() {
    let or = WorldOracles::bare();
    let (mut st, _, chest) = world(&or);
    let at = st.now;
    let record = |to| Effect::ItemState {
        item: chest,
        from: None,
        to,
    };
    apply_effects(
        &mut st,
        &or,
        &[
            open(chest, None, "locked"),
            open(chest, Some("locked"), "coated"),
            record(ItemState::Wet),
        ],
        None,
        at,
    )
    .expect("locked");
    assert!(st.locked.contains(&chest));
    assert!(apply_effects(
        &mut st,
        &or,
        &[open(chest, Some("unlocked"), "cut")],
        None,
        at
    )
    .is_err());
    apply_effects(
        &mut st,
        &or,
        &[
            open(chest, Some("locked"), "unlocked"),
            open(chest, Some("unlocked"), "open"),
        ],
        None,
        at,
    )
    .expect("unlocked");
    assert_eq!(
        (st.locked.contains(&chest), state_of(&st, chest)),
        (false, Some("open"))
    );
    apply_effects(
        &mut st,
        &or,
        &[
            open(chest, None, "locked"),
            record(ItemState::Broken),
            open(chest, Some("unlocked"), "cut"),
        ],
        None,
        at,
    )
    .expect("broken");
    assert!(!st.locked.contains(&chest));
}

/// A thing of this kind on the floor of `PLACE`.
fn thing(st: &mut WorldState, spec: &str, kind: ItemKind, kg: f64, size: ItemSize) -> ItemId {
    st.items.create(
        &mut st.ids,
        kind,
        SpecKey::new(spec).expect("key"),
        kg,
        size,
        ItemAt::Place {
            slot: PlaceSlot::Place,
            holder: PLACE,
            pos: None,
        },
        None,
    )
}

fn moved(item: ItemId, to: ItemAt) -> Effect {
    Effect::ItemMoved { item, to }
}

/// Into a container goes what fits, and no container into itself; when the container is used up its contents stay there.
#[test]
fn a_container_takes_what_fits() {
    let or = WorldOracles::bare();
    let (mut st, who, loaf) = world(&or);
    let at = st.now;
    let sack = thing(&mut st, "sack", ItemKind::Container, 0.3, ItemSize::Medium);
    let purse = thing(&mut st, "purse", ItemKind::Container, 0.1, ItemSize::Small);
    let beam = thing(&mut st, "beam", ItemKind::Misc, 40.0, ItemSize::Huge);
    let into = |item, container| moved(item, ItemAt::In { container });
    for bad in [
        into(beam, sack),
        into(purse, loaf),
        into(sack, sack),
        into(purse, ItemId(999_999)),
    ] {
        assert!(
            apply_effects(&mut st, &or, std::slice::from_ref(&bad), None, at).is_err(),
            "{bad:?}"
        );
        assert_eq!(
            settle_late(&st, std::slice::from_ref(&bad)),
            (vec![], vec![bad])
        );
    }
    // The purse in the sack, then the sack in the purse: refused as a whole, judged in batch order.
    assert!(apply_effects(
        &mut st,
        &or,
        &[into(purse, sack), into(sack, purse)],
        None,
        at
    )
    .is_err());
    assert_eq!(st.items.get(purse).and_then(|i| i.at.container()), None);
    apply_effects(
        &mut st,
        &or,
        &[into(purse, sack), into(loaf, purse)],
        None,
        at,
    )
    .expect("packed");
    // At hand is what lies in a sack that is at hand.
    let me = ActorId::Person(who);
    let take = moved(
        loaf,
        ItemAt::Person {
            slot: PersonSlot::Hand,
            holder: me,
        },
    );
    st.whereabouts.relocate(me, PLACE, None, at);
    assert_eq!(
        settle_late(&st, std::slice::from_ref(&take)),
        (vec![take.clone()], vec![])
    );
    st.whereabouts.relocate(me, PlaceId(78), None, at);
    assert_eq!(
        settle_late(&st, std::slice::from_ref(&take)),
        (vec![], vec![take])
    );
    let rags = Effect::ItemMade {
        spec: ThingSpec {
            spec: SpecKey::new("rag").expect("key"),
            kind: ItemKind::Misc,
            mass_kg: 0.1,
            from: vec![purse],
            state: ItemState::Whole,
        },
        by: me,
        at: PLACE,
    };
    // The same batch already finds the loaf in the sack.
    apply_effects(&mut st, &or, &[rags, open(loaf, None, "cut")], None, at).expect("rags");
    assert_eq!(
        st.items.get(loaf).map(|i| i.at.clone()),
        Some(ItemAt::In { container: sack })
    );
    let nobody = moved(
        loaf,
        ItemAt::Person {
            slot: PersonSlot::Hand,
            holder: ActorId::Person(PersonId(999_999)),
        },
    );
    assert!(matches!(
        apply_effects(&mut st, &or, &[nobody], None, at),
        Err(SimError::UnknownPerson(_))
    ));
}

/// Of a late act: the product weighs no more than what is left of its material.
#[test]
fn a_late_product_weighs_what_is_left() {
    let or = WorldOracles::bare();
    let (mut st, who, loaf) = world(&or);
    let made = |kg| Effect::ItemMade {
        spec: ThingSpec {
            spec: SpecKey::new("rag").expect("key"),
            kind: ItemKind::Misc,
            mass_kg: kg,
            from: vec![loaf],
            state: ItemState::Whole,
        },
        by: ActorId::Person(who),
        at: PLACE,
    };
    for (left, planned, want) in [(1.0, 1.5, 1.0), (2.0, 1.5, 1.5)] {
        st.items.get_mut(loaf).expect("loaf").mass_kg = left;
        // The plan stays as it is; what it weighs is decided where it is made.
        let (kept, left_out) = settle_late(&st, &[made(planned)]);
        assert_eq!((&kept, left_out), (&vec![made(planned)], vec![]));
        let mut then = st.clone();
        let at = then.now;
        apply_effects(&mut then, &or, &kept, None, at).expect("made");
        let rag = then.items.at_place(PLACE);
        let rag = rag.iter().find(|i| i.spec.as_str() == "rag").expect("rag");
        assert!(
            (rag.mass_kg - want).abs() < 1e-9,
            "{} of {want}",
            rag.mass_kg
        );
        assert!(then.items.get(loaf).is_none(), "the material is over");
    }
}

/// A torch burns from its lighting, keeps what it has burnt when it is put out, and is not lit again when it is spent.
#[test]
fn a_spent_torch_is_not_lit_again() {
    let or = WorldOracles::bare();
    let (mut st, _, _) = world(&or);
    let torch = thing(&mut st, "torch", ItemKind::Misc, 0.8, ItemSize::Medium);
    let t0 = st.now;
    let set = |st: &mut WorldState, to, min: i64| {
        apply_effects(
            st,
            &or,
            &[Effect::ItemState {
                item: torch,
                from: None,
                to,
            }],
            None,
            t0.saturating_add(we_core::time::Span::minutes(min)),
        )
    };
    let burnt = |st: &WorldState| {
        st.items
            .get(torch)
            .map(|i| (i.burnt_s, i.lit_since.is_some()))
    };
    set(&mut st, ItemState::Lit, 0).expect("lit");
    // Lighting what burns is no new start.
    set(&mut st, ItemState::Lit, 10).expect("lit");
    set(&mut st, ItemState::Whole, 20).expect("out");
    assert_eq!(burnt(&st), Some((1200.0, false)));
    set(&mut st, ItemState::Lit, 30).expect("lit again");
    set(&mut st, ItemState::Broken, 55).expect("spent");
    assert_eq!(burnt(&st), Some((2700.0, false)));
    set(&mut st, ItemState::Whole, 60).expect("mended");
    assert!(set(&mut st, ItemState::Lit, 60).is_err());
    let light = Effect::ItemState {
        item: torch,
        from: None,
        to: ItemState::Lit,
    };
    assert_eq!(
        settle_late(&st, std::slice::from_ref(&light)),
        (vec![], vec![light])
    );
    // A lamp is filled again.
    let lamp = thing(&mut st, "oil_lamp", ItemKind::Misc, 0.5, ItemSize::Small);
    let state = |to| Effect::ItemState {
        item: lamp,
        from: None,
        to,
    };
    apply_effects(&mut st, &or, &[state(ItemState::Lit)], None, t0).expect("lit");
    apply_effects(
        &mut st,
        &or,
        &[state(ItemState::Whole)],
        None,
        t0.saturating_add(we_core::time::Span::hours(10)),
    )
    .expect("empty");
    assert_eq!(st.items.get(lamp).map(|i| i.burnt_s), Some(0.0));
}

/// Two persons of one place, the second a neighbour of the first.
fn two(or: &WorldOracles) -> (WorldState, PersonId, PersonId) {
    let (mut st, a, _) = world(or);
    let mut init = PersonInit::new(
        "p1".to_string(),
        SiteId {
            cell: CellId(7),
            nth: 0,
        },
    );
    init.age = Some(30.0);
    let b = st.add_person(or, init).expect("person").0;
    let now = st.now;
    for p in [a, b] {
        st.whereabouts
            .relocate(ActorId::Person(p), PLACE, None, now);
        st.people.get_mut(p).expect("p").econ.stock.0.clear();
        crate::gear::sync_person(&mut st, p);
    }
    (st, a, b)
}

fn count(st: &WorldState, p: PersonId, good: &str) -> u32 {
    st.person(p)
        .expect("p")
        .econ
        .stock
        .count(&we_contracts::keys::GoodId::new(good).expect("good"))
}

/// The counters follow the thing itself, and a batch the mind refuses moves nothing.
#[test]
fn a_thing_handed_over_is_counted_where_it_is() {
    use we_core::units::Money;
    let or = WorldOracles::bare();
    let (mut st, a, b) = two(&or);
    let at = st.now;
    let on = |p| ItemAt::Person {
        slot: PersonSlot::Hand,
        holder: ActorId::Person(p),
    };
    let made = Effect::ItemMade {
        spec: ThingSpec {
            spec: SpecKey::new("axe").expect("key"),
            kind: ItemKind::Weapon,
            mass_kg: 1.5,
            from: vec![],
            state: ItemState::Whole,
        },
        by: ActorId::Person(a),
        at: PLACE,
    };
    apply_effects(&mut st, &or, &[made], None, at).expect("forged");
    let axe = st
        .items
        .at_place(PLACE)
        .iter()
        .find(|i| i.spec.as_str() == "axe")
        .map(|i| i.id)
        .expect("axe");
    assert_eq!(
        count(&st, a, "axe"),
        0,
        "what lies at the forge is nobody's yet"
    );
    apply_effects(&mut st, &or, &[moved(axe, on(a))], None, at).expect("picked up");
    crate::gear::sync(&mut st);
    assert_eq!(
        (count(&st, a, "axe"), st.items.holder_of(axe)),
        (1, Some(ActorId::Person(a)))
    );
    // Too little cash for the price: the knife stays, too.
    let dear = Effect::Money {
        from: Party::Person(b),
        to: Party::Person(a),
        amount: Money(i64::from(i32::MAX)),
    };
    assert!(apply_effects(&mut st, &or, &[moved(axe, on(b)), dear], None, at).is_err());
    assert_eq!((count(&st, a, "axe"), count(&st, b, "axe")), (1, 0));
    apply_effects(
        &mut st,
        &or,
        &[
            moved(axe, on(b)),
            Effect::ItemOwner {
                item: axe,
                to: Some(ActorId::Person(b)),
            },
        ],
        None,
        at,
    )
    .expect("given");
    crate::gear::sync(&mut st);
    assert_eq!((count(&st, a, "axe"), count(&st, b, "axe")), (0, 1));
    assert_eq!(
        st.items
            .on(ActorId::Person(b))
            .iter()
            .filter(|i| i.spec.as_str() == "axe")
            .map(|i| i.id)
            .collect::<Vec<_>>(),
        [axe]
    );
    // A counted gift hands over the thing itself, with its state.
    apply_effects(
        &mut st,
        &or,
        &[Effect::ItemState {
            item: axe,
            from: None,
            to: ItemState::Broken,
        }],
        None,
        at,
    )
    .expect("broken");
    let gift = Effect::Thing {
        from: Party::Person(b),
        to: Party::Person(a),
        good: we_contracts::keys::GoodId::new("axe").expect("good"),
        count: 1,
    };
    apply_effects(&mut st, &or, &[gift], None, at).expect("given back");
    assert_eq!((count(&st, a, "axe"), count(&st, b, "axe")), (1, 0));
    assert_eq!(
        (st.items.holder_of(axe), st.items.get(axe).map(|i| i.state)),
        (Some(ActorId::Person(a)), Some(ItemState::Broken))
    );
}

/// The body keeps the posture: who sits stands up to go, and the unconscious takes none.
#[test]
fn the_posture_is_that_of_the_body() {
    use we_contracts::scales::ForcedCause;
    let or = WorldOracles::bare();
    let (mut st, who, _) = world(&or);
    let at = st.now;
    let me = ActorId::Person(who);
    let posture = |st: &WorldState| {
        st.person(who)
            .ok()
            .and_then(|p| p.body.as_ref())
            .map(|b| b.posture)
    };
    let sit = Effect::Posture {
        who: me,
        to: Posture::Sit,
    };
    let go = |place| Effect::Move {
        who: me,
        to: we_contracts::effect::Location { place, pos: None },
    };
    apply_effects(&mut st, &or, std::slice::from_ref(&sit), None, at).expect("sits");
    assert_eq!(posture(&st), Some(Posture::Sit));
    apply_effects(&mut st, &or, &[go(PLACE)], None, at).expect("goes");
    assert_eq!(posture(&st), Some(Posture::Stand));
    apply_effects(
        &mut st,
        &or,
        &[Effect::Forced {
            who: me,
            cause: ForcedCause::Pushed,
        }],
        None,
        at,
    )
    .expect("falls");
    assert_eq!(posture(&st), Some(Posture::LieDown));
    st.people
        .get_mut(who)
        .and_then(|p| p.body.as_mut())
        .expect("a body")
        .vit
        .loc_cause = Some(we_body::types::LocCause::Shock);
    let ev = apply_effects(&mut st, &or, std::slice::from_ref(&sit), None, at).expect("reported");
    assert_eq!(
        ev,
        vec![SimEvent::Routed {
            owner: "body".to_string(),
            effect: Box::new(sit)
        }]
    );
    assert_eq!(posture(&st), Some(Posture::LieDown));
}

/// A walk begins when its act began; a grip and a hiding end with the change of place, not with a step in the room.
#[test]
fn a_walk_takes_its_time_and_ends_the_contacts() {
    use we_space::whereabouts::Spot;
    let or = WorldOracles::bare();
    let (mut st, a, b) = two(&or);
    let (one, other) = (ActorId::Person(a), ActorId::Person(b));
    let spent = we_core::time::Span::minutes(12);
    let (start, at) = (st.now, st.now.saturating_add(spent));
    let go = |place| Effect::Move {
        who: one,
        to: we_contracts::effect::Location { place, pos: None },
    };
    let hide = Effect::Hidden {
        who: one,
        from: None,
        hidden: true,
    };
    apply_effects(
        &mut st,
        &or,
        &[
            Effect::Grab {
                who: one,
                target: other,
                on: true,
            },
            hide,
            go(PLACE),
        ],
        None,
        start,
    )
    .expect("holds");
    assert_eq!(crate::marks::held_fast(&st, b, st.now), Some(one));
    assert_eq!(st.marks.hidden_since.get(&one), Some(&start));
    assert!(st.hidden_from(one, other));
    apply_effects(
        &mut st,
        &or,
        &[Effect::Time { who: one, spent }, go(PlaceId(78))],
        None,
        at,
    )
    .expect("goes");
    let spot = |min| {
        st.whereabouts
            .spot_at(one, start.saturating_add(we_core::time::Span::minutes(min)))
    };
    assert_eq!(
        [spot(0), spot(11), spot(12)],
        [
            Some(Spot::OnTheWay),
            Some(Spot::OnTheWay),
            Some(Spot::At(PlaceId(78)))
        ]
    );
    assert_eq!(
        (
            crate::marks::held_fast(&st, b, st.now),
            st.marks.hidden_since.contains_key(&one)
        ),
        (None, false)
    );
}

/// A believed lie is what the listener now takes for true, as told by the speaker; an unbelieved one only leaves a grudge.
#[test]
fn a_believed_lie_is_learned() {
    use we_contracts::keys::FactId;
    use we_contracts::simple::SimpleValue;
    let or = WorldOracles::bare();
    for believed in [true, false] {
        let (mut st, a, b) = two(&or);
        let (at, fact) = (st.now, FactId::new("shop.open").expect("key"));
        let lie = |listener, value| Effect::Lie {
            speaker: ActorId::Person(a),
            listener,
            believed,
            claim: FactRef {
                fact: fact.clone(),
                value,
                topic: None,
            },
        };
        assert!(matches!(
            apply_effects(
                &mut st,
                &or,
                &[lie(ActorId::Person(PersonId(999_999)), SimpleValue::int(1))],
                None,
                at
            ),
            Err(SimError::UnknownPerson(_))
        ));
        assert!(st.marks.lies.is_empty());
        apply_effects(
            &mut st,
            &or,
            &[lie(ActorId::Person(b), SimpleValue::int(1))],
            None,
            at,
        )
        .expect("told");
        // What one is told is kept under the name of the teller.
        let told = we_perception::knowledge::refs::target_key(
            &fact,
            &we_perception::knowledge::PersonRef::actor(ActorId::Person(a)),
        )
        .expect("a key that may be told");
        let held = st
            .knowledge
            .belief(ActorId::Person(b), &told, at)
            .map(|x| x.value);
        assert_eq!(held, believed.then_some(Value::Int(1)));
        assert!(
            st.knowledge.belief(ActorId::Person(a), &fact, at).is_none(),
            "the liar has not told himself"
        );
        assert_eq!(st.marks.lies.len(), 1);
        let grudge = st.ties.value(
            b,
            a,
            TieAxis::Grudge,
            at.minute().0,
            &NoBases,
            1440,
            &or.mind.ties,
        );
        assert_eq!(grudge, i8::from(!believed));
    }
}

/// Who is held already is not taken by a second captor.
#[test]
fn a_captive_surrenders_to_nobody_else() {
    let or = WorldOracles::bare();
    let (mut st, a, b) = two(&or);
    let at = st.now;
    let give_up = |to| Effect::Surrender {
        who: ActorId::Person(a),
        to,
    };
    apply_effects(&mut st, &or, &[give_up(ActorId::Person(b))], None, at).expect("asked");
    let asked = st.society.captives.get(&a).cloned().expect("a record");
    assert_eq!(asked.captor, Captor::Actor(ActorId::Person(b)));
    let held = crate::law::accept(asked.captor, asked, at).expect("held");
    st.society.captives.insert(a, held.clone());
    apply_effects(
        &mut st,
        &or,
        &[give_up(ActorId::Person(PersonId(3)))],
        None,
        at.saturating_add(we_core::time::Span::hours(1)),
    )
    .expect("no change");
    assert_eq!(st.society.captives.get(&a), Some(&held));
}

// ---- the deeds: from the offence to the ties and the memory of those who perceived it ----

use crate::tests::site_a;
use we_mind::events::MindEvent;
use we_mind::person::ties::{NoBases, TieAxis};

/// Four neighbours, no kin, in a room by daylight: the doer, his victim, one awake, one asleep.
fn room() -> (WorldState, WorldOracles, [PersonId; 4]) {
    use we_contracts::scales::{Light, PlaceKind};
    let mut or = crate::tests::oracles(false);
    or.bare_lux = Some(10_000.0);
    let graph = we_contracts::space::PlaceGraph {
        seed: WorldSeed(1),
        settlement: site_a(),
        places: vec![crate::tests::spot(PLACE, PlaceKind::Room, Light::Indoor)],
        links: Vec::new(),
        doors: Vec::new(),
        home: None,
        work: None,
    };
    or.roads = Some(std::sync::Arc::new(crate::oracles::GraphRoads {
        graphs: [(site_a(), graph)].into_iter().collect(),
        opts: Default::default(),
    }));
    let (mut st, ids) = crate::tests::world(61, &or);
    let now = st.now;
    let mut init = PersonInit::new("stranger".to_string(), site_a());
    init.age = Some(35.0);
    let four = [
        ids[2],
        ids[3],
        ids[4],
        st.add_person(&or, init).expect("person").0,
    ];
    for (n, who) in four.into_iter().enumerate() {
        st.whereabouts
            .relocate(ActorId::Person(who), PLACE, None, now);
        let p = st.people.get_mut(who).expect("p");
        let t = p.body_min(now).expect("a body");
        let awake = we_body::needs::SleepAnchor::awake(t - 60.0, 0.2);
        p.body.as_mut().expect("a body").needs.sleep = if n == 3 {
            we_body::needs::SleepAnchor {
                asleep: true,
                s0: 0.5,
                until: t + 300.0,
                ..awake
            }
        } else {
            awake
        };
    }
    (st, or, four)
}

/// Closeness, trust, grudge, fear and respect of one toward another now.
fn tie(st: &WorldState, or: &WorldOracles, of: PersonId, to: PersonId) -> [i8; 5] {
    [
        TieAxis::Close,
        TieAxis::Trust,
        TieAxis::Grudge,
        TieAxis::Fear,
        TieAxis::Respect,
    ]
    .map(|x| {
        st.ties
            .value(of, to, x, st.now.minute().0, &NoBases, 1440, &or.mind.ties)
    })
}

/// The last memory: what, of whom, how strong.
fn memory(st: &WorldState, who: PersonId) -> Option<(String, Option<PersonId>, u8)> {
    st.person(who)
        .ok()
        .and_then(|p| p.mind.events.last())
        .map(|e| (e.kind.as_str().to_string(), e.who, e.weight))
}

fn offence(kind: OffenceKind, actor: PersonId, victim: PersonId) -> Effect {
    Effect::Offence {
        kind,
        actor,
        victim: Some(victim),
        taken: Vec::new(),
    }
}

#[test]
fn a_theft_seen_costs_the_thief_his_friend() {
    let (mut st, or, [thief, victim, awake, asleep]) = room();
    let (at, now) = (st.now, st.now.minute().0);
    let other = st.residents(site_a())[0];
    st.ties.insert(victim, thief, Tie::new(50, 40, now));
    st.ties.insert(victim, other, Tie::new(45, 40, now));
    let worth = |st: &WorldState| {
        let v = crate::agents::agent_view(st, &or, &[thief, other], victim, now).partner_value;
        (v.get(&thief).copied(), v.get(&other).copied())
    };
    let before = worth(&st);
    assert!(before.0 > before.1, "{before:?}");
    let ev = apply_effects(
        &mut st,
        &or,
        &[offence(OffenceKind::Stole, thief, victim)],
        None,
        at,
    )
    .expect("a theft");
    assert_eq!(tie(&st, &or, victim, thief), [42, 30, 8, 0, 0]);
    let [_, trust, _, _, respect] = tie(&st, &or, awake, thief);
    assert_eq!((trust, respect), (-5, -3));
    assert!(st.ties.get(asleep, thief).is_none() && memory(&st, asleep).is_none());
    assert_eq!(
        memory(&st, victim),
        Some(("stole".to_string(), Some(thief), 7))
    );
    let changed = ev
        .iter()
        .filter(|e| matches!(e, SimEvent::Mind(MindEvent::TieChanged(t)) if t.cause == "stole"))
        .count();
    assert_eq!(changed, 3 + 2);
    // To the end: he would rather talk to the other now.
    let after = worth(&st);
    assert!(after.0 < after.1, "{after:?}");
}

#[test]
fn a_robbery_is_a_threat_and_a_breach() {
    let (mut st, or, [robber, victim, ..]) = room();
    let at = st.now;
    apply_effects(
        &mut st,
        &or,
        &[offence(OffenceKind::Robbed, robber, victim)],
        None,
        at,
    )
    .expect("a robbery");
    assert_eq!(tie(&st, &or, victim, robber)[..4], [-17, -25, 23, 12]);
    assert_eq!(
        memory(&st, victim),
        Some(("robbed".to_string(), Some(robber), 10))
    );
}

#[test]
fn one_act_with_two_offences_is_felt_once() {
    let (mut st, or, [a, b, ..]) = room();
    let at = st.now;
    apply_effects(
        &mut st,
        &or,
        &[
            offence(OffenceKind::Struck, a, b),
            offence(OffenceKind::Wounded, a, b),
        ],
        None,
        at,
    )
    .expect("a blow");
    assert_eq!(tie(&st, &or, b, a)[..4], [-10, -8, 15, 10]);
    assert_eq!(st.person(b).expect("b").mind.events.len(), 1);
}

#[test]
fn a_thief_nobody_sees_is_blamed_by_nobody() {
    for (kind, felt) in [
        (OffenceKind::Stole, None),
        (OffenceKind::Struck, Some("struck")),
    ] {
        let (mut st, or, [a, b, c, _]) = room();
        let at = st.now;
        apply_effects(
            &mut st,
            &or,
            &[
                Effect::Hidden {
                    who: ActorId::Person(a),
                    from: None,
                    hidden: true,
                },
                offence(kind, a, b),
            ],
            None,
            at,
        )
        .expect("unseen");
        assert!(st.ties.get(b, a).is_none() && st.ties.get(c, a).is_none());
        // Who is struck feels it all the same, but not from whom.
        assert_eq!(
            memory(&st, b).map(|(k, who, _)| (k, who)),
            felt.map(|k| (k.to_string(), None))
        );
    }
}

#[test]
fn a_talk_act_is_not_judged_twice() {
    for typed in [true, false] {
        let (mut st, or, [a, b, ..]) = room();
        let at = st.now;
        let src = EffectSource {
            verb: we_contracts::keys::VerbKey::new("talk_society.insult").expect("verb"),
            actor: a,
            target: Some(b),
        };
        apply_effects(
            &mut st,
            &or,
            &[offence(OffenceKind::Insulted, a, b)],
            typed.then_some(&src),
            at,
        )
        .expect("an insult");
        let [close, _, grudge, _, respect] = tie(&st, &or, b, a);
        assert_eq!(
            (close, grudge, respect),
            if typed { (0, 0, 0) } else { (-6, 10, -4) }
        );
    }
}

#[test]
fn kin_who_meet_stay_kin() {
    let or = crate::tests::oracles(false);
    let (mut st, ids) = crate::tests::world(62, &or);
    let (head, stranger) = (ids[0], ids[5]);
    let mut brothers = Vec::new();
    for n in 0..2 {
        let mut init = PersonInit::new(format!("son{n}"), site_a());
        (init.age, init.relation, init.head, init.sex) = (
            Some(12.0 + f64::from(n)),
            Some(crate::state::Relation::Son),
            Some(head),
            Some(we_contracts::scales::Sex::Male),
        );
        brothers.push(st.add_person(&or, init).expect("person").0);
    }
    let (at, me) = (st.now, brothers[0]);
    for (whom, want) in [(brothers[1], (25, 28)), (stranger, (0, 0))] {
        st.ties = Default::default();
        apply_effects(&mut st, &or, &[Effect::Known { who: me, whom }], None, at).expect("met");
        assert_eq!(
            st.ties.get(me, whom).map(|t| (t.close, t.trust)),
            Some(want)
        );
        assert!(crate::acquaintance::knows(&st, me, whom));
    }
}

/// What the case says was taken: what the sender names of the victim's, else the money and goods of the same batch.
#[test]
fn a_case_names_what_was_taken() {
    use we_core::units::Money;
    let (mut st, or, [thief, victim, ..]) = room();
    let at = st.now;
    let his = thing(&mut st, "bread", ItemKind::Food, 0.5, ItemSize::Small);
    let nobodys = thing(&mut st, "bread", ItemKind::Food, 0.5, ItemSize::Small);
    st.items.get_mut(his).expect("bread").owner = Some(ActorId::Person(victim));
    let steal = |taken| Effect::Offence {
        kind: OffenceKind::Stole,
        actor: thief,
        victim: Some(victim),
        taken,
    };
    let pay = Effect::Money {
        from: Party::Person(victim),
        to: Party::Person(thief),
        amount: Money(1),
    };
    st.people.get_mut(victim).expect("victim").econ.wallet.cash = Money(10);
    let batches = [
        vec![
            steal(vec![Taken::Item(his), Taken::Item(nobodys)]),
            pay.clone(),
        ],
        vec![steal(vec![Taken::Money(Money(5))]), pay],
    ];
    // Two deeds, a minute apart: at one instant they would be one.
    for (n, batch) in (0..).zip(&batches) {
        let when = at.saturating_add(we_core::time::Span::minutes(n));
        apply_effects(&mut st, &or, batch, None, when).expect("a theft");
    }
    crate::law::take_new(&mut st);
    let taken: Vec<Vec<Taken>> = st
        .society
        .cases
        .iter()
        .map(|c| c.raw.taken.clone())
        .collect();
    assert_eq!(
        taken,
        [
            vec![Taken::Item(his), Taken::Money(Money(1))],
            vec![Taken::Money(Money(5))]
        ]
    );
}
