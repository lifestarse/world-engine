use super::*;

/// The state an act leaves on a person or a place is what the next act finds there.
#[test]
pub(in super::super) fn the_state_of_a_person_and_of_a_place_is_read_by_the_next_act() {
    use we_contracts::control::Handle;
    use we_contracts::scales::Role;
    let (mut e, c, who, _, _, _) = bread_and_knife(74);
    let me = ActorId::Person(who);
    let here = e.st.whereabouts.place_of(me).unwrap();
    let other = ActorId::Person(e.st.people.keys().find(|p| *p != who).unwrap());
    let s = e.sessions.get_mut(&c).unwrap();
    let (h_other, h_here) = (s.handle(HKey::Actor(other)), s.handle(HKey::Place(here)));
    let acts = Arc::clone(&e.acts);
    for (class, target, id, left) in [
        (
            "groom",
            EntityRef::Stranger(Handle(h_other)),
            TargetRef::Actor(other),
            "groomed",
        ),
        (
            "cool",
            EntityRef::Place(Handle(h_here)),
            TargetRef::Place(here),
            "cool",
        ),
    ] {
        let act = frame(class, &[(Role::Patient, target)]);
        assert!(
            e.dispatch_free(c, who, &act).done,
            "{class}: gaps {:?}",
            e.st.gaps
        );
        assert_eq!(
            last_from(&e, &id),
            None,
            "{class}: nothing done to it before"
        );
        let roles = [(Role::Patient, RoleFill::Entity(id.clone()))]
            .into_iter()
            .collect();
        let facts = e.process_facts(&acts.catalog, me, &roles, None).unwrap();
        assert_eq!(
            facts.entities[&id].state.as_ref().map(|k| k.as_str()),
            Some(left)
        );
        assert!(
            e.dispatch_free(c, who, &act).done,
            "{class} again: gaps {:?}",
            e.st.gaps
        );
        assert_eq!(last_from(&e, &id).as_deref(), Some(left));
    }
    // The state brings its props: "dry" needs a wet patient, and a person can be one.
    let id = TargetRef::Actor(other);
    let dry = frame(
        "dry",
        &[(Role::Patient, EntityRef::Stranger(Handle(h_other)))],
    );
    assert!(
        !e.dispatch_free(c, who, &dry).done,
        "a groomed person is not wet"
    );
    e.st.entity_states
        .insert(id.clone(), StateKey::new("wet").unwrap());
    assert!(
        e.dispatch_free(c, who, &dry).done,
        "dry: gaps {:?}",
        e.st.gaps
    );
    assert_eq!(e.st.entity_states.get(&id).map(|k| k.as_str()), Some("dry"));
}

