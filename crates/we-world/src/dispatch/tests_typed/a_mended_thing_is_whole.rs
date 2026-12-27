use super::*;

/// Moods and ties of a typed social outcome reach the mind stores.
#[test]
pub(in super::super) fn social_mood_and_tie_rows_reach_the_mind() {
    use we_acts_social::common::{MoodAxis, SocEffect, TieAxis};
    let mut e = bare(79, 3);
    let people: Vec<PersonId> = e.st.people.keys().take(2).collect();
    let (a, b) = (people[0], people[1]);
    let cls = ClassId::new("talk_society.praise").unwrap();
    let mood = |e: &Engine<MemStore>| format!("{:?}", e.st.people.get(a).unwrap().mind.mood);
    let mood0 = mood(&e);
    e.apply_soc(
        &cls,
        &[SocEffect::Mood {
            who: TargetRef::Actor(ActorId::Person(a)),
            axis: MoodAxis::Pleasure,
            delta: 20,
        }],
        None,
        e.st.now,
    );
    assert_ne!(mood(&e), mood0, "gaps {:?}", e.st.gaps);
    let tie0 = e.st.ties.get(a, b).map(|t| t.close).unwrap_or(0);
    e.apply_soc(
        &cls,
        &[SocEffect::Tie {
            who: TargetRef::Actor(ActorId::Person(a)),
            toward: ActorId::Person(b),
            axis: TieAxis::Close,
            delta: 1,
        }],
        None,
        e.st.now,
    );
    assert!(
        e.st.ties.get(a, b).map(|t| t.close).unwrap_or(0) > tie0,
        "gaps {:?}",
        e.st.gaps
    );
    // REQ-ACTS-2: a thing given up with no new owner loses its owner on the item record.
    let me = ActorId::Person(a);
    let place = e.st.whereabouts.place_of(me).unwrap();
    let floor = we_contracts::items::ItemAt::Place {
        slot: we_contracts::scales::PlaceSlot::Place,
        holder: place,
        pos: None,
    };
    let spec = we_contracts::keys::SpecKey::new("bread").unwrap();
    let id = e.st.items.create(
        &mut e.st.ids,
        we_contracts::scales::ItemKind::Food,
        spec,
        0.5,
        we_contracts::scales::ItemSize::Small,
        floor,
        Some(me),
    );
    e.apply_soc(
        &cls,
        &[SocEffect::Owner {
            item: TargetRef::Item(id),
            to: None,
        }],
        None,
        e.st.now,
    );
    assert_eq!(
        e.st.items.get(id).map(|i| i.owner),
        Some(None),
        "gaps {:?}",
        e.st.gaps
    );
    // spec-mind-perc:F1: a stress mood reaches mood.stress_add (it used to be a gap).
    let now = e.st.now;
    let stress0 =
        e.st.people
            .get(a)
            .unwrap()
            .mind
            .stress_at(now.minute().0, &e.or.mind.mood);
    e.apply_soc(
        &cls,
        &[SocEffect::Mood {
            who: TargetRef::Actor(ActorId::Person(a)),
            axis: MoodAxis::Stress,
            delta: 200,
        }],
        None,
        now,
    );
    assert!(
        !gaps(&e, "world.acts.social")
            .iter()
            .any(|g| g == "talk_society.praise:mood"),
        "{:?}",
        e.st.gaps
    );
    assert!(
        e.st.people
            .get(a)
            .unwrap()
            .mind
            .stress_at(now.minute().0, &e.or.mind.mood)
            > stress0,
        "gaps {:?}",
        e.st.gaps
    );
}

/// A state row the pipeline carries is no gap; one with values (who stole it, when) has no place in
/// a `StateChange` and is reported.
#[test]
pub(in super::super) fn a_social_state_with_values_is_a_gap() {
    use we_acts_social::common::{vals, SocEffect, Val, Vals};
    let mut e = bare(83, 3);
    let who = e.info().head.unwrap();
    let bread = give(&mut e, who, ItemKind::Food, "bread", 0.8, PersonSlot::Hand);
    let cls = ClassId::new("things_exchange.steal").unwrap();
    let row = |vals: Vals| SocEffect::State {
        who: TargetRef::Item(bread),
        key: "stolen".into(),
        on: true,
        vals,
    };
    let now = e.st.now;
    e.apply_soc(&cls, &[row(Vals::new())], None, now);
    assert!(gaps(&e, "world.acts.social").is_empty(), "{:?}", e.st.gaps);
    e.apply_soc(&cls, &[row(vals(vec![("minute", Val::Int(5))]))], None, now);
    assert_eq!(
        gaps(&e, "world.acts.social"),
        ["things_exchange.steal:state"]
    );
}

