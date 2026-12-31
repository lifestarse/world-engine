//! \[NEW\] The green kinds of the tree of life: the other half of the same tree. They come of the one cell that bound the light
//! ([we_planet::Dawn]) and branch epoch by epoch beside the moving bodies ([super::tree]) by the same rules: a daughter has the
//! traits of her mother, each moved a little by chance, and a kind lives when what it binds pays for its body. The light and
//! the ground of a planet are one table: what all its plants grow is what the planet grows, and those of like size in like
//! lands share it. The animals of the epoch eat from them, which makes poison and thorns worth their price and lets sweet
//! flesh round a seed pay where somebody carries it off. What people call a tree, a grass or a root is read off the traits
//! ([we_contracts::plants::PlantCard]).

use super::species::species_name;
use super::tree::{kind_lasts, spreads, Ground};
use serde::{Deserialize, Serialize};
use we_contracts::plants::{Flora, PlantCard};
use we_core::math;
use we_core::rng::{Domain, SeqRng, Stream};

/// The branching of the green kinds of a world.
pub const LIFE_FLORA_DOMAIN: Domain = Domain("cosmos.life.flora");

/// \[A\] Branches of plants that are followed at once, in the water and on the land.
const BRANCHES: [usize; 2] = [12, 48];
/// \[A\] New makes that come up in the time in which a kind parts, and how much worse one may be and still spread by luck.
const MAKES: usize = 5;
/// \[A\] What the light brings a plain plant that has the ground for itself, against what its body costs.
const FULL_LIGHT: f64 = 2.5;
/// \[A\] How a kind that gets more than it needs grows in an epoch, as a power.
const SETTLES: f64 = 2.0;
/// \[A\] A kind that has less than this part of the growth is gone.
const LEAST_PART: f64 = 1.0e-6;
/// \[A\] A sprout grows e-fold in a week of the season, so many times in a season.
const SWELLS_A_SEASON: f64 = 25.0;
/// \[A\] What the shade of those who stand there already takes from the young of a seed for each e-fold it is finer than one
/// that brings enough with it, and that seed under low plants, g (Leishman and Westoby 1994).
const SHADE: f64 = 0.06;
const SHADE_G: f64 = 0.005;
/// \[A\] What an e-fold finer seed gains by the places it finds, and what a seed of a gram loses by falling near.
const MORE_FIND: f64 = 0.02;
const FALLS: f64 = 0.1;
/// \[A\] What a full crown costs in a land without any water or 20 K below 10 C, and how often in a year a piece of a wet
/// land is laid bare.
const CROWN: f64 = 0.8;
const BREAKS_A_YEAR: f64 = 0.005;
/// \[A\] Years in which bare land closes again.
const BARE_YEARS: f64 = 25.0;
/// Warmth in which a sprout grows e-fold, degree-days \[A\].
const SWELL_GDD: f64 = 50.0;
const LN_1000: f64 = 6.907_755_278_982_137;
/// \[A\] The first green bodies, dry kg: a cell in the water, and the film that came ashore.
const FIRST_KG: f64 = 1.0e-12;
const ASHORE_KG: f64 = 1.0e-5;
/// Plants of every size bind as much on a piece of land (Enquist et al. 1998). \[A\] The decades of mass that share the land,
/// those of what drifts in the water, and those of the weeds at its shores with their part of its growth.
const LAND_KG: (f64, f64) = (1.0e-5, 1.0e4);
const DRIFT_KG: (f64, f64) = (1.0e-15, 1.0e-8);
const WEED_KG: (f64, f64) = (1.0e-8, 1.0e1);
const WEED_PART: f64 = 0.07;
/// \[A\] The yearly means of the lands of a planet lie this far round its own, K; a kind is at home so far from the mean it is made
/// for, K, and so far from the wetness it wants.
/// \[A\] What the pressure of its sap does for a stem, as wood.
const SAP: f64 = 0.06;
const LANDS_K: f64 = 11.0;
const HOME_K: f64 = 12.0;
const HOME_WET: f64 = 0.3;
/// \[A\] How wet the land is where things grow on a planet (`wetness`): the middle, how far it goes round it, and the wettest.
const LANDS_WET: (f64, f64) = (0.55, 0.22);
const WETTEST: f64 = 0.95;
/// How alike two kinds are at the same table falls by half over so many decades of mass, K and wetness \[A\].
const LIKE_DECADES: f64 = 0.7;
const LIKE_K: f64 = 5.0;
const LIKE_WET: f64 = 0.15;

