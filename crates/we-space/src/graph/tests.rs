use super::*;

fn graph_of(n: u64, links: &[(u64, u64, u8, Option<f64>)]) -> PlaceGraph {
    let (mut g, ..) = super::tests_support::two_link_graph();
    g.places = (1..=n)
        .map(|i| super::tests_support::plain(i, PlaceKind::Street, Some(100.0)))
        .collect();
    g.doors.clear();
    g.links = links
        .iter()
        .map(|&(a, b, k, len)| {
            let kind = [
                LinkKind::Street,
                LinkKind::Door,
                LinkKind::Window,
                LinkKind::Road,
            ][k as usize % 4];
            Link {
                a: PlaceId(a),
                b: PlaceId(b),
                kind,
                length_m: len,
                door_id: None,
            }
        })
        .collect();
    g
}

/// The whole way counts, not the first link; an unknown length is estimated, not free; of places
/// equally far the lowest id is taken, also behind a link of 0 m.
#[test]
fn nearest_where_is_by_the_whole_way() {
    // 5 = start, 4 = a hall; 1, 2 and 3 are accepted
    let near = |links: &[(u64, u64, u8, Option<f64>)]| {
        nearest_where(&graph_of(5, links), PlaceId(5), &PathOpts::default(), |p| {
            p.id.0 <= 3
        })
        .map(|p| p.0)
    };
    assert_eq!(
        near(&[
            (5, 4, 1, Some(5.0)),
            (4, 3, 1, Some(5.0)),
            (5, 2, 1, Some(12.0))
        ]),
        Some(3),
        "10 m through the hall, 12 m straight"
    );
    assert_eq!(
        near(&[
            (5, 4, 1, Some(5.0)),
            (4, 3, 1, Some(9.0)),
            (5, 2, 1, Some(12.0))
        ]),
        Some(2),
        "14 m through the hall, 12 m straight"
    );
    assert_eq!(
        near(&[(5, 3, 1, Some(20.0)), (5, 2, 0, None)]),
        Some(3),
        "an unknown length is not 0 m"
    );
    assert_eq!(
        near(&[(5, 3, 1, Some(10.0)), (5, 2, 1, Some(10.0))]),
        Some(2),
        "equally far"
    );
    assert_eq!(
        near(&[
            (5, 3, 1, Some(10.0)),
            (5, 2, 1, Some(10.0)),
            (3, 1, 1, Some(0.0))
        ]),
        Some(1),
        "equally far behind a link of 0 m"
    );
    assert_eq!(
        near(&[(5, 4, 1, Some(5.0))]),
        None,
        "no way to an accepted place"
    );
    let g = graph_of(2, &[(1, 2, 1, Some(1.0))]);
    assert_eq!(
        nearest_where(&g, PlaceId(2), &PathOpts::default(), |_| true),
        Some(PlaceId(2)),
        "the start counts itself"
    );
    assert_eq!(
        nearest_where(&g, PlaceId(9), &PathOpts::default(), |_| true),
        None,
        "not a place of the graph"
    );
}

/// SPEC5-06: the heap search returns exactly what the full-label search returns, on a uniform grid
/// where nearly every route ties on weight and hops (the lexicographic rule decides).
#[test]
fn path_heap_matches_reference_on_tied_grid() {
    let w = 9u64;
    let mut links = vec![];
    for y in 0..w {
        for x in 0..w {
            let i = y * w + x + 1;
            if x + 1 < w {
                links.push((i, i + 1, 0u8, Some(1.0)));
            }
            if y + 1 < w {
                links.push((i, i + w, 0u8, Some(1.0)));
            }
        }
    }
    let g = graph_of(w * w, &links);
    let o = PathOpts::default();
    for a in 1..=w * w {
        for b in [1, w, w * w / 2 + 1, w * w - w + 1, w * w] {
            assert_eq!(
                path(&g, PlaceId(a), PlaceId(b), &o),
                path_reference(&g, PlaceId(a), PlaceId(b), &o),
                "{a} -> {b}"
            );
        }
    }
}

