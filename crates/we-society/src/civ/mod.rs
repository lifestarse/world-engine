//! Civilisation and tech tier (s04b part C): the knowledge tree, the epoch chronicle and the single
//! tech source of the engine (ARCHITECTURE "Critic corrections" C2): 'Civ::tech_tier'.

pub mod ages;
pub mod chronicle;
pub mod crafts;
mod order;
pub mod space;
pub mod tree;

use crate::geo::Land;
use crate::tech::{machine_yield, tier_from_rung, Species, CIV_BASE_YIELD, MACHINES_FILL};
use crate::{stream, DOM_CIV, DOM_CIV_STEP};
use ages::Ages;
use chronicle::{fade, simulate, Chronicle, CivProfile, Gift, Heritage, SimInput, BIO_EPOCH};
use space::SpaceBranch;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use tree::{KnowMask, Tag, TagMask};
use we_contracts::genesis::{TechConfig, TechTier};
use we_contracts::keys::SpeciesId;
use we_contracts::scales::Habitat;
use we_contracts::world::{Biosphere, MindCard, PlanetConditions, SpeciesProfile, FINE_GRIP};
use we_core::math;

pub type Year = i64;

/// Body of a species as the tree needs it: manipulator grade, machine ceiling and mind.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Body {
    pub grip: f64,
    pub cap: u8,
    pub mind: MindCard,
}

impl Body {
    /// A man with hands for any work.
    #[cfg(test)]
    pub(crate) const MAN: Body = Body {
        grip: 0.9,
        cap: 16,
        mind: MindCard {
            quotient: 6.6,
            herd: 150.0,
            hunts: 0.3,
            learns: 1.0,
            words: 1.0,
            mixes: true,
        },
    };
    /// The body of a species profile (s04b C.3.1 step 2, \[NEW\]: read from the profile, which
    /// carries the manipulator grade and the tech ceiling).
    pub fn of(p: &SpeciesProfile) -> Body {
        Body {
            grip: p.manipulator,
            cap: p.tech_cap,
            mind: p.mind,
        }
    }
}

/// Everything the civilisation needs to know about its planet and minds.
#[derive(Clone, Debug, PartialEq)]
pub struct CivWorld {
    pub seed: u64,
    pub planet: u64,
    /// Address path of the planet (the target provider starts from it).
    pub path: [i64; 5],
    pub o2_bar: f64,
    pub pressure_bar: f64,
    pub gravity_g: f64,
    pub sea_fraction: f64,
    pub minds_from: Option<f64>,
    pub life_until: Option<f64>,
    /// Area-weighted land means (C.3.1 step 1), already clamped to 0..1.
    pub metal: f64,
    pub fuel: f64,
    pub fertile: f64,
    pub species: Vec<Species>,
    pub shares: Vec<f64>,
    pub bodies: Vec<Body>,
}

/// Land means of the resource columns (C.3.1 step 1).
#[derive(Copy, Clone, Debug, Default, PartialEq)]
pub struct Stores {
    pub metal: f64,
    pub fuel: f64,
    pub fertile: f64,
}

impl CivWorld {
    pub fn new(c: &PlanetConditions, b: &Biosphere, stores: Stores) -> CivWorld {
        let seed = c.planet.seed.0;
        let species: Vec<Species> = b.species.iter().map(Species::from_profile).collect();
        // C.3.1 step 2 [NEW]: the species' own manipulator grade and tech ceiling (s03 3.30).
        let bodies = b.species.iter().map(Body::of).collect();
        CivWorld {
            seed,
            planet: c.planet.planet_id.0,
            path: c.planet.path,
            o2_bar: c.o2_bar,
            pressure_bar: c.pressure_bar,
            gravity_g: c.gravity_g,
            sea_fraction: c.sea_fraction,
            // Knowledge lives in heads: the kinds of an epoch of life begin with what their hands find, whoever thought
            // before them.
            minds_from: c.minds_from.map(|y| y.0.max(b.epoch as f64 * BIO_EPOCH)),
            life_until: c.life_until.map(|y| y.0),
            metal: stores.metal.clamp(0.0, 1.0),
            fuel: stores.fuel.clamp(0.0, 1.0),
            fertile: stores.fertile.clamp(0.0, 1.0),
            shares: b.shares.clone(),
            species,
            bodies,
        }
    }

    /// Species in lead order: descending share, then id.
    pub fn lead_order(&self) -> Vec<usize> {
        let mut v: Vec<usize> = (0..self.species.len()).collect();
        let share = |i: usize| self.shares.get(i).copied().unwrap_or(0.0);
        v.sort_by(|a, b| {
            share(*b)
                .total_cmp(&share(*a))
                .then(self.species[*a].id.cmp(&self.species[*b].id))
        });
        v
    }

    /// \[NEW\] Whose history the planet has: the first of the lead order that lives on land and keeps a fire, without one the
    /// first of all. Their land, their craft and their home are one people's.
    pub fn makers(&self) -> Option<usize> {
        let order = self.lead_order();
        let fit = |i: &usize| {
            let s = &self.species[*i];
            s.habitat != Habitat::Water && s.fire_possible(self.o2_bar, self.pressure_bar)
        };
        order.iter().copied().find(fit).or(order.first().copied())
    }

    fn bio_tag(&self) -> bool {
        self.species.iter().any(|s| {
            s.habitat == Habitat::Water
                || matches!(s.diet.as_str(), "fungivore" | "filter" | "chemotroph")
        })
    }