/// s13 6.3.7: a thing handed over is in the other's hand. It becomes his only by a gift of what was
/// the giver's; a loan, a hand-over and a thing of a third person keep the owner.
#[test]
pub(in super::super) fn only_a_gift_of_an_own_thing_changes_its_owner() {
    use we_contracts::control::{EntityRef, Handle};
    use we_contracts::scales::Role;
    let mut e = bare(82, 3);
    let who = e.info().head.unwrap();
    let c = e.attach(who, ControlMode::External).unwrap();
    let me = ActorId::Person(who);
    let others: Vec<ActorId> =
        e.st.people
            .keys()
            .filter(|p| *p != who)
            .map(ActorId::Person)
            .collect();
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
        f.roles
            .insert(Role::Recipient, EntityRef::Stranger(Handle(h)));
        let r = e.dispatch_free_in(c, who, &f, None);
        assert!(r.done, "{class}: {r:?} gaps {:?}", e.st.gaps);
        let it = e.st.items.get(bread).unwrap();
        assert_eq!(
            it.at,
            ItemAt::Person {
                slot: PersonSlot::Hand,
                holder: to
            },
            "{class}"
        );
        assert_eq!(it.owner, Some(after), "{class}: owner before {owner:?}");
    }
}

/// Moves everything a person carries into his bag, so that his hands are free.
pub(in super::super) fn empty_hands(e: &mut Engine<MemStore>, who: PersonId) {
    let me = ActorId::Person(who);
    let carried: Vec<ItemId> = e.st.items.on(me).iter().map(|it| it.id).collect();
    for id in carried {
        e.st.items.get_mut(id).unwrap().at = ItemAt::Person {
            slot: PersonSlot::Bag,
            holder: me,
        };
    }
}

/// s13 8.3.5: the stake of a game goes into the winner's hand and is his; the stake of a third
/// person, who does not play, changes hands and keeps its owner (DECISIONS.md 27).
#[test]
pub(in super::super) fn the_stake_of_a_game_goes_to_the_winner() {
    use we_contracts::control::{EntityRef, Handle};
    use we_contracts::scales::Role;
    let mut e = bare(86, 3);
    let who = e.info().head.unwrap();
    let c = e.attach(who, ControlMode::External).unwrap();
    let me = ActorId::Person(who);
    let others: Vec<ActorId> =
        e.st.people
            .keys()
            .filter(|p| *p != who)
            .map(ActorId::Person)
            .collect();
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
            e.st.items.get_mut(dice).unwrap().at = ItemAt::Person {
                slot: PersonSlot::Bag,
                holder: me,
            };
            let stake = give(&mut e, who, ItemKind::Misc, "ring", 0.01, PersonSlot::Bag);
            e.st.items.get_mut(stake).unwrap().owner = Some(owner);
            let mut f = frame_on(
                &mut e,
                c,
                "play_art_faith.dice",
                &[
                    (Role::Patient, dice),
                    (Role::Instrument, dice),
                    (Role::Material, stake),
                ],
            );
            let h = e.sessions.get_mut(&c).unwrap().handle(HKey::Actor(to));
            f.roles
                .insert(Role::Recipient, EntityRef::Stranger(Handle(h)));
            let r = e.dispatch_free_in(c, who, &f, None);
            assert!(
                e.st.acts.log.last().is_some_and(|l| l.ok),
                "the game was played: {r:?} log {:?} gaps {:?}",
                e.st.acts.log.last(),
                e.st.gaps
            );
            *(if r.done { &mut won } else { &mut lost }) = true;
            let winner = if r.done { me } else { to };
            let it = e.st.items.get(stake).unwrap();
            assert_eq!(
                it.at,
                ItemAt::Person {
                    slot: PersonSlot::Hand,
                    holder: winner
                },
                "gaps {:?}",
                e.st.gaps
            );
            assert_eq!(
                it.owner,
                Some(if owner == me { winner } else { third }),
                "won {}",
                r.done
            );
        }
        assert!(won && lost, "60 games: won {won}, lost {lost}");
    }
    let left = gaps(&e, "world.acts.social");
    assert!(
        !left
            .iter()
            .any(|g| g.ends_with(":item") || g.ends_with(":owner")),
        "{left:?}"
    );
}