/// SPEC5-06: a long route stays fast (the full-label search cloned the whole sequence on every
/// relaxation and scanned every label on every extraction: O(V^2 L)).
#[test]
fn path_long_line_is_linear_enough() {
    let n = 20_000u64;
    let links: Vec<_> = (1..n).map(|i| (i, i + 1, 0u8, Some(1.0))).collect();
    let g = graph_of(n, &links);
    let t0 = std::time::Instant::now();
    let p = path(&g, PlaceId(1), PlaceId(n), &PathOpts::default()).unwrap();
    // The heap search takes milliseconds here; the full-label search took ~27 s (measured).
    assert!(
        t0.elapsed().as_secs_f64() < 10.0,
        "path() took {:?}",
        t0.elapsed()
    );
    assert_eq!(p.len() as u64, n - 1);
    assert_eq!(p, (0..(n - 1) as usize).collect::<Vec<_>>());
}

proptest::proptest! {
    /// SPEC5-06: random small graphs (parallel links, unknown lengths, windows, zero and tied weights,
    /// non-integer sums): path() equals the reference search for every pair, windows on and off.
    #[test]
    fn path_heap_matches_reference(
        n in 2u64..9,
        raw in proptest::collection::vec((1u64..9, 1u64..9, 0u8..4, proptest::option::of(proptest::sample::select(vec![0.0f64, 0.1, 0.2, 0.3, 1.0, 2.0, 3.0]))), 0..24),
        windows in proptest::bool::ANY,
    ) {
        let links: Vec<_> = raw.into_iter().map(|(a, b, k, l)| (1 + (a - 1) % n, 1 + (b - 1) % n, k, l)).collect();
        let g = graph_of(n, &links);
        let o = PathOpts { windows, street_unknown_m: 0.3, other_unknown_m: 0.1 };
        for a in 1..=n + 1 {
            for b in 1..=n + 1 {
                proptest::prop_assert_eq!(path(&g, PlaceId(a), PlaceId(b), &o), path_reference(&g, PlaceId(a), PlaceId(b), &o), "{} -> {}", a, b);
            }
        }
    }
}
use we_contracts::validate::Record;
use we_core::id::CellId;
use we_environ::dwelling::{build_dwelling, DwellingClimate};

pub(crate) fn site(people: i64, tech: Option<TechTier>) -> SettlementInfo {
    SettlementInfo {
        site: SiteId {
            cell: CellId(7),
            nth: 0,
        },
        planet: None,
        people,
        tech,
        is_land: true,
    }
}
pub(crate) fn hh(class: HousingClass, flat: Option<u32>) -> Household {
    Household {
        address: Address {
            street: 3,
            house: 7,
            flat,
        },
        housing: class,
        workplace: None,
        holders: vec![ActorId::Person(PersonId(1))],
        members: vec![PersonId(1)],
    }
}
pub(crate) fn build(class: HousingClass, tech: TechTier) -> Build {
    build_dwelling(
        class,
        tech,
        &DwellingClimate::default(),
        1,
        Some(5000),
        1.71,
    )
}

#[test]
fn geometry() {
    assert_eq!(capacity_of(Some(10.0)), Some(20));
    assert_eq!(capacity_of(Some(0.3)), Some(1));
    assert_eq!(capacity_of(None), None);
    assert!(
        (mean_city_trip_m(20_000) - 2312.97).abs() < 0.01,
        "{}",
        mean_city_trip_m(20_000)
    );
    assert!((settlement_area_km2(10.0) - 0.1681).abs() < 1e-12);
}