    /// C.3.1: planet + body profile.
    pub fn profile(&self) -> CivProfile {
        let any = |f: &dyn Fn(&Species) -> bool| self.species.iter().any(f);
        let land = any(&|s| s.habitat != Habitat::Water);
        let water = any(&|s| s.habitat == Habitat::Water);
        let vents = any(&|s| s.habitat == Habitat::Underground);
        // The heavy ores lie with the others: a crust that was worked over holds both.
        let rare = self.metal;
        let grip = self.bodies.iter().map(|b| b.grip).fold(0.0, f64::max);
        let bio_t = self.bio_tag();
        let mut tags: TagMask = Tag::Cities.bit();
        let mut set = |on: bool, t: Tag| {
            if on {
                tags |= t.bit();
            }
        };
        set(land, Tag::Land);
        set(water, Tag::Water);
        set(
            any(&|s| s.fire) && we_core::air::open_fire_lives(self.o2_bar, self.pressure_bar),
            Tag::Fire,
        );
        set((self.metal >= 0.3 && land) || vents, Tag::Metal);
        set(self.fuel >= 0.22 && land, Tag::Fuel);
        set(rare >= 0.25, Tag::Rare);
        set(self.fertile >= 0.22 && self.sea_fraction >= 0.1, Tag::Farm);
        set(bio_t, Tag::Bio);
        set(grip >= FINE_GRIP, Tag::Fine);
        set(grip >= 0.3, Tag::Grip);
        set(self.gravity_g <= 1.35, Tag::Launch);
        set(self.pressure_bar >= 0.5 && land, Tag::Air);
        set(vents, Tag::Vents);
        let cap = self.bodies.iter().map(|b| b.cap).max().unwrap_or(0);
        let bio = if bio_t {
            self.bodies
                .iter()
                .map(|b| tree::bio_limit(b.grip))
                .max()
                .unwrap_or(0)
        } else {
            0
        };
        let n = self.species.len().max(1) as f64;
        let first = self.makers();
        let lead = first.map(|i| &self.species[i]);
        let mind = first.and_then(|i| self.bodies.get(i)).map(|b| b.mind);
        CivProfile {
            tags,
            ban: tree::body_ban(cap, bio),
            cap,
            bio,
            lead: lead.map_or(0, |s| s.id.0),
            lead_water: lead.is_some_and(|s| s.habitat == Habitat::Water),
            metal: self.metal,
            fuel: self.fuel,
            rare,
            fertile: self.fertile,
            pace: self
                .species
                .iter()
                .map(|s| crate::people::pace(s.maturity_y))
                .sum::<f64>()
                / n,
            war: 1.0,
            gravity_g: self.gravity_g,
            kinds: self.species.len() as u32,
            life_y: self.species.iter().map(|s| s.lifespan_y).sum::<f64>() / n,
            mind: mind.unwrap_or_default(),
            grown_y: lead.map_or(18.0, |s| s.maturity_y),
        }
    }
}

/// How the tech tier is produced.
#[derive(Clone, Debug)]
pub enum CivMode {
    Fixed(TechTier),
    Schedule {
        initial: TechTier,
        changes: Vec<(Year, TechTier)>,
    },
    /// 'space' = the space branch (C.3.4); None = off.
    Chronicle {
        gifts: Vec<Gift>,
        doom: bool,
        space: Option<SpaceBranch>,
    },
}

impl CivMode {
    /// From the contract config. Gift keys that do not parse are reported, never ignored silently.
    pub fn from_config(cfg: &TechConfig) -> Result<CivMode, chronicle::GiftError> {
        Ok(match cfg {
            TechConfig::Fixed(t) => CivMode::Fixed(*t),
            TechConfig::Schedule { initial, changes } => {
                let mut ch = changes.clone();
                ch.sort_by_key(|c| c.0);
                CivMode::Schedule {
                    initial: *initial,
                    changes: ch,
                }
            }
            TechConfig::Chronicle(c) => {
                let keys: Vec<String> = c
                    .gifts
                    .iter()
                    .map(|g| g.as_str().replace(':', "|"))
                    .collect();
                CivMode::Chronicle {
                    gifts: Gift::parse_all(&keys)?,
                    doom: c.doom,
                    space: None,
                }
            }
        })
    }
}

/// Built once per (world, planet, biosphere); pure; memoises chronicles internally.
#[derive(Debug)]
pub struct Civ {
    pub mode: CivMode,
    pub world: CivWorld,
    /// What the land feeds of its people (`CivWorld::makers`), and what the planet does to it; a chronicle asks for them.
    land: Land,
    ages: Arc<Ages>,
    cache: Mutex<BTreeMap<u32, (Arc<Chronicle>, Option<Heritage>)>>,
}

impl Civ {
    pub fn new(mode: CivMode, world: CivWorld, land: Land, ages: Arc<Ages>) -> Civ {
        Civ {
            mode,
            world,
            land,
            ages,
            cache: Mutex::new(BTreeMap::new()),
        }
    }

    /// The species' place in the world; None for an id this world does not have. Every query then
    /// answers "no capability" (no fire, no body, Neolithic), never with another species' body.
    fn index(&self, species: SpeciesId) -> Option<usize> {
        self.world.species.iter().position(|s| s.id == species)
    }

