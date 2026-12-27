use super::*;
use crate::simple::SimpleValue;
use crate::validate::{parse, to_json};

fn forest() -> Place {
    Place {
        id: PlaceId(1),
        key: "wild.forest".into(),
        kind: PlaceKind::Forest,
        name: None,
        capacity: None,
        light: Light::Outdoor,
        medium: PlaceMedium::Land,
        cell: None,
        hide_spots: None,
        cover: None,
        area_m2: Some(250000.0),
        parent: None,
        address: None,
        tags: vec![],
        sky_light: None,
        biome: None,
        sight_path_m: None,
    }
}

#[test]
fn place_round_trip() {
    let p = forest();
    assert_eq!(parse::<Place>(&to_json(&p).unwrap()).unwrap(), p);
    let j = to_json(&p)
        .unwrap()
        .replace("\"forest\",\"light\"", "\"woods\",\"light\"");
    assert!(parse::<Place>(&j).is_err());
}

#[test]
fn place_key_is_required_and_name_and_address_are_sparse() {
    let plain = to_json(&forest()).unwrap();
    assert!(plain.contains(r#""key":"wild.forest""#));
    assert!(
        !plain.contains(r#""name""#) && !plain.contains(r#""address""#),
        "{plain}"
    );
    assert!(parse::<Place>(&plain.replace(r#""key":"wild.forest","#, "")).is_err());
    assert_eq!(
        Place {
            key: String::new(),
            ..forest()
        }
        .errors(),
        vec![ContractError::invalid("place.key", InvalidReason::Empty)]
    );
    let full = Place {
        name: Some("Old Wood".into()),
        address: Some(FLAT_80),
        ..forest()
    };
    let j = to_json(&full).unwrap();
    assert!(
        j.contains(r#""address":{"flat":80,"house":17,"street":3}"#)
            && j.contains(r#""name":"Old Wood""#),
        "{j}"
    );
    assert_eq!(parse::<Place>(&j).unwrap(), full);
}

const FLAT_80: Address = Address {
    street: 3,
    house: 17,
    flat: Some(80),
};

#[test]
fn address_text_round_trip() {
    assert_eq!(FLAT_80.to_string(), "s3.h17.f80");
    assert_eq!(FLAT_80.building().to_string(), "s3.h17");
    for a in [
        FLAT_80,
        FLAT_80.building(),
        Address {
            street: u32::MAX,
            house: 0,
            flat: Some(u32::MAX),
        },
    ] {
        assert_eq!(Address::parse(&a.to_string()), Some(a));
    }
    for bad in [
        "",
        "s3",
        "s3.",
        "s3.h",
        "s3.h17.",
        "s3.h17.f",
        "s3.h17.80",
        "h17.s3",
        "s3.h17.f80.r1",
        "bld.s3.h17",
        "s-3.h17",
        "s+3.h17",
        "s03.h17",
        "s3.h17.f080",
        " s3.h17",
        "s4294967296.h1",
    ] {
        assert_eq!(Address::parse(bad), None, "{bad:?}");
    }
}

#[test]
fn address_json_is_the_saved_form() {
    let house = FLAT_80.building();
    assert_eq!(
        serde_json::to_string(&FLAT_80).unwrap(),
        r#"{"street":3,"house":17,"flat":80}"#
    );
    assert_eq!(
        serde_json::to_string(&house).unwrap(),
        r#"{"street":3,"house":17,"flat":null}"#
    );
    assert_eq!(
        we_core::canon::to_canon_string(&house).unwrap(),
        r#"{"flat":null,"house":17,"street":3}"#
    );
    for a in [FLAT_80, house] {
        assert_eq!(
            serde_json::from_str::<Address>(&serde_json::to_string(&a).unwrap()).unwrap(),
            a
        );
    }
}

#[test]
fn address_place_keys() {
    assert_eq!(FLAT_80.base_key(), "bld.s3.h17.f80");
    assert_eq!(FLAT_80.building_key(), "bld.s3.h17");
    assert_eq!(FLAT_80.building().base_key(), "bld.s3.h17");
    assert_eq!(
        Address {
            street: 100_003,
            ..FLAT_80
        }
        .building_key(),
        "bld.s3.h17"
    );
}

/// room -> hall -> stairs of flat 80.
fn flat_graph() -> PlaceGraph {
    let place =
        |id: u64, key: String, kind: PlaceKind, address: Address, parent: Option<u64>| Place {
            id: PlaceId(id),
            key,
            kind,
            light: Light::Indoor,
            address: Some(address),
            parent: parent.map(PlaceId),
            ..forest()
        };
    PlaceGraph {
        seed: we_core::id::WorldSeed(1),
        settlement: SiteId {
            cell: CellId(0),
            nth: 0,
        },
        places: vec![
            place(
                1,
                format!("{}.room0", FLAT_80.base_key()),
                PlaceKind::Room,
                FLAT_80,
                Some(2),
            ),
            place(
                2,
                format!("{}.hall", FLAT_80.base_key()),
                PlaceKind::Hall,
                FLAT_80,
                Some(3),
            ),
            place(
                3,
                format!("{}.stairs", FLAT_80.building_key()),
                PlaceKind::Stairs,
                FLAT_80.building(),
                None,
            ),
        ],
        links: vec![],
        doors: vec![],
        home: None,
        work: None,
    }
}

#[test]
fn a_room_belongs_to_its_hall_and_the_hall_to_the_stairs() {
    assert_eq!(flat_graph().errors(), vec![]);
}

#[test]
fn place_keys_are_unique_in_a_graph() {
    let mut g = flat_graph();
    g.places[1].key = g.places[0].key.clone();
    assert_eq!(
        g.errors(),
        vec![ContractError::invalid(
            "place.key",
            InvalidReason::Duplicate
        )]
    );
}

#[test]
fn parents_never_form_a_cycle() {
    let cycle = ContractError::rule("place.parent", "a cycle of parents");
    let mut g = flat_graph();
    g.places[2].parent = Some(PlaceId(1));
    assert_eq!(g.errors(), vec![cycle.clone()]);
    // A place that only leads into a cycle: hall <-> stairs, room outside it.
    g.places[2].parent = Some(PlaceId(2));
    assert_eq!(g.errors(), vec![cycle]);
    g.places[2].parent = Some(PlaceId(3));
    assert_eq!(
        g.errors(),
        vec![ContractError::rule("place.parent", "a place inside itself")]
    );
    g.places[2].parent = Some(PlaceId(9));
    assert_eq!(
        g.errors(),
        vec![ContractError::rule("place.parent", "parent not in graph")]
    );
}

#[test]
fn a_parent_is_in_the_same_building() {
    let mut g = flat_graph();
    g.places[2].address = Some(Address {
        house: 18,
        ..FLAT_80.building()
    });
    assert_eq!(
        g.errors(),
        vec![ContractError::rule(
            "place.parent",
            "parent in another building"
        )]
    );
    g.places[2].address = None;
    assert_eq!(
        g.errors(),
        vec![],
        "a parent without an address says nothing of the building"
    );
}

#[test]
fn indoors_is_a_roof_over_dry_land() {
    assert!(!forest().is_indoors());
    assert!(Place {
        light: Light::Indoor,
        ..forest()
    }
    .is_indoors());
    assert!(Place {
        light: Light::Window,
        ..forest()
    }
    .is_indoors());
    assert!(!Place {
        light: Light::Indoor,
        medium: PlaceMedium::Water,
        ..forest()
    }
    .is_indoors());
}

#[test]
fn door_plain_form_and_bounds() {
    let d = Door::new(DoorId(1), DoorKind::Door, DoorState::Closed);
    let v: serde_json::Value = serde_json::from_str(&to_json(&d).unwrap()).unwrap();
    let keys: Vec<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(
        keys,
        vec![
            "id",
            "key_holders",
            "kind",
            "see_through",
            "sound_loss_db",
            "state",
            "strength_n"
        ]
    );
    for bad in [0.0, -0.01, f64::NAN, f64::INFINITY] {
        assert!(
            Door {
                thickness_m: Some(bad),
                ..d.clone()
            }
            .check()
            .is_err(),
            "{bad}"
        );
    }
    assert!(Door {
        thickness_m: Some(1e-6),
        ..d.clone()
    }
    .check()
    .is_ok());
    assert!(parse::<Door>(&to_json(&d).unwrap().replace(
        "\"strength_n\":null",
        "\"strength_n\":null,\"thickness_m\":\"0.04\""
    ))
    .is_err());
    for s in [
        Screws(0, 0.004, 0.05),
        Screws(2, 0.0, 0.05),
        Screws(2, 0.004, 0.0),
        Screws(2, 0.004, f64::INFINITY),
    ] {
        assert!(
            Door {
                screws: Some(s.clone()),
                ..d.clone()
            }
            .check()
            .is_err(),
            "{s:?}"
        );
    }
    assert!(parse::<Door>(&to_json(&d).unwrap().replace(
        "\"strength_n\":null",
        "\"strength_n\":null,\"screws\":[1.0,0.004,0.05]"
    ))
    .is_err());
    assert!(parse::<Door>(&to_json(&d).unwrap().replace(
        "\"strength_n\":null",
        "\"strength_n\":null,\"screws\":[2,0.004]"
    ))
    .is_err());
    let full = Door {
        screws: Some(Screws(2, 0.004, 0.05)),
        bar: Some(DoorBar {
            mat: MaterialKey::new("wood_oak").unwrap(),
            b_m: 0.05,
            h_m: 0.08,
            span_m: 1.0,
        }),
        lockable: false,
        state: DoorState::Open,
        ..d.clone()
    };
    let back: Door = parse(&to_json(&full).unwrap()).unwrap();
    assert_eq!(back, full);
    assert_eq!(full.with_state(DoorState::Closed).screws, full.screws);
}

#[test]
fn bar_and_char() {
    let f = bar_break_n(50e6, 0.05, 0.08, 1.0).unwrap();
    assert!((f - 2.0 * 50e6 * 0.05 * 0.0064 / 3.0).abs() < 1e-6);
    assert!(bar_break_n(50e6, 0.0, 0.08, 1.0).is_none());
    assert_eq!(char_rate_m_s(0.02, true), Some(CHAR_BOARD_M_S));
    assert_eq!(char_rate_m_s(0.05, true), Some(CHAR_THICK_M_S));
    assert_eq!(char_rate_m_s(0.05, false), None);
    assert_eq!(char_rate_m_s(0.0, true), None);
    assert!((CHAR_BOARD_M_S - 1.5e-5).abs() < 1e-12);
    assert!((burn_through_s(0.02, true).unwrap() - 0.02 / 1.5e-5).abs() < 1e-6);
}

#[test]
fn graph_lookups() {
    let mut room = forest();
    room.id = PlaceId(2);
    room.key = "home.room0".into();
    room.kind = PlaceKind::Room;
    let d = Door::new(DoorId(7), DoorKind::Door, DoorState::Closed);
    let g = PlaceGraph {
        seed: we_core::id::WorldSeed(1),
        settlement: SiteId {
            cell: CellId(0),
            nth: 0,
        },
        places: vec![forest(), room],
        links: vec![Link {
            a: PlaceId(1),
            b: PlaceId(2),
            kind: LinkKind::Door,
            length_m: Some(3.0),
            door_id: Some(DoorId(7)),
        }],
        doors: vec![d.clone()],
        home: Some(PlaceId(2)),
        work: None,
    };
    assert!(g.check().is_ok());
    assert!(g.is_connected());
    assert!(g.place(PlaceId(9)).is_err());
    assert!(g
        .with_door(Door::new(DoorId(8), DoorKind::Door, DoorState::Open))
        .is_err());
    let g2 = g.with_door(d.with_state(DoorState::Open)).unwrap();
    assert!(g2.door(DoorId(7)).unwrap().passable());
    assert!(Link {
        a: PlaceId(1),
        b: PlaceId(1),
        kind: LinkKind::Street,
        length_m: None,
        door_id: None
    }
    .check()
    .is_err());
}

#[test]
fn built_key_order_independent() {
    let mut a = BuiltFacts::default();
    a.raw.insert(MaterialKey::new("wood").unwrap(), true);
    a.raw.insert(MaterialKey::new("clay").unwrap(), false);
    a.tech = vec![PropKey::new("saw").unwrap(), PropKey::new("axe").unwrap()];
    let mut b = BuiltFacts::default();
    b.raw.insert(MaterialKey::new("clay").unwrap(), false);
    b.raw.insert(MaterialKey::new("wood").unwrap(), true);
    b.tech = vec![PropKey::new("axe").unwrap(), PropKey::new("saw").unwrap()];
    assert_eq!(built_key(&a), built_key(&b));
    b.slope_deg = Some(5.0);
    assert_ne!(built_key(&a), built_key(&b));
}

#[test]
fn built_result_rules() {
    let k = |s: &str| PropKey::new(s).unwrap();
    let r = BuiltResult::none(vec![k("b"), k("a")], true, vec![]);
    assert!(r.choice.tie && r.choice.front == vec![k("a"), k("b")]);
    assert_eq!(r.dropped[0].what.as_str(), "built.choice");
    assert!(r.check().is_ok());
    let n = BuiltResult::none(vec![k("a")], false, vec![]);
    assert!(n.choice.front.is_empty() && !n.choice.tie);
    assert_eq!(n.choice.life_src, LifeSource::Resident);
    let open = OpenRange::open(10.0);
    assert!(open.errors("x").is_empty());
    assert!(serde_json::to_string(&open).unwrap().contains("null"));
}

#[test]
fn door_patches() {
    let d = Door {
        glass_m: Some(0.004),
        ..Door::new(DoorId(1), DoorKind::Door, DoorState::Closed)
    };
    let mut p = SimpleMap::new();
    p.insert("glass_m".into(), SimpleValue::NULL);
    p.insert("thickness_m".into(), SimpleValue::number(0.04).unwrap());
    let d2 = apply_door_patch(&d, &p).unwrap();
    assert_eq!(d2.glass_m, None);
    assert_eq!(d2.thickness_m, Some(0.04));
    let mut bad = SimpleMap::new();
    bad.insert("state".into(), SimpleValue::text("open"));
    assert!(apply_door_patch(&d, &bad).is_err());
    let mut layout = serde_json::Map::new();
    layout.insert("walls".into(), serde_json::json!({"mat": "wood", "m": 0.1}));
    layout.insert("floors".into(), serde_json::json!(1));
    let mut edits = SimpleMap::new();
    edits.insert(
        "walls".into(),
        SimpleValue::new(serde_json::json!({"m": 0.2})).unwrap(),
    );
    edits.insert("floors".into(), SimpleValue::int(2));
    merge_build_edits(&mut layout, &edits);
    assert_eq!(
        layout["walls"],
        serde_json::json!({"mat": "wood", "m": 0.2})
    );
    assert_eq!(layout["floors"], serde_json::json!(2));
}

#[test]
fn material_table() {
    let mut t = MaterialTable::default();
    let wood = MaterialKey::new("wood").unwrap();
    let rho = PropKey::new("rho").unwrap();
    t.0.entry(wood.clone()).or_default().insert(
        rho.clone(),
        MaterialCell {
            v: PropValue::Range(400.0, 700.0),
            marks: vec![SourceMark::Primary],
            src: "x".into(),
        },
    );
    assert_eq!(t.prop(&wood, &rho).bounds(), Some((400.0, 700.0)));
    assert!(t.prop(&wood, &PropKey::new("mor").unwrap()).is_none());
    assert_eq!(t.source(&wood, &PropKey::new("mor").unwrap()), "");
    assert!(t.check().is_ok());
    assert!(MaterialCell {
        v: PropValue::Num(1.0),
        marks: vec![],
        src: String::new()
    }
    .check()
    .is_err());
}