#[test]
fn flat_graph() {
    let cfg = SpaceConfig::default();
    let b = build(HousingClass::Flat, TechTier::Modern);
    let m = build_places(
        WorldSeed(1),
        &hh(HousingClass::Flat, Some(9)),
        &site(5000, Some(TechTier::Modern)),
        None,
        &[],
        &b,
        &cfg,
    );
    for k in [
        "bld.s3.h7.f9.hall",
        "bld.s3.h7.f9.kitchen",
        "bld.s3.h7.f9.room0",
        "bld.s3.h7.stairs",
        "street.home",
    ] {
        assert!(m.has(k), "{k}");
    }
    assert!(m.graph.check().is_ok(), "{:?}", m.graph.check());
    assert!(m.graph.is_connected());
    // flat 9, 4 per floor -> floor 2 -> climb = 2 floor_m
    let hall = m.get("bld.s3.h7.f9.hall").unwrap();
    let st = m.get("bld.s3.h7.stairs").unwrap();
    let l = link_between(&m.graph, hall, st).unwrap();
    assert_eq!(l.kind, LinkKind::Stairs);
    assert!((l.length_m.unwrap() - 2.0 * b.floor_m).abs() < 1e-9);
    assert_eq!(m.graph.home, Some(hall));
    // a village shop exists for a town
    assert!(m.has("pub.shop"));
}

/// REQ-SPACE-2, 3, 5 (DECISIONS 61): the natural key is in 'key' and no display name is made up, the
/// address is typed, and a room belongs to the entry of its dwelling, the entry to the stairs.
#[test]
fn places_carry_key_address_and_parent() {
    let cfg = SpaceConfig::default();
    for (class, flat, entry, stairs) in [
        (HousingClass::Flat, Some(9), "bld.s3.h7.f9.hall", true),
        (HousingClass::RoomInFlat, Some(9), "bld.s3.h7.f9.hall", true),
        (HousingClass::Dorm, Some(9), "bld.s3.h7.f9.hall", true),
        (HousingClass::House, None, "bld.s3.h7.hall", false),
        (HousingClass::RoomInHouse, None, "bld.s3.h7.hall", false),
    ] {
        let b = build(class, TechTier::Modern);
        let mut m = build_places(
            WorldSeed(1),
            &hh(class, flat),
            &site(5000, Some(TechTier::Modern)),
            None,
            &[],
            &b,
            &cfg,
        );
        // a second dwelling of the same building shares its stairs
        let next = Address {
            street: 3,
            house: if stairs { 7 } else { 8 },
            flat: flat.map(|f| f + 1),
        };
        let e2 = add_dwelling(&mut m, &next, class, &[], &b, &cfg).unwrap();
        assert!(m.graph.check().is_ok(), "{class:?} {:?}", m.graph.check());
        assert!(
            m.graph.places.iter().all(|p| p.name.is_none()
                && m.get(&p.key) == Some(p.id)
                && m.key_of(p.id) == Some(p.key.as_str())),
            "{class:?}"
        );
        let addr = Address {
            street: 3,
            house: 7,
            flat,
        };
        let entry = m.get(entry).unwrap();
        let up = if stairs {
            m.get("bld.s3.h7.stairs")
        } else {
            None
        };
        assert_eq!(m.place(entry).unwrap().parent, up, "{class:?}");
        assert_eq!(m.place(e2).unwrap().parent, up, "{class:?}");
        assert_eq!(
            m.place(m.get("street.home").unwrap()).unwrap().address,
            None
        );
        if let Some(s) = up {
            let s = m.place(s).unwrap();
            assert_eq!(
                (s.address, s.parent),
                (Some(addr.building()), None),
                "{class:?}"
            );
        }
        let room = m
            .place(m.get(&format!("{}.room0", addr.base_key())).unwrap())
            .unwrap();
        assert_eq!(
            (room.address, room.parent),
            (Some(addr), Some(entry)),
            "{class:?}"
        );
    }
}

