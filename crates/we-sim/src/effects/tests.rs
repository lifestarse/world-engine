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
    st.add_site(SiteState::new(site, 45.0, 10.0, now));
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
/// leaves the person as hungry and thirsty as he was. A full stomach still had its meal.
#[test]
fn a_need_that_is_spent_is_no_meal_and_no_drink() {
    let or = WorldOracles::bare();
    let (mut st, who, _) = world(&or);
    let at = st.now;
    let (now, then) = (at.minute().0, at.minute().0 - 480);
    for (delta, taken) in [(0, false), (-300, false), (300, true)] {
        for need in [NeedKey::Hunger, NeedKey::Thirst] {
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
        .is_some_and(|p| p.mind.marks.contains(&SkillId::CRAFT))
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