    /// Rule 1: the fire cap, in every mode. A species this world does not have makes no fire in it.
    pub fn fire_ok(&self, species: SpeciesId) -> bool {
        self.index(species).is_some_and(|i| {
            self.world.species[i].fire_possible(self.world.o2_bar, self.world.pressure_bar)
        })
    }

    /// Machine and living-tech ceilings of the species' body; without a body there is no capability.
    fn body(&self, species: SpeciesId) -> (u8, u8) {
        let bio_t = self.world.bio_tag();
        self.index(species)
            .and_then(|i| self.world.bodies.get(i))
            .map_or((0, 0), |b| {
                (b.cap, if bio_t { tree::bio_limit(b.grip) } else { 0 })
            })
    }

    /// Epoch index and its absolute start year; None outside the mind window.
    pub fn epoch_of(&self, year: f64) -> Option<(u32, f64)> {
        let from = self.world.minds_from?;
        if year < from || self.world.life_until.is_some_and(|u| year > u) {
            return None;
        }
        let e = ((year - from) / BIO_EPOCH).floor();
        Some((e as u32, from + e * BIO_EPOCH))
    }

    fn span(&self, start: f64) -> f64 {
        self.world
            .life_until
            .map_or(BIO_EPOCH, |u| BIO_EPOCH.min(u - start))
    }

    /// The chronicle of an epoch (None outside Chronicle mode or the mind window). Each epoch is simulated
    /// with its own profile (bug C-1) and inherits from the previous one; ruins of an extinct
    /// civilisation fade by half per epoch instead of vanishing every third epoch (bug C-2).
    pub fn chronicle(&self, epoch: u32) -> Option<Arc<Chronicle>> {
        let CivMode::Chronicle { gifts, doom, space } = &self.mode else {
            return None;
        };
        let minds = |t: &chronicle::SpaceTarget, year: f64| {
            space
                .as_ref()
                .is_some_and(|s| s.provider.minds(&self.world, t, year))
        };
        let from = self.world.minds_from?;
        let mut cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
        let first = (0..=epoch)
            .rev()
            .find(|e| cache.contains_key(e))
            .map_or(0, |e| e + 1);
        for e in first..=epoch {
            let start = from + f64::from(e) * BIO_EPOCH;
            let span = self.span(start);
            if span <= 0.0 {
                return None;
            }
            let heritage = if e == 0 {
                None
            } else {
                cache.get(&(e - 1)).and_then(|x| x.1.clone())
            };
            let profile = self.world.profile();
            let ages: Vec<(f64, tree::Node, f64)> = gifts
                .iter()
                .filter(|g| g.year >= start && g.year < start + span)
                .map(|g| (g.year - start, g.node, g.strength))
                .collect();
            let last_epoch = self.world.life_until.is_some_and(|u| start + span >= u);
            let ch = simulate(&SimInput {
                stream: stream(self.world.seed, DOM_CIV).sub((self.world.planet, e)),
                profile: &profile,
                span,
                heritage: heritage.as_ref(),
                gifts: &ages,
                targets: space.as_ref().map_or(&[], |s| s.targets.as_slice()),
                minds: &minds,
                start,
                doom: *doom && last_epoch,
                land: &self.land,
                ages: &self.ages,
            });
            let out = ch.legacy();
            let pass = if out.carry {
                Some(out)
            } else {
                // The stronger of this epoch's ruins and the faded older ones.
                let old = heritage
                    .as_ref()
                    .filter(|h| !h.carry)
                    .and_then(|h| fade(h, 1));
                match (fade(&out, 1), old) {
                    (Some(a), Some(b)) => Some(if a.ruins >= b.ruins { a } else { b }),
                    (a, b) => a.or(b),
                }
            };
            cache.insert(e, (Arc::new(ch), pass));
        }
        cache.get(&epoch).map(|x| x.0.clone())
    }

    /// Tier steps of one epoch for one species: the tier at the epoch start and the (year, tier) steps.
    fn epoch_steps(
        &self,
        species: SpeciesId,
        epoch: u32,
        start: f64,
    ) -> (TechTier, Vec<(Year, TechTier)>) {
        let Some(ch) = self.chronicle(epoch) else {
            return (TechTier::Neolithic, Vec::new());
        };
        let (cap, bio) = self.body(species);
        let tier = |i: usize| tier_from_rung(tree::rung(ch.masks[i].0, cap, bio));
        let st = stream(self.world.seed, DOM_CIV_STEP).sub((self.world.planet, species, epoch));
        let first = if ch.masks.is_empty() {
            TechTier::Neolithic
        } else {
            tier(0)
        };
        let mut prev = first;
        let mut out: Vec<(Year, TechTier)> = Vec::new();
        for i in 1..ch.years.len() {
            let k = tier(i);
            if k != prev {
                let when = ch.years[i] - st.unit(i as u64) * (ch.years[i] - ch.years[i - 1]);
                let y = ((start + when).ceil() as Year).max(out.last().map_or(Year::MIN, |x| x.0));
                out.push((y, k));
                prev = k;
            }
        }
        (first, out)
    }

    fn raw_tier(&self, species: SpeciesId, year: Year) -> TechTier {
        match &self.mode {
            CivMode::Fixed(t) => *t,
            CivMode::Schedule { initial, changes } => changes
                .iter()
                .take_while(|c| c.0 <= year)
                .last()
                .map_or(*initial, |c| c.1),
            CivMode::Chronicle { .. } => match self.epoch_of(year as f64) {
                None => TechTier::Neolithic,
                Some((e, start)) => {
                    let (first, steps) = self.epoch_steps(species, e, start);
                    steps
                        .iter()
                        .take_while(|s| s.0 <= year)
                        .last()
                        .map_or(first, |s| s.1)
                }
            },
        }
    }