/// Putting a wet cloak on moves it to the worn slot: it can still be dried, it stays worn when it
/// is dry, and it can be taken off into the hand. An open state does not hide the state of the
/// item record: a lit torch that was struck can still be put out.
#[test]
pub(in super::super) fn an_open_state_keeps_the_props_of_the_records_own_state() {
    use we_contracts::control::Handle;
    use we_contracts::effect::Effect;
    use we_contracts::items::ItemAt;
    use we_contracts::scales::{ItemKind, ItemState, PersonSlot, Role};
    let (mut e, c, who, _, _, _) = bread_and_knife(75);
    let me = ActorId::Person(who);
    // Empty the hands (bread and knife) for the cloak and the torch.
    let held: Vec<_> = e.st.items.on(me).iter().map(|it| it.id).collect();
    for id in held {
        e.st.items.get_mut(id).unwrap().at = ItemAt::Person {
            slot: PersonSlot::Bag,
            holder: me,
        };
    }
    let hand = ItemAt::Person {
        slot: PersonSlot::Hand,
        holder: me,
    };
    let cloak = put(
        &mut e,
        ItemKind::Clothing,
        "cloak",
        1.5,
        hand.clone(),
        Some(me),
    );
    let torch = put(&mut e, ItemKind::Light, "torch", 0.5, hand, Some(me));
    e.st.items.get_mut(cloak).unwrap().state = ItemState::Wet;
    e.st.items.get_mut(torch).unwrap().state = ItemState::Lit;
    let s = e.sessions.get_mut(&c).unwrap();
    let (h_cloak, h_torch) = (s.handle(HKey::Item(cloak)), s.handle(HKey::Item(torch)));
    let on = |class: &str, h: u32| frame(class, &[(Role::Patient, EntityRef::Thing(Handle(h)))]);
    let cat = FamilyRegistry::standard().unwrap().catalog().unwrap();
    let seen = |e: &mut Engine<we_core::record::MemStore>, item| {
        let f = e.act_facts(who, &cat).entities[&TargetRef::Item(item)].clone();
        let props: Vec<String> = f.props.iter().map(|p| p.as_str().to_string()).collect();
        (f.state.map(|k| k.as_str().to_string()), props)
    };

    assert!(
        e.dispatch_free(c, who, &on("wear", h_cloak)).done,
        "wear: gaps {:?}",
        e.st.gaps
    );
    let slot = |e: &Engine<we_core::record::MemStore>, slot| {
        e.st.items.get(cloak).unwrap().at == ItemAt::Person { slot, holder: me }
    };
    assert!(slot(&e, PersonSlot::Worn), "{:?}", e.st.items.get(cloak));
    let (state, props) = seen(&mut e, cloak);
    assert_eq!(state.as_deref(), Some("wet"));
    assert!(
        props.iter().any(|p| p == "worn") && props.iter().any(|p| p == "wet"),
        "{props:?}"
    );
    assert!(
        e.dispatch_free(c, who, &on("dry", h_cloak)).done,
        "dry: gaps {:?}",
        e.st.gaps
    );
    assert_eq!(
        e.st.items.get(cloak).map(|i| i.state),
        Some(ItemState::Whole)
    );
    let (_, props) = seen(&mut e, cloak);
    assert!(
        props.iter().any(|p| p == "worn") && !props.iter().any(|p| p == "wet"),
        "{props:?}"
    );
    assert!(
        e.dispatch_free(c, who, &on("undress", h_cloak)).done,
        "undress: gaps {:?}",
        e.st.gaps
    );
    assert!(slot(&e, PersonSlot::Hand), "{:?}", e.st.items.get(cloak));
    assert!(!seen(&mut e, cloak).1.iter().any(|p| p == "worn"));

    // Struck: the open state is set directly, a strike rolls dice.
    let struck = Effect::EntityState {
        entity: TargetRef::Item(torch),
        from: None,
        to: StateKey::new("struck").unwrap(),
    };
    let now = e.st.now;
    e.apply_act_contract(&[struck], false, now, "t.contract");
    let (state, props) = seen(&mut e, torch);
    assert_eq!(state.as_deref(), Some("struck"));
    assert!(props.iter().any(|p| p == "burning"), "{props:?}");
    assert!(
        e.dispatch_free(c, who, &on("extinguish", h_torch)).done,
        "extinguish: gaps {:?}",
        e.st.gaps
    );
    assert_eq!(
        e.st.items.get(torch).map(|i| i.state),
        Some(ItemState::Whole)
    );
}

