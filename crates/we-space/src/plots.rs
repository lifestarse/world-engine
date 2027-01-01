//! \[NEW\] The plan of a village on its ground: which cells are lots, what street and number each has, where the market is
//! and where its trades work.
//!
//! An address is a place: the street is the number of its line on the ground (the streets that run west to east from the
//! south, then those that run south to north from the west), the house number is how far along it the lot lies and on
//! which side. So a lot has its number whether anybody lives there or not, nobody's number changes when a neighbour comes,
//! and two houses cannot have one lot without having one address. A lot at a corner is counted to the street that runs west
//! to east \[A\]: it has one door, and either street would do.
//!
//! The houses of the layout stand from the beginning (`ready`). When all are lived in, the village builds on the yards
//! along its streets (`spare`), the one nearest to the crossing first: infill. When those are full too, it has no lot left.
use crate::graph::{centre_key, nearest, steps_from, CellXy};
use crate::ids::DOMAIN_PICK;
use std::collections::{BTreeMap, BTreeSet};
use we_contracts::space::Address;
use we_core::rng::{KeyPart, Stream};
use we_environ::consts::{Medium, Tile, GRID};
use we_environ::terrain::{Ground, StreetGrid};

/// A lot: one cell of the ground beside a street.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Lot {
    pub address: Address,
    pub cell: CellXy,
    /// The cell of its street the door opens to.
    pub door: CellXy,
    /// Steps from the crossing to `door`.
    pub steps: u32,
}

/// The plan of a village.
#[derive(Clone, Debug, PartialEq)]
pub struct SettlementPlan {
    pub ground: Ground,
    /// Where two streets meet, the nearest to the middle of the ground; where none meet, the street cell nearest to it.
    pub crossing: Option<CellXy>,
    /// The four cells of the market at the crossing; empty when water leaves no corner of it free.
    pub market: Vec<CellXy>,
    /// The water nearest to the crossing, over land; None = none on this ground.
    pub water: Option<CellXy>,
    lots: BTreeMap<Address, Lot>,
    ready: Vec<Address>,
    spare: Vec<Address>,
    works: BTreeMap<String, Lot>,
}

/// The lot a cell is, if it lies beside a street that `steps` reaches.
fn lot_at(
    tiles: &[Vec<Tile>],
    lines: &StreetGrid,
    steps: &BTreeMap<CellXy, u32>,
    (x, y): CellXy,
) -> Option<Lot> {
    let rows = |to: usize| (0..to).filter(|y| lines.on_row(*y)).count();
    let columns = |to: usize| (0..to).filter(|x| lines.on_column(*x)).count();
    // The street to the south, north, west, east of it, and on which side of that street the lot lies.
    [
        (Some(x), y.checked_sub(1), true, 0),
        (Some(x), Some(y + 1), true, 1),
        (x.checked_sub(1), Some(y), false, 0),
        (Some(x + 1), Some(y), false, 1),
    ]
    .into_iter()
    .find_map(|(sx, sy, along_row, side)| {
        let door = (sx?, sy?);
        let line = if along_row {
            lines.on_row(door.1)
        } else {
            lines.on_column(door.0)
        };
        if !line || tiles.get(door.1)?.get(door.0) != Some(&Tile::Street) {
            return None;
        }
        let (street, along) = if along_row {
            (rows(door.1), x)
        } else {
            (rows(tiles.len()) + columns(door.0), y)
        };
        let address = Address {
            street: street as u32,
            house: (2 * along + side + 1) as u32,
            flat: None,
        };
        Some(Lot {
            address,
            cell: (x, y),
            door,
            steps: *steps.get(&door)?,
        })
    })
}

/// The corner of the crossing where the market is: two cells by two, all of them land and none a street.
fn market_at(tiles: &[Vec<Tile>], (x, y): CellXy) -> Vec<CellXy> {
    let beside = |c: usize, up: bool| match up {
        true => Some([c + 1, c + 2]),
        false => Some([c.checked_sub(1)?, c.checked_sub(2)?]),
    };
    let free = |(x, y): &CellXy| {
        let t = tiles.get(*y).and_then(|r| r.get(*x));
        matches!(t, Some(Tile::House | Tile::Yard))
    };
    [(true, true), (false, true), (true, false), (false, false)]
        .into_iter()
        .filter_map(|(east, north)| Some((beside(x, east)?, beside(y, north)?)))
        .map(|(xs, ys)| ys.into_iter().flat_map(|y| xs.map(|x| (x, y))).collect())
        .find(|cells: &Vec<CellXy>| cells.iter().all(free))
        .unwrap_or_default()
}

