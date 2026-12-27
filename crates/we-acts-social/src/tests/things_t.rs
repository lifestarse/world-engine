use super::*;
use crate::things::*;
use we_contracts::scales::{DoorState, ItemKind, ItemSize};
use we_core::id::PlaceId;

const HERO: u64 = 1;
const OLGA: u64 = 2;
fn here() -> PlaceId {
    PlaceId(5)
}
fn base() -> XFacts {
    let mut x = XFacts::new(p(HERO));
    x.timing = timing(&Hands(1.0), p(HERO));
    x.place = Some(here());
    x.present = vec![p(HERO), p(OLGA)];
    x
}
fn knife() -> XItem {
    XItem::new(
        "knife",
        ItemKind::Tool,
        Slot::Place,
        Ent::Place(here()),
        0.2,
    )
    .tag("blade")
}
fn phys(d: Degree) -> FixedPhysics {
    FixedPhysics::degree(d)
}

#[test]
fn take_ownerless_knife() {
    let x = base().with(ItemId(1), knife());
    let r = run(
        &XFrame::new(XCls::Take, p(HERO)).p(XEnt::Item(ItemId(1))),
        &x,
        &phys(Degree::Success),
        &rc(FAMILY, "take"),
    );
    assert!(r.ok, "{r:?}");
    assert!(r.seconds > 0.0);
    assert!(r
        .effects
        .iter()
        .any(|e| matches!(e, SocEffect::Item { to: Ent::Actor(a), .. } if *a == p(HERO))));
    assert!(r
        .effects
        .iter()
        .any(|e| matches!(e, SocEffect::Owner { to: Some(a), .. } if *a == p(HERO))));
}

#[test]
fn unseen_and_far() {
    let mut x = base();
    x.items.insert(
        ItemId(1),
        XItem::new(
            "knife",
            ItemKind::Tool,
            Slot::Place,
            Ent::Place(PlaceId(99)),
            0.2,
        ),
    );
    let v = judge(
        &XFrame::new(XCls::Take, p(HERO)).p(XEnt::Item(ItemId(1))),
        &x,
    );
    assert_eq!(v.refusal.as_ref().map(|r| r.reason), Some(XReason::Unseen));
    assert!(!v.refusal.unwrap().attempt);
    x.visible.insert(ItemId(1));
    let v = judge(
        &XFrame::new(XCls::Take, p(HERO)).p(XEnt::Item(ItemId(1))),
        &x,
    );
    assert_eq!(v.refusal.map(|r| r.reason), Some(XReason::OutOfReach));
}

fn chest() -> XItem {
    XItem::new(
        "chest",
        ItemKind::Container,
        Slot::Place,
        Ent::Place(here()),
        20.0,
    )
    .sized(ItemSize::Large)
    .as_container()
}

#[test]
fn put_in_chest_and_locked_chest() {
    let mut held = knife();
    held.slot = Slot::Hand;
    held.holder = Ent::Actor(p(HERO));
    let mut x = base().with(ItemId(1), held).with(ItemId(2), chest());
    x.store.open.insert(ItemId(2), true);
    let f = XFrame::new(XCls::PutIn, p(HERO))
        .p(XEnt::Item(ItemId(1)))
        .dest(XEnt::Item(ItemId(2)));
    let r = run(&f, &x, &phys(Degree::Success), &rc(FAMILY, "put_in"));
    assert!(r.ok, "{r:?}");
    assert!(r
        .effects
        .iter()
        .any(|e| matches!(e, SocEffect::Item { to: Ent::Item(c), .. } if *c == ItemId(2))));
    x.store.open.insert(ItemId(2), false);
    x.store.locked.insert(ItemId(2), true);
    let v = judge(
        &XFrame::new(XCls::Open, p(HERO)).p(XEnt::Item(ItemId(2))),
        &x,
    );
    assert_eq!(v.refusal.map(|r| r.reason), Some(XReason::Locked));
}

#[test]
fn unlock_without_key_needs_pick() {
    let mut x = base().with(ItemId(2), chest());
    x.store.locked.insert(ItemId(2), true);
    let v = judge(
        &XFrame::new(XCls::Unlock, p(HERO)).p(XEnt::Item(ItemId(2))),
        &x,
    );
    assert_eq!(v.refusal.map(|r| r.reason), Some(XReason::NoKey));
    let mut pick = XItem::new(
        "wire",
        ItemKind::Tool,
        Slot::Hand,
        Ent::Actor(p(HERO)),
        0.01,
    );
    pick.slot = Slot::Hand;
    let x = x.with(ItemId(3), pick);
    let mut f = XFrame::new(XCls::Unlock, p(HERO)).p(XEnt::Item(ItemId(2)));
    f.instrument = Some(XEnt::Item(ItemId(3)));
    let v = judge(&f, &x);
    assert!(v.ok());
    assert_eq!(v.manner, Some(XManner::Pick));
    assert_eq!(f.manner, None, "the frame is never mutated");
    assert_eq!(
        v.check.as_ref().map(|c| c.spec.skill),
        Some(SkillId::LOCKPICKING)
    );
    let (s, _) = cost(&f, &x, &v, false).unwrap();
    assert_eq!(s, PICK_S);
    let mut y = x.clone();
    y.manual = 2.0;
    assert_eq!(cost(&f, &y, &judge(&f, &y), false).unwrap().0, PICK_S * 2.0);
}

