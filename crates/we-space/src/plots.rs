//! \[NEW\] The plan of a village on its ground: which cells are lots, what street and number each has, where the market is
//! and where its trades work.
//!
//! An address is a place: the street is the number of its line on the ground (the streets that run west to east from the
//! south, then those that run south to north from the west), the house number is how far along it the lot lies and on
//! which side. So a lot has its number whether anybody lives there or not, nobody's number changes when a neighbour comes,
//! and two houses cannot have one lot without having one address. A lot at a corner is counted to the street that runs west
//! to east \[A\]: it has one door, and either street would do.
//!
//! The streets are roads with lengths: they are cut where two of them cross and where a door opens (`streets_to`), so that the
//! way between two doors is as long as the ground between them, and who lives next door is next door. Where they run out of
//! the ground the country begins, and its fields and woods.
//!
//! The houses of the layout stand from the beginning (`ready`). When all are lived in, the village builds on the yards
//! along its streets (`spare`), the one nearest to the crossing first: infill. When those are full too, it has no lot left.
use crate::graph::{centre_key, nearest, steps_from, CellXy, CENTRE};
use crate::ids::DOMAIN_PICK;
use std::collections::{BTreeMap, BTreeSet};
use we_contracts::space::Address;
use we_core::id::PlaceId;
use we_core::math;
use we_core::rng::{KeyPart, Stream};
use we_environ::consts::{Medium, Tile, CELL_M, GRID};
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

/// The way from the streets of a village to its water.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Shore {
    /// The street cell it leaves the streets at.
    pub from: CellXy,
    pub m: f64,
}

/// The streets of a village as far as some doors need them: the cells where two cross or a door opens, and the ways between
/// them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StreetNet {
    pub cells: BTreeSet<CellXy>,
    pub ways: Vec<StreetWay>,
}