/// Worn is where the thing is, not something said of it: what genesis or anybody put in the worn
/// slot can be taken off, and a worn thing that passes into another's hand is not worn there.
#[test]
pub(in super::super) fn worn_is_the_slot_the_thing_is_in() {
    use we_contracts::control::Handle;
    use we_contracts::effect::Effect;
    use we_contracts::items::ItemAt;
    use we_contracts::scales::{ItemKind, PersonSlot, Role};
    let (mut e, c, who, _, _, _) = bread_and_knife(77);
    let me = ActorId::Person(who);
    let held: Vec<_> = e.st.items.on(me).iter().map(|it| it.id).collect();
    for id in held {
        e.st.items.get_mut(id).unwrap().at = ItemAt::Person {
            slot: PersonSlot::Bag,
            holder: me,
        };
    }
    let cat = FamilyRegistry::standard().unwrap().catalog().unwrap();
    let worn_by = |e: &mut Engine<we_core::record::MemStore>, p: PersonId, item| {
        e.act_facts(p, &cat).entities[&TargetRef::Item(item)]
            .props
            .iter()
            .any(|k| k.as_str() == "worn")
    };
    let on_me = ItemAt::Person {
        slot: PersonSlot::Worn,
        holder: me,
    };
    let cloak = put(&mut e, ItemKind::Clothing, "cloak", 1.5, on_me, Some(me));
    assert!(worn_by(&mut e, who, cloak));
    let other = e.st.people.keys().find(|p| *p != who).unwrap();
    let theirs = ItemAt::Person {
        slot: PersonSlot::Hand,
        holder: ActorId::Person(other),
    };
    let now = e.st.now;
    e.apply_act_contract(
        &[Effect::ItemMoved {
            item: cloak,
            to: theirs,
        }],
        false,
        now,
        "t.contract",
    );
    assert!(!worn_by(&mut e, other, cloak));

    let on_me = ItemAt::Person {
        slot: PersonSlot::Worn,
        holder: me,
    };
    let cloak = put(&mut e, ItemKind::Clothing, "cloak", 1.5, on_me, Some(me));
    let h = e.sessions.get_mut(&c).unwrap().handle(HKey::Item(cloak));
    let undress = frame("undress", &[(Role::Patient, EntityRef::Thing(Handle(h)))]);
    assert!(
        e.dispatch_free(c, who, &undress).done,
        "undress: gaps {:?}",
        e.st.gaps
    );
    assert_eq!(
        e.st.items.get(cloak).unwrap().at,
        ItemAt::Person {
            slot: PersonSlot::Hand,
            holder: me
        }
    );
}

/// Wearing is having the thing on oneself: a cloak within reach, on the ground or on somebody else,
/// is taken first, so dressing in it works and takes its time.
#[test]
pub(in super::super) fn dressing_in_a_cloak_in_reach_takes_it_first() {
    use we_contracts::control::Handle;
    use we_contracts::items::ItemAt;
    use we_contracts::scales::{ItemKind, PersonSlot, PlaceSlot, Role};
    let (mut e, c, who, _, _, _) = bread_and_knife(78);
    let me = ActorId::Person(who);
    let held: Vec<_> = e.st.items.on(me).iter().map(|it| it.id).collect();
    for id in held {
        e.st.items.get_mut(id).unwrap().at = ItemAt::Person {
            slot: PersonSlot::Bag,
            holder: me,
        };
    }
    let other =
        e.st.people
            .keys()
            .find(|p| *p != who)
            .map(ActorId::Person)
            .unwrap();
    let here = e.st.whereabouts.place_of(me).unwrap();
    assert!(crate::engine::put(&mut e.st, other, here));
    for from in [
        ItemAt::Place {
            slot: PlaceSlot::Place,
            holder: here,
            pos: None,
        },
        ItemAt::Person {
            slot: PersonSlot::Hand,
            holder: other,
        },
        ItemAt::Person {
            slot: PersonSlot::Worn,
            holder: other,
        },
    ] {
        let cloak = put(
            &mut e,
            ItemKind::Clothing,
            "cloak",
            1.5,
            from.clone(),
            Some(me),
        );
        let h = e.sessions.get_mut(&c).unwrap().handle(HKey::Item(cloak));
        let dress = frame("dress", &[(Role::Patient, EntityRef::Thing(Handle(h)))]);
        e.st.people.get_mut(who).unwrap().ext.onscreen = None;
        let before = e.st.now;
        assert!(
            e.dispatch_free(c, who, &dress).done,
            "{from:?}: gaps {:?}",
            e.st.gaps
        );
        assert_eq!(
            e.st.items.get(cloak).unwrap().at,
            ItemAt::Person {
                slot: PersonSlot::Worn,
                holder: me
            },
            "{from:?}"
        );
        assert!(
            e.st.people
                .get(who)
                .unwrap()
                .ext
                .onscreen
                .is_some_and(|t| t > before),
            "{from:?}: no time charged"
        );
        assert!(
            !e.st
                .gaps
                .seen()
                .any(|(code, _)| code.as_str() == "world.dispatch.effects"),
            "{from:?}: {:?}",
            e.st.gaps
        );
    }
}

