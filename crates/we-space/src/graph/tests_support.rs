use super::*;
use we_core::id::CellId;
use we_environ::dwelling::{build_dwelling, DwellingClimate};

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

pub(crate) fn plain(id: u64, kind: PlaceKind, area: Option<f64>) -> Place {
    Place {
        id: PlaceId(id),
        key: format!("p{id}"),
        kind,
        name: None,
        capacity: capacity_of(area),
        light: light_of(kind),
        medium: PlaceMedium::Land,
        cell: None,
        hide_spots: None,
        cover: None,
        area_m2: area,
        parent: None,
        address: None,
        tags: vec![],
        sky_light: None,
        biome: None,
        sight_path_m: None,
    }
}

/// a -(street 50 m)- b -(door 50 m, open)- c.
pub(crate) fn two_link_graph() -> (PlaceGraph, PlaceId, PlaceId, DoorId) {
    let d = DoorId(77);
    let mut door = Door::new(d, DoorKind::Door, DoorState::Open);
    door.wood_g = Some(0.45);
    let g = PlaceGraph {
        seed: WorldSeed(1),
        settlement: SiteId {
            cell: CellId(0),
            nth: 0,
        },
        places: vec![
            plain(1, PlaceKind::Street, Some(100.0)),
            plain(2, PlaceKind::Street, Some(100.0)),
            plain(3, PlaceKind::Room, Some(20.0)),
        ],
        links: vec![
            Link {
                a: PlaceId(1),
                b: PlaceId(2),
                kind: LinkKind::Street,
                length_m: Some(50.0),
                door_id: None,
            },
            Link {
                a: PlaceId(2),
                b: PlaceId(3),
                kind: LinkKind::Door,
                length_m: Some(50.0),
                door_id: Some(d),
            },
        ],
        doors: vec![door],
        home: None,
        work: None,
    };
    (g, PlaceId(1), PlaceId(3), d)
}