    /// THE tech source for history and the political map. A step function of the year; deterministic and
    /// independent of the order of queries. Rule 1 stands above the body's ceiling: a species without
    /// fire stays Neolithic whatever its `cap` and `bio` allow, so the cap of 2 that hydrothermal vents
    /// give aquatic species (s03 8.10) is a limit on what they can know, not a Bronze tier.
    pub fn tech_tier(&self, species: SpeciesId, year: Year) -> TechTier {
        let t = self.raw_tier(species, year);
        if self.fire_ok(species) {
            t
        } else {
            t.min(TechTier::Neolithic)
        }
    }

    /// Steps of tech_tier in (from, to], derived from the same representation.
    pub fn tech_changes(&self, species: SpeciesId, from: Year, to: Year) -> Vec<(Year, TechTier)> {
        let mut at: Vec<Year> = match &self.mode {
            CivMode::Fixed(_) => Vec::new(),
            CivMode::Schedule { changes, .. } => changes.iter().map(|c| c.0).collect(),
            CivMode::Chronicle { .. } => {
                let mut v = Vec::new();
                let Some(mf) = self.world.minds_from else {
                    return Vec::new();
                };
                let e0 = (((from as f64 - mf) / BIO_EPOCH).floor().max(0.0)) as u32;
                let e1 = (((to as f64 - mf) / BIO_EPOCH).floor().max(0.0)) as u32;
                for e in e0..=e1.min(e0 + 64) {
                    let start = mf + f64::from(e) * BIO_EPOCH;
                    v.push(start.ceil() as Year);
                    v.extend(self.epoch_steps(species, e, start).1.iter().map(|s| s.0));
                }
                v.extend(self.world.life_until.map(|u| u.floor() as Year + 1));
                v
            }
        };
        at.retain(|y| *y > from && *y <= to);
        at.sort_unstable();
        at.dedup();
        let mut prev = self.tech_tier(species, from);
        let mut out = Vec::new();
        for y in at {
            let t = self.tech_tier(species, y);
            if t != prev {
                out.push((y, t));
                prev = t;
            }
        }
        out
    }

    /// \[NEW\] The year in which the share `u` of all who lived before the machines, from the first of them on, has lived: whose
    /// year is asked for is one of them. None without a chronicle or without people.
    pub fn lived_year(&self, species: SpeciesId, u: f64) -> Option<Year> {
        let from = self.world.minds_from?;
        let ch = self.chronicle(0)?;
        let (cap, bio) = self.body(species);
        let by_hand =
            |i: &usize| tier_from_rung(tree::rung(ch.masks[*i].0, cap, bio)) < TechTier::Industrial;
        // People-years up to every frame.
        let mut lived = vec![0.0];
        // Those of the next epoch of life are others.
        let end = ((from / BIO_EPOCH).floor() + 1.0) * BIO_EPOCH - from;
        let theirs = |i: &usize| ch.years[*i] < end && by_hand(i);
        for i in (1..ch.years.len()).take_while(theirs) {
            let years = ch.years[i] - ch.years[i - 1];
            lived.push(lived[i - 1] + years * 0.5 * (ch.pops[i] + ch.pops[i - 1]));
        }
        let all = lived.last().copied().filter(|a| *a > 0.0)?;
        let want = u.clamp(0.0, 1.0) * all;
        let i = lived
            .partition_point(|l| *l < want)
            .clamp(1, lived.len() - 1);
        let part = (want - lived[i - 1]) / (lived[i] - lived[i - 1]).max(1e-300);
        let age = math::lerp(ch.years[i - 1], ch.years[i], part.clamp(0.0, 1.0));
        Some((from + age).ceil() as Year)
    }

    /// Population fill s(t); Some only in Chronicle mode (0 outside the mind window).
    pub fn civ_fill(&self, year: f64) -> Option<f64> {
        if !matches!(self.mode, CivMode::Chronicle { .. }) {
            return None;
        }
        let Some((e, start)) = self.epoch_of(year) else {
            return Some(0.0);
        };
        Some(
            self.chronicle(e)
                .map_or(0.0, |c| c.size((year - start).clamp(0.0, c.span))),
        )
    }

    fn tags_ban(&self, species: SpeciesId) -> (TagMask, KnowMask, u8, u8) {
        let p = self.world.profile();
        let (cap, bio) = self.body(species);
        let tags = if self.fire_ok(species) {
            p.tags
        } else {
            p.tags & !Tag::Fire.bit()
        };
        (tags, tree::body_ban(cap, bio), cap, bio)
    }

    /// Known nodes. Fixed/Schedule: the consistent node set of the tier (tier_mask).
    pub fn known(&self, species: SpeciesId, year: Year) -> KnowMask {
        if let (CivMode::Chronicle { .. }, Some((e, start))) =
            (&self.mode, self.epoch_of(year as f64))
        {
            let (_, ban, _, _) = self.tags_ban(species);
            return self.chronicle(e).map_or(0, |c| {
                let mask = c.mask(year as f64 - start);
                // What the body bars takes along what is built on it.
                if mask & ban == 0 {
                    mask
                } else {
                    tree::closure(mask & !ban)
                }
            });
        }
        if matches!(self.mode, CivMode::Chronicle { .. }) {
            return 0;
        }
        let (tags, ban, cap, bio) = self.tags_ban(species);
        tree::tier_mask(self.tech_tier(species, year), tags, ban, cap, bio)
    }

