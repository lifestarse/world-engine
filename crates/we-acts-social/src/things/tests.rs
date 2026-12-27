use super::*;
use we_core::id::{PersonId, WorldSeed};

fn p(n: u64) -> ActorId {
    ActorId::Person(PersonId(n))
}
fn good(key: &str) -> XEnt {
    XEnt::Counted(GoodId::new(key).expect("valid key"))
}
fn rc(cls: XCls) -> RollCtx {
    RollCtx::new(FAMILY, cls.key(), p(1), None, 1000, 7)
}
/// Person 1 next to a mug of person 2, seen by the given watchers.
fn mug_watched_by(watchers: &[u64]) -> XFacts {
    let here = PlaceId(5);
    let mut x = XFacts::new(p(1)).with(
        ItemId(1),
        XItem::new("mug", ItemKind::Misc, Slot::Place, Ent::Place(here), 0.3).owned(p(2)),
    );
    x.place = Some(here);
    x.present = vec![p(1), p(2), p(3), p(4)];
    x.watchers = watchers
        .iter()
        .map(|w| Watcher {
            id: p(*w),
            sees: true,
        })
        .collect();
    x.timing = timing(&crate::tests::Hands(1.0), p(1));
    x
}
fn sheets(ids: &[u64]) -> JudgePhysics {
    ids.iter().fold(JudgePhysics::new(WorldSeed(3)), |ph, i| {
        ph.with_sheet(
            p(*i),
            30.0,
            &[(SkillId::STEALTH, 60), (SkillId::ATTENTION, 30)],
        )
    })
}

#[test]
fn a_watcher_without_a_sheet_is_a_gap_not_a_blind_watcher() {
    for cls in [XCls::Steal, XCls::Hide, XCls::Appropriate] {
        let f = XFrame::new(cls, p(1)).p(XEnt::Item(ItemId(1)));
        // One watcher without a sheet; then two, of whom only one (the first or the second) has a sheet.
        for (watchers, with_sheet) in [
            (vec![3], vec![1]),
            (vec![3, 4], vec![1, 3]),
            (vec![3, 4], vec![1, 4]),
        ] {
            let r = run(
                &f,
                &mug_watched_by(&watchers),
                &sheets(&with_sheet),
                &rc(cls),
            );
            assert!(!r.ok, "{r:?}");
            assert_eq!(r.reason.as_deref(), Some("gap"), "{r:?}");
            assert_eq!(r.gaps, vec![Gap::new("sheet", &["stealth"])]);
            assert!(
                r.effects.is_empty() && r.offences.is_empty(),
                "the act did nothing: {r:?}"
            );
        }
        // Every sheet present, and nobody watching: the act is rolled.
        for (watchers, with_sheet) in [(vec![3, 4], vec![1, 3, 4]), (vec![], vec![1])] {
            let r = run(
                &f,
                &mug_watched_by(&watchers),
                &sheets(&with_sheet),
                &rc(cls),
            );
            assert!(r.gaps.is_empty() && r.degree.is_some(), "{r:?}");
        }
    }
}

/// The fact names the thief by the text form of his id, which an observation turns into a handle.
#[test]
fn a_noticed_thief_is_named_by_his_id_text() {
    let mut phys = FixedPhysics::degree(Degree::Success);
    phys.detected.insert(p(3), true);
    let r = run(
        &XFrame::new(XCls::Steal, p(1)).p(XEnt::Item(ItemId(1))),
        &mug_watched_by(&[3]),
        &phys,
        &rc(XCls::Steal),
    );
    assert_eq!(known(&r), vec![(p(3), format!("saw.steal.{}", p(1)))]);
    assert!(we_contracts::control::has_id_text(&known(&r)[0].1));
}

/// Every (who, key) an act made known.
fn known(r: &XResult) -> Vec<(ActorId, String)> {
    r.effects
        .iter()
        .filter_map(|e| {
            if let SocEffect::Known { who, key, .. } = e {
                Some((*who, key.clone()))
            } else {
                None
            }
        })
        .collect()
}