#[test]
fn search_finds_hidden_knife_with_disorder() {
    let mut k = knife();
    k.hidden = true;
    let mut x = base();
    x.items.insert(ItemId(1), k);
    let r = run(
        &XFrame::new(XCls::Search, p(HERO)),
        &x,
        &phys(Degree::Great),
        &rc(FAMILY, "search"),
    );
    assert!(r.ok, "{r:?}");
    assert!(r
        .effects
        .iter()
        .any(|e| matches!(e, SocEffect::Known { key, .. } if key.contains("item"))));
    assert!(r.traces.iter().any(|t| t.kind == "disorder"));
}

#[test]
fn break_someones_cup() {
    let cup =
        XItem::new("mug", ItemKind::Misc, Slot::Place, Ent::Place(here()), 0.3).owned(p(OLGA));
    let x = base().with(ItemId(1), cup);
    let f = XFrame::new(XCls::Break, p(HERO)).p(XEnt::Item(ItemId(1)));
    let r = run(&f, &x, &phys(Degree::Failure), &rc(FAMILY, "break"));
    assert!(!r.ok);
    let r = run(&f, &x, &phys(Degree::Success), &rc(FAMILY, "break"));
    assert!(r.ok);
    assert!(r
        .effects
        .iter()
        .any(|e| matches!(e, SocEffect::State { key, on: true, .. } if key == "broken")));
    assert_eq!(r.offences.first().map(|o| o.kind), Some(Offence::Damaged));
}

#[test]
fn mouth_only_tie_and_tie_person() {
    let mut x = base().with(ItemId(1), knife());
    x.species.hands = 0;
    x.species.mouth = true;
    let v = judge(
        &XFrame::new(XCls::Tie, p(HERO)).p(XEnt::Item(ItemId(1))),
        &x,
    );
    assert_eq!(v.refusal.map(|r| r.reason), Some(XReason::NoHands));
    let v = judge(
        &XFrame::new(XCls::Tie, p(HERO)).p(XEnt::Person(p(OLGA))),
        &base(),
    );
    assert_eq!(
        v.delegate.map(|d| d.verb),
        Some("bind_prisoner".to_string())
    );
}

/// REQ-SOC-6 (DECISIONS 64): a door act lasts what it takes the actor's body, whose slow hands are in
/// the seconds of the port already: `manual` does not slow them again.
#[test]
fn door_timings_are_those_of_the_body_and_bolt() {
    for (slow, manual) in [(1.0, 1.0), (2.5, 1.0), (2.5, 2.5)] {
        let mut x = base();
        x.timing = timing(&Hands(slow), p(HERO));
        x.manual = manual;
        x.keys.insert(we_contracts::keys::DoorId(1));
        x.doors.insert(
            we_contracts::keys::DoorId(1),
            XDoor {
                state: DoorState::Closed,
                inside: false,
                lockable: true,
                owner: None,
            },
        );
        let f = XFrame::new(XCls::Open, p(HERO)).p(XEnt::Door(we_contracts::keys::DoorId(1)));
        let v = judge(&f, &x);
        assert!(v.ok(), "{v:?}");
        assert_eq!(cost(&f, &x, &v, false).unwrap().0, r2(2.0 * slow));
        // From outside a key turns in the lock.
        let f = XFrame::new(XCls::Lock, p(HERO)).p(XEnt::Door(we_contracts::keys::DoorId(1)));
        let v = judge(&f, &x);
        assert!(v.ok(), "{v:?}");
        assert_eq!(cost(&f, &x, &v, false).unwrap().0, r2(3.0 * slow));
        // Lock from inside uses the bolt.
        x.doors.insert(
            we_contracts::keys::DoorId(1),
            XDoor {
                state: DoorState::Closed,
                inside: true,
                lockable: true,
                owner: None,
            },
        );
        let f = XFrame::new(XCls::Lock, p(HERO)).p(XEnt::Door(we_contracts::keys::DoorId(1)));
        let v = judge(&f, &x);
        assert!(v.ok(), "{v:?}");
        assert_eq!(cost(&f, &x, &v, false).unwrap().0, r2(1.5 * slow));
    }
}