/// DECISIONS 61: the ids of places and doors come from the literal s09 key texts ("bld.s3.h7..."), not
/// from the text form of the address ("s3.h7..."), so the typed address moves no id. Every room of
/// every flat, added later or not, is under its own hall, and the halls are under the shared stairs.
#[test]
fn ids_come_from_the_literal_keys_and_flats_hang_on_the_stairs() {
    let cfg = SpaceConfig::default();
    let b = build(HousingClass::Flat, TechTier::Modern);
    let mut m = build_places(
        WorldSeed(1),
        &hh(HousingClass::Flat, Some(9)),
        &site(5000, Some(TechTier::Modern)),
        None,
        &[],
        &b,
        &cfg,
    );
    add_dwelling(
        &mut m,
        &Address {
            street: 3,
            house: 7,
            flat: Some(2),
        },
        HousingClass::Flat,
        &[],
        &b,
        &cfg,
    )
    .unwrap();
    // the street number of a key is taken modulo 100 000
    add_dwelling(
        &mut m,
        &Address {
            street: 100_004,
            house: 1,
            flat: None,
        },
        HousingClass::House,
        &[],
        &b,
        &cfg,
    )
    .unwrap();
    assert!(m.graph.check().is_ok(), "{:?}", m.graph.check());

    let k = Keyer::new(
        WorldSeed(1),
        SiteId {
            cell: CellId(7),
            nth: 0,
        },
        None,
    );
    for key in [
        "street.home",
        "pub.shop",
        "bld.s3.h7.stairs",
        "bld.s3.h7.f9.hall",
        "bld.s3.h7.f9.room0",
        "bld.s3.h7.f2.kitchen",
        "street.bld_s4_h1",
        "bld.s4.h1.hall",
        "bld.s4.h1.yard",
    ] {
        assert_eq!(m.get(key), Some(k.place(key)), "{key}");
        assert_eq!(m.key_of(k.place(key)), Some(key));
    }
    assert!(m.graph.places.iter().all(|p| p.id == k.place(&p.key)));
    for key in [
        "door.pub.shop",
        "door.bld.s3.h7.stairs.street",
        "door.bld.s3.h7.f9.hall.stairs",
        "door.bld.s3.h7.f9.room0.street",
        "door.bld.s3.h7.f2.hall.kitchen",
        "door.bld.s4.h1.yard.street",
    ] {
        assert!(m.graph.door(k.door(key)).is_ok(), "{key}");
    }

    for flat in ["bld.s3.h7.f9", "bld.s3.h7.f2"] {
        let hall = m.get(&format!("{flat}.hall")).unwrap();
        let rooms: Vec<&Place> = m
            .graph
            .places
            .iter()
            .filter(|p| p.key.starts_with(&format!("{flat}.")) && p.id != hall)
            .collect();
        assert!(rooms.len() >= 2, "{flat}: a kitchen and a room");
        assert!(rooms.iter().all(|p| p.parent == Some(hall)), "{flat}");
        assert_eq!(
            m.place(hall).unwrap().parent,
            m.get("bld.s3.h7.stairs"),
            "{flat}"
        );
    }
    assert_eq!(m.place(k.place("bld.s3.h7.stairs")).unwrap().parent, None);
}

#[test]
fn flat_entrance_is_hall_stairs() {
    let cfg = SpaceConfig::default();
    let b = build(HousingClass::Flat, TechTier::Modern);
    let m = build_places(
        WorldSeed(1),
        &hh(HousingClass::Flat, Some(9)),
        &site(5000, Some(TechTier::Modern)),
        None,
        &[],
        &b,
        &cfg,
    );
    let hall = m.get("bld.s3.h7.f9.hall").unwrap();
    let room0 = m.get("bld.s3.h7.f9.room0").unwrap();
    let st = m.get("bld.s3.h7.stairs").unwrap();
    let entry = link_between(&m.graph, hall, st).unwrap().door_id.unwrap();
    let inner_link = link_between(&m.graph, hall, room0).unwrap().clone();
    let inner = inner_link.door_id.unwrap();
    assert_eq!(crate::doors::scene_link(&m, hall), Some(entry));
    assert!(m.entrances.contains(&entry) && m.sealed_entrances.contains(&entry));
    assert!(!m.entrances.contains(&inner));
    // the inner room door keeps its drawn fallback with a gap, not the 30 dB entrance norm
    let d = m.graph.doors.iter().find(|x| x.id == inner).unwrap();
    let sealed = m.sealed_entrances.contains(&inner);
    let (db, gap) = crate::doors::sound_loss_db(&inner_link, Some(d), sealed, Some(&b));
    assert_eq!(db, d.sound_loss_db);
    assert!(gap.is_some());
    assert!((db - crate::doors::DWELLING_DOOR_DB).abs() > 1e-9);
}