/// A thing is in reach where it is: on somebody at the same place or lying there, and not on one who
/// went away or lying elsewhere. An act on a thing out of reach is refused.
#[test]
pub(in super::super) fn a_thing_is_in_reach_only_at_the_actors_place() {
    use we_contracts::control::Handle;
    use we_contracts::items::ItemAt;
    use we_contracts::scales::{ItemKind, PersonSlot, PlaceSlot, RefuseReason, Role};
    let (mut e, c, who, _, _, _) = bread_and_knife(80);
    let me = ActorId::Person(who);
    let carried: Vec<_> = e.st.items.on(me).iter().map(|it| it.id).collect();
    for id in carried {
        e.st.items.get_mut(id).unwrap().at = ItemAt::Person {
            slot: PersonSlot::Bag,
            holder: me,
        };
    }
    let other =
        e.st.people
            .keys()
            .find(|p| *p != who)
            .map(ActorId::Person)
            .unwrap();
    let here = e.st.whereabouts.place_of(me).unwrap();
    let away = {
        let (g, at) = e.place_of(who).unwrap();
        assert_eq!(at, here);
        let l = g
            .graph
            .links
            .iter()
            .find(|l| l.a == here || l.b == here)
            .unwrap();
        if l.a == here {
            l.b
        } else {
            l.a
        }
    };
    assert_ne!(away, here);
    let theirs = ItemAt::Person {
        slot: PersonSlot::Hand,
        holder: other,
    };
    let lying = |holder| ItemAt::Place {
        slot: PlaceSlot::Place,
        holder,
        pos: None,
    };
    let cloak = put(
        &mut e,
        ItemKind::Clothing,
        "cloak",
        1.5,
        theirs.clone(),
        Some(me),
    );
    let id = TargetRef::Item(cloak);
    let roles = [(Role::Patient, RoleFill::Entity(id.clone()))]
        .into_iter()
        .collect();
    let acts = Arc::clone(&e.acts);
    let h = e.sessions.get_mut(&c).unwrap().handle(HKey::Item(cloak));
    let grasp = frame("grasp", &[(Role::Patient, EntityRef::Thing(Handle(h)))]);
    for (other_at, at, reach) in [
        (here, theirs.clone(), true),
        (away, theirs, false),
        (away, lying(here), true),
        (here, lying(away), false),
    ] {
        assert!(crate::engine::put(&mut e.st, other, other_at));
        e.st.items.get_mut(cloak).unwrap().at = at.clone();
        let facts = e.process_facts(&acts.catalog, me, &roles, None).unwrap();
        assert_eq!(facts.entities[&id].reach, reach, "{at:?}");
        assert_eq!(
            e.dispatch_free(c, who, &grasp).done,
            reach,
            "{at:?}: gaps {:?}",
            e.st.gaps
        );
        let taken = ItemAt::Person {
            slot: PersonSlot::Hand,
            holder: me,
        };
        assert_eq!(
            e.st.items.get(cloak).unwrap().at,
            if reach { taken } else { at }
        );
        let refused =
            e.st.acts
                .log
                .last()
                .unwrap()
                .refusal
                .as_ref()
                .map(|r| r.reason);
        assert_eq!(refused, (!reach).then_some(RefuseReason::ThingNoReach));
    }
}