/// REQ-SOC-6: no reference seconds stand in for a body nobody timed; the act does nothing and tells it.
#[test]
fn an_untimed_body_opens_no_door() {
    assert!(
        timing(&Hands(1.0), p(OLGA)).is_empty(),
        "the port knows the hero only"
    );
    let door = we_contracts::keys::DoorId(1);
    let mut x = base();
    x.doors.insert(
        door,
        XDoor {
            state: DoorState::Closed,
            inside: false,
            lockable: true,
            owner: None,
        },
    );
    let f = XFrame::new(XCls::Open, p(HERO)).p(XEnt::Door(door));
    let ok = run(&f, &x, &phys(Degree::Success), &rc(FAMILY, "open"));
    assert!(
        ok.ok && ok.gaps.is_empty() && !ok.effects.is_empty(),
        "{ok:?}"
    );
    x.timing = timing(&Hands(1.0), p(OLGA));
    let gap = Gap::new("timing", &["open door"]);
    assert_eq!(cost(&f, &x, &judge(&f, &x), false), Err(gap.clone()));
    let r = run(&f, &x, &phys(Degree::Success), &rc(FAMILY, "open"));
    assert!(!r.ok && r.effects.is_empty(), "{r:?}");
    assert_eq!(
        (r.reason.as_deref(), r.gaps),
        (Some("gap"), vec![gap.clone()])
    );
    // the staged run hands the gap to the world
    let s = crate::staging::Staged::Things {
        f,
        x,
        roll: rc(FAMILY, "open"),
    };
    assert_eq!(s.price(), None);
    assert_eq!(
        s.run_at(Degree::Success)
            .outcome
            .map(|o| (o.result, o.gaps)),
        Some(("gap".to_string(), vec![gap]))
    );
}

/// The class table quotes the door acts for the reference adult of we-body, not from a list of its own.
#[test]
fn the_class_table_quotes_the_body_table() {
    use we_body::timing::{DOOR_CLOSE_S, DOOR_OPEN_S, KEY_IN_LOCK_S};
    let fam = crate::family::SocialFamily::things().unwrap();
    for (cls, s) in [
        (XCls::Open, DOOR_OPEN_S),
        (XCls::Close, DOOR_CLOSE_S),
        (XCls::Lock, KEY_IN_LOCK_S),
        (XCls::Unlock, KEY_IN_LOCK_S),
        (XCls::Tie, 20.0),
    ] {
        let id = we_contracts::keys::ClassId::new(format!("{FAMILY}.{}", cls.key())).unwrap();
        assert_eq!(fam.meta(&id).map(|m| m.seconds), Some(s), "{}", cls.key());
    }
}

#[test]
fn give_cash_gift_lend_pay() {
    let mut x = base();
    x.cash.insert(p(HERO), 10);
    let r = run(
        &XFrame::new(XCls::Give, p(HERO))
            .p(XEnt::Cash)
            .to(p(OLGA))
            .amount(3),
        &x,
        &phys(Degree::Success),
        &rc(FAMILY, "give"),
    );
    assert!(
        r.effects
            .iter()
            .any(|e| matches!(e, SocEffect::Money { amount: 3, .. })),
        "{r:?}"
    );
    let mut held = knife();
    held.slot = Slot::Hand;
    held.holder = Ent::Actor(p(HERO));
    held = held.owned(p(HERO));
    let x2 = base().with(ItemId(1), held);
    let g = run(
        &XFrame::new(XCls::Gift, p(HERO))
            .p(XEnt::Item(ItemId(1)))
            .to(p(OLGA)),
        &x2,
        &phys(Degree::Success),
        &rc(FAMILY, "gift"),
    );
    assert!(g
        .effects
        .iter()
        .any(|e| matches!(e, SocEffect::Owner { to: Some(a), .. } if *a == p(OLGA))));
    assert!(g.effects.iter().any(|e| matches!(e, SocEffect::Tie { .. })));
    let l = run(
        &XFrame::new(XCls::Lend, p(HERO))
            .p(XEnt::Item(ItemId(1)))
            .to(p(OLGA)),
        &x2,
        &phys(Degree::Success),
        &rc(FAMILY, "lend"),
    );
    assert!(!l
        .effects
        .iter()
        .any(|e| matches!(e, SocEffect::Owner { .. })));
    assert!(l.effects.iter().any(
        |e| matches!(e, SocEffect::Obligation { due_min: Some(d), .. } if *d == LOAN_DUE_MIN)
    ));
    let mut x3 = base();
    x3.cash.insert(p(HERO), 10);
    x3.debts.push(Debt {
        debtor: p(HERO),
        creditor: p(OLGA),
        good: None,
        amount: 5,
    });
    let pay = run(
        &XFrame::new(XCls::Pay, p(HERO)).to(p(OLGA)),
        &x3,
        &phys(Degree::Success),
        &rc(FAMILY, "pay"),
    );
    assert!(
        pay.effects
            .iter()
            .any(|e| matches!(e, SocEffect::Settle { amount: 5, .. })),
        "{pay:?}"
    );
}