/// The body of a green kind as numbers, as those of [super::tree::Traits].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GreenTraits {
    pub ln_kg: f64,
    pub on_land: bool,
    /// Where the growth goes: leaves, roots, wood, seeds; they make 1.
    pub parts: [f64; 4],
    pub ln_life_y: f64,
    pub keeps: f64,
    pub ln_seed_g: f64,
    pub flesh: f64,
    pub rich: f64,
    pub bitter: f64,
    pub fibre: f64,
    pub binds: f64,
    /// The yearly mean and the wetness of the land it is made for.
    pub home_c: f64,
    pub home_wet: f64,
}

/// What the moving bodies of an epoch do to the plants of the land: the part of the leaves that is eaten, and of the seeds.
#[derive(Copy, Clone, Debug, Default, PartialEq)]
pub(super) struct Mouths {
    pub leaves: f64,
    pub seeds: f64,
}

impl GreenTraits {
    fn first(t_c: f64) -> GreenTraits {
        GreenTraits {
            ln_kg: math::ln(FIRST_KG),
            on_land: false,
            parts: [1.0, 0.0, 0.0, 0.0],
            ln_life_y: -4.0,
            keeps: 0.0,
            ln_seed_g: -20.0,
            flesh: 0.0,
            rich: 0.3,
            bitter: 0.0,
            fibre: 0.0,
            binds: 0.0,
            home_c: t_c,
            home_wet: 0.7,
        }
    }
    /// The film of cells that lives on where the water has gone.
    fn ashore(&self) -> GreenTraits {
        GreenTraits {
            ln_kg: math::ln(ASHORE_KG),
            on_land: true,
            parts: [0.55, 0.2, 0.0, 0.25],
            ln_life_y: 0.0,
            ln_seed_g: math::ln(1.0e-6),
            ..self.clone()
        }
    }
    pub fn kg(&self) -> f64 {
        math::exp(self.ln_kg)
    }
    pub fn life_y(&self) -> f64 {
        math::exp(self.ln_life_y)
    }
    /// How many times e-fold a sprout grows from its seed to its size.
    fn swells(&self) -> f64 {
        (self.ln_kg + LN_1000 - self.ln_seed_g).max(0.0)
    }
    /// Height of its body, m: slender while it is small, stout when its own weight could bend it.
    pub fn height_m(&self, gravity_g: f64) -> f64 {
        let kg = self.kg();
        5.0 * math::powf(kg, 0.28) / (1.0 + kg / (kg + 10.0)) / math::cbrt(gravity_g.max(0.05))
    }

    /// A body born a little other than its mother.
    fn born_other(&self, r: &mut SeqRng) -> GreenTraits {
        let part = |r: &mut SeqRng, x: f64| (x + 0.12 * r.normal()).clamp(0.0, 1.0);
        let mut t = self.clone();
        for _ in 0..2 {
            // In the water a body has leaves alone.
            match r.below(if t.on_land { 16 } else { 4 }) {
                0 | 1 => {
                    let (low, high) = if t.on_land {
                        LAND_KG
                    } else {
                        (DRIFT_KG.0, WEED_KG.1)
                    };
                    t.ln_kg = (t.ln_kg + 0.8 * r.normal()).clamp(math::ln(low), math::ln(high));
                }
                2 => t.home_c += 3.0 * r.normal(),
                3 => t.bitter = part(r, t.bitter),
                4..=7 => {
                    let (from, to) = (r.below(4) as usize, r.below(4) as usize);
                    let moved = t.parts[from].min(0.08 * r.normal().abs());
                    t.parts[from] -= moved;
                    t.parts[to] += moved;
                }
                8 => t.ln_life_y = (t.ln_life_y + 0.6 * r.normal()).clamp(-1.0, 8.0),
                9 => t.keeps = part(r, t.keeps),
                10 => t.ln_seed_g = (t.ln_seed_g + 1.0 * r.normal()).clamp(-16.0, 7.0),
                11 => t.flesh = part(r, t.flesh),
                12 => t.rich = part(r, t.rich),
                13 => t.fibre = part(r, t.fibre),
                14 => t.binds = part(r, t.binds),
                _ => t.home_wet = (t.home_wet + 0.08 * r.normal()).clamp(0.03, WETTEST),
            }
        }
        t
    }