#[test]
fn house_hall_yard_is_scene_door_but_not_sealed() {
    let cfg = SpaceConfig::default();
    let b = build(HousingClass::House, TechTier::Modern);
    let m = build_places(
        WorldSeed(1),
        &hh(HousingClass::House, None),
        &site(5000, Some(TechTier::Modern)),
        None,
        &[],
        &b,
        &cfg,
    );
    let hall = m
        .get("bld.s3.h7.hall")
        .or_else(|| {
            m.graph
                .places
                .iter()
                .find(|p| p.key.ends_with(".hall"))
                .map(|p| p.id)
        })
        .unwrap();
    let yard = m
        .graph
        .places
        .iter()
        .find(|p| p.key.ends_with(".yard"))
        .map(|p| p.id)
        .unwrap();
    let d = link_between(&m.graph, hall, yard).unwrap().door_id.unwrap();
    assert_eq!(crate::doors::scene_link(&m, hall), Some(d));
    assert!(!m.sealed_entrances.contains(&d));
}

#[test]
fn bus_only_station_keeps_key() {
    let cfg = SpaceConfig::default();
    let b = build(HousingClass::House, TechTier::Medieval);
    let h = hh(HousingClass::House, None);
    let m = build_places(
        WorldSeed(1),
        &h,
        &site(5000, Some(TechTier::Modern)),
        None,
        &[],
        &b,
        &cfg,
    );
    let p = m.place(m.get("pub.station").unwrap()).unwrap();
    let stop = p.tags.iter().any(|t| t.as_str() == tags::STOP);
    assert_eq!(stop, !m.modes.contains(&TransportMode::Train));
    assert!(!m.has("pub.stop"));
}

#[test]
fn public_places_by_kind() {
    let cfg = SpaceConfig::default();
    let b = build(HousingClass::House, TechTier::Medieval);
    let h = hh(HousingClass::House, None);
    let v = build_places(
        WorldSeed(1),
        &h,
        &site(500, Some(TechTier::Medieval)),
        None,
        &[],
        &b,
        &cfg,
    );
    assert!(v.has("pub.shop"));
    let ham = build_places(
        WorldSeed(1),
        &h,
        &site(50, Some(TechTier::Medieval)),
        None,
        &[],
        &b,
        &cfg,
    );
    assert!(!ham.has("pub.shop"));
    let wild = build_places(
        WorldSeed(1),
        &h,
        &site(0, Some(TechTier::Medieval)),
        None,
        &[],
        &b,
        &cfg,
    );
    assert!(!wild.has("pub.shop"));
    let bus = build_places(
        WorldSeed(1),
        &h,
        &site(5000, Some(TechTier::Modern)),
        None,
        &[],
        &b,
        &cfg,
    );
    assert!(bus.has("pub.station"), "modern has trains");
    // no water on land without a grid -> no pier
    assert!(!bus.has("pub.pier"));
    let mut sea = site(5000, Some(TechTier::Modern));
    sea.is_land = false;
    let p = build_places(WorldSeed(1), &h, &sea, None, &[], &b, &cfg);
    assert!(p.has("pub.pier") && p.has("water.0"));
}

#[test]
fn same_building_shares_stairs() {
    let cfg = SpaceConfig::default();
    let b = build(HousingClass::Flat, TechTier::Modern);
    let mut m = build_places(
        WorldSeed(1),
        &hh(HousingClass::Flat, Some(1)),
        &site(5000, Some(TechTier::Modern)),
        None,
        &[],
        &b,
        &cfg,
    );
    let st = m.get("bld.s3.h7.stairs").unwrap();
    let before = m
        .graph
        .links
        .iter()
        .filter(|l| {
            (l.a == st || l.b == st)
                && m.place(l.other(st).unwrap()).unwrap().kind == PlaceKind::Street
        })
        .count();
    let e = add_dwelling(
        &mut m,
        &Address {
            street: 3,
            house: 7,
            flat: Some(2),
        },
        HousingClass::Flat,
        &[],
        &b,
        &cfg,
    )
    .unwrap();
    let after = m
        .graph
        .links
        .iter()
        .filter(|l| {
            (l.a == st || l.b == st)
                && m.place(l.other(st).unwrap()).unwrap().kind == PlaceKind::Street
        })
        .count();
    assert_eq!(before, after);
    assert_eq!(before, 1);
    assert_eq!(
        m.graph
            .places
            .iter()
            .filter(|p| p.key.ends_with(".stairs"))
            .count(),
        1
    );
    assert_eq!(
        add_dwelling(
            &mut m,
            &Address {
                street: 3,
                house: 7,
                flat: Some(2)
            },
            HousingClass::Flat,
            &[],
            &b,
            &cfg
        ),
        Ok(e),
        "idempotent"
    );
    // a new building gets its own street
    add_dwelling(
        &mut m,
        &Address {
            street: 4,
            house: 1,
            flat: None,
        },
        HousingClass::House,
        &[],
        &b,
        &cfg,
    )
    .unwrap();
    assert!(m.has("street.bld_s4_h1"));
    assert!(m.graph.check().is_ok());
    assert!(m.graph.is_connected());
}

