use super::*;
use we_contracts::keys::DoorId;
use we_contracts::scales::{DoorKind, DoorState};

#[test]
fn band_zero_price_keeps_order() {
    let (fair, floor, ask) = crate::things::band(0);
    assert!(floor <= fair && fair <= ask, "{floor} {fair} {ask}");
    for fair in [1u32, 2, 4, 10, 1000] {
        let (f, fl, a) = crate::things::band(fair);
        assert!(fl <= f && f <= a);
    }
}

#[test]
fn haggle_free_good_does_not_panic() {
    use crate::things::*;
    let mut x = XFacts::new(p(1));
    x.place = Some(we_core::id::PlaceId(5));
    x.present = vec![p(1), p(2)];
    x.prices.insert("soap".into(), 0);
    x.things.insert(
        p(2),
        std::collections::BTreeMap::from([("soap".to_string(), 4)]),
    );
    let f = XFrame::new(XCls::Haggle, p(1))
        .p(XEnt::Counted(
            we_contracts::keys::GoodId::new("soap").expect("valid key"),
        ))
        .src(XEnt::Person(p(2)));
    let mut phys = FixedPhysics::degree(Degree::Success);
    phys.agreed = Some(false);
    let r = run(&f, &x, &phys, &rc("things", "haggle"));
    assert!(r.price.is_none_or(|v| v == 0), "{r:?}");
}

#[test]
fn missing_sheet_is_gap_knowledge() {
    use crate::knowledge::*;
    let mut s = KEnt::thing();
    s.kind = KKind::Group;
    s.count = Some(40);
    let x = KFacts::human(p(1)).with(Ent::Item(ItemId(6)), s);
    let f = KFrame::new(KCls::Count, p(1)).patient(Ent::Item(ItemId(6)));
    let (_, o) = run(
        &f,
        &x,
        &FixedPhysics::default(),
        &rc("knowledge", "count"),
        1.0,
    )
    .unwrap();
    assert_eq!(o.result, "gap");
    assert!(o.effects.is_empty());
    assert_eq!(o.gaps, vec![Gap::new("sheet", &["skill"])]);
}

#[test]
fn missing_gravity_is_gap_for_drag() {
    use crate::motion::*;
    let mut x = MFacts::new(MActor::human(p(1)));
    x.g = None;
    let k = cost(&MFrame::new(MCls::Drag, p(1)), &x);
    assert_eq!(k.gap, Some(Gap::new("planet", &["g"])));
}

#[test]
fn break_door_through_space_door_act() {
    use crate::violence::*;
    let mut phys = FixedPhysics::degree(Degree::Success);
    phys.force_n.insert(p(1), 500.0);
    phys.dies.insert(1000, 500);
    let force = break_force(500.0, 1.0, 500.0);
    let fx = |strength: Option<f64>| {
        let mut v = VPatient::person(p(2), 0.5);
        v.id = Ent::Door(DoorId(4));
        v.kind = PKind::Door;
        let mut sd = we_contracts::space::Door::new(DoorId(4), DoorKind::Door, DoorState::Closed);
        sd.strength_n = strength;
        v.door = Some(VDoor {
            id: Ent::Door(DoorId(4)),
            state: DoorState::Closed,
            lockable: true,
            key_ok: None,
            strength_n: None,
            strength_missing: Vec::new(),
            space: Some(sd),
        });
        let mut x = VFacts::new(VActor::person(p(1)));
        x.timing = Timing::of(&crate::tests::Hands(1.0), p(1));
        x.patient = Some(v);
        x
    };
    let blows = SimpleBlows { dice: None };
    let f = VFrame::new(VCls::BreakBarrier, p(1), Some(Ent::Door(DoorId(4))));
    let kit = VKit {
        phys: &phys,
        body: &blows,
        roll: rc("violence", "break_barrier"),
    };
    let raw = execute(&f, &fx(Some(force * 0.99)), &kit).unwrap();
    assert_eq!(
        (raw.ok, raw.door_to, raw.degree),
        (Some(true), Some(DoorState::Open), Some(2))
    );
    assert_eq!(result_of(&raw), VResult::Ok);
    let raw = execute(&f, &fx(Some(force * 1.01)), &kit).unwrap();
    assert_eq!((raw.ok, raw.door_to), (Some(false), None));
    let g = execute(&f, &fx(None), &kit).unwrap_err();
    assert_eq!(g.what, "strength_unset");
}

#[test]
fn text_units_count_chars_not_bytes() {
    use crate::knowledge::*;
    let x = KFacts::human(p(1));
    let a = cost(&KFrame::new(KCls::Read, p(1)).topic(&"ж".repeat(800)), &x);
    let b = cost(&KFrame::new(KCls::Read, p(1)).topic(&"z".repeat(800)), &x);
    assert_eq!(format!("{a:?}"), format!("{b:?}"));
    let c = cost(&KFrame::new(KCls::Read, p(1)).topic(&"z".repeat(1600)), &x);
    assert_ne!(
        format!("{b:?}"),
        format!("{c:?}"),
        "topic length must matter for the test to bite"
    );
}
