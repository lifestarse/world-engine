//! The stores behind the shocks and the eruptions: strain in the stretches of the plate borders, melt under the vents, floods
//! of basalt. Each fills at the even pace of its planet, and a burst comes when its store has gathered what it spends. So a
//! stretch that has just broken is empty, and over the years as much goes out as came in.
//!
//! A store is cut into blocks of equal content. The bursts of a block are drawn from its number alone, so any time can be asked
//! for without what came before it.

use super::input::{PlanetInput, VolcanoKind};
use super::types::Kind;
use crate::physics::{
    self, Bursts, CALDERA_DRAWS, CHAMBER_KM3, FLOOD_GTC_PER_KM3, FLOOD_KM3_YR, FLOOD_MOST_KM3,
    THROWN_KM3_YR,
};
use std::collections::BTreeMap;
use we_core::rng::Stream;

/// Least quake of the schedule, magnitude; smaller ones belong to the sites.
pub const LEAST_MW: f64 = 6.5;
/// Least eruption of the schedule, VEI.
pub const LEAST_VEI: f64 = 4.0;
/// Least flood of basalt, Gt of carbon.
pub const LEAST_FLOOD_GTC: f64 = 1000.0;
/// A block holds this many of the largest bursts.
const BLOCK: f64 = 4.0;

/// The least burst of a kind the schedule knows, in its measure.
pub fn least(kind: Kind) -> f64 {
    match kind {
        Kind::Earthquake => LEAST_MW,
        Kind::Volcano => LEAST_VEI,
        Kind::Greenhouse => LEAST_FLOOD_GTC,
        _ => 0.0,
    }
}

/// Where a store lies.
#[derive(Clone, Debug, PartialEq)]
pub enum Place {
    /// A stretch of plate border that breaks as one: its segments in `PlanetInput::boundaries`.
    Fault(Vec<usize>),
    /// A vent of `PlanetInput::volcanoes`.
    Vent(usize),
    /// Heads of hot rock out of the deep, anywhere.
    Plume,
}

/// One store and what it spends.
#[derive(Clone, Debug, PartialEq)]
pub struct Store {
    pub place: Place,
    /// Fill a year and most of one burst: N m, or km3 of rock.
    pub law: Bursts,
    least: f64,
    /// Fill of the bursts above `least`, a year.
    spends: f64,
    /// What the store holds at the start of the world, of one block.
    ahead: f64,
}

/// One burst: when, Julian years since the world start, and what it spends.
pub type Burst = (f64, f64);

impl Store {
    fn new(place: Place, law: Bursts, least: f64, ahead: f64) -> Option<Store> {
        let spends = law.spent_above(least);
        (spends > 0.0).then_some(Store {
            place,
            law,
            least,
            spends,
            ahead,
        })
    }
    pub fn kind(&self) -> Kind {
        match self.place {
            Place::Fault(_) => Kind::Earthquake,
            Place::Vent(_) => Kind::Volcano,
            Place::Plume => Kind::Greenhouse,
        }
    }
    /// No burst of it is greater: the sizes of a block are stretched to spend it whole, by an eighth at most.
    pub fn never_above(&self) -> f64 {
        self.law.most * BLOCK / (BLOCK - 0.5)
    }
    fn block(&self) -> f64 {
        BLOCK * self.law.most
    }
    /// The block that is being spent at `t`.
    pub fn block_at(&self, t: f64) -> i64 {
        (t * self.spends / self.block() + self.ahead).floor() as i64
    }
    /// The bursts of one block in order of time; together they spend it whole.
    pub fn bursts(&self, seeds: Stream, index: i64) -> Vec<Burst> {
        let mut rng = seeds.sub(index).seq();
        let whole = self.block();
        let mut sizes = Vec::new();
        let mut sum = 0.0;
        loop {
            let s = self.law.size(self.least, rng.unit());
            // The last one goes to the block it fills better.
            if sum + 0.5 * s > whole {
                break;
            }
            sum += s;
            sizes.push(s);
        }
        let fits = whole / sum;
        let mut gone = 0.0;
        sizes
            .into_iter()
            .map(|s| {
                gone += s * fits;
                let t = ((index as f64 - self.ahead) * whole + gone) / self.spends;
                (t, (s * fits).max(self.least))
            })
            .collect()
    }
}

/// The size of a burst in the measure of its kind (magnitude, VEI, Gt of carbon).
pub fn measure(kind: Kind, size: f64) -> f64 {
    match kind {
        Kind::Earthquake => physics::mw_from_moment(size),
        Kind::Volcano => physics::vei_of_volume(size),
        Kind::Greenhouse => size * FLOOD_GTC_PER_KM3,
        _ => size,
    }
}
/// The inverse of [`measure`].
pub fn size_of(kind: Kind, x: f64) -> f64 {
    match kind {
        Kind::Earthquake => physics::moment_from_mw(x),
        Kind::Volcano => physics::vei_volume_km3(x),
        Kind::Greenhouse => x / FLOOD_GTC_PER_KM3,
        _ => x,
    }
}