/// `fetch` goes to the source and takes the thing there (s11 3.2): the step that takes it is judged
/// from the place the step before it led to. An act that does not go there does not reach the thing.
#[test]
pub(in super::super) fn fetch_takes_the_thing_at_the_place_it_goes_to() {
    use we_contracts::control::Handle;
    use we_contracts::items::ItemAt;
    use we_contracts::scales::{ItemKind, PersonSlot, PlaceSlot, RefuseReason, Role};
    let (mut e, c, who, _, _, _) = bread_and_knife(80);
    let me = ActorId::Person(who);
    let carried: Vec<_> = e.st.items.on(me).iter().map(|it| it.id).collect();
    for id in carried {
        e.st.items.get_mut(id).unwrap().at = ItemAt::Person {
            slot: PersonSlot::Bag,
            holder: me,
        };
    }
    let (away, here) = {
        let (g, at) = e.place_of(who).unwrap();
        let l = g
            .graph
            .links
            .iter()
            .find(|l| l.a == at || l.b == at)
            .unwrap();
        (if l.a == at { l.b } else { l.a }, at)
    };
    assert_ne!(away, here);
    let there = ItemAt::Place {
        slot: PlaceSlot::Place,
        holder: away,
        pos: None,
    };
    let loaf = put(&mut e, ItemKind::Food, "bread", 0.5, there.clone(), None);
    let s = e.sessions.get_mut(&c).unwrap();
    let patient = (
        Role::Patient,
        EntityRef::Thing(Handle(s.handle(HKey::Item(loaf)))),
    );
    let from_here = (
        Role::Source,
        EntityRef::Place(Handle(s.handle(HKey::Place(here)))),
    );
    let from_there = (
        Role::Source,
        EntityRef::Place(Handle(s.handle(HKey::Place(away)))),
    );
    for act in [
        frame("grasp", &[patient.clone()]),
        frame("fetch", &[patient.clone(), from_here]),
    ] {
        assert!(!e.dispatch_free(c, who, &act).done, "{act:?}");
        let refused =
            e.st.acts
                .log
                .last()
                .unwrap()
                .refusal
                .as_ref()
                .map(|r| r.reason);
        assert_eq!(refused, Some(RefuseReason::ThingNoReach), "{act:?}");
        assert_eq!(e.st.items.get(loaf).unwrap().at, there);
        assert_eq!(e.st.whereabouts.place_of(me), Some(here));
    }
    // Neither the going nor the taking is rolled.
    let r = e.dispatch_free(c, who, &frame("fetch", &[patient, from_there]));
    assert!(r.done, "{r:?} gaps {:?}", e.st.gaps);
    assert_eq!(
        e.st.whereabouts.place_of(me),
        Some(away),
        "gaps {:?}",
        e.st.gaps
    );
    assert_eq!(
        e.st.items.get(loaf).unwrap().at,
        ItemAt::Person {
            slot: PersonSlot::Hand,
            holder: me
        }
    );
}