    /// What the light brings such a body for what it costs, with the land to itself. `bound`: the part of the growth of the land by
    /// kinds that bind nitrogen; the ground they leave is richer for all.
    fn gets(&self, g: &Ground, eaten: Mouths, bound: f64) -> f64 {
        let [leaf, root, wood, seed] = self.parts;
        let kg = self.kg();
        let unhurt = 1.0 - 0.5 * eaten.leaves * (1.0 - 0.8 * self.bitter);
        if !self.on_land {
            // What drifts sinks the sooner the greater it is; a weed holds on to the shore.
            let sinks = 0.04 * (self.ln_kg - math::ln(FIRST_KG)).max(0.0);
            let weed = self.kg() > WEED_KG.0;
            return FULL_LIGHT * unhurt
                / (1.0 + 0.1 * self.bitter + if weed { 0.1 } else { sinks });
        }
        // A stem bears its crown against its weight.
        let bulk = math::sqrt(kg * g.gravity_g / 5.0);
        let bulk = bulk / (1.0 + bulk);
        let stem = SAP + wood + 0.2 * self.fibre * leaf;
        let holds = (stem / (0.45 * bulk).max(1.0e-9)).min(1.0);
        let sees = 1.0 + 0.45 * bulk;
        // Leaves without water and roots without light bind nothing. A store is no root that drinks.
        let drinks = root * (1.0 - 0.6 * self.keeps);
        let thirst = 0.06 + 0.2 * (1.0 - self.home_wet);
        let feeds = 2.0 / (0.4 / leaf.max(1.0e-3) + thirst / drinks.max(1.0e-3));
        // What stands for long stands on wood.
        let life = self.life_y();
        let lasts = ((1.5 + 900.0 * wood * math::powf(bulk, 0.8) + 20.0 * self.keeps * root)
            / life)
            .min(1.0);
        // A body comes to its size in time that goes as the quarter power of it \[A\], years.
        let full = 4.0 * math::powf(kg, 0.25);
        // Who dies soon needs many young; a great seed sprouts in the shade, a small one flies far.
        let sown = seed * (1.0 - 0.5 * self.flesh);
        let young = 1.0 - math::exp(-1.5 * sown / (0.015 + 0.08 / (1.0 + 0.3 * life)));
        // A fine seed has far to grow, and each year of its life is short of that; where others stand for long it sprouts in
        // their shade, under trees the deepest. But of fine seeds there are more, and one of them finds a bare place; a
        // great one falls at the foot of its mother.
        let (swells, seed_g) = (self.swells(), math::exp(self.ln_seed_g));
        let late = swells / SWELLS_A_SEASON / life.max(1.0);
        let taken = SHADE * (1.0 - 1.0 / (1.0 + 0.3 * life));
        let enough = math::ln(SHADE_G * (1.0 + 40.0 * bulk));
        let shaded = taken * (enough - self.ln_seed_g).max(0.0);
        let seed_fits = math::exp(MORE_FIND * swells)
            / (1.0 + late)
            / (1.0 + shaded)
            / (1.0 + FALLS * math::cbrt(seed_g));
        let carried = 1.0 + 0.2 * eaten.seeds * self.flesh / (self.flesh + 0.3);
        // The season without growth is slept through in a root or in a seed.
        let lean =
            0.5 * ((22.0 - self.home_c) / 30.0).clamp(0.0, 1.0) + 0.4 * (1.0 - self.home_wet);
        let stored = (self.keeps * root / 0.15).min(1.0);
        let sleeps = 1.0 + lean * (0.24 * stored).max(0.45 / (1.0 + life * life * 0.3));
        let nitrogen = 1.0 + 0.25 * self.binds * (1.0 - 2.0 * bound).max(0.0);
        // A crown gives the wind its water, and its stem breathes through the cold months too: the drier and the colder the
        // land the dearer it is. And fire, storm and flood come before a great body is grown, oftener where it is dry.
        let (dry, cold) = (1.0 - self.home_wet, ((10.0 - self.home_c) / 20.0).max(0.0));
        let stands = CROWN * bulk * (dry * dry + cold * cold);
        let breaks = BREAKS_A_YEAR * (1.0 + 3.0 * dry);
        let spared = math::exp(-breaks * full);
        // On the bare land who is grown in a season has the light alone till the others come.
        let bare = 1.0 + BARE_YEARS * breaks / (1.0 + 0.3 * life * life);
        let cost = 1.0
            + stands
            + 0.03 * math::ln_1p(life)
            + 0.10 * self.bitter
            + 0.07 * self.fibre
            + 0.12 * self.binds
            + 0.02 * self.rich;
        FULL_LIGHT
            * unhurt
            * math::powf(holds, 1.5)
            * sees
            * feeds
            * math::sqrt(lasts)
            * young
            * spared
            * bare
            * seed_fits
            * carried
            * sleeps
            * nitrogen
            / cost
            / (1.0 + 0.5 * full / life)
    }