/// The stretches of the plate borders: segments of one kind that follow each other, cut where no break runs on.
fn stretches(planet: &PlanetInput) -> Vec<Vec<usize>> {
    let b = &planet.boundaries;
    let end = |p: (f64, f64)| (p.0.to_bits(), p.1.to_bits());
    let mut from: BTreeMap<_, Vec<usize>> = BTreeMap::new();
    let mut into = BTreeMap::new();
    for (i, s) in b.iter().enumerate() {
        from.entry((s.kind, end(s.a))).or_default().push(i);
        into.insert((s.kind, end(s.b)), ());
    }
    let headed = |i: &usize| into.contains_key(&(b[*i].kind, end(b[*i].a)));
    // Those nothing leads into first; what is left then are rings.
    let (rest, heads): (Vec<usize>, Vec<usize>) = (0..b.len()).partition(headed);
    let mut used = vec![false; b.len()];
    let mut out = Vec::new();
    for start in heads.into_iter().chain(rest) {
        let mut at = Some(start).filter(|i| !used[*i]);
        let (mut run, mut long) = (Vec::new(), 0.0);
        while let Some(i) = at {
            used[i] = true;
            run.push(i);
            long += b[i].length_km;
            if long >= b[i].kind.unbroken_km(planet.heat_flow_w_m2) {
                out.push(std::mem::take(&mut run));
                long = 0.0;
            }
            at = from
                .get(&(b[i].kind, end(b[i].b)))
                .and_then(|next| next.iter().copied().find(|j| !used[*j]));
        }
        if !run.is_empty() {
            out.push(run);
        }
    }
    out
}

/// Every store of a planet.
pub fn stores(planet: &PlanetInput, seeds: Stream) -> Vec<Store> {
    let mut out = Vec::new();
    let mut push = |kind: Kind, place: Place, law: Bursts| {
        let ahead = seeds.sub(("ahead", out.len() as u64)).unit(0u8);
        out.extend(Store::new(place, law, size_of(kind, least(kind)), ahead));
    };
    for run in stretches(planet) {
        let of = |f: fn(&super::input::PlateBoundary) -> f64| -> f64 {
            run.iter().map(|i| f(&planet.boundaries[*i])).sum()
        };
        let law = Bursts {
            fills: of(|b| b.stores_nm_yr),
            most: planet.boundaries[run[0]]
                .kind
                .most_moment(of(|b| b.length_km), planet.heat_flow_w_m2),
        };
        push(Kind::Earthquake, Place::Fault(run), law);
    }
    // The melt of the planet goes where it can come up.
    let melt = planet.volcanism_index * planet.area();
    let draws = |k: VolcanoKind| match k {
        VolcanoKind::Arc => 1.0,
        VolcanoKind::Caldera => CALDERA_DRAWS,
    };
    let all: f64 = planet.volcanoes.iter().map(|v| draws(v.kind)).sum();
    for (i, v) in planet.volcanoes.iter().enumerate() {
        let law = Bursts {
            fills: THROWN_KM3_YR * melt * draws(v.kind) / all,
            most: match v.kind {
                VolcanoKind::Arc => CHAMBER_KM3.0,
                VolcanoKind::Caldera => CHAMBER_KM3.1,
            },
        };
        push(Kind::Volcano, Place::Vent(i), law);
    }
    // A carbon pulse forces the CO2 already in the air; an air without CO2 has no such event.
    if planet.co2_base_ppm().is_some() {
        let law = Bursts {
            fills: FLOOD_KM3_YR * melt,
            most: FLOOD_MOST_KM3,
        };
        push(Kind::Greenhouse, Place::Plume, law);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::super::input::example_planet;
    use super::*;
    use we_core::id::WorldSeed;

    fn seeds() -> Stream {
        Stream::root(WorldSeed(5)).domain(super::super::DOMAIN)
    }

    #[test]
    fn a_store_spends_what_it_gathered_and_never_more() {
        let planet = example_planet(3, 1e9, 12).validated().unwrap();
        let all = stores(&planet, seeds());
        assert!(all.iter().any(|s| s.kind() == Kind::Earthquake));
        assert!(all.iter().any(|s| s.kind() == Kind::Volcano));
        for s in &all {
            let (mut spent, mut last) = (0.0, f64::NEG_INFINITY);
            for k in 0..3 {
                for (t, size) in s.bursts(seeds(), k) {
                    assert!(t > last && size <= s.never_above() * (1.0 + 1e-9));
                    assert!((k..=k + 1).contains(&s.block_at(t)));
                    last = t;
                    spent += size;
                }
            }
            let years = 3.0 * s.block() / s.spends;
            assert!((spent / (years * s.spends) - 1.0).abs() < 0.02, "{spent}");
        }
    }

    #[test]
    fn a_great_break_is_waited_for() {
        let s = Store::new(
            Place::Plume,
            Bursts {
                fills: 1.0,
                most: 1000.0,
            },
            1.0,
            0.3,
        )
        .unwrap();
        let v = s.bursts(seeds(), 0);
        for w in v.windows(2) {
            let gathered = (w[1].0 - w[0].0) * s.spends;
            assert!(
                (gathered - w[1].1).abs() <= 0.35 * w[1].1,
                "{gathered} {:?}",
                w[1]
            );
        }
    }

    #[test]
    fn every_segment_lies_in_one_stretch() {
        let planet = example_planet(3, 1e9, 12).validated().unwrap();
        let mut seen: Vec<usize> = stretches(&planet).concat();
        seen.sort_unstable();
        assert_eq!(seen, (0..planet.boundaries.len()).collect::<Vec<_>>());
    }
}