#[test]
fn steal_unseen_cup() {
    let cup =
        XItem::new("mug", ItemKind::Misc, Slot::Place, Ent::Place(here()), 0.3).owned(p(OLGA));
    let x = base().with(ItemId(1), cup);
    let r = run(
        &XFrame::new(XCls::Steal, p(HERO)).p(XEnt::Item(ItemId(1))),
        &x,
        &phys(Degree::Success),
        &rc(FAMILY, "steal"),
    );
    assert!(r.ok, "{r:?}");
    assert!(r.detected.is_empty());
    let o = r.offences.first().unwrap();
    assert_eq!(
        (o.kind, o.actor, o.victim.clone()),
        (Offence::Stole, p(HERO), Some(Ent::Actor(p(OLGA))))
    );
}

#[test]
fn buy_below_floor_refused() {
    let mut x = base();
    x.present_sellers = true;
    x.cash.insert(p(HERO), 10);
    x.things
        .insert(p(OLGA), BTreeMap::from([("soap".to_string(), 4)]));
    x.prices.insert("soap".into(), 4);
    let f = XFrame::new(XCls::Buy, p(HERO))
        .p(XEnt::Counted(
            we_contracts::keys::GoodId::new("soap").expect("valid key"),
        ))
        .src(XEnt::Person(p(OLGA)))
        .amount(1);
    let mut f1 = f.clone();
    f1.amount = None;
    // A named price of 1 is below the floor (0.85 x 4 = 3).
    let mut x1 = x.clone();
    x1.store.deals.insert((p(HERO), p(OLGA), "soap".into()), 1);
    let v = judge(&f1, &x1);
    assert_eq!(v.refusal.map(|r| r.reason), Some(XReason::Refused));
    let v = judge(&f1, &x);
    assert!(v.ok(), "{v:?}");
}

#[test]
fn share_nine_among_three() {
    let mut x = base();
    x.present = vec![p(HERO), p(2), p(3)];
    x.cash.insert(p(HERO), 9);
    let r = run(
        &XFrame::new(XCls::Share, p(HERO)).p(XEnt::Cash),
        &x,
        &phys(Degree::Success),
        &rc(FAMILY, "share"),
    );
    let out: u32 = r
        .effects
        .iter()
        .filter_map(|e| {
            if let SocEffect::Money { amount, .. } = e {
                Some(*amount)
            } else {
                None
            }
        })
        .sum();
    assert_eq!(out, 6);
}

#[test]
fn weigh_estimates_in_weight_bands() {
    let mut sack = XItem::new(
        "sack",
        ItemKind::Container,
        Slot::Place,
        Ent::Place(here()),
        10.0,
    );
    sack.size = Some(ItemSize::Medium);
    let x = base().with(ItemId(1), sack);
    let r = run(
        &XFrame::new(XCls::Weigh, p(HERO)).p(XEnt::Item(ItemId(1))),
        &x,
        &phys(Degree::Success),
        &rc(FAMILY, "weigh"),
    );
    assert!(r.effects.iter().any(|e| matches!(e, SocEffect::Estimate { est, .. } if est.bucket == crate::knowledge::bucket(crate::knowledge::Scale::WeightHand, 10.0, 0))));
}

#[test]
fn determinism() {
    let mut k = knife();
    k.hidden = true;
    let mut x = base();
    x.items.insert(ItemId(1), k);
    let phys =
        JudgePhysics::new(WorldSeed(3)).with_sheet(p(HERO), 30.0, &[(SkillId::ATTENTION, 50)]);
    let f = XFrame::new(XCls::Search, p(HERO));
    assert_eq!(
        run(&f, &x, &phys, &rc(FAMILY, "search")),
        run(&f, &x, &phys, &rc(FAMILY, "search"))
    );
}

#[test]
fn haggle_band_and_price_at() {
    assert_eq!(band(4), (4, 3, 6));
    let (fair, floor, ask) = price_at(10, 1.0, 50, 30, 30);
    assert!(floor <= fair && fair <= ask);
}

#[test]
fn offer_rows_sorted_and_judged() {
    let x = base().with(ItemId(1), knife());
    let rows = offer(&x);
    assert!(rows.iter().any(|r| r.cls == "things_exchange.take"));
    assert_eq!(rows, offer(&x));
}