/// Opening a container, finding a hidden thing and a gift name the thing or the giver by the id text,
/// which an observation turns into a handle.
#[test]
fn what_opening_searching_and_giving_teach_is_keyed_by_id_text() {
    let here = PlaceId(5);
    let phys = FixedPhysics::degree(Degree::Success);
    let ring = ItemId(2);
    // A closed chest with a ring in it.
    let mut x = mug_watched_by(&[])
        .with(
            ItemId(3),
            XItem::new(
                "chest",
                ItemKind::Container,
                Slot::Place,
                Ent::Place(here),
                20.0,
            )
            .as_container(),
        )
        .with(
            ring,
            XItem::new("ring", ItemKind::Misc, Slot::In, Ent::Item(ItemId(3)), 0.01),
        );
    x.visible.insert(ItemId(3));
    let opened = run(
        &XFrame::new(XCls::Open, p(1)).p(XEnt::Item(ItemId(3))),
        &x,
        &phys,
        &rc(XCls::Open),
    );
    assert!(opened.ok, "{opened:?}");
    assert_eq!(known(&opened), vec![(p(1), format!("item:{ring}"))]);
    // A ring hidden in the room.
    let mut hidden = XItem::new("ring", ItemKind::Misc, Slot::Place, Ent::Place(here), 0.01);
    hidden.hidden = true;
    let found = run(
        &XFrame::new(XCls::Search, p(1)),
        &mug_watched_by(&[]).with(ring, hidden),
        &phys,
        &rc(XCls::Search),
    );
    assert!(found.ok, "{found:?}");
    assert_eq!(known(&found), vec![(p(1), format!("item:{ring}"))]);
    // A gift to person 2.
    let own = XItem::new("ring", ItemKind::Misc, Slot::Hand, Ent::Actor(p(1)), 0.01).owned(p(1));
    let gift = run(
        &XFrame::new(XCls::Gift, p(1)).p(XEnt::Item(ring)).to(p(2)),
        &mug_watched_by(&[]).with(ring, own),
        &phys,
        &rc(XCls::Gift),
    );
    assert!(gift.ok, "{gift:?}");
    assert_eq!(known(&gift), vec![(p(2), format!("gift.{}", p(1)))]);
    for r in [&opened, &found, &gift] {
        assert!(
            known(r)
                .iter()
                .all(|(_, key)| we_contracts::control::has_id_text(key)),
            "{r:?}"
        );
    }
}

/// s13 6.3.4: the dark makes hiding one step harder, also when somebody watches.
#[test]
fn a_watched_hide_is_harder_in_the_dark() {
    let phys = sheets(&[1, 3]);
    for cls in [XCls::Hide, XCls::Appropriate] {
        let f = XFrame::new(cls, p(1)).p(XEnt::Item(ItemId(1)));
        let mut worse = 0;
        for n in 0..200 {
            let at = |lux: f64| {
                let mut x = mug_watched_by(&[3]);
                x.lux = Some(lux);
                run(
                    &f,
                    &x,
                    &phys,
                    &RollCtx::new(FAMILY, cls.key(), p(1), None, 1000, n),
                )
            };
            let (light, dark) = (at(500.0), at(0.5));
            let (l, d) = (light.degree.expect("rolled"), dark.degree.expect("rolled"));
            // The same dice: the dark never helps the roll, and never hides the act better.
            assert!(d <= l, "{} {n}: dark {d} light {l}", cls.key());
            assert!(
                light.detected.iter().all(|w| dark.detected.contains(w)),
                "{} {n}",
                cls.key()
            );
            worse += usize::from(d < l);
        }
        assert!(worse > 0, "{}: the dark changed no roll", cls.key());
    }
}

#[test]
fn a_haggle_without_a_sheet_is_a_gap_not_a_refusal() {
    let mut x = mug_watched_by(&[]);
    x.prices.insert("soap".into(), 10);
    x.things
        .insert(p(2), BTreeMap::from([("soap".to_string(), 4)]));
    let f = XFrame::new(XCls::Haggle, p(1))
        .p(good("soap"))
        .src(XEnt::Person(p(2)))
        .to(p(2));
    // Only the buyer has a sheet; only the seller has one.
    for with_sheet in [1, 2] {
        let r = run(&f, &x, &sheets(&[with_sheet]), &rc(XCls::Haggle));
        assert!(!r.ok, "{r:?}");
        assert_eq!(r.reason.as_deref(), Some("gap"), "{r:?}");
        assert_eq!(r.gaps, vec![Gap::new("sheet", &["persuasion"])]);
        assert!(
            r.effects.is_empty() && r.price.is_none(),
            "the act did nothing: {r:?}"
        );
        assert_eq!(r.seconds, 0.0, "no round was held: {r:?}");
    }
    // Both sheets: the haggle is held, and a refusal is a refusal.
    let r = run(&f, &x, &sheets(&[1, 2]), &rc(XCls::Haggle));
    assert!(r.gaps.is_empty() && r.seconds > 0.0, "{r:?}");
    assert!(
        r.ok || r.reason.as_deref() == Some("trade.no_deal"),
        "{r:?}"
    );
}