    /// How near two kinds stand to each other at the table, 1 = in the same place.
    fn like(&self, o: &GreenTraits) -> f64 {
        if self.on_land != o.on_land {
            return 0.0;
        }
        let far = |d: f64| 1.0 + d * d;
        let all = far((self.ln_kg - o.ln_kg) * (1.0 / (std::f64::consts::LN_10 * LIKE_DECADES)))
            * far((self.home_c - o.home_c) * (1.0 / LIKE_K));
        if self.on_land {
            1.0 / (all * far((self.home_wet - o.home_wet) * (1.0 / LIKE_WET)))
        } else {
            1.0 / all
        }
    }

    /// The growth of the planet within reach of a kind of this size in such a land, kg of carbon a year.
    fn room(&self, g: &Ground) -> f64 {
        let pi = std::f64::consts::PI;
        let decades = |(low, high): (f64, f64)| math::ln(high / low) / std::f64::consts::LN_10;
        let within = |(low, high): (f64, f64)| (low..=high).contains(&self.kg());
        let d = (self.home_c - g.t_c) / LANDS_K;
        let lands = math::exp(-0.5 * d * d) / (LANDS_K * math::sqrt(2.0 * pi)) * pi * LIKE_K;
        let sized = |r: (f64, f64)| (pi * LIKE_DECADES / decades(r)).min(1.0);
        if self.on_land {
            let at_home =
                |x: f64, width: f64| math::exp(-0.5 * x * x) / (width * math::sqrt(2.0 * pi));
            let wet = at_home((self.home_wet - LANDS_WET.0) / LANDS_WET.1, LANDS_WET.1);
            // A great plant was small: its young stand among the small ones, and it lives of every size up to its own.
            let sizes = 0.4 + 1.2 * decades((LAND_KG.0, self.kg())) / decades(LAND_KG);
            return g.on_land_kg * sized(LAND_KG) * sizes * lands * (wet * pi * LIKE_WET).min(1.0);
        }
        let part = if within(DRIFT_KG) {
            (1.0 - WEED_PART) * sized(DRIFT_KG)
        } else if within(WEED_KG) {
            WEED_PART * sized(WEED_KG)
        } else {
            0.0
        };
        g.in_water_kg * part * lands
    }

    /// The card of such a kind that binds the part `takes` of the growth of its planet's land (or water).
    pub fn card(&self, g: &Ground, takes: f64) -> PlantCard {
        let [leaf, root, wood, _] = self.parts;
        let (kg, t) = (self.kg(), self.home_c);
        let grows_c = (4.0 + 0.25 * (t - 10.0)).clamp(-1.0, 12.0);
        PlantCard {
            kg,
            height_m: self.height_m(g.gravity_g),
            leaf,
            root,
            wood,
            seed: 1.0 - leaf - root - wood,
            life_y: self.life_y(),
            keeps: self.keeps,
            seed_g: math::exp(self.ln_seed_g),
            flesh: self.flesh,
            rich: self.rich,
            bitter: self.bitter,
            fibre: self.fibre,
            binds: self.binds,
            t_c: (t - HOME_K, t + HOME_K),
            wet: (self.home_wet - HOME_WET, self.home_wet + HOME_WET),
            grows_c,
            frost_c: (0.5 * (t - 20.0) - 2.0).clamp(-40.0, 1.0),
            // The warmer the land the longer the season it fills \[A\]; a fine seed takes longer to become a plant.
            gdd: 350.0 + 45.0 * t.max(0.0) + SWELL_GDD * self.swells().min(16.0),
            in_water: !self.on_land,
            takes,
        }
    }
}

/// A green kind.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Green {
    /// The epoch it sprang up in, and its number there; they name it.
    pub born: i64,
    pub number: u32,
    pub traits: GreenTraits,
    /// Carbon it binds in a year, kg.
    pub kg_yr: f64,
    grew: f64,
}

/// The green kinds of a planet in an epoch.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Greens {
    pub kinds: Vec<Green>,
}

/// The last two places that somebody asked for, by mass, warmth and wetness: the growth within reach there, and what the
/// others ask of it.
#[derive(Default)]
struct Seats {
    rows: [Option<([f64; 3], (f64, f64))>; 2],
}