/// s13 6.3.3: a bought thing comes into the buyer's hand and is his; s13 7: an agreement over a thing
/// moves nothing.
#[test]
pub(in super::super) fn buying_brings_the_thing_and_negotiating_does_not() {
    use we_contracts::control::{EntityRef, Handle};
    use we_contracts::scales::{PlaceSlot, Role};
    let mut e = bare(87, 3);
    let who = e.info().head.unwrap();
    let c = e.attach(who, ControlMode::External).unwrap();
    empty_hands(&mut e, who);
    let me = ActorId::Person(who);
    let seller =
        e.st.people
            .keys()
            .find(|p| *p != who)
            .map(ActorId::Person)
            .unwrap();
    let place = e.st.whereabouts.place_of(me).unwrap();
    // On the seller's stall.
    let stall = ItemAt::Place {
        slot: PlaceSlot::Place,
        holder: place,
        pos: None,
    };
    let bread = give(&mut e, who, ItemKind::Food, "bread", 0.8, PersonSlot::Hand);
    let it = e.st.items.get_mut(bread).unwrap();
    (it.at, it.owner) = (stall.clone(), Some(seller));
    let h = e.sessions.get_mut(&c).unwrap().handle(HKey::Actor(seller));
    // The skill roll may fail; a failed act changes nothing.
    let run = |e: &mut Engine<MemStore>, class: &str| {
        let mut f = frame_on(e, c, class, &[(Role::Patient, bread)]);
        f.roles
            .insert(Role::Recipient, EntityRef::Stranger(Handle(h)));
        for _ in 0..40 {
            let r = e.dispatch_free_in(c, who, &f, None);
            let it = e.st.items.get(bread).unwrap();
            let now = (it.at.clone(), it.owner);
            if r.done {
                return now;
            }
            assert_eq!(now, (stall.clone(), Some(seller)), "{class} failed");
        }
        panic!(
            "no {class} succeeded: log {:?} gaps {:?}",
            e.st.acts.log.last(),
            e.st.gaps
        );
    };
    assert_eq!(
        run(&mut e, "talk_society.negotiate"),
        (stall.clone(), Some(seller))
    );
    assert_eq!(
        run(&mut e, "things_exchange.buy"),
        (
            ItemAt::Person {
                slot: PersonSlot::Hand,
                holder: me
            },
            Some(me)
        )
    );
}

/// s13 6.3.1 (`source_here`, `seller_has`): without a person who sells his own thing there is no
/// purchase. It is refused with the reason, and the thing stays where and whose it was.
#[test]
pub(in super::super) fn a_purchase_from_nobody_is_refused() {
    use we_contracts::control::{EntityRef, Handle};
    use we_contracts::scales::{PlaceSlot, RefuseReason, Role};
    let mut e = bare(88, 3);
    let who = e.info().head.unwrap();
    let c = e.attach(who, ControlMode::External).unwrap();
    empty_hands(&mut e, who);
    let me = ActorId::Person(who);
    let others: Vec<ActorId> =
        e.st.people
            .keys()
            .filter(|p| *p != who)
            .map(ActorId::Person)
            .collect();
    let (seller, third) = (others[0], others[1]);
    let place = e.st.whereabouts.place_of(me).unwrap();
    let stall = ItemAt::Place {
        slot: PlaceSlot::Place,
        holder: place,
        pos: None,
    };
    let bread = give(&mut e, who, ItemKind::Food, "bread", 0.8, PersonSlot::Hand);
    let s = e.sessions.get_mut(&c).unwrap();
    let by_seller = (
        Role::Recipient,
        EntityRef::Stranger(Handle(s.handle(HKey::Actor(seller)))),
    );
    let at_shop = (
        Role::Source,
        EntityRef::Place(Handle(s.handle(HKey::Place(place)))),
    );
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
        assert_eq!(
            log.refusal.as_ref().map(|x| (x.reason, x.role)),
            Some((RefuseReason::ThingNone, Some(lacks)))
        );
    }
}

/// s13 6.3.5: who sells a thing of a third person hands it over all the same (society never forbids),
/// and the theft from its owner reaches the law. The sale of an own thing is no offence.
#[test]
pub(in super::super) fn selling_a_thing_of_a_third_person_is_a_theft_from_him() {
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
        e.st.society
            .raw
            .iter()
            .filter(|r| r.kind == OffenceKind::Stole && r.actor == who)
            .map(|r| r.victim)
            .collect()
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
            f.roles
                .insert(Role::Recipient, EntityRef::Stranger(Handle(h)));
            if e.dispatch_free_in(c, who, &f, None).done {
                let it = e.st.items.get(bread).unwrap();
                assert_eq!(
                    (&it.at, it.owner),
                    (
                        &ItemAt::Person {
                            slot: PersonSlot::Hand,
                            holder: buyer
                        },
                        Some(buyer)
                    )
                );
                sold = true;
                break;
            }
        }
        assert!(
            sold,
            "no sale succeeded: log {:?} gaps {:?}",
            e.st.acts.log.last(),
            e.st.gaps
        );
        if owner == me {
            assert_eq!(thefts(&e), vec![]);
        }
    }
    let cases = thefts(&e);
    assert!(
        !cases.is_empty() && cases.iter().all(|v| *v == Some(third)),
        "{cases:?}"
    );
}