impl SettlementPlan {
    /// The plan on a ground that is laid out already (`terrain::read_ground`). Every trade of `works` has a lot of its own
    /// among the yards nearest to the crossing, whether anybody does it now or not: else a new smith would move the baker.
    /// Which of them is nearer is drawn, nothing says it \[A\].
    pub fn on(
        mut ground: Ground,
        works: &[&str],
        rng: Stream,
        key: impl KeyPart + Copy,
    ) -> SettlementPlan {
        let crossing = ground
            .streets
            .and_then(|lines| {
                let ways = (0..GRID).filter(|y| lines.on_row(*y));
                ways.flat_map(|y| (0..GRID).map(move |x| (x, y)))
                    .filter(|(x, y)| {
                        lines.on_column(*x) && ground.tile(*x, *y) == Some(Tile::Street)
                    })
                    .min_by_key(|c| centre_key(*c))
            })
            .or_else(|| nearest(&ground.tiles, &[Tile::Street]));
        let market = crossing.map_or_else(Vec::new, |c| market_at(&ground.tiles, c));
        for (x, y) in &market {
            ground.tiles[*y][*x] = Tile::Open;
        }
        let steps = crossing.map(|c| steps_from(&ground.tiles, c, Medium::Land));
        let steps = steps.unwrap_or_default();
        let wet = |(x, y): &CellXy| ground.tile(*x, *y).is_some_and(Tile::is_water);
        let water = steps
            .iter()
            .filter(|(c, _)| wet(c))
            .min_by_key(|(c, n)| (**n, c.1, c.0))
            .map(|(c, _)| *c);
        let mut all: Vec<(bool, Lot)> = Vec::new();
        if let Some(lines) = ground.streets {
            for (y, row) in ground.tiles.iter().enumerate() {
                for (x, t) in row.iter().enumerate() {
                    if matches!(t, Tile::House | Tile::Yard) {
                        let lot = lot_at(&ground.tiles, &lines, &steps, (x, y));
                        all.extend(lot.map(|l| (*t == Tile::House, l)));
                    }
                }
            }
        }
        all.sort_by_key(|(_, l)| (l.steps, l.address));
        let (houses, yards): (Vec<_>, Vec<_>) = all.into_iter().partition(|(house, _)| *house);
        let draw = rng.domain(DOMAIN_PICK).sub(key);
        let names: BTreeSet<&str> = works.iter().copied().collect();
        let mut trades: Vec<(f64, &str)> = names
            .into_iter()
            .map(|w| (draw.unit(("trade", w)), w))
            .collect();
        trades.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(b.1)));
        let mut yards = yards.into_iter().map(|(_, l)| l);
        let works = trades
            .into_iter()
            .zip(yards.by_ref())
            .map(|((_, w), l)| (w.to_string(), l))
            .collect();
        let yards: Vec<Lot> = yards.collect();
        let mut ready: Vec<Address> = houses.iter().map(|(_, l)| l.address).collect();
        ready.sort_unstable();
        SettlementPlan {
            ground,
            crossing,
            market,
            water,
            spare: yards.iter().map(|l| l.address).collect(),
            lots: (houses.into_iter().map(|(_, l)| l))
                .chain(yards)
                .map(|l| (l.address, l))
                .collect(),
            ready,
            works,
        }
    }

    /// The houses that stand from the beginning, by address.
    pub fn ready(&self) -> &[Address] {
        &self.ready
    }

    /// Those of one street.
    pub fn ready_on(&self, street: u32) -> &[Address] {
        let to = |s: u32| self.ready.partition_point(|a| a.street < s);
        &self.ready[to(street)..to(street + 1)]
    }

    /// The lot of an address people can live at. None = the plan has no such lot, or a trade has it.
    pub fn lot(&self, a: &Address) -> Option<&Lot> {
        self.lots.get(a)
    }

    /// The lot a trade works on.
    pub fn work(&self, trade: &str) -> Option<&Lot> {
        self.works.get(trade)
    }

    /// The first lot that is not `taken`: `a` itself, then the next houses of its street and those of the following
    /// streets, all around; then the yard nearest to the crossing. None = the village has no lot left.
    pub fn free(&self, a: &Address, taken: impl Fn(&Address) -> bool) -> Option<Address> {
        let (before, after) = self.ready.split_at(self.ready.partition_point(|r| r < a));
        let own = self.lots.get(a).map(|l| &l.address);
        own.into_iter()
            .chain(after)
            .chain(before)
            .chain(&self.spare)
            .find(|a| !taken(a))
            .copied()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use we_core::id::WorldSeed;
    use we_environ::consts::SettlementKind;
    use we_environ::terrain::lay_out;

    const TRADES: [&str; 3] = ["baker", "potter", "smith"];

    fn plan(seed: u64, wet: impl Fn(usize, usize) -> bool) -> SettlementPlan {
        let rng = Stream::root(WorldSeed(seed));
        let mut g = Ground {
            tiles: vec![vec![Tile::Open; GRID]; GRID],
            biomes: Vec::new(),
            elev_m: None,
            streets: None,
            t_c: 10.0,
            day_h: None,
            real: false,
            kind: SettlementKind::Village,
        };
        for (y, row) in g.tiles.iter_mut().enumerate() {
            for (x, t) in row.iter_mut().enumerate().filter(|(x, _)| wet(*x, y)) {
                *t = if x % 2 == 0 { Tile::Lake } else { Tile::Sea };
            }
        }
        g.streets = lay_out(&mut g.tiles, g.kind, rng, 1u32);
        SettlementPlan::on(g, &TRADES, rng, 1u32)
    }

    fn everybody(p: &SettlementPlan) -> Vec<Address> {
        p.ready.iter().chain(&p.spare).copied().collect()
    }

    /// A lot lies on land beside a street that leads to the crossing, and its door opens to that street.
    #[test]
    fn a_lot_is_land_with_a_door_to_its_street() {
        for seed in 0..12 {
            for shore in [0, 15] {
                let p = plan(seed, |x, _| x < shore);
                assert!(p.ready.len() > 30, "{shore} {seed}: {}", p.ready.len());
                for a in everybody(&p) {
                    let l = p.lot(&a).expect("a lot");
                    let on = p.ground.tile(l.cell.0, l.cell.1);
                    assert!(
                        matches!(on, Some(Tile::House | Tile::Yard)),
                        "{seed} {a}: {on:?}"
                    );
                    let before = p.ground.tile(l.door.0, l.door.1);
                    assert_eq!(before, Some(Tile::Street), "{seed} {a}");
                    let off = l.cell.0.abs_diff(l.door.0) + l.cell.1.abs_diff(l.door.1);
                    assert_eq!(off, 1, "{seed} {a}");
                }
            }
        }
    }

    /// No two addresses share a cell, and none has the market or the lot of a trade.
    #[test]
    fn a_lot_has_one_owner() {
        for seed in 0..12 {
            let p = plan(seed, |_, _| false);
            assert_eq!((p.market.len(), p.works.len()), (4, TRADES.len()));
            let mut cells: BTreeSet<CellXy> = p.market.iter().copied().collect();
            let trades: Vec<Lot> = p.works.values().copied().collect();
            let homes = everybody(&p);
            let homes = homes.iter().map(|a| p.lot(a).expect("a lot").cell);
            for c in trades.iter().map(|l| l.cell).chain(homes) {
                assert!(cells.insert(c), "seed {seed}: {c:?} twice");
            }
            for l in trades {
                assert_eq!(p.lot(&l.address), None, "nobody lives where a trade works");
            }
        }
    }

    /// The village fills its houses first, then its yards from the crossing outward, and then it is full.
    #[test]
    fn a_full_village_has_no_lot_left() {
        let p = plan(3, |_, _| false);
        let mut taken = BTreeSet::new();
        let start = p.ready[p.ready.len() / 2];
        while let Some(a) = p.free(&start, |a| taken.contains(a)) {
            assert!(taken.insert(a));
            assert_eq!(
                taken.len() <= p.ready.len(),
                p.ready.contains(&a),
                "a yard is built on only when no house stands empty"
            );
        }
        assert_eq!(taken.len(), p.ready.len() + p.spare.len());
        let steps = p.spare.iter().map(|a| p.lot(a).expect("a lot").steps);
        assert!(steps.is_sorted());
    }

    /// Water without land: no lots, and nothing is made up.
    #[test]
    fn where_there_is_no_land_there_is_no_lot() {
        let p = plan(1, |_, _| true);
        assert!(everybody(&p).is_empty() && p.market.is_empty() && p.crossing.is_none());
        let any = Address {
            street: 0,
            house: 1,
            flat: None,
        };
        assert_eq!(p.free(&any, |_| false), None);
        assert_eq!(p.work("smith"), None);
    }

    #[test]
    fn the_nearest_water_is_that_of_the_ground() {
        assert_eq!(plan(1, |_, _| false).water, None);
        let at = plan(1, |x, _| x < 5).water.expect("the lake");
        assert_eq!(at.0, 4);
    }
}