impl Seats {
    fn of(&mut self, at: [f64; 3], make: impl FnOnce() -> (f64, f64)) -> (f64, f64) {
        let known = |row: &Option<([f64; 3], (f64, f64))>| row.filter(|r| r.0 == at);
        if let Some(row) = known(&self.rows[0]) {
            return row.1;
        }
        let row = known(&self.rows[1]).unwrap_or_else(|| (at, make()));
        self.rows = [Some(row), self.rows[0]];
        row.1
    }
}

impl Greens {
    /// The parts of the growth of the land and of the water that each kind binds; those of either make 1.
    pub fn takes(&self) -> Vec<f64> {
        let mut all = [0.0; 2];
        for k in &self.kinds {
            all[usize::from(k.traits.on_land)] += k.kg_yr;
        }
        (self.kinds.iter())
            .map(|k| k.kg_yr / all[usize::from(k.traits.on_land)])
            .collect()
    }
    /// Their cards, in order.
    pub fn cards(&self, g: &Ground) -> Vec<PlantCard> {
        let takes = self.takes();
        (self.kinds.iter().zip(takes))
            .map(|(k, takes)| k.traits.card(g, takes))
            .collect()
    }

    /// The part of the growth of the land by kinds that bind nitrogen.
    fn bound(&self) -> f64 {
        let on_land = || self.kinds.iter().filter(|k| k.traits.on_land);
        let all: f64 = on_land().map(|k| k.kg_yr).sum();
        let by: f64 = on_land().map(|k| k.kg_yr * k.traits.binds).sum();
        if all > 0.0 {
            by / all
        } else {
            0.0
        }
    }

    /// What a body like this gets for what it burns beside all the others, above 1 it spreads. `all`: that kind goes over to
    /// this body whole, and its old place is free. `seats`: the places asked for last, while nobody else moves.
    fn fares(
        &self,
        g: &Ground,
        t: &GreenTraits,
        eaten: Mouths,
        bound: f64,
        all: Option<usize>,
        seats: &mut Seats,
    ) -> f64 {
        let gets = t.gets(g, eaten, bound);
        // Too little for a body to live on.
        if !(gets > 0.0) {
            return 0.0;
        }
        let (room, asked) = seats.of([t.ln_kg, t.home_c, t.home_wet], || {
            let beside = |(i, k): (usize, &Green)| {
                k.kg_yr
                    * if all == Some(i) {
                        1.0
                    } else {
                        k.traits.like(t)
                    }
            };
            let room = t.room(g);
            let kinds = self.kinds.iter().enumerate();
            (room, kinds.map(beside).sum::<f64>())
        });
        if !(room > 0.0) {
            return 0.0;
        }
        gets * room / (room + asked * gets)
    }