/// DECISIONS.md 68: who hands a thing to its owner steals nothing from him, by whatever act he does it. In
/// the hands of anybody else the same thing is a theft from the owner.
#[test]
pub(in super::super) fn handing_a_thing_to_its_owner_is_no_theft() {
    use we_contracts::control::{EntityRef, Handle};
    use we_contracts::effect::OffenceKind;
    use we_contracts::scales::Role;
    for class in [
        "transfer_possession",
        "things_exchange.return",
        "things_exchange.give",
    ] {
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
                let h = e
                    .sessions
                    .get_mut(&c)
                    .unwrap()
                    .handle(HKey::Actor(ActorId::Person(to)));
                f.roles
                    .insert(Role::Recipient, EntityRef::Stranger(Handle(h)));
                let done = e.dispatch_free_in(c, who, &f, None).done;
                let taken = ItemAt::Person {
                    slot: PersonSlot::Hand,
                    holder: ActorId::Person(to),
                };
                assert!(
                    !done || e.st.items.get(bread).unwrap().at == taken,
                    "{class}: {:?}",
                    e.st.gaps
                );
                done
            });
            assert!(
                done,
                "{class}: log {:?} gaps {:?}",
                e.st.acts.log.last(),
                e.st.gaps
            );
            let robbed: Vec<Option<PersonId>> =
                e.st.society
                    .raw
                    .iter()
                    .filter(|r| r.kind == OffenceKind::Stole && r.actor == who)
                    .map(|r| r.victim)
                    .collect();
            assert!(
                robbed.iter().all(|v| *v == want) && robbed.is_empty() == want.is_none(),
                "{class} to {to:?}: {robbed:?}"
            );
        }
    }
}

/// A broken rope mended by the craft engine is whole. The core steps of the act say "attached" and
/// "made of the rope" first; its thing is made by the residue, so the rope is not used up and its
/// new state must stand, for an act done at once and for the late contract of a long one.
#[test]
pub(in super::super) fn a_mended_thing_is_whole() {
    use we_contracts::effect::{Effect, ThingSpec};
    use we_contracts::keys::StateKey;
    use we_contracts::scales::Role;
    let mut e = bare(84, 3);
    let who = e.info().head.unwrap();
    let me = ActorId::Person(who);
    let c = e.attach(who, ControlMode::External).unwrap();
    let bag = ItemAt::Person {
        slot: PersonSlot::Bag,
        holder: me,
    };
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
        let f = frame_on(
            &mut e,
            c,
            "craft.repair",
            &[(Role::Patient, rope), (Role::Instrument, knife)],
        );
        let r = e.dispatch_free_in(c, who, &f, None);
        assert!(gaps(&e, "world.acts.typed").is_empty(), "{:?}", e.st.gaps);
        if r.done {
            break rope;
        }
        // The grasp may have left the knife in the hand, and the work needs both.
        e.st.items.get_mut(knife).unwrap().at = bag.clone();
        tries += 1;
        assert!(
            tries < 40,
            "no repair succeeded: log {:?}",
            e.st.acts.log.last()
        );
    };
    let whole = |e: &Engine<MemStore>, rope: ItemId| {
        assert_eq!(
            e.st.items.get(rope).map(|it| it.state),
            Some(ItemState::Whole),
            "gaps {:?}",
            e.st.gaps
        );
        assert_eq!(e.st.entity_states.get(&TargetRef::Item(rope)), None);
        assert!(
            !e.st.attached.contains(&rope),
            "what mended it is part of it"
        );
    };
    whole(&e, rope);

    let rope = broken(&mut e);
    let at = e.st.whereabouts.place_of(me).unwrap();
    let spec = ThingSpec {
        spec: SpecKey::new("thing").unwrap(),
        kind: ItemKind::Misc,
        mass_kg: 0.5,
        from: vec![rope],
        state: ItemState::Whole,
    };
    let contract = [
        Effect::EntityState {
            entity: TargetRef::Item(rope),
            from: None,
            to: StateKey::new("attached").unwrap(),
        },
        Effect::ItemState {
            item: rope,
            from: None,
            to: ItemState::Whole,
        },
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
pub(in super::super) fn indoor_air_is_the_dwelling_air() {
    let mut e = bare(80, 3);
    let who = e.info().head.unwrap();
    e.act_air(who, false).expect("bare weather outside");
    let inside = e
        .act_air(who, true)
        .expect("the dwelling air of the bare weather");
    let site = e.st.people.get(who).unwrap().core.site;
    let room = we_sim::sky::sheltered_env(&e.st, &e.or, site, e.st.now).unwrap();
    assert_eq!(Some(inside.0), room.air_c);
    assert_eq!(Some(inside.1 / 100.0), room.rh.map(|h| h.clamp(0.0, 1.0)));
    e.or.weather = None;
    assert!(e.act_air(who, true).is_err());
}