#[test]
fn weighing_what_has_no_item_mass_is_refused_without_an_estimate() {
    let mut x = mug_watched_by(&[]);
    x.doors.insert(
        DoorId(1),
        XDoor {
            state: DoorState::Closed,
            inside: false,
            lockable: true,
            owner: None,
        },
    );
    let phys = FixedPhysics::degree(Degree::Success);
    for e in [
        XEnt::Person(p(2)),
        XEnt::Door(DoorId(1)),
        XEnt::Place(PlaceId(5)),
        XEnt::OwnBag,
    ] {
        // Alone, and next to a thing that can be weighed.
        for f in [
            XFrame::new(XCls::Weigh, p(1)).p(e.clone()),
            XFrame::new(XCls::Weigh, p(1))
                .p(XEnt::Item(ItemId(1)))
                .p(e.clone()),
        ] {
            let r = run(&f, &x, &phys, &rc(XCls::Weigh));
            assert!(!r.ok, "{e:?}: {r:?}");
            assert_eq!(r.reason.as_deref(), Some("frame.wrong_patient"));
            assert_eq!(r.seconds, 0.0, "a wrong frame is no attempt");
            assert!(
                !r.effects
                    .iter()
                    .any(|s| matches!(s, SocEffect::Estimate { .. })),
                "{r:?}"
            );
        }
    }
    for e in [XEnt::Item(ItemId(1)), good("grain"), XEnt::Cash] {
        let r = run(
            &XFrame::new(XCls::Weigh, p(1)).p(e),
            &x,
            &phys,
            &rc(XCls::Weigh),
        );
        assert!(
            r.ok && r
                .effects
                .iter()
                .any(|s| matches!(s, SocEffect::Estimate { .. })),
            "{r:?}"
        );
    }
}

#[test]
fn every_weighed_patient_gets_the_estimate_of_its_own_mass() {
    let x = mug_watched_by(&[]).with(
        ItemId(2),
        XItem::new("sack", ItemKind::Misc, Slot::Hand, Ent::Actor(p(1)), 10.0),
    );
    let phys = FixedPhysics::degree(Degree::Success);
    // Items, a counted good (3 x 1 kg) and coins (3 x 5 g), in both orders.
    let mut mix = [
        (XEnt::Item(ItemId(2)), 10.0),
        (good("grain"), 3.0 * GOOD_KG),
        (XEnt::Cash, 3.0 * COIN_KG),
        (XEnt::Item(ItemId(1)), 0.3),
    ];
    for _ in 0..2 {
        let f = mix
            .iter()
            .fold(XFrame::new(XCls::Weigh, p(1)).amount(3), |f, (e, _)| {
                f.p(e.clone())
            });
        let r = run(&f, &x, &phys, &rc(XCls::Weigh));
        assert!(r.ok, "{r:?}");
        let got: Vec<_> = r
            .effects
            .iter()
            .filter_map(|s| {
                if let SocEffect::Estimate { about, est, .. } = s {
                    Some((about.clone(), est.bucket))
                } else {
                    None
                }
            })
            .collect();
        let want: Vec<_> = mix
            .iter()
            .map(|(e, kg)| {
                (
                    format!("mass:{}", e.ent(&x).fact_word()),
                    bucket(Scale::WeightHand, *kg, 0),
                )
            })
            .collect();
        assert_eq!(got, want);
        // An item is named by its id text, which an observation turns into a handle.
        assert!(
            got.iter()
                .filter(|(about, _)| we_contracts::control::has_id_text(about))
                .count()
                >= 2,
            "{got:?}"
        );
        mix.reverse();
    }
}