/// P2: a load he can lift is carried without a roll, a heavier one is refused with that reason and stays.
#[test]
pub(in super::super) fn a_load_beyond_his_strength_is_refused_and_a_lighter_one_carried() {
    use we_contracts::control::Handle;
    use we_contracts::items::ItemAt;
    use we_contracts::scales::{ItemKind, PlaceSlot, RefuseReason, Role};
    for (class, share, done) in [
        ("bring", 0.9, true),
        ("bring", 1.1, false),
        ("fetch", 0.9, true),
        ("fetch", 1.1, false),
    ] {
        let (mut e, c, who, _, _, _) = bread_and_knife(80);
        empty_hands(&mut e, who);
        let me = ActorId::Person(who);
        let acts = Arc::clone(&e.acts);
        let kg = share * e.act_facts(who, &acts.catalog).body.lift_kg.unwrap();
        let (g, here) = e.place_of(who).unwrap();
        let away = g.neighbours(here)[0].0;
        let (lies, role) = if class == "bring" {
            (here, Role::Destination)
        } else {
            (away, Role::Source)
        };
        let at = ItemAt::Place {
            slot: PlaceSlot::Place,
            holder: lies,
            pos: None,
        };
        let sack = put(&mut e, ItemKind::Food, "bread", kg, at.clone(), None);
        let s = e.sessions.get_mut(&c).unwrap();
        let patient = (
            Role::Patient,
            EntityRef::Thing(Handle(s.handle(HKey::Item(sack)))),
        );
        let place = (role, EntityRef::Place(Handle(s.handle(HKey::Place(away)))));
        let r = e.dispatch_free(c, who, &frame(class, &[patient, place]));
        let why = (!done).then_some(RefuseReason::BodyWeak);
        assert_eq!(
            (r.done, r.refusal),
            (done, why),
            "{class} {kg} kg: {r:?} gaps {:?}",
            e.st.gaps
        );
        assert_eq!(
            e.st.items.get(sack).unwrap().at == at,
            !done,
            "{class} {kg} kg"
        );
        if !done {
            assert_eq!(e.st.whereabouts.place_of(me), Some(here), "{class} {kg} kg");
        }
    }
}

/// An item the gear sync drops leaves the registry without an act; its food state goes at the next
/// day boundary, and the state of food that is still there stays.
#[test]
pub(in super::super) fn food_states_of_things_that_are_gone_end_with_the_day() {
    use we_acts_material::food::new_state;
    let (mut e, _, who, bread, _, _) = bread_and_knife(79);
    let hand = e.st.items.get(bread).unwrap().at.clone();
    let gone = put(
        &mut e,
        we_contracts::scales::ItemKind::Food,
        "meat",
        0.5,
        hand,
        Some(ActorId::Person(who)),
    );
    for (id, food) in [(bread, "bread"), (gone, "meat")] {
        e.acts_ext.food.insert(id, new_state(food, &[], 0.3));
    }
    e.st.items.remove(gone);
    let at = e.st.now;
    e.acts_day(at, 1, 0);
    assert_eq!(e.acts_ext.food.keys().copied().collect::<Vec<_>>(), [bread]);
}

/// What `attach` left can be detached, also when the thing was cut since, and a loose thing cannot
/// (`state:attached` of the prop table).
#[test]
pub(in super::super) fn an_attached_rope_can_be_detached() {
    use we_contracts::control::Handle;
    use we_contracts::effect::Effect;
    use we_contracts::items::ItemAt;
    use we_contracts::scales::{ItemKind, PersonSlot, RefuseReason, Role};
    let (mut e, c, who, _, _, _) = bread_and_knife(76);
    let me = ActorId::Person(who);
    let bag = ItemAt::Person {
        slot: PersonSlot::Bag,
        holder: me,
    };
    let held: Vec<_> = e.st.items.on(me).iter().map(|it| it.id).collect();
    for id in held {
        e.st.items.get_mut(id).unwrap().at = bag.clone();
    }
    let cat = FamilyRegistry::standard().unwrap().catalog().unwrap();
    let ruling = |e: &mut Engine<we_core::record::MemStore>, item| {
        let af = ActFrame {
            cls: ClassId::new("detach").unwrap(),
            lemma: None,
            roles: [(Role::Patient, RoleFill::Entity(TargetRef::Item(item)))]
                .into_iter()
                .collect(),
            unbound: Vec::new(),
            source: we_contracts::scales::FrameSource::Free,
        };
        let facts = e.act_facts(who, &cat);
        we_acts::judge(&cat, &we_acts::decompose(&cat, &af).unwrap(), &facts)
    };
    // The roll may fail, and a bad failure spoils the rope: each try is on a new one.
    for _ in 0..40 {
        let rope = put(&mut e, ItemKind::Rope, "rope", 0.5, bag.clone(), Some(me));
        let h = e.sessions.get_mut(&c).unwrap().handle(HKey::Item(rope));
        let detach = frame("detach", &[(Role::Patient, EntityRef::Thing(Handle(h)))]);
        assert_eq!(
            ruling(&mut e, rope).reason,
            Some(RefuseReason::ThingUnfit),
            "a loose rope"
        );
        assert!(!e.dispatch_free(c, who, &detach).done, "a loose rope");
        let to = |key: &str| Effect::EntityState {
            entity: TargetRef::Item(rope),
            from: None,
            to: StateKey::new(key).unwrap(),
        };
        let now = e.st.now;
        e.apply_act_contract(&[to("attached"), to("cut")], false, now, "t.contract");
        assert!(e.st.attached.contains(&rope), "gaps {:?}", e.st.gaps);
        assert!(
            ruling(&mut e, rope).ok,
            "an attached rope: gaps {:?}",
            e.st.gaps
        );
        if e.dispatch_free(c, who, &detach).done {
            assert!(!e.st.attached.contains(&rope), "gaps {:?}", e.st.gaps);
            assert_eq!(
                e.st.entity_states
                    .get(&TargetRef::Item(rope))
                    .map(|k| k.as_str()),
                Some("cut")
            );
            assert_eq!(
                ruling(&mut e, rope).reason,
                Some(RefuseReason::ThingUnfit),
                "loose again"
            );
            return;
        }
    }
    panic!("no detach succeeded: log {:?}", e.st.acts.log.last());
}