    /// One epoch beside the moving bodies that ate from them. `green`: plants can live on the land by now.
    pub(super) fn step(&mut self, g: &Ground, epoch: i64, green: bool, eaten: Mouths, dying: bool) {
        let mut r = Stream::root(g.seed)
            .domain(LIFE_FLORA_DOMAIN)
            .sub((g.lot, epoch))
            .seq();
        let new = |number: u32, traits: GreenTraits, kg_yr: f64| Green {
            born: epoch,
            number,
            traits,
            kg_yr,
            grew: 1.0,
        };
        let mut number = 0;
        if self.kinds.is_empty() {
            self.kinds
                .push(new(0, GreenTraits::first(g.t_c), 0.1 * g.in_water_kg));
            number = 1;
        }
        if green && g.on_land_kg > 0.0 && !self.kinds.iter().any(|k| k.traits.on_land) {
            // The land has grown green: the kind of the waters that binds the most is the one that came ashore.
            let most = self.kinds.iter().max_by(|a, b| a.kg_yr.total_cmp(&b.kg_yr));
            if let Some(t) = most.map(|k| k.traits.ashore()) {
                self.kinds.push(new(number, t, 0.1 * g.on_land_kg));
                number += 1;
            }
        }
        let bound = self.bound();
        let fares: Vec<f64> = (self.kinds.iter())
            .map(|k| {
                let fares = self.fares(g, &k.traits, eaten, bound, None, &mut Seats::default());
                fares.clamp(0.01, 100.0)
            })
            .collect();
        for (k, f) in self.kinds.iter_mut().zip(fares) {
            k.grew = math::powf(f, SETTLES);
            k.kg_yr *= k.grew;
        }
        // All of a kind moves on with the makes that thrive, as the moving ones do.
        for i in 0..self.kinds.len() {
            let mut seats = Seats::default();
            let traits = &self.kinds[i].traits;
            let mut best = self.fares(g, traits, eaten, bound, Some(i), &mut seats);
            for _ in 0..MAKES {
                let other = self.kinds[i].traits.born_other(&mut r);
                let f = self.fares(g, &other, eaten, bound, Some(i), &mut seats);
                if f > 0.0 && spreads(&mut r, f, best) {
                    self.kinds[i].traits = other;
                    best = f;
                }
            }
        }
        self.kinds.retain(|k| {
            let (by_chance, by_dying) = (r.unit(), r.unit());
            let all = if k.traits.on_land {
                g.on_land_kg
            } else {
                g.in_water_kg
            };
            // A plant outlives a bad time as a seed or a root: its kinds last twice as long as the moving ones, and a
            // great dying ends a fifth of them \[A\].
            k.kg_yr > LEAST_PART * all
                && by_chance < math::sqrt(kind_lasts(k.grew))
                && !(dying && by_dying < 0.2)
        });
        for (side, most) in [false, true].into_iter().zip(BRANCHES) {
            let of = |k: &Green| k.traits.on_land == side;
            let mothers = self.kinds.iter().filter(|k| of(k)).count();
            let weight = |k: &Green| if of(k) { k.grew } else { 0.0 };
            let weights: Vec<f64> = self.kinds.iter().map(weight).collect();
            for _ in 0..most.saturating_sub(mothers).min(2 * mothers) {
                let Some(m) = r.pick_weighted(&weights) else {
                    break;
                };
                let mut t = self.kinds[m].traits.clone();
                let mut seats = Seats::default();
                let mut best = self.fares(g, &t, eaten, bound, None, &mut seats);
                for _ in 0..MAKES {
                    let other = t.born_other(&mut r);
                    let f = self.fares(g, &other, eaten, bound, None, &mut seats);
                    if spreads(&mut r, f, best) {
                        (t, best) = (other, f);
                    }
                }
                if best <= 0.0 {
                    continue;
                }
                let half = 0.5 * self.kinds[m].kg_yr;
                self.kinds[m].kg_yr -= half;
                self.kinds.push(new(number, t, half));
                number += 1;
            }
        }
    }
}

/// \[NEW\] The plants of a planet: every green kind of its tree that lives in the last grown epoch, as a card. The name is that of
/// its birth with a word for how it stands.
pub fn plants_of(greens: &Greens, g: &Ground) -> Flora {
    let mut out = Flora::new();
    for (k, card) in greens.kinds.iter().zip(greens.cards(g)) {
        let word = match () {
            _ if card.in_water && card.kg < DRIFT_KG.1 => "drift",
            _ if card.in_water => "weed",
            _ if card.is_tree() => "tree",
            _ if !card.is_herb() => "bush",
            _ if card.height_m < 0.05 => "moss",
            _ if card.store().is_some() => "root",
            _ if card.life_y < 1.5 => "stalk",
            _ => "grass",
        };
        let (_, own) = species_name(g.seed, g.lot, k.born, k.number);
        let name = format!("{}_{word}", own.to_lowercase());
        let free = (2..)
            .map(|n| format!("{name}_{n}"))
            .find(|n| !out.contains_key(n));
        let name = if out.contains_key(&name) {
            free.unwrap_or(name)
        } else {
            name
        };
        out.insert(name, card);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::super::species::tests::earthlike;
    use super::super::tree::Tree;
    use super::*;
    use we_contracts::plants::lies;

    /// All the green kinds together are what the planet grows, and each is a body that pays for itself.
    #[test]
    fn the_plants_are_the_growth_of_their_planet() {
        let g = Ground::of(&earthlike(3, 1)).unwrap();
        let t = Tree::grown(g.clone(), g.movers + 90);
        let cards = t.greens().cards(&g);
        for water in [false, true] {
            let all: f64 = cards
                .iter()
                .filter(|c| c.in_water == water)
                .map(|c| c.takes)
                .sum();
            assert!((all - 1.0).abs() < 1.0e-9, "{all}");
        }
        for c in &cards {
            assert!((c.leaf + c.root + c.wood + c.seed - 1.0).abs() < 1.0e-9);
            assert!(c.leaf > 0.0 && c.kg > 0.0 && c.height_m > 0.0);
        }
        let l = lies(cards.iter().map(|c| (c, c.takes)));
        assert!(l.iter().flatten().all(|x| (0.0..=1.0).contains(x)));
    }
}