    /// \[NEW\] What the land knows in a year around a settlement: `people` says how many live on so many km2 there, `heard` =
    /// what the running world brought to the land. `rank` = the place of the settlement, 0..1, in the row of such circles by
    /// node. Where the level is given and no history tells how its people live, they fill their land and are at peace.
    pub fn lore(
        &self,
        species: SpeciesId,
        year: Year,
        heard: KnowMask,
        people: impl Fn(f64) -> f64,
        rank: impl Fn(tree::Node) -> f64,
    ) -> crafts::Lore {
        let known = self.known(species, year) | heard;
        let told = self.epoch_of(year as f64).and_then(|(e, start)| {
            let c = self.chronicle(e)?;
            let i = c.frame(year as f64 - start);
            Some((
                *c.lives.get(i)?,
                c.finer.get(i).cloned().unwrap_or_default(),
            ))
        });
        let (living, finer) = told.unwrap_or_else(|| {
            let (lv, p) = (tree::levels(known), self.world.profile());
            let level = |t: tree::Track| f64::from(lv[t as usize]);
            let ways = (level(tree::Track::Transport), level(tree::Track::Comms));
            (
                chronicle::Living::of(p.mind, p.grown_y, 1.0, 0.0, 1.0, ways),
                Vec::new(),
            )
        });
        let people = people(living.km2);
        crafts::Lore {
            left: living.held(known, &finer, people, rank),
            year,
            known,
            finer,
            living,
            people,
        }
    }

    pub fn rung(&self, species: SpeciesId, year: Year) -> u8 {
        let (cap, bio) = self.body(species);
        tree::rung(self.known(species, year), cap, bio)
    }

    /// External compute available to one individual.
    pub fn compute_per_person(&self, species: SpeciesId, year: Year) -> f64 {
        let m = self.known(species, year);
        if tree::has_net(m) {
            tree::compute_of(self.rung(species, year))
        } else {
            0.0
        }
    }
}