#[test]
pub(in super::super) fn mixing_held_flour_in_a_pot_makes_a_mixture_item_with_mass() {
    // lower() makes an Effect::ItemMade only when the sources have a mass > 0 (s11 3.8):
    // the item records give it.
    use we_contracts::items::ItemAt;
    use we_contracts::scales::{ItemKind, PersonSlot, Role};
    let (mut e, c, who, _, _, _) = bread_and_knife(72);
    let me = ActorId::Person(who);
    // Empty the hands (bread and knife) for the flour and the pot.
    let in_hand: Vec<_> =
        e.st.items
            .on(me)
            .iter()
            .filter(|it| {
                matches!(
                    it.at,
                    ItemAt::Person {
                        slot: PersonSlot::Hand,
                        ..
                    }
                )
            })
            .map(|it| it.id)
            .collect();
    for id in in_hand {
        e.st.items.get_mut(id).unwrap().at = ItemAt::Person {
            slot: PersonSlot::Bag,
            holder: me,
        };
    }
    let hand = ItemAt::Person {
        slot: PersonSlot::Hand,
        holder: me,
    };
    let flour = put(&mut e, ItemKind::Food, "flour", 0.4, hand.clone(), Some(me));
    let pot = put(&mut e, ItemKind::Misc, "pot", 1.2, hand, Some(me));
    let s = e.sessions.get_mut(&c).unwrap();
    let (hf, hp) = (s.handle(HKey::Item(flour)), s.handle(HKey::Item(pot)));
    let mix = frame(
        "mix",
        &[
            (
                Role::Material,
                EntityRef::Thing(we_contracts::control::Handle(hf)),
            ),
            (
                Role::Destination,
                EntityRef::Thing(we_contracts::control::Handle(hp)),
            ),
        ],
    );
    let r = e.dispatch_free(c, who, &mix);
    assert!(r.done, "mix flour in the pot: gaps {:?}", e.st.gaps);
    let made: Vec<f64> =
        e.st.items
            .iter()
            .filter(|it| it.spec.as_str() == "mixture")
            .map(|it| it.mass_kg)
            .collect();
    assert_eq!(made.len(), 1, "one mixture made: gaps {:?}", e.st.gaps);
    assert!(made[0] > 0.0, "mixture mass {made:?}");
}

