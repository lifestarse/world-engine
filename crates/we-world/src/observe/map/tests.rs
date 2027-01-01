//! Tests of the map: what it says of a house agrees with the ground it gives, and asking changes nothing.

use super::*;
use crate::control::ControlMode;
use crate::scene::fixture::{bare, people};
use std::collections::BTreeSet;

#[test]
fn every_house_stands_on_its_own_lot_with_its_door_to_a_street() {
    for seed in [3, 43] {
        let mut e = bare(seed, 12, |_| {});
        let c = e.attach(people(&e)[0], ControlMode::External).unwrap();
        let before = e.fingerprint().unwrap();
        let m = e.map(c).unwrap();
        assert_eq!(e.map(c).unwrap(), m);
        assert_eq!(e.fingerprint().unwrap(), before);
        let g = m.ground.as_ref().expect("the ground");
        let tile = |x: usize, y: usize| g.legend[&g.tiles[y].chars().nth(x).unwrap()];
        let mut cells: BTreeSet<[usize; 2]> = g.market.iter().copied().collect();
        assert_eq!(cells.len(), 4);
        let mut houses = 0;
        for p in &m.places {
            assert_eq!(p.cell.is_none(), p.off.is_some(), "{p:?}");
            let (Some(cell), Some(door)) = (p.cell, p.door) else {
                continue;
            };
            assert!(cells.insert(cell), "two on one lot: {p:?}");
            let [x, y] = cell;
            assert!(matches!(tile(x, y), Tile::House | Tile::Yard), "{p:?}");
            let street = match door {
                "south" => tile(x, y - 1),
                "north" => tile(x, y + 1),
                "west" => tile(x - 1, y),
                _ => tile(x + 1, y),
            };
            assert_eq!(street, Tile::Street, "{p:?}");
            let Some(a) = p.address else { continue };
            let s = g.streets.iter().find(|s| s.number == a.street).unwrap();
            let line = if s.eastward { y } else { x };
            assert_eq!(line.abs_diff(s.line), 1, "{p:?} is not on {s:?}");
            let o = p.outside.expect("a house where people live has a size");
            assert!(o.width_m <= g.cell_m && o.depth_m <= g.cell_m, "{o:?}");
            assert!(o.ridge_m >= o.eaves_m && o.eaves_m > 1.0, "{o:?}");
            assert!(p.walls.is_some() && p.roof.is_some() && !p.windows.is_empty());
            houses += 1;
        }
        assert!(houses > 1, "seed {seed}: {houses}");
        // The lengths people walk by are not those of this ground: the answer says so and gives none.
        assert!(m.unknown.iter().any(|u| u.contains("roads")));
        assert!(!serde_json::to_string(&m).unwrap().contains("length_m"));
    }
}