/// A way between two cells of a street, or over land where no street joins them.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct StreetWay {
    pub a: CellXy,
    pub b: CellXy,
    pub m: f64,
    pub street: bool,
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
    /// The way to the nearest water, on this ground or beyond it; None = nobody knows where it is.
    pub shore: Option<Shore>,
    /// Steps from the crossing to every cell of a street that can be reached.
    streets: BTreeMap<CellXy, u32>,
    /// The places the cells of the streets are, where they have been given names.
    named: BTreeMap<PlaceId, CellXy>,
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
        let paved = |(x, y): &CellXy| ground.tile(*x, *y) == Some(Tile::Street);
        let streets: BTreeMap<CellXy, u32> = (steps.iter())
            .filter(|(c, _)| paved(c))
            .map(|(c, n)| (*c, *n))
            .collect();
        let shore = water.and_then(|w| {
            let off = steps_from(&ground.tiles, w, Medium::Land);
            let way = |c: &CellXy| Some((*off.get(c)?, c.1, c.0));
            let (n, y, x) = streets.keys().filter_map(way).min()?;
            Some(Shore {
                from: (x, y),
                m: f64::from(n) * CELL_M,
            })
        });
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
            shore,
            streets,
            named: BTreeMap::new(),
            spare: yards.iter().map(|l| l.address).collect(),
            lots: (houses.into_iter().map(|(_, l)| l))
                .chain(yards)
                .map(|l| (l.address, l))
                .collect(),
            ready,
            works,
        }
    }

    /// The same plan with the water that lies beyond its ground, m to the east and to the north of its middle. People leave
    /// the village by the end of a street that makes the way from the crossing the shortest, and go on over the country.
    pub fn with_water_at(mut self, beyond: Option<(f64, f64)>) -> SettlementPlan {
        if self.shore.is_none() {
            self.shore = beyond.and_then(|(east, north)| {
                let off = |c: usize, mid: usize| (c as f64 - mid as f64) * CELL_M;
                let way =
                    |c: CellXy| math::hypot(east - off(c.0, CENTRE.0), north - off(c.1, CENTRE.1));
                let all = self
                    .ends()
                    .map(|(c, n)| (f64::from(n) * CELL_M + way(c), c));
                let (_, from) = all.min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)))?;
                let m = way(from);
                Some(Shore { from, m })
            });
        }
        self
    }

    /// The same plan with the place every cell of its streets is.
    pub fn with_names(mut self, id: impl Fn(CellXy) -> PlaceId) -> SettlementPlan {
        self.named = self.streets.keys().map(|c| (id(*c), *c)).collect();
        self
    }

    /// The cell of a street a place is; None = it is no street of this village.
    pub fn stretch(&self, place: PlaceId) -> Option<CellXy> {
        self.named.get(&place).copied()
    }

    /// Where the streets run out of the ground, with the steps from the crossing.
    fn ends(&self) -> impl Iterator<Item = (CellXy, u32)> + '_ {
        let edge = |c: usize| c == 0 || c + 1 == GRID;
        let all = self.streets.iter().map(|(c, n)| (*c, *n));
        all.filter(move |((x, y), _)| edge(*x) || edge(*y))
    }

    /// The end of a street nearest to the crossing and how far it is from there, m: there the built ground ends and the
    /// country begins.
    pub fn way_out(&self) -> Option<(CellXy, f64)> {
        let (c, n) = self.ends().min_by_key(|(c, n)| (*n, c.1, c.0))?;
        Some((c, f64::from(n) * CELL_M))
    }

    /// The streets between the crossing and these cells of them: cut where two cross and at every one of these cells. A
    /// crossing that leads to none of them is left out. Where water cuts a street off, the way goes over land.
    pub fn streets_to(&self, doors: &BTreeSet<CellXy>) -> StreetNet {
        let (Some(first), Some(lines)) = (self.crossing, self.ground.streets) else {
            return StreetNet::default();
        };
        let meets = |c: &CellXy| lines.on_row(c.1) && lines.on_column(c.0);
        let kept = |c: &CellXy| *c == first || doors.contains(c);
        let mut cells: BTreeSet<CellXy> = self.streets.keys().copied().collect();
        cells.retain(|c| kept(c) || meets(c));
        // Along a line from cell to cell, as long as all between them is street.
        let whole = |a: CellXy, b: CellXy| {
            let between = (a.1..=b.1).flat_map(|y| (a.0..=b.0).map(move |x| (x, y)));
            between.into_iter().all(|c| self.streets.contains_key(&c))
        };
        let mut joined: BTreeSet<(CellXy, CellXy)> = BTreeSet::new();
        for a in &cells {
            let east = cells.iter().filter(|b| b.1 == a.1 && b.0 > a.0);
            let north = cells.iter().filter(|b| b.0 == a.0 && b.1 > a.1);
            let next = [
                lines.on_row(a.1).then(|| east.min()).flatten(),
                lines.on_column(a.0).then(|| north.min()).flatten(),
            ];
            joined.extend(next.into_iter().flatten().map(|b| (*a, *b)));
        }
        joined.retain(|(a, b)| whole(*a, *b));
        loop {
            let ways = |c: &CellXy| joined.iter().filter(|(a, b)| a == c || b == c).count();
            let blind = cells.iter().find(|c| !kept(c) && ways(c) < 2).copied();
            let Some(blind) = blind else { break };
            cells.remove(&blind);
            joined.retain(|(a, b)| *a != blind && *b != blind);
        }
        let way = |(a, b): &(CellXy, CellXy)| StreetWay {
            a: *a,
            b: *b,
            m: (a.0.abs_diff(b.0) + a.1.abs_diff(b.1)) as f64 * CELL_M,
            street: true,
        };
        let mut ways: Vec<StreetWay> = joined.iter().map(way).collect();
        let mut apart = cells.clone();
        let mut start = Some(first);
        while let Some(from) = start {
            apart.remove(&from);
            let mut open = vec![from];
            while let Some(c) = open.pop() {
                for (a, b) in joined.iter().filter(|(a, b)| *a == c || *b == c) {
                    let n = if *a == c { *b } else { *a };
                    if apart.remove(&n) {
                        open.push(n);
                    }
                }
            }
            start = apart.iter().copied().min_by_key(|c| (self.streets[c], *c));
            ways.extend(start.map(|b| StreetWay {
                a: first,
                b,
                m: f64::from(self.streets[&b]) * CELL_M,
                street: false,
            }));
        }
        StreetNet { cells, ways }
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
        assert_eq!(
            (p.way_out(), p.streets_to(&BTreeSet::new())),
            (None, StreetNet::default())
        );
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
        let dry = plan(1, |_, _| false);
        assert_eq!((dry.water, dry.shore), (None, None));
        let p = plan(1, |x, _| x < 5);
        let at = p.water.expect("the lake");
        assert_eq!(at.0, 4);
        let s = p.shore.expect("the way to it");
        let off = at.0.abs_diff(s.from.0) + at.1.abs_diff(s.from.1);
        assert!(p.streets.contains_key(&s.from));
        assert_eq!(s.m, off as f64 * CELL_M);
        // What lies farther is not asked for.
        assert_eq!(p.clone().with_water_at(Some((900.0, 0.0))).shore, p.shore);
    }

    /// Water beyond the ground is as far as it is: the streets to their end, then over the country.
    #[test]
    fn water_beyond_the_ground_is_reached_from_the_end_of_a_street() {
        for (east, north) in [(900.0, 0.0), (0.0, -1500.0), (-2000.0, 1000.0)] {
            let p = plan(2, |_, _| false).with_water_at(Some((east, north)));
            let s = p.shore.expect("the way to it");
            let (x, y) = s.from;
            assert!([x, y].iter().any(|c| *c == 0 || *c == GRID - 1), "{s:?}");
            let all = math::hypot(east, north);
            let walked = f64::from(p.streets[&s.from]) * CELL_M + s.m;
            let (cx, cy) = p.crossing.expect("a crossing");
            let off = |c: usize, mid: usize| (c as f64 - mid as f64) * CELL_M;
            let straight = math::hypot(east - off(cx, CENTRE.0), north - off(cy, CENTRE.1));
            assert!(walked >= straight - 1e-6, "{walked} {straight}");
            assert!(walked < 1.5 * all + 410.0, "{walked} {all}");
        }
        assert_eq!(plan(2, |_, _| false).with_water_at(None).shore, None);
    }

    /// The shortest way between two cells of the net, m.
    fn far(net: &StreetNet, a: CellXy, b: CellXy) -> Option<f64> {
        let mut at = BTreeMap::from([(a, 0.0_f64)]);
        for _ in 0..net.cells.len() {
            for w in &net.ways {
                for (p, q) in [(w.a, w.b), (w.b, w.a)] {
                    if let Some(m) = at.get(&p).map(|m| m + w.m) {
                        let old = at.entry(q).or_insert(f64::INFINITY);
                        *old = old.min(m);
                    }
                }
            }
        }
        at.get(&b).copied()
    }

    /// The ways are those of the ground: every door is as far from the crossing as its steps say, and two doors on one
    /// stretch of street as far apart as they stand, those next to each other one cell.
    #[test]
    fn the_ways_between_doors_are_as_long_as_the_ground_between_them() {
        for (seed, wet) in [(0, 0), (1, 0), (2, 15), (5, 22)] {
            let p = plan(seed, |x, _| (x == 9 && wet > 0) || x < wet.min(3));
            let all: Vec<CellXy> = (everybody(&p).iter())
                .map(|a| p.lot(a).expect("a lot").door)
                .collect();
            let some: BTreeSet<CellXy> = all.iter().step_by(7).copied().collect();
            let net = p.streets_to(&some);
            assert!(some.is_subset(&net.cells));
            let first = p.crossing.expect("a crossing");
            for d in &some {
                let m = far(&net, first, *d).expect("a way");
                let steps = f64::from(p.streets[d]) * CELL_M;
                assert!(m >= steps, "{seed} {d:?}: {m} {steps}");
                if wet == 0 {
                    assert_eq!(m, steps, "{seed} {d:?}");
                }
            }
            let line = |a: &CellXy, b: &CellXy| a.1 == b.1 && p.ground.streets.unwrap().on_row(a.1);
            for a in &some {
                for b in some.iter().filter(|b| wet == 0 && line(a, b)) {
                    let m = a.0.abs_diff(b.0) as f64 * CELL_M;
                    assert_eq!(far(&net, *a, *b), Some(m), "{seed} {a:?} {b:?}");
                }
            }
        }
        // Nobody needs a street: the crossing alone, and no ways to nowhere but those round a block.
        let p = plan(1, |_, _| false);
        let net = p.streets_to(&BTreeSet::new());
        for c in net.cells.iter().filter(|c| Some(**c) != p.crossing) {
            let ways = net.ways.iter().filter(|w| w.a == *c || w.b == *c).count();
            assert!(ways >= 2, "{c:?}");
        }
    }
}