/// The land store of the world (decoded from `ActsStore.family_state`), None while empty.
pub(in super::super) fn land_of(
    e: &Engine<we_core::record::MemStore>,
) -> Option<we_acts_material::land::LandStore> {
    let id = FamilyId::new(we_acts_material::common::LAND).unwrap();
    e.st.acts
        .family_state
        .get(&id)
        .map(|v| serde_json::from_value(v.get().clone()).unwrap())
}

/// A world whose head person stands on the field of his site with only a spade in hand, his
/// controller, the person and the field.
pub(in super::super) fn on_field(
    seed: u64,
) -> (
    Engine<we_core::record::MemStore>,
    ControllerId,
    PersonId,
    PlaceId,
) {
    use we_contracts::items::ItemAt;
    use we_contracts::scales::{ItemKind, PersonSlot};
    let (mut e, c, who, _, _, _) = bread_and_knife(seed);
    let me = ActorId::Person(who);
    for it in e.st.items.on(me).iter().map(|it| it.id).collect::<Vec<_>>() {
        if let Some(it) = e.st.items.get_mut(it) {
            it.at = ItemAt::Person {
                slot: PersonSlot::Bag,
                holder: me,
            };
        }
    }
    let hand = ItemAt::Person {
        slot: PersonSlot::Hand,
        holder: me,
    };
    put(&mut e, ItemKind::Tool, "spade", 2.0, hand, Some(me));
    let site = e.st.people.get(who).unwrap().core.site;
    let field = e.graphs[&site].keys["field"];
    assert!(crate::engine::put(&mut e.st, me, field));
    (e, c, who, field)
}

/// The world of `on_field` after he plowed the field (a free act staged on the land family), the
/// controller detached. A bad roll is tried again. Returns the engine and the field.
pub(in super::super) fn plowed(seed: u64) -> (Engine<we_core::record::MemStore>, PlaceId) {
    let (mut e, c, who, field) = on_field(seed);
    let done = (0..20).any(|_| e.dispatch_free(c, who, &frame("land.plow", &[])).done);
    assert!(done, "log {:?}, gaps {:?}", e.st.acts.log.last(), e.st.gaps);
    assert!(!held_gap(&e), "{:?}", e.st.gaps);
    e.detach(c).unwrap();
    (e, field)
}

/// DECISIONS 43: a step of field work leaves the tool in the hand, so the next step goes on with it.
#[test]
pub(in super::super) fn a_second_plow_step_goes_on_with_the_spade_in_the_hand() {
    use we_contracts::items::ItemAt;
    use we_contracts::scales::PersonSlot;
    let (mut e, c, who, field) = on_field(81);
    let plot = TargetRef::Place(field);
    let hand = ItemAt::Person {
        slot: PersonSlot::Hand,
        holder: ActorId::Person(who),
    };
    let spade =
        e.st.items
            .iter()
            .find(|it| it.spec.as_str() == "spade" && it.at == hand)
            .unwrap()
            .id;
    let done = (0..20).any(|_| e.dispatch_free(c, who, &frame("land.plow", &[])).done);
    assert!(done, "log {:?}, gaps {:?}", e.st.acts.log.last(), e.st.gaps);
    let first = land_of(&e).unwrap().plots[&plot].tilled;
    assert!(first > 0.0);
    assert_eq!(e.st.items.get(spade).unwrap().at, hand);
    // The work goes on with the roll it began with, so this step cannot fail.
    let degree = e.st.acts.log.last().unwrap().degree;
    assert!(
        e.dispatch_free(c, who, &frame("land.plow", &[])).done,
        "log {:?}, gaps {:?}",
        e.st.acts.log.last(),
        e.st.gaps
    );
    assert_eq!(e.st.acts.log.last().unwrap().degree, degree);
    assert!(land_of(&e).unwrap().plots[&plot].tilled > first);
    assert_eq!(e.st.items.get(spade).unwrap().at, hand);
}