/// Stairs without a street are an error and no made-up street: neither the place 0 nor "street.home",
/// onto which the building does not open. The refused call adds nothing.
#[test]
fn stairs_without_a_street_take_no_new_flat() {
    let cfg = SpaceConfig::default();
    let b = build(HousingClass::Flat, TechTier::Modern);
    let mut m = build_places(
        WorldSeed(1),
        &hh(HousingClass::Flat, Some(1)),
        &site(5000, Some(TechTier::Modern)),
        None,
        &[],
        &b,
        &cfg,
    );
    let st = m.get("bld.s3.h7.stairs").unwrap();
    let street = m.get("street.home").unwrap();
    m.graph.links.retain(|l| l.other(st) != Some(street));
    let size = (
        m.graph.places.len(),
        m.graph.links.len(),
        m.graph.doors.len(),
    );
    let r = add_dwelling(
        &mut m,
        &Address {
            street: 3,
            house: 7,
            flat: Some(2),
        },
        HousingClass::Flat,
        &[],
        &b,
        &cfg,
    );
    assert_eq!(r, Err(SpaceError::NoStreet("bld.s3.h7.stairs".into())));
    assert_eq!(
        (
            m.graph.places.len(),
            m.graph.links.len(),
            m.graph.doors.len()
        ),
        size
    );
}

#[test]
fn paths() {
    let cfg = SpaceConfig::default();
    let b = build(HousingClass::Flat, TechTier::Modern);
    let m = build_places(
        WorldSeed(1),
        &hh(HousingClass::Flat, Some(1)),
        &site(5000, Some(TechTier::Modern)),
        None,
        &[],
        &b,
        &cfg,
    );
    let room = m.get("bld.s3.h7.f1.room0").unwrap();
    let street = m.get("street.home").unwrap();
    let p = path(&m.graph, room, street, &m.path_opts(false)).unwrap();
    assert!(
        p.iter().all(|i| m.graph.links[*i].kind != LinkKind::Window),
        "no window links"
    );
    let kinds: Vec<LinkKind> = p.iter().map(|i| m.graph.links[*i].kind).collect();
    assert_eq!(
        kinds,
        vec![LinkKind::Door, LinkKind::Stairs, LinkKind::Door],
        "room -> hall -> stairs -> street"
    );
    let pw = path(&m.graph, room, street, &m.path_opts(true)).unwrap();
    assert_eq!(pw.len(), 1);
    assert_eq!(
        path(&m.graph, room, room, &m.path_opts(false)),
        Some(vec![])
    );
    assert_eq!(neighbors(&m.graph, room).len(), 2);
    assert_eq!(
        place_of_address(
            &m,
            &Address {
                street: 3,
                house: 7,
                flat: Some(1)
            }
        ),
        m.get("bld.s3.h7.f1.hall")
    );
    assert_eq!(
        place_of_address(
            &m,
            &Address {
                street: 3,
                house: 7,
                flat: None
            }
        ),
        m.get("bld.s3.h7.stairs")
    );
}