#[test]
fn a_barter_against_cash_receives_the_coin() {
    let mut x = mug_watched_by(&[]).with(
        ItemId(2),
        XItem::new("cup", ItemKind::Misc, Slot::Hand, Ent::Actor(p(1)), 0.3).owned(p(1)),
    );
    x.cash.insert(p(2), 4);
    let mut f = XFrame::new(XCls::Barter, p(1))
        .p(XEnt::Item(ItemId(2)))
        .to(p(2));
    f.material = Some(XEnt::Cash);
    let phys = FixedPhysics::degree(Degree::Success);
    let r = run(&f, &x, &phys, &rc(XCls::Barter));
    assert!(r.ok, "{r:?}");
    assert!(
        r.effects.contains(&SocEffect::Owner {
            item: Ent::Item(ItemId(2)),
            to: Some(p(2))
        }),
        "{r:?}"
    );
    assert!(
        r.effects.contains(&SocEffect::Money {
            from: Ent::Actor(p(2)),
            to: Ent::Actor(p(1)),
            amount: 1
        }),
        "{r:?}"
    );
    // The other side has no coin: nothing changes hands.
    x.cash.insert(p(2), 0);
    let r = run(&f, &x, &phys, &rc(XCls::Barter));
    assert_eq!(r.reason.as_deref(), Some("trade.other_has_none"), "{r:?}");
    assert!(
        !r.effects.iter().any(|s| matches!(
            s,
            SocEffect::Item { .. } | SocEffect::Owner { .. } | SocEffect::Money { .. }
        )),
        "{r:?}"
    );
}

#[test]
fn a_patient_of_a_wrong_kind_is_refused_and_delegates_stay() {
    let mut x = mug_watched_by(&[]);
    x.doors.insert(
        DoorId(1),
        XDoor {
            state: DoorState::Closed,
            inside: false,
            lockable: true,
            owner: None,
        },
    );
    for cls in [
        XCls::Take,
        XCls::Unpack,
        XCls::Hide,
        XCls::Steal,
        XCls::Appropriate,
        XCls::Open,
    ] {
        let v = judge(&XFrame::new(cls, p(1)).p(XEnt::Person(p(2))), &x);
        assert_eq!(
            v.refusal.map(|r| (r.reason, r.attempt)),
            Some((XReason::WrongPatient, false)),
            "{}",
            cls.key()
        );
    }
    assert!(
        judge(&XFrame::new(XCls::Tie, p(1)).p(XEnt::Person(p(2))), &x)
            .delegate
            .is_some()
    );
    assert!(
        judge(&XFrame::new(XCls::Break, p(1)).p(XEnt::Door(DoorId(1))), &x)
            .delegate
            .is_some()
    );
    assert!(judge(&XFrame::new(XCls::Open, p(1)).p(XEnt::Door(DoorId(1))), &x).ok());
    assert!(judge(&XFrame::new(XCls::Search, p(1)).p(XEnt::Person(p(2))), &x).ok());
}

/// s13 6.3.1 roles gate, the whole table: which kinds each class accepts as its patient.
#[test]
fn every_class_accepts_only_its_kinds_of_patient() {
    let mut x = mug_watched_by(&[]);
    x.doors.insert(
        DoorId(1),
        XDoor {
            state: DoorState::Closed,
            inside: false,
            lockable: true,
            owner: None,
        },
    );
    let kinds = [
        ("item", XEnt::Item(ItemId(1))),
        ("door", XEnt::Door(DoorId(1))),
        ("person", XEnt::Person(p(2))),
        ("counted", good("grain")),
        ("cash", XEnt::Cash),
        ("own_bag", XEnt::OwnBag),
        ("place", XEnt::Place(PlaceId(5))),
    ];
    for cls in XCls::ALL.iter().copied() {
        use XCls as C;
        let want: &[&str] = match cls {
            C::Take
            | C::TakeOut
            | C::Weigh
            | C::Give
            | C::Gift
            | C::Lend
            | C::Return
            | C::Steal
            | C::Share => &["item", "counted", "cash"],
            C::Discard | C::Barter | C::Buy | C::Sell | C::Haggle => &["item", "counted"],
            C::Open | C::Close | C::Lock | C::Unlock => &["item", "door", "own_bag"],
            C::Unpack => &["item", "own_bag"],
            C::Put | C::PutIn | C::Pack | C::Hide | C::Untie | C::Appropriate => &["item"],
            // Binding a person and kicking a door in are delegated.
            C::Tie => &["item", "person"],
            C::Break => &["item", "door"],
            C::Search | C::Find | C::Pay | C::Borrow => &[
                "item", "door", "person", "counted", "cash", "own_bag", "place",
            ],
        };
        let accepted: Vec<&str> = kinds
            .iter()
            .filter(|(_, e)| {
                // A person as the source: buying from nobody is delegated to the shop before the gate.
                let v = judge(
                    &XFrame::new(cls, p(1)).p(e.clone()).src(XEnt::Person(p(2))),
                    &x,
                );
                v.refusal.is_none_or(|r| r.reason != XReason::WrongPatient)
            })
            .map(|(k, _)| *k)
            .collect();
        assert_eq!(accepted, want, "{}", cls.key());
    }
}

