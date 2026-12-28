//! Tests of moods, ties, gifts, stakes, sales and thefts of social acts, and of a mended thing and the indoor air.

use super::*;

/// Moods and ties of a typed social outcome reach the mind stores.
#[test]
pub(super) fn social_mood_and_tie_rows_reach_the_mind() {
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
pub(super) fn a_social_state_with_values_is_a_gap() {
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
/// the giver's; a loan and a hand-over keep the owner, and what is a third person's nobody can make a gift of.
#[test]
pub(super) fn only_a_gift_of_an_own_thing_changes_its_owner() {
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
    let here = e.st.whereabouts.place_of(me).unwrap();
    assert!(crate::engine::put(&mut e.st, to, here));
    for (class, owner, after) in [
        ("things_exchange.gift", me, to),
        ("things_exchange.gift", third, third),
        ("things_exchange.lend", me, me),
        ("things_exchange.give", me, me),
        ("things_exchange.give", third, third),
    ] {
        empty_hands(&mut e, who);
        empty_hands(&mut e, to.person().unwrap());
        let bread = give(&mut e, who, ItemKind::Food, "bread", 0.8, PersonSlot::Hand);
        e.st.items.get_mut(bread).unwrap().owner = Some(owner);
        let mut f = frame_on(&mut e, c, class, &[(Role::Patient, bread)]);
        let h = e.sessions.get_mut(&c).unwrap().handle(HKey::Actor(to));
        f.roles
            .insert(Role::Recipient, EntityRef::Stranger(Handle(h)));
        f.due_days = (class == "things_exchange.lend").then_some(3);
        let r = e.dispatch_free_in(c, who, &f, None, None);
        let refused = class == "things_exchange.gift" && owner != me;
        let why = refused.then_some(we_contracts::scales::RefuseReason::ThingUnfit);
        assert_eq!(
            (r.done, r.refusal),
            (!refused, why),
            "{class}, owner {owner:?}: {r:?} gaps {:?}",
            e.st.gaps
        );
        let it = e.st.items.get(bread).unwrap();
        assert_eq!(
            it.at,
            ItemAt::Person {
                slot: PersonSlot::Hand,
                holder: if refused { me } else { to }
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
pub(super) fn the_stake_of_a_game_goes_to_the_winner() {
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
            empty_hands(&mut e, to.person().unwrap());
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
            let r = e.dispatch_free_in(c, who, &f, None, None);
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

/// s13 6.3.3: a bought thing comes into the buyer's hand and is his, and its price goes to the seller; s13 7:
/// an agreement over a thing moves nothing.
#[test]
pub(super) fn buying_brings_the_thing_and_negotiating_does_not() {
    use we_contracts::control::{EntityRef, Handle};
    use we_contracts::scales::Role;
    use we_core::scale::SkillId;
    let mut e = bare(87, 3);
    let who = e.info().head.unwrap();
    let c = e.attach(who, ControlMode::External).unwrap();
    empty_hands(&mut e, who);
    let me = ActorId::Person(who);
    let other = e.st.people.keys().find(|p| *p != who).unwrap();
    let seller = ActorId::Person(other);
    let place = e.st.whereabouts.place_of(me).unwrap();
    assert!(crate::engine::put(&mut e.st, seller, place));
    empty_hands(&mut e, other);
    set_cash(&mut e, who, 1000);
    set_cash(&mut e, other, 0);
    e.st.people
        .get_mut(who)
        .unwrap()
        .mind
        .learned
        .insert(SkillId::PERSUASION, 90);
    // Soap has a price in every settlement.
    let soap = give(&mut e, other, ItemKind::Misc, "soap", 0.1, PersonSlot::Hand);
    let offered = e.st.items.get(soap).unwrap().at.clone();
    let h = e.sessions.get_mut(&c).unwrap().handle(HKey::Actor(seller));
    // The skill roll may fail; a failed act changes nothing.
    let run = |e: &mut Engine<MemStore>, class: &str| {
        let mut f = frame_on(e, c, class, &[(Role::Patient, soap)]);
        f.roles
            .insert(Role::Recipient, EntityRef::Stranger(Handle(h)));
        if class == "talk_society.negotiate" {
            (f.topic, f.due_days) = (Some("things_exchange.gift".into()), Some(2));
        }
        for _ in 0..40 {
            let r = e.dispatch_free_in(c, who, &f, None, None);
            let it = e.st.items.get(soap).unwrap();
            let now = (it.at.clone(), it.owner);
            if r.done {
                return now;
            }
            assert_eq!(now, (offered.clone(), Some(seller)), "{class} failed");
        }
        panic!(
            "no {class} succeeded: log {:?} gaps {:?}",
            e.st.acts.log.last(),
            e.st.gaps
        );
    };
    assert_eq!(
        run(&mut e, "talk_society.negotiate"),
        (offered.clone(), Some(seller))
    );
    assert_eq!(
        (cash(&e, who), cash(&e, other)),
        (1000, 0),
        "nothing is paid yet"
    );
    let price = price_of(&e, who, "soap");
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
    assert_eq!((cash(&e, who), cash(&e, other)), (1000 - price, price));
}

/// s13 6.3.1 (`source_here`, `seller_has`): without a person who sells his own thing there is no
/// purchase. It is refused with the reason, and the thing stays where and whose it was.
#[test]
pub(super) fn a_purchase_from_nobody_is_refused() {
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
    assert!(crate::engine::put(&mut e.st, seller, place));
    set_cash(&mut e, who, 1000);
    let soap = give(&mut e, who, ItemKind::Misc, "soap", 0.1, PersonSlot::Hand);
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
        // The seller has not got what he should sell.
        (third, Some(by_seller), Role::Patient),
        // Nobody sells it: no seller is named, or only the place.
        (seller, None, Role::Recipient),
        (seller, Some(at_shop), Role::Recipient),
    ] {
        let it = e.st.items.get_mut(soap).unwrap();
        (it.at, it.owner) = (stall.clone(), Some(owner));
        let mut f = frame_on(&mut e, c, "things_exchange.buy", &[(Role::Patient, soap)]);
        f.roles.extend(from);
        let r = e.dispatch_free_in(c, who, &f, None, None);
        assert_eq!(
            (r.done, r.refusal),
            (false, Some(RefuseReason::ThingNone)),
            "{lacks:?}: {r:?}"
        );
        let it = e.st.items.get(soap).unwrap();
        assert_eq!((&it.at, it.owner), (&stall, Some(owner)), "{lacks:?}");
        assert_eq!(cash(&e, who), 1000, "{lacks:?}");
    }
}

/// s13 6.3.5: who sells a thing of a third person hands it over all the same (society never forbids),
/// and the theft from its owner reaches the law. The sale of an own thing is no offence.
#[test]
pub(super) fn selling_a_thing_of_a_third_person_is_a_theft_from_him() {
    use we_contracts::control::{EntityRef, Handle};
    use we_contracts::effect::OffenceKind;
    use we_contracts::scales::Role;
    let mut e = bare(89, 3);
    let who = e.info().head.unwrap();
    let c = e.attach(who, ControlMode::External).unwrap();
    let me = ActorId::Person(who);
    let others: Vec<PersonId> = e.st.people.keys().filter(|p| *p != who).collect();
    let (buyer, third) = (ActorId::Person(others[0]), others[1]);
    let here = e.st.whereabouts.place_of(me).unwrap();
    assert!(crate::engine::put(&mut e.st, buyer, here));
    set_cash(&mut e, others[0], 1000);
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
            empty_hands(&mut e, others[0]);
            let soap = give(&mut e, who, ItemKind::Misc, "soap", 0.1, PersonSlot::Hand);
            e.st.items.get_mut(soap).unwrap().owner = Some(owner);
            let mut f = frame_on(&mut e, c, "things_exchange.sell", &[(Role::Patient, soap)]);
            let h = e.sessions.get_mut(&c).unwrap().handle(HKey::Actor(buyer));
            f.roles
                .insert(Role::Recipient, EntityRef::Stranger(Handle(h)));
            if e.dispatch_free_in(c, who, &f, None, None).done {
                let it = e.st.items.get(soap).unwrap();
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
/// the hands of anybody else the same thing is a theft from the owner, also when it is "given back" to the wrong one.
#[test]
pub(super) fn handing_a_thing_to_its_owner_is_no_theft() {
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
                empty_hands(&mut e, to);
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
                let done = e.dispatch_free_in(c, who, &f, None, None).done;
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
pub(super) fn a_mended_thing_is_whole() {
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
        let r = e.dispatch_free_in(c, who, &f, None, None);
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
pub(super) fn indoor_air_is_the_dwelling_air() {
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

/// The coins in the purse of a person.
fn cash(e: &Engine<MemStore>, who: PersonId) -> i64 {
    e.st.people.get(who).unwrap().econ.wallet.cash.0
}

fn set_cash(e: &mut Engine<MemStore>, who: PersonId, coins: i64) {
    e.st.people.get_mut(who).unwrap().econ.wallet.cash.0 = coins;
}

/// What a unit of a household good costs where a person lives.
fn price_of(e: &Engine<MemStore>, who: PersonId, good: &str) -> i64 {
    let site = e.st.people.get(who).unwrap().core.site;
    i64::from(
        e.price_here(site, &we_mind::person::money::good(good))
            .expect("a known price"),
    )
}

/// A controlled person and another whom the engine moves, at one place and with free hands.
fn two_here(seed: u64) -> (Engine<MemStore>, ControllerId, PersonId, PersonId) {
    let mut e = bare(seed, 3);
    let who = e.info().head.unwrap();
    let c = e.attach(who, ControlMode::External).unwrap();
    let other = e.st.people.keys().find(|p| *p != who).unwrap();
    let here = e.st.whereabouts.place_of(ActorId::Person(who)).unwrap();
    assert!(crate::engine::put(&mut e.st, ActorId::Person(other), here));
    for p in [who, other] {
        empty_hands(&mut e, p);
    }
    (e, c, who, other)
}

/// An act of the controller towards a person, of a number of a good or of coins.
fn towards(
    e: &mut Engine<MemStore>,
    c: ControllerId,
    class: &str,
    to: PersonId,
    amount: Option<(u32, Option<&str>)>,
) -> Frame {
    use we_contracts::control::{AmountUnit, EntityRef, Handle, Quantity};
    let mut f = frame(class);
    let h = e
        .sessions
        .get_mut(&c)
        .unwrap()
        .handle(HKey::Actor(ActorId::Person(to)));
    f.roles.insert(
        we_contracts::scales::Role::Recipient,
        EntityRef::Stranger(Handle(h)),
    );
    f.amount = amount.map(|(n, good)| Quantity {
        n,
        unit: AmountUnit::Count,
        good: good.map(we_mind::person::money::good),
    });
    f
}

/// Soap in the stock of a person.
fn soap_of(e: &Engine<MemStore>, who: PersonId) -> u32 {
    e.st.people
        .get(who)
        .unwrap()
        .econ
        .stock
        .count(&we_mind::person::money::good("soap"))
}

fn set_soap(e: &mut Engine<MemStore>, who: PersonId, n: u32) {
    let stock = &mut e.st.people.get_mut(who).unwrap().econ.stock.0;
    stock.remove(&we_mind::person::money::good("soap"));
    if n > 0 {
        stock.insert(we_mind::person::money::good("soap"), n);
    }
}

/// Money and goods change hands together, at the price of the place; with one coin too few neither does.
#[test]
pub(super) fn buying_soap_pays() {
    use we_contracts::scales::RefuseReason;
    let (mut e, c, who, seller) = two_here(110);
    let price = price_of(&e, who, "soap");
    set_soap(&mut e, who, 0);
    set_soap(&mut e, seller, 2);
    set_cash(&mut e, seller, 0);
    let buy = towards(
        &mut e,
        c,
        "things_exchange.buy",
        seller,
        Some((2, Some("soap"))),
    );

    set_cash(&mut e, who, 2 * price - 1);
    let r = e.dispatch_free_in(c, who, &buy, None, None);
    assert_eq!(
        (r.done, r.refusal),
        (false, Some(RefuseReason::CostMoney)),
        "{r:?}"
    );
    assert_eq!((cash(&e, who), soap_of(&e, who)), (2 * price - 1, 0));
    assert_eq!((cash(&e, seller), soap_of(&e, seller)), (0, 2));

    set_cash(&mut e, who, 100);
    let r = e.dispatch_free_in(c, who, &buy, None, None);
    assert!(r.done, "{r:?} gaps {:?}", e.st.gaps);
    assert_eq!((cash(&e, who), soap_of(&e, who)), (100 - 2 * price, 2));
    assert_eq!((cash(&e, seller), soap_of(&e, seller)), (2 * price, 0));
    assert!(e.st.society.raw.is_empty(), "a sale is no offence");
}

/// Money lent is owed until the term the lender named.
#[test]
pub(super) fn lending_makes_a_debt() {
    use we_mind::person::obligations::Owed;
    let (mut e, c, who, other) = two_here(111);
    set_cash(&mut e, who, 100);
    set_cash(&mut e, other, 0);
    let before = e.st.obligations.open_of(other).len();
    let mut lend = towards(&mut e, c, "things_exchange.lend", other, Some((30, None)));
    lend.due_days = Some(3);
    let r = e.dispatch_free_in(c, who, &lend, None, None);
    assert!(r.done, "{r:?} gaps {:?}", e.st.gaps);
    assert_eq!((cash(&e, who), cash(&e, other)), (70, 30));
    let open = e.st.obligations.open_of(other);
    assert_eq!(open.len(), before + 1);
    let debt = open
        .iter()
        .find(|o| o.debtor == other && o.creditor == who)
        .expect("he owes it");
    let due = e.st.now.minute().0 + 3 * i64::from(e.st.clock_of(who).day_minutes());
    assert_eq!((&debt.what, debt.owed(), debt.due), (&Owed::Cash, 30, due));
}

/// A payment lowers the debt by what was paid, and the last one ends it.
#[test]
pub(super) fn paying_half_leaves_half() {
    use we_mind::person::obligations::{NewObligation, ObligationKind, Owed};
    let (mut e, c, who, other) = two_here(112);
    set_cash(&mut e, who, 100);
    set_cash(&mut e, other, 0);
    let made = e.st.now.minute().0;
    let debt = NewObligation {
        kind: ObligationKind::Debt,
        debtor: who,
        creditor: other,
        what: Owed::Cash,
        amount: 30,
        due: made + 10_000,
        made,
        witnesses: vec![],
        terms: vec![],
    };
    e.st.obligations.add(debt).unwrap();
    let owed = |e: &Engine<MemStore>| -> u32 {
        e.st.obligations
            .open_of(who)
            .iter()
            .filter(|o| o.debtor == who && o.creditor == other)
            .map(|o| o.owed())
            .sum()
    };
    for (n, left) in [(10, 20), (20, 0)] {
        let pay = towards(&mut e, c, "things_exchange.pay", other, Some((n, None)));
        let r = e.dispatch_free_in(c, who, &pay, None, None);
        assert!(r.done, "{r:?} gaps {:?}", e.st.gaps);
        assert_eq!(owed(&e), left);
        assert_eq!(
            cash(&e, who) + cash(&e, other),
            100,
            "no coin is made or lost"
        );
    }
    assert_eq!(cash(&e, other), 30);
}

/// A promise names a deed and a term; the deed done to that person keeps it.
#[test]
pub(super) fn a_promise_is_kept_by_its_deed() {
    use we_contracts::scales::{RefuseReason, Role};
    use we_mind::person::obligations::Owed;
    let (mut e, c, who, other) = two_here(113);
    let owed = |e: &Engine<MemStore>| -> Vec<(Owed, i64)> {
        e.st.obligations
            .open_of(who)
            .iter()
            .filter(|o| o.debtor == who && o.creditor == other)
            .map(|o| (o.what.clone(), o.due))
            .collect()
    };
    let before = owed(&e);
    let mut promise = towards(&mut e, c, "talk_society.promise", other, None);
    promise.topic = Some("things_exchange.gift".into());
    let r = e.dispatch_free_in(c, who, &promise, None, None);
    assert_eq!(
        (r.done, r.refusal),
        (false, Some(RefuseReason::Unclear)),
        "no term: {r:?}"
    );
    assert_eq!(owed(&e), before);

    promise.due_days = Some(2);
    let r = e.dispatch_free_in(c, who, &promise, None, None);
    assert!(r.done, "{r:?} gaps {:?}", e.st.gaps);
    let due = e.st.now.minute().0 + 2 * i64::from(e.st.clock_of(who).day_minutes());
    let mut want = before.clone();
    want.push((Owed::Deed("things_exchange.gift".into()), due));
    assert_eq!(owed(&e), want);

    let ring = give(&mut e, who, ItemKind::Misc, "ring", 0.01, PersonSlot::Hand);
    let mut gift = frame_on(&mut e, c, "things_exchange.gift", &[(Role::Patient, ring)]);
    gift.roles
        .extend(towards(&mut e, c, "things_exchange.gift", other, None).roles);
    let r = e.dispatch_free_in(c, who, &gift, None, None);
    assert!(r.done, "{r:?} gaps {:?}", e.st.gaps);
    assert_eq!(owed(&e), before, "the word is kept");
}

/// An act whose result nothing in the world holds says so and does nothing: it is never "done".
#[test]
pub(super) fn unmodelled_acts_say_so() {
    use we_contracts::scales::RefuseReason;
    let (mut e, c, who, _) = two_here(114);
    let acts = Arc::clone(&e.acts);
    for class in super::super::social_way::NO_OUTCOME {
        assert!(
            acts.catalog.classes().any(|k| k.id.as_str() == *class),
            "{class} is no class of the catalogue"
        );
        let logged = e.st.acts.log.len();
        let r = e.dispatch_free_in(c, who, &frame(class), None, None);
        assert!(!r.done && !r.going && r.refusal.is_some(), "{class}: {r:?}");
        // The body, the ground or the thing may refuse a motion before that.
        if !class.starts_with("motion.") {
            assert_eq!(r.refusal, Some(RefuseReason::NoOutcome), "{class}");
        }
        assert_eq!(e.st.acts.log.len(), logged, "{class}: nothing was tried");
    }
}

/// A locked chest opens for nobody without its key, by whatever act he tries it.
#[test]
pub(super) fn a_locked_chest_stays_shut() {
    use we_contracts::scales::{PlaceSlot, RefuseReason, Role};
    let (mut e, c, who, other) = two_here(115);
    let c2 = e.attach(other, ControlMode::External).unwrap();
    let here = e.st.whereabouts.place_of(ActorId::Person(who)).unwrap();
    let chest = give(
        &mut e,
        who,
        ItemKind::Container,
        "chest",
        8.0,
        PersonSlot::Bag,
    );
    e.st.items.get_mut(chest).unwrap().at = ItemAt::Place {
        slot: PlaceSlot::Place,
        holder: here,
        pos: None,
    };
    give(
        &mut e,
        who,
        ItemKind::Misc,
        &format!("key:{chest}"),
        0.02,
        PersonSlot::Hand,
    );
    let act = |e: &mut Engine<MemStore>, c: ControllerId, p: PersonId, class: &str| {
        let f = frame_on(e, c, class, &[(Role::Patient, chest)]);
        e.dispatch_free_in(c, p, &f, None, None)
    };
    let r = act(&mut e, c, who, "things_exchange.lock");
    assert!(r.done, "{r:?} gaps {:?}", e.st.gaps);
    assert!(e.st.locked.contains(&chest));

    let r = act(&mut e, c2, other, "things_exchange.unlock");
    assert_eq!(
        (r.done, r.refusal),
        (false, Some(RefuseReason::ThingNoTool)),
        "{r:?}"
    );
    for class in ["things_exchange.open", "open"] {
        let r = act(&mut e, c2, other, class);
        assert!(!r.done && r.refusal.is_some(), "{class}: {r:?}");
        assert!(e.st.locked.contains(&chest), "{class}");
    }

    for class in ["things_exchange.unlock", "things_exchange.open"] {
        let r = act(&mut e, c, who, class);
        assert!(r.done, "{class}: {r:?} gaps {:?}", e.st.gaps);
    }
    assert!(!e.st.locked.contains(&chest));
    assert_eq!(
        e.st.entity_states
            .get(&TargetRef::Item(chest))
            .map(|k| k.as_str()),
        Some("open")
    );
}

/// Teaching marks the skill of the pupil, not of the teacher; who knows no more than the pupil teaches nothing,
/// and a lesson in nothing is none.
#[test]
pub(super) fn teaching_reaches_the_pupil() {
    use we_core::scale::SkillId;
    let (mut e, c, who, pupil) = two_here(116);
    let marked = |e: &Engine<MemStore>, p: PersonId| {
        e.st.people
            .get(p)
            .unwrap()
            .mind
            .marks
            .contains(&SkillId::CRAFT)
    };
    for p in [who, pupil] {
        e.st.people.get_mut(p).unwrap().mind.marks.clear();
    }
    let mut teach = towards(&mut e, c, "knowledge.teach", pupil, None);
    assert!(
        !e.dispatch_free_in(c, who, &teach, None, None).done,
        "a lesson in what?"
    );
    teach.topic = Some("craft".into());
    for (level, taught) in [(0, false), (90, true)] {
        e.st.people
            .get_mut(who)
            .unwrap()
            .mind
            .learned
            .insert(SkillId::CRAFT, level);
        e.st.people
            .get_mut(pupil)
            .unwrap()
            .mind
            .learned
            .insert(SkillId::CRAFT, 0);
        // The lesson has a roll.
        let done = (0..40).any(|_| {
            e.dispatch_free_in(c, who, &teach, None, None);
            marked(&e, pupil)
        });
        assert_eq!(
            done,
            taught,
            "teacher at {level}: log {:?} gaps {:?}",
            e.st.acts.log.last(),
            e.st.gaps
        );
    }
    assert!(!marked(&e, who), "the teacher learned nothing of it");
}

/// Who is driven by another controller is asked: nothing moves until he accepts, and then only if both still can.
#[test]
pub(super) fn a_driven_seller_answers_himself() {
    for spent in [false, true] {
        let (mut e, c, who, seller) = two_here(117);
        let c2 = e.attach(seller, ControlMode::External).unwrap();
        let price = price_of(&e, who, "soap");
        set_soap(&mut e, who, 0);
        set_soap(&mut e, seller, 2);
        set_cash(&mut e, who, 100);
        set_cash(&mut e, seller, 0);
        let buy = towards(
            &mut e,
            c,
            "things_exchange.buy",
            seller,
            Some((2, Some("soap"))),
        );
        e.dispatch_free_in(c, who, &buy, None, None);
        assert_eq!(
            (cash(&e, who), soap_of(&e, seller)),
            (100, 2),
            "only asked: {:?}",
            e.st.gaps
        );
        assert_eq!(e.offers_to(ActorId::Person(seller)).len(), 1);
        if spent {
            set_cash(&mut e, who, 0);
        }
        let r = e.dispatch_free_in(c2, seller, &frame("talk_society.accept"), None, None);
        assert_eq!(r.done, !spent, "{r:?} gaps {:?}", e.st.gaps);
        let (coins, sold) = if spent { (0, 0) } else { (2 * price, 2) };
        assert_eq!(
            (cash(&e, seller), soap_of(&e, who), soap_of(&e, seller)),
            (coins, sold, 2 - sold)
        );
        assert!(
            e.offers_to(ActorId::Person(seller)).is_empty(),
            "it is answered"
        );
    }
}