#[test]
fn grid_and_determinism() {
    let cfg = SpaceConfig::default();
    let mut tiles = vec![vec![Tile::Open; GRID]; GRID];
    for row in tiles.iter_mut().take(5) {
        for t in row.iter_mut() {
            *t = Tile::Sea;
        }
    }
    we_environ::terrain::lay_out(
        &mut tiles,
        SettlementKind::Village,
        we_core::rng::Stream::root(WorldSeed(3)),
        "t",
    );
    let b = build(HousingClass::House, TechTier::Medieval);
    let jobs = vec![
        Job {
            person: Some(PersonId(10)),
            workplace: WorkplaceRef {
                key: "smithy".into(),
                kind: PlaceKind::Work,
            },
        },
        Job {
            person: Some(PersonId(11)),
            workplace: WorkplaceRef {
                key: "market".into(),
                kind: PlaceKind::Market,
            },
        },
    ];
    let mut h = hh(HousingClass::House, None);
    h.workplace = Some(WorkplaceRef {
        key: "mill".into(),
        kind: PlaceKind::Work,
    });
    let st = site(800, Some(TechTier::Medieval));
    let a = build_places(WorldSeed(3), &h, &st, Some(&tiles), &jobs, &b, &cfg);
    let c = build_places(WorldSeed(3), &h, &st, Some(&tiles), &jobs, &b, &cfg);
    assert_eq!(
        serde_json::to_string(&a).unwrap(),
        serde_json::to_string(&c).unwrap(),
        "I2 determinism"
    );
    assert!(a.graph.check().is_ok(), "{:?}", a.graph.check());
    assert!(a.graph.is_connected());
    assert!(a.has("water.0"));
    assert!(a.has("pub.pier"), "medieval boats on water");
    assert_eq!(a.work_of.get(&PersonId(10)), a.get("pub.smithy").as_ref());
    assert_eq!(a.work_of.get(&PersonId(1)), a.get("work.mill").as_ref());
    assert!(a.graph.links.iter().all(|l| l.a != l.b));
    for l in &a.graph.links {
        if l.kind == LinkKind::Window {
            assert_eq!(l.length_m, Some(0.0), "I3");
        }
    }
}

#[test]
fn grid_helpers() {
    let mut t = vec![vec![Tile::Open; 5]; 5];
    t[2][1] = Tile::House;
    t[2][2] = Tile::House;
    t[1][1] = Tile::Street;
    let c = components(&t, Tile::House);
    assert_eq!(c.len(), 1);
    assert_eq!(c[0].len(), 2);
    assert_eq!(front(&t, &c[0]), Some((1, 1)));
    let p = cell_path(&t, (0, 0), (1, 2), we_environ::consts::Medium::Land).unwrap();
    assert_eq!(*p.last().unwrap(), (1, 2), "target may be impassable");
    assert_eq!(cell_metres(&p), 30.0);
    assert!(cell_path(&t, (0, 0), (9, 9), we_environ::consts::Medium::Land).is_none());
}

#[test]
fn wild() {
    let cfg = SpaceConfig::default();
    assert!((sky_light(0.6, 0.55, 5.0) - 0.43836).abs() < 1e-5);
    assert!((sight_path_m(60.0, 50.0) - 44.64).abs() < 0.01);
    assert!((sight_path_m(70.0, 10.0) - 9.73).abs() < 0.01);
    let b = build(HousingClass::House, TechTier::Medieval);
    let mut m = build_places(
        WorldSeed(1),
        &hh(HousingClass::House, None),
        &site(50, Some(TechTier::Medieval)),
        None,
        &[],
        &b,
        &cfg,
    );
    let front = m.get("street.home").unwrap();
    let w = add_wild_places(
        &mut m,
        &BiomeKey::new("temperate_forest").unwrap(),
        0.6,
        front,
        &cfg,
    );
    assert_eq!(w.len(), 2);
    let field = m.place(m.get("field.0").unwrap()).unwrap();
    assert_eq!(field.hide_spots, Some(40));
    let forest = m.place(m.get("wild.forest").unwrap()).unwrap();
    assert_eq!(forest.hide_spots, Some(1344));
    assert!(add_wild_places(&mut m, &BiomeKey::new("ocean").unwrap(), 0.0, front, &cfg).is_empty());
    assert!(m.graph.check().is_ok());
}