/// s13 6.3.1 "own bag counts as container", 6.3.7 "unpack: untie, take each, put down".
#[test]
fn unpacking_puts_down_what_is_inside_the_own_bag_or_a_container() {
    let here = Ent::Place(PlaceId(5));
    let cup = |slot, holder| XItem::new("cup", ItemKind::Misc, slot, holder, 0.3);
    let mut hidden = cup(Slot::Bag, Ent::Actor(p(1)));
    hidden.hidden = true;
    let mut in_chest = cup(Slot::In, Ent::Item(ItemId(8)));
    in_chest.hidden = true;
    let x = mug_watched_by(&[])
        .with(ItemId(2), cup(Slot::Bag, Ent::Actor(p(1))))
        .with(ItemId(3), hidden)
        // Not in the own bag: in the hand, and in the bag of another person.
        .with(ItemId(4), cup(Slot::Hand, Ent::Actor(p(1))))
        .with(ItemId(5), cup(Slot::Bag, Ent::Actor(p(2))))
        // A purse in the bag comes out with what it holds.
        .with(
            ItemId(6),
            XItem::new(
                "purse",
                ItemKind::Container,
                Slot::Bag,
                Ent::Actor(p(1)),
                0.1,
            )
            .as_container(),
        )
        .with(ItemId(7), cup(Slot::In, Ent::Item(ItemId(6))))
        .with(
            ItemId(8),
            XItem::new(
                "chest",
                ItemKind::Container,
                Slot::Place,
                here.clone(),
                20.0,
            )
            .as_container(),
        )
        .with(ItemId(9), in_chest);
    let phys = FixedPhysics::degree(Degree::Success);
    for (patient, from, moved, shown) in [
        (XEnt::OwnBag, Ent::Actor(p(1)), vec![2, 3, 6], 3),
        (XEnt::Item(ItemId(8)), Ent::Item(ItemId(8)), vec![9], 9),
    ] {
        let f = XFrame::new(XCls::Unpack, p(1)).p(patient);
        assert!(judge(&f, &x).ok(), "{f:?}");
        let r = run(&f, &x, &phys, &rc(XCls::Unpack));
        assert!(r.ok && r.seconds > 0.0, "{r:?}");
        let got: Vec<_> = r
            .effects
            .iter()
            .filter(|e| matches!(e, SocEffect::Item { .. }))
            .cloned()
            .collect();
        let want: Vec<_> = moved
            .into_iter()
            .map(|i| SocEffect::Item {
                item: Ent::Item(ItemId(i)),
                from: Some(from.clone()),
                to: here.clone(),
                slot: Some("place".into()),
            })
            .collect();
        assert_eq!(got, want);
        // What lies in the open is hidden no more.
        let state: Vec<_> = r
            .effects
            .iter()
            .filter(|e| matches!(e, SocEffect::State { .. }))
            .cloned()
            .collect();
        assert_eq!(
            state,
            [SocEffect::State {
                who: Ent::Item(ItemId(shown)),
                key: "hidden".into(),
                on: false,
                vals: Vals::new()
            }]
        );
    }
}

/// Money for money is no trade: nothing is paid when the frame names no thing to hand over.
#[test]
fn cash_is_never_the_thing_traded() {
    let mut x = mug_watched_by(&[]);
    x.cash = BTreeMap::from([(p(1), 9), (p(2), 9)]);
    let phys = FixedPhysics::degree(Degree::Success);
    for cls in [XCls::Buy, XCls::Sell, XCls::Haggle] {
        let f = XFrame::new(cls, p(1))
            .p(XEnt::Cash)
            .src(XEnt::Person(p(2)))
            .to(p(2))
            .amount(5);
        let r = run(&f, &x, &phys, &rc(cls));
        assert!(!r.ok, "{r:?}");
        assert_eq!(
            r.reason.as_deref(),
            Some("frame.wrong_patient"),
            "{}",
            cls.key()
        );
        assert!(
            !r.effects
                .iter()
                .any(|s| matches!(s, SocEffect::Money { .. } | SocEffect::State { .. })),
            "{r:?}"
        );
    }
}