/// People of a land whose civilisation stands at `fill`: nobody without one, and with machines
/// max(0, round(fill * sum(Ks) / yield(tier) * CIV_BASE_YIELD)). None = the history of the land says it.
pub fn civ_people(fill: f64, sum_ks: f64, tier: TechTier) -> Option<u64> {
    if !(fill > 0.0) {
        return Some(0);
    }
    let y = machine_yield(tier.index())?;
    // `sum_ks` counts the people the land keeps, the table its capacity.
    let table = sum_ks * crate::hist::f0(tier.index()) / MACHINES_FILL;
    Some(math::round_half_even(fill * table / y * CIV_BASE_YIELD).max(0.0) as u64)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::geo::fixtures::even_land;

    /// A people on an even land of a quiet planet.
    pub(crate) fn civ_of(mode: CivMode, world: CivWorld) -> Civ {
        Civ::new(mode, world, even_land(), Arc::new(Ages::default()))
    }

    pub(crate) fn earth(minds_from: Option<f64>) -> CivWorld {
        CivWorld {
            seed: 7,
            planet: 3,
            path: [0; 5],
            o2_bar: 0.21,
            pressure_bar: 1.0,
            gravity_g: 1.0,
            sea_fraction: 0.7,
            minds_from,
            life_until: None,
            metal: 0.6,
            fuel: 0.6,
            fertile: 0.5,
            species: vec![Species::human()],
            shares: vec![1.0],
            bodies: vec![Body {
                grip: 0.9,
                cap: 16,
                ..Body::MAN
            }],
        }
    }
    fn chron() -> Civ {
        civ_of(
            CivMode::Chronicle {
                gifts: vec![],
                doom: false,
                space: None,
            },
            earth(Some(1_000_000.0)),
        )
    }

    #[test]
    fn fixed_and_schedule() {
        let h = Species::human().id;
        let c = civ_of(
            CivMode::from_config(&TechConfig::default()).unwrap(),
            earth(None),
        );
        assert_eq!(c.tech_tier(h, 5), TechTier::Medieval);
        assert!(c.tech_changes(h, 0, 10_000).is_empty());
        assert_eq!(c.civ_fill(5.0), None);
        assert_eq!(tier_from_rung(c.rung(h, 5)), TechTier::Medieval);
        let s = civ_of(
            CivMode::Schedule {
                initial: TechTier::Bronze,
                changes: vec![
                    (100, TechTier::Iron),
                    (300, TechTier::Bronze),
                    (500, TechTier::Modern),
                ],
            },
            earth(None),
        );
        assert_eq!(
            (
                s.tech_tier(h, 99),
                s.tech_tier(h, 100),
                s.tech_tier(h, 400),
                s.tech_tier(h, 9000)
            ),
            (
                TechTier::Bronze,
                TechTier::Iron,
                TechTier::Bronze,
                TechTier::Modern
            )
        );
        assert_eq!(
            s.tech_changes(h, 100, 500),
            vec![(300, TechTier::Bronze), (500, TechTier::Modern)]
        );
        // No fire: always Neolithic.
        let mut w = earth(None);
        w.o2_bar = 0.05;
        let nf = civ_of(CivMode::Fixed(TechTier::Modern), w);
        assert_eq!(nf.tech_tier(h, 1), TechTier::Neolithic);
        assert_eq!(nf.known(h, 1) & tree::Node::Fire.bit(), 0);
    }

    #[test]
    fn bodies_come_from_the_species_profile() {
        use crate::engine::tests::{biosphere, conditions, handle};
        let c = conditions(&handle());
        let stores = crate::surface::tests::earth_surface().stores();
        let mut b = biosphere(&c, true);
        // The second species' own grade and ceiling, not a draw from its id.
        for (grip, cap) in [(0.15, 0u8), (0.7, 13)] {
            b.species[1].manipulator = grip;
            b.species[1].tech_cap = cap;
            let w = CivWorld::new(&c, &b, stores);
            assert_eq!(
                w.bodies[1],
                Body {
                    grip,
                    cap,
                    ..Body::MAN
                }
            );
            assert_eq!(w.bodies[0], Body::of(&b.species[0]));
        }
        // The grade decides what the civilisation can make: no Grip tag for clumsy limbs alone.
        b.species.remove(0);
        b.shares = vec![1.0];
        let tags = |grip: f64| {
            let mut b = b.clone();
            b.species[0].manipulator = grip;
            CivWorld::new(&c, &b, stores).profile().tags
        };
        assert_eq!(tags(0.15) & (Tag::Grip.bit() | Tag::Fine.bit()), 0);
        assert_eq!(
            tags(0.7) & (Tag::Grip.bit() | Tag::Fine.bit()),
            Tag::Grip.bit() | Tag::Fine.bit()
        );
    }

    /// C.3.1 step 1 (requests we-society 3 / spec-society:SOC-6): metal, fuel and farmland of a
    /// civilisation are the ones of its own planet, so the resource tags follow the planet's columns.
    #[test]
    fn stores_come_from_the_planet_columns() {
        use crate::engine::tests::{biosphere, conditions, handle};
        let c = conditions(&handle());
        let b = biosphere(&c, false);
        let earth = crate::surface::tests::earth_surface();
        let with = |v: f64| {
            let mut s = earth.clone();
            for col in [
                &mut s.iron,
                &mut s.copper,
                &mut s.tin,
                &mut s.coal,
                &mut s.fertile,
            ] {
                col.fill(v);
            }
            CivWorld::new(&c, &b, s.stores())
        };
        let got = |w: &CivWorld| (w.metal, w.fuel, w.fertile);
        let gated = Tag::Metal.bit() | Tag::Fuel.bit() | Tag::Farm.bit();
        // The same species and conditions over a barren and over a rich crust.
        let (barren, rich) = (with(0.0), with(1.0));
        assert_eq!(got(&barren), (0.0, 0.0, 0.0));
        assert_eq!(got(&rich), (1.0, 1.0, 1.0));
        assert_eq!(barren.profile().tags & gated, 0);
        assert_eq!(rich.profile().tags & gated, gated);
        // The test Earth keeps its own means.
        let st = earth.stores();
        assert_eq!(
            got(&CivWorld::new(&c, &b, st)),
            (st.metal, st.fuel, st.fertile)
        );
        // Each store goes to its own field, and out-of-range means are clamped.
        assert_eq!(
            got(&CivWorld::new(
                &c,
                &b,
                Stores {
                    metal: 0.1,
                    fuel: 0.2,
                    fertile: 0.3
                }
            )),
            (0.1, 0.2, 0.3)
        );
        assert_eq!(
            got(&CivWorld::new(
                &c,
                &b,
                Stores {
                    metal: 1.7,
                    fuel: -0.2,
                    fertile: 2.0
                }
            )),
            (1.0, 0.0, 1.0)
        );
    }

    #[test]
    fn no_body_means_no_capability() {
        let h = Species::human().id;
        let year = 1_000_500;
        let empty = || CivWorld {
            species: vec![],
            shares: vec![],
            bodies: vec![],
            ..earth(Some(1_000_000.0))
        };
        assert_eq!(empty().lead_order(), Vec::<usize>::new());
        let p = empty().profile();
        assert_eq!((p.cap, p.bio, p.kinds, p.lead), (0, 0, 0, 0));
        for mode in [
            CivMode::Fixed(TechTier::Modern),
            CivMode::Chronicle {
                gifts: vec![],
                doom: false,
                space: None,
            },
        ] {
            let c = civ_of(mode, empty());
            assert_eq!(c.index(h), None);
            assert_eq!(c.body(h), (0, 0), "no made-up human ceiling");
            assert!(!c.fire_ok(h));
            assert_eq!(c.tags_ban(h).1, tree::body_ban(0, 0));
            assert_eq!(c.tech_tier(h, year), TechTier::Neolithic);
            assert!(c.tech_changes(h, year, year + 50_000).is_empty());
            assert_eq!(c.known(h, year) & tree::body_ban(0, 0), 0);
            assert_eq!((c.rung(h, year), c.compute_per_person(h, year)), (0, 0.0));
        }
        // An id this world does not have gets nothing either, not the lead species' body and fire.
        let other = SpeciesId(999);
        for mode in [
            CivMode::Fixed(TechTier::Modern),
            CivMode::Chronicle {
                gifts: vec![],
                doom: false,
                space: None,
            },
        ] {
            let c = civ_of(mode, earth(Some(1_000_000.0)));
            assert_eq!((c.index(h), c.index(other)), (Some(0), None));
            assert_eq!((c.body(h), c.body(other)), ((16, 0), (0, 0)));
            assert!(c.fire_ok(h) && !c.fire_ok(other));
            assert_eq!(c.tech_tier(other, 2_900_000), TechTier::Neolithic);
            assert!(c.tech_changes(other, 1_000_000, 2_900_000).is_empty());
            assert_eq!(
                (
                    c.rung(other, 2_900_000),
                    c.compute_per_person(other, 2_900_000)
                ),
                (0, 0.0)
            );
        }
        // A species whose body is missing does not get a human one either.
        let c = civ_of(
            CivMode::Fixed(TechTier::Modern),
            CivWorld {
                bodies: vec![],
                ..earth(None)
            },
        );
        assert_eq!(
            (c.index(h), c.body(h), c.rung(h, year)),
            (Some(0), (0, 0), 0)
        );
        // With its body, the same world does climb.
        assert!(civ_of(CivMode::Fixed(TechTier::Modern), earth(None)).rung(h, year) >= 10);
    }

    /// s04b C.5 rule 1 over s03 8.10: vents raise the ceiling of an aquatic body from 0 to 2, but without
    /// fire the tier stays Neolithic and the course of the civilisation is the same.
    #[test]
    fn a_vent_ceiling_does_not_lift_the_fire_cap() {
        let sea = Species::aquatic();
        let id = sea.id;
        let world = |cap: u8, with_humans: bool| {
            let mut w = CivWorld {
                species: vec![sea.clone()],
                shares: vec![1.0],
                bodies: vec![Body {
                    grip: 0.95,
                    cap,
                    ..Body::MAN
                }],
                ..earth(Some(1_000_000.0))
            };
            if with_humans {
                w.species.push(Species::human());
                w.shares = vec![0.2, 0.8];
                w.bodies.push(Body {
                    grip: 1.0,
                    cap: 16,
                    ..Body::MAN
                });
            }
            w
        };
        let modes = || {
            [
                CivMode::Fixed(TechTier::Modern),
                CivMode::Schedule {
                    initial: TechTier::Bronze,
                    changes: vec![(1_500_000, TechTier::Iron)],
                },
                CivMode::Chronicle {
                    gifts: vec![],
                    doom: false,
                    space: None,
                },
            ]
        };
        for with_humans in [false, true] {
            for cap in [0u8, 2] {
                for mode in modes() {
                    let c = civ_of(mode, world(cap, with_humans));
                    assert_eq!(c.body(id).0, cap);
                    for y in (1_000_000..3_000_000).step_by(100_000) {
                        assert_eq!(
                            c.tech_tier(id, y),
                            TechTier::Neolithic,
                            "cap {cap}, humans {with_humans}, year {y}"
                        );
                    }
                    assert!(c.tech_changes(id, 1_000_000, 2_900_000).is_empty());
                }
            }
        }
        let run = |cap: u8| {
            let [_, _, chronicle] = modes();
            civ_of(chronicle, world(cap, false)).chronicle(0).unwrap()
        };
        let (plain, vented) = (run(0), run(2));
        assert_eq!(
            (&plain.years, &plain.pops, &plain.masks),
            (&vented.years, &vented.pops, &vented.masks)
        );
    }

    /// The production path of the space branch (C.3.4): `Civ::chronicle` hands the fetched targets and the
    /// provider's answer about minds, asked with the absolute year, to the simulation.
    #[test]
    fn the_chronicle_uses_the_space_branch() {
        use crate::civ::chronicle::SpaceTarget;
        use crate::civ::space::tests::SyntheticTargets;
        use crate::civ::space::{TargetError, TargetProvider};

        /// The synthetic sky, where every target has minds of its own from an absolute year on.
        #[derive(Debug)]
        struct NativesFrom(f64);
        impl TargetProvider for NativesFrom {
            fn targets(&self, w: &CivWorld) -> Result<Vec<SpaceTarget>, TargetError> {
                SyntheticTargets.targets(w)
            }
            fn minds(&self, _: &CivWorld, _: &SpaceTarget, abs_year: f64) -> bool {
                abs_year >= self.0
            }
        }

        // Epoch 1 of a world with minds from year 1e6 starts at 3e6. Natives always, from 5 000 years into
        // the epoch (before the first launches have used up the targets), and never.
        let start = 1_000_000.0 + BIO_EPOCH;
        let cases = [f64::NEG_INFINITY, start + 5_000.0, f64::INFINITY];
        let (mut colonies, mut encounters) = ([0usize; 3], [0u32; 3]);
        for seed in 0..8u64 {
            let w = CivWorld {
                seed,
                ..earth(Some(1_000_000.0))
            };
            let base = civ_of(
                CivMode::Chronicle {
                    gifts: vec![],
                    doom: false,
                    space: None,
                },
                w.clone(),
            )
            .chronicle(0)
            .unwrap();
            // The epoch inherits a spacefaring civilisation, so that it launches.
            let profile = w.profile();
            let all = tree::closure(tree::reach_mask(profile.tags, profile.ban));
            let h = Heritage {
                last: all,
                ever: all,
                carry: true,
                pop: 0.9,
                stab: 0.9,
                stores: (1.0, 1.0, 1.0),
                ..base.legacy()
            };
            for (i, from) in cases.into_iter().enumerate() {
                let provider = NativesFrom(from);
                let targets = provider.targets(&w).unwrap();
                let direct = simulate(&SimInput {
                    stream: stream(seed, DOM_CIV).sub((w.planet, 1u32)),
                    profile: &profile,
                    span: BIO_EPOCH,
                    heritage: Some(&h),
                    gifts: &[],
                    targets: &targets,
                    minds: &|_, year| year >= from,
                    start,
                    doom: false,
                    land: &even_land(),
                    ages: &Ages::default(),
                });
                let space = Some(SpaceBranch {
                    targets: Arc::new(targets.clone()),
                    provider: Arc::new(provider),
                });
                let civ = civ_of(
                    CivMode::Chronicle {
                        gifts: vec![],
                        doom: false,
                        space,
                    },
                    w.clone(),
                );
                civ.cache
                    .lock()
                    .unwrap()
                    .insert(0, (base.clone(), Some(h.clone())));
                let ch = civ.chronicle(1).unwrap();
                assert_eq!(*ch, direct, "seed {seed}, natives from {from}");
                for col in &ch.colonies {
                    assert!(
                        targets.iter().any(|t| t.key == col.to),
                        "seed {seed}: {col:?} is on no provided target"
                    );
                    assert_eq!(
                        col.natives,
                        start + col.start >= from,
                        "seed {seed}, natives from {from}: {col:?}"
                    );
                }
                colonies[i] += ch.colonies.len();
                encounters[i] += ch.encounters;
            }
        }
        assert!(
            colonies.iter().all(|n| *n > 0),
            "colonies are founded on the targets: {colonies:?}"
        );
        // The middle case has encounters only if the provider is asked with the absolute year, not the age.
        assert!(
            encounters[0] > 0 && encounters[1] > 0 && encounters[2] == 0,
            "the provider decides who has minds: {encounters:?}"
        );
    }

    #[test]
    fn chronicle_is_deterministic_and_consistent() {
        let h = Species::human().id;
        let (a, b) = (chron(), chron());
        let ys: Vec<Year> = (0..40).map(|i| 1_000_000 + i * 49_000).collect();
        let fwd: Vec<TechTier> = ys.iter().map(|y| a.tech_tier(h, *y)).collect();
        let mut back: Vec<TechTier> = ys.iter().rev().map(|y| b.tech_tier(h, *y)).collect();
        back.reverse();
        assert_eq!(fwd, back);
        assert_eq!(a.chronicle(0), b.chronicle(0));
        let ch = a.chronicle(0).unwrap();
        assert!(ch.years.windows(2).all(|w| w[0] < w[1]));
        assert!(ch.pops.iter().all(|p| p.is_finite() && *p >= 0.0));
        assert_eq!(ch.masks[0].0, tree::BASE);
        assert!(
            ch.peak >= 3,
            "an Earth-like world gets past iron in 2 Myr (peak {})",
            ch.peak
        );
        assert_eq!(a.civ_fill(10.0), Some(0.0));
        assert!(a.civ_fill(1_500_000.0).unwrap() > 0.0 || ch.extinct.is_some());
        // tech_changes agrees with tech_tier over a window.
        let (from, to) = (1_000_000, 1_400_000);
        let steps = a.tech_changes(h, from, to);
        let mut cur = a.tech_tier(h, from);
        let mut it = steps.iter().peekable();
        for y in (from + 1..=to).step_by(997) {
            while it.peek().is_some_and(|s| s.0 <= y) {
                cur = it.next().unwrap().1;
            }
            assert_eq!(a.tech_tier(h, y), cur, "year {y}");
        }
        // The second epoch continues the first.
        let c1 = a.chronicle(1).unwrap();
        if ch.extinct.is_none() {
            assert_eq!(c1.masks[0].0 & !ch.masks.last().unwrap().0, 0);
        }
    }

    #[test]
    fn gifts_and_profile() {
        assert_eq!(
            Gift::parse("1200|Printing|0.5").unwrap().node,
            tree::Node::Printing
        );
        assert_eq!(
            Gift::parse("1200|coal_and_steam|1").unwrap().node,
            tree::Node::CoalAndSteam
        );
        assert!(
            Gift::parse("x|Printing|0.5").is_err()
                && Gift::parse("1|Nope|0.5").is_err()
                && Gift::parse("1|Fire|2").is_err()
        );
        let p = earth(Some(0.0)).profile();
        assert_eq!((p.cap, p.bio), (16, 0));
        assert!(p.tags & Tag::Fire.bit() != 0 && p.tags & Tag::Bio.bit() == 0);
        assert_eq!((p.mind, p.grown_y), (MindCard::default(), 16.0));
        assert_eq!(civ_people(0.5, 1000.0, TechTier::Medieval), None);
        assert_eq!(civ_people(0.0, 1000.0, TechTier::Medieval), Some(0));
        let kept = 1000.0 * MACHINES_FILL / crate::hist::f0(TechTier::Industrial.index());
        assert_eq!(civ_people(0.5, kept, TechTier::Industrial), Some(83));
        // A gift is said, then absorbed or forgotten, never both ways.
        let g = vec![Gift {
            year: 1_000_000.0 + 5000.0,
            node: tree::Node::Farming,
            strength: 1.0,
        }];
        let c = civ_of(
            CivMode::Chronicle {
                gifts: g,
                doom: false,
                space: None,
            },
            earth(Some(1_000_000.0)),
        );
        let ch = c.chronicle(0).unwrap();
        assert_eq!(ch.gifts[0][0].1, chronicle::GiftStatus::Said);
        assert!(ch.gift_status(0, 1000.0).is_none());
    }
}