#[test]
fn a_thing_is_put_only_into_a_container_or_the_own_bag() {
    let held = |size| {
        XItem::new("cup", ItemKind::Misc, Slot::Hand, Ent::Actor(p(1)), 0.3)
            .owned(p(1))
            .sized(size)
    };
    let mut x = mug_watched_by(&[])
        .with(ItemId(2), held(ItemSize::Small))
        .with(ItemId(3), held(ItemSize::Huge));
    x = x.with(
        ItemId(4),
        XItem::new(
            "chest",
            ItemKind::Container,
            Slot::Place,
            Ent::Place(PlaceId(5)),
            20.0,
        )
        .as_container(),
    );
    x.doors.insert(
        DoorId(1),
        XDoor {
            state: DoorState::Open,
            inside: false,
            lockable: true,
            owner: None,
        },
    );
    // A chest in the room that the actor has not seen.
    x.items.insert(ItemId(5), x.items[&ItemId(4)].clone());
    let phys = FixedPhysics::degree(Degree::Success);
    for cls in [XCls::PutIn, XCls::Pack] {
        let go = |item: u64, dest: Option<XEnt>| {
            let mut f = XFrame::new(cls, p(1)).p(XEnt::Item(ItemId(item)));
            f.destination = dest;
            run(&f, &x, &phys, &rc(cls))
        };
        let wrong = "frame.wrong_destination";
        for (item, dest, reason) in [
            (2, Some(XEnt::Place(PlaceId(5))), wrong),
            (2, Some(XEnt::Person(p(2))), wrong),
            (2, Some(XEnt::Door(DoorId(1))), wrong),
            (2, Some(XEnt::Cash), wrong),
            (2, Some(good("grain")), wrong),
            (2, None, "frame.no_destination"),
            (2, Some(XEnt::Item(ItemId(99))), "world.no_such"),
            (2, Some(XEnt::Item(ItemId(5))), "sense.unseen"),
            (2, Some(XEnt::Item(ItemId(1))), "thing.not_container"),
            (3, Some(XEnt::OwnBag), "thing.does_not_fit"),
        ] {
            let r = go(item, dest.clone());
            assert!(!r.ok, "{} {dest:?}: {r:?}", cls.key());
            assert_eq!(r.reason.as_deref(), Some(reason), "{} {dest:?}", cls.key());
            assert!(
                !r.effects
                    .iter()
                    .any(|s| matches!(s, SocEffect::Item { .. })),
                "{r:?}"
            );
        }
        for (dest, to, slot) in [
            (XEnt::OwnBag, Ent::Actor(p(1)), "bag"),
            (XEnt::Item(ItemId(4)), Ent::Item(ItemId(4)), "in"),
        ] {
            let r = go(2, Some(dest));
            assert!(r.ok, "{r:?}");
            assert!(
                r.effects.contains(&SocEffect::Item {
                    item: Ent::Item(ItemId(2)),
                    from: Some(Ent::Actor(p(1))),
                    to,
                    slot: Some(slot.to_string())
                }),
                "{r:?}"
            );
        }
    }
}

/// A counted good is a catalogue key (s13 6.1): a name that is none does not make a frame, and two
/// goods never share one estimate.
#[test]
fn a_counted_good_has_a_valid_key_of_its_own() {
    assert!(serde_json::from_str::<XEnt>(r#"{"counted":"Rye Bread"}"#).is_err());
    assert_eq!(
        serde_json::from_str::<XEnt>(r#"{"counted":"rye_bread"}"#).expect("valid key"),
        good("rye_bread")
    );
    let f = XFrame::new(XCls::Weigh, p(1))
        .p(good("rye_bread"))
        .p(good("salt_fish"));
    let r = run(
        &f,
        &mug_watched_by(&[]),
        &FixedPhysics::degree(Degree::Success),
        &rc(XCls::Weigh),
    );
    let about: Vec<_> = r
        .effects
        .iter()
        .filter_map(|s| {
            if let SocEffect::Estimate { about, .. } = s {
                Some(about.as_str())
            } else {
                None
            }
        })
        .collect();
    assert_eq!(about, ["mass:g.rye_bread", "mass:g.salt_fish"]);
}
