//! Civilisation chronicle of one mind epoch (s04b C.1, C.3): population fill, stability, inequality,
//! trade, stores and the mask of known discoveries, in coarse steps of 1000-2500 years.
//!
//! \[NEW\] (8b-C2, bug C-4) every draw is addressed by (step, channel, sub): a chronicle cut at age a
//! equals the prefix of the full one as far as the draws go.

use super::tree::{self, closure, durable, levels, KnowMask, Node, TagMask, Track};
use crate::hist::par::FREE_LAND;
use crate::people;
use crate::plague::{self, Plague};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use we_core::math;
use we_core::rng::Stream;

pub const DT_LOW: f64 = 2500.0;
pub const DT_MID: f64 = 1500.0;
pub const DT_HIGH: f64 = 1000.0;
/// A frame is written at least this often.
pub const FRAME_YEARS: f64 = 4000.0;
/// Horizon of ruins: an extinct civilisation's ruins halve per epoch and vanish below 0.5 (bug C-2 fix).
pub const RUIN_EPOCHS: u32 = 3;
pub const MAX_COLONIES: usize = 32;
/// Below this fill the population is extinct.
pub const VIABLE: f64 = 0.0025;
/// Years over which unsupported knowledge fades after a species change.
pub const TRANSITION: f64 = 30_000.0;
/// Length of an end-of-epoch mass extinction.
pub const DOOM_YEARS: f64 = 30_000.0;
/// Rediscovering lost knowledge is this much easier.
pub const LOST_BOOST: f64 = 2.5;
/// Fastest ship, fraction of c.
pub const LIGHT_MAX: f64 = 0.2;
/// After this many events MINOR kinds are no longer recorded.
pub const MAX_EVENTS_MINOR: usize = 600;
pub const CLIMATE_WAVE_YEARS: f64 = 40_000.0;
/// \[A\] People of a planet whose fill is one: the germs ask for a number, the chronicle knows a fill.
const FULL_PEOPLE: f64 = 5.0e8;
/// Length of a mind epoch, years (life subsystem: CYCLE 20 000 * EPOCH_CYCLES 100).
pub const BIO_EPOCH: f64 = 2_000_000.0;

/// Planet + body profile for one epoch (s04b C.3.1).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CivProfile {
    pub tags: TagMask,
    #[serde(with = "we_core::canon::u128_str")]
    pub ban: KnowMask,
    pub cap: u8,
    pub bio: u8,
    pub lead: u64,
    pub lead_water: bool,
    pub metal: f64,
    pub fuel: f64,
    pub rare: f64,
    pub fertile: f64,
    /// Human years that its peoples live through in one.
    pub pace: f64,
    pub war: f64,
    pub gravity_g: f64,
    pub kinds: u32,
    pub life_y: f64,
    pub drive: f64,
}

/// What survives into the next epoch.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Heritage {
    pub ruins: f64,
    #[serde(with = "we_core::canon::u128_str")]
    pub ever: KnowMask,
    #[serde(with = "we_core::canon::u128_str")]
    pub last: KnowMask,
    pub langs: u32,
    pub diaspora: u32,
    pub lead: u64,
    pub peak: u8,
    /// The civilisation is alive at the end of the epoch: it continues, not restarts.
    pub carry: bool,
    pub pop: f64,
    pub stab: f64,
    pub ineq: f64,
    pub stores: (f64, f64, f64),
}

/// A transferred piece of knowledge (a person teaching a node).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Gift {
    /// Absolute year.
    pub year: f64,
    pub node: Node,
    /// 0 < s <= 1.
    pub strength: f64,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GiftStatus {
    Said,
    Absorbed,
    Lost,
    Forgotten,
}

#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum GiftError {
    #[error("gift {0:?}: expected year|node|strength")]
    Shape(String),
    #[error("gift {0:?}: unknown node")]
    Node(String),
    #[error("gift {0:?}: year must be finite and 0 < strength <= 1")]
    Range(String),
}

impl Gift {
    /// Parse "year|node|strength" (the node by its English name, case-insensitive snake or camel).
    pub fn parse(s: &str) -> Result<Gift, GiftError> {
        let p: Vec<&str> = s.split('|').collect();
        if p.len() != 3 {
            return Err(GiftError::Shape(s.to_string()));
        }
        let year: f64 = p[0]
            .trim()
            .parse()
            .map_err(|_| GiftError::Range(s.to_string()))?;
        let strength: f64 = p[2]
            .trim()
            .parse()
            .map_err(|_| GiftError::Range(s.to_string()))?;
        let want: String = p[1]
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .collect::<String>()
            .to_ascii_lowercase();
        let node = Node::ALL
            .iter()
            .copied()
            .find(|n| n.name().to_ascii_lowercase() == want)
            .ok_or_else(|| GiftError::Node(s.to_string()))?;
        if !year.is_finite() || !(strength > 0.0 && strength <= 1.0) {
            return Err(GiftError::Range(s.to_string()));
        }
        Ok(Gift {
            year,
            node,
            strength,
        })
    }
    /// Parse and sort a list.
    pub fn parse_all<S: AsRef<str>>(xs: &[S]) -> Result<Vec<Gift>, GiftError> {
        let mut v = xs
            .iter()
            .map(|s| Gift::parse(s.as_ref()))
            .collect::<Result<Vec<_>, _>>()?;
        v.sort_by(|a, b| a.year.total_cmp(&b.year).then(a.node.cmp(&b.node)));
        Ok(v)
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CivEventKind {
    SpeciesChange,
    Loss,
    MassExtinction,
    Discovery,
    Rediscovery,
    War,
    Epidemic,
    Climate,
    Fall,
    Extinction,
    Contact,
    Colony,
    ColonyLost,
    Secession,
    Empire,
    EmpireFell,
    GiftAbsorbed,
}

impl CivEventKind {
    pub fn is_minor(self) -> bool {
        matches!(
            self,
            CivEventKind::War
                | CivEventKind::Epidemic
                | CivEventKind::Climate
                | CivEventKind::Discovery
                | CivEventKind::Rediscovery
        )
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CivEvent {
    /// Years since epoch start.
    pub age: f64,
    pub kind: CivEventKind,
    /// Node mask (losses, discoveries) as bits.
    #[serde(with = "we_core::canon::u128_str")]
    pub nodes: KnowMask,
    /// Colony, ColonyLost, Secession: index into 'Chronicle::colonies'. Contact: planet id of the
    /// planet met ('SpaceTarget::key'), which need not become a colony. GiftAbsorbed: gift index.
    /// Extinction: cause code, 0 exhaustion (no shock before it), 1 war, 2 epidemic, 3 climate, 4 fall,
    /// 5 mass extinction. Loss: 1 = faded after a species change, 0 = lost in a shock or in the mass
    /// extinction. 0 for every other kind.
    pub arg: u64,
}

/// A colonisation target supplied by the cosmos (space branch, C.3.4).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SpaceTarget {
    /// Planet id of the target.
    pub key: u64,
    /// Address path of the target planet.
    pub path: [i64; 5],
    /// Star system of the target (equal for planets of one star).
    pub system: u64,
    pub ly: f64,
    /// Same star system.
    pub same: bool,
    pub born: f64,
    pub dies: f64,
    pub ocean: Option<bool>,
    /// \[NEW\] Absolute year from which the target can have minds of its own; None = never. Whether
    /// it has them in a given year is the provider's answer ('TargetProvider::minds').
    pub minds_from: Option<f64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Colony {
    pub to: u64,
    pub system: u64,
    pub ly: f64,
    pub start: f64,
    pub end: f64,
    pub limit: f64,
    /// Seceded at.
    pub free: Option<f64>,
    pub kid: u64,
    pub r: f64,
    pub k: f64,
    pub natives: bool,
    pub speed: f64,
}

/// One epoch of one planet. Queries never look past the asked age.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Chronicle {
    pub years: Vec<f64>,
    pub pops: Vec<f64>,
    pub masks: Vec<canon_mask::M>,
    pub stabs: Vec<f64>,
    pub trades: Vec<f64>,
    pub ineqs: Vec<f64>,
    pub held: Vec<u32>,
    pub events: Vec<CivEvent>,
    pub colonies: Vec<Colony>,
    /// Rung -> first age it was reached (capped rung, bug C-5 fix).
    pub first: BTreeMap<u8, f64>,
    pub peak: u8,
    /// Per gift: status log (age, status).
    pub gifts: Vec<Vec<(f64, GiftStatus)>>,
    pub span: f64,
    pub ever: canon_mask::M,
    pub lead: u64,
    /// Ships are impossible on this planet with these bodies.
    pub stuck: bool,
    pub falls: u32,
    pub losses: u32,
    pub empires: u32,
    pub encounters: u32,
    /// 0 none, 1 own system, 2 other stars.
    pub reach: u8,
    pub tags: TagMask,
    pub extinct: Option<f64>,
    pub stores: (f64, f64, f64),
    pub cap: u8,
    pub bio: u8,
}

/// Serde wrapper: a KnowMask as a decimal string (canonical JSON has no 128-bit numbers).
pub mod canon_mask {
    use serde::{Deserialize, Serialize};
    #[derive(Copy, Clone, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
    #[serde(transparent)]
    pub struct M(#[serde(with = "we_core::canon::u128_str")] pub u128);
}
use canon_mask::M;

/// Far-view summary (C.3.3 overview).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CivOverview {
    pub level: u8,
    pub levels: [u8; 10],
    pub peak: u8,
    pub falls: u32,
    pub live_colonies: u32,
    pub held: u32,
    pub empires: u32,
    pub closed_by_nature: bool,
    pub losses: u32,
    pub size: f64,
    pub territory: f64,
    pub declined: bool,
}

mod ch {
    pub const KEEP: u32 = 1;
    pub const FADE: u32 = 2;
    pub const CLIMATE: u32 = 3;
    pub const DISCOVER: u32 = 4;
    pub const PICK: u32 = 5;
    pub const SHOCK: u32 = 6;
    pub const SIZE: u32 = 7;
    pub const SIDE: u32 = 8;
    pub const LOSE: u32 = 9;
    pub const LAUNCH: u32 = 10;
    pub const TARGET: u32 = 11;
    pub const NATIVES: u32 = 12;
    pub const COL_R: u32 = 13;
    pub const COL_K: u32 = 14;
    pub const COL_LOST: u32 = 15;
    pub const COL_FREE: u32 = 16;
    pub const GIFT: u32 = 17;
    pub const TAIL: u32 = 18;
    pub const FALL_FREE: u32 = 19;
    pub const GERM: u32 = 20;
}

/// Inputs of one epoch simulation.
pub struct SimInput<'a> {
    /// Stream of (planet, epoch): root.domain("society.civ").sub((planet, epoch)).
    pub stream: Stream,
    pub profile: &'a CivProfile,
    pub span: f64,
    pub heritage: Option<&'a Heritage>,
    /// Gifts as ages inside the epoch.
    pub gifts: &'a [(f64, Node, f64)],
    pub targets: &'a [SpaceTarget],
    /// minds(target, abs_year) of C.3.4: does the target have minds of its own in that year.
    pub minds: &'a dyn Fn(&SpaceTarget, f64) -> bool,
    /// Absolute year of the epoch start.
    pub start: f64,
    pub doom: bool,
}

struct Sim<'a> {
    inp: &'a SimInput<'a>,
    step: u64,
    mask: KnowMask,
    ever: KnowMask,
    lost: KnowMask,
    possible: KnowMask,
    events: Vec<CivEvent>,
    first: BTreeMap<u8, f64>,
    losses: u32,
    lose_calls: u64,
}

impl Sim<'_> {
    fn u(&self, channel: u32, sub: u64) -> f64 {
        self.inp.stream.unit((self.step, channel, sub))
    }
    fn note(&mut self, age: f64, kind: CivEventKind, nodes: KnowMask, arg: u64) {
        if self.events.len() >= MAX_EVENTS_MINOR && kind.is_minor() {
            return;
        }
        self.events.push(CivEvent {
            age,
            kind,
            nodes,
            arg,
        });
    }
    fn rung(&self) -> u8 {
        tree::rung(self.mask, self.inp.profile.cap, self.inp.profile.bio)
    }
    fn mark(&mut self, when: f64) {
        for r in 1..=self.rung() {
            self.first.entry(r).or_insert(when);
        }
    }
    fn record_gone(&mut self, age: f64, before: KnowMask, arg: u64) {
        let gone = before & !self.mask;
        if gone != 0 {
            self.lost |= gone & self.possible;
            self.losses += gone.count_ones();
            self.note(age, CivEventKind::Loss, gone, arg);
        }
    }
    fn lose(&mut self, age: f64, severity: f64) {
        let keep = durable(self.mask);
        let before = self.mask;
        let call = self.lose_calls;
        self.lose_calls += 1;
        for n in Node::ALL {
            let tier = f64::from(n.def().tier);
            if before & n.bit() != 0
                && tier >= 1.0
                && self.u(ch::LOSE, call * 128 + n.index() as u64)
                    < severity * (1.0 - keep) * (0.25 + tier / 12.0)
            {
                self.mask &= !n.bit();
            }
        }
        self.mask = closure(self.mask);
        self.record_gone(age, before, 0);
    }
}

/// simulate (s04b C.3.2).
pub fn simulate(inp: &SimInput<'_>) -> Chronicle {
    let p = inp.profile;
    let span = inp.span.max(0.0);
    let mut s = Sim {
        inp,
        step: 0,
        mask: tree::base_for(p.tags),
        ever: 0,
        lost: 0,
        possible: tree::reach_mask(p.tags, p.ban),
        events: Vec::new(),
        first: BTreeMap::new(),
        losses: 0,
        lose_calls: 0,
    };
    s.ever = s.mask;
    let mut ruin_bonus = 0.0;
    if let Some(h) = inp.heritage {
        s.lost = h.ever & s.possible & !s.mask;
        ruin_bonus = (h.ruins / 12.0).min(1.0);
    }
    let (mut pop, mut stab, mut ineq) = (0.03 + 0.05 * ruin_bonus, 0.7, 0.15);
    let (mut metal, mut fuel, mut rare) = (p.metal, p.fuel, p.rare);
    let mut fading: Vec<(f64, Node)> = Vec::new();
    let mut changed = false;
    if let Some(h) = inp.heritage.filter(|h| h.carry) {
        s.mask = h.last;
        s.ever |= s.mask;
        s.lost &= !s.mask;
        pop = h.pop;
        stab = h.stab;
        ineq = h.ineq;
        metal = metal.min(h.stores.0);
        fuel = fuel.min(h.stores.1);
        rare = rare.min(h.stores.2);
        changed = h.lead != p.lead;
        let keep = durable(s.mask);
        for n in Node::ALL {
            if s.mask & n.bit() == 0 {
                continue;
            }
            let tier = f64::from(n.def().tier);
            let must = s.possible & n.bit() == 0 && tree::BASE & n.bit() == 0;
            if must
                || (changed
                    && tier >= 1.0
                    && s.u(ch::KEEP, n.index() as u64) < (1.0 - keep) * (0.25 + tier / 12.0))
            {
                fading.push((
                    1000.0 + s.u(ch::FADE, n.index() as u64) * (TRANSITION - 1000.0),
                    n,
                ));
            }
        }
        fading.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    }
    let (pop0, mask0, stab0, ineq0) = (pop, s.mask, stab, ineq);
    let doom_at = if inp.doom && span > 2.0 * DOOM_YEARS {
        Some(span - DOOM_YEARS)
    } else {
        None
    };
    if inp.heritage.is_some_and(|h| h.carry) && mask0 != tree::BASE {
        s.mark(0.0);
    }
    if changed {
        s.note(0.0, CivEventKind::SpeciesChange, 0, 0);
    }
    let mut c = Chronicle {
        years: vec![],
        pops: vec![],
        masks: vec![],
        stabs: vec![],
        trades: vec![],
        ineqs: vec![],
        held: vec![],
        events: vec![],
        colonies: vec![],
        first: BTreeMap::new(),
        peak: 0,
        gifts: vec![Vec::new(); inp.gifts.len()],
        span,
        ever: M(0),
        lead: p.lead,
        stuck: s.possible & tree::SHIPS == 0,
        falls: 0,
        losses: 0,
        empires: 0,
        encounters: 0,
        reach: 0,
        tags: p.tags,
        extinct: None,
        stores: (metal, fuel, rare),
        cap: p.cap,
        bio: p.bio,
    };
    let mut gift_s: Vec<f64> = inp.gifts.iter().map(|g| g.2).collect();
    let mut arrivals: Vec<(f64, CivEventKind, u64)> = Vec::new();
    let (mut year, mut doomed, mut last_cause, mut empire) = (0.0f64, false, 0u64, false);
    let mut germs = Plague::settled(&plague::land(
        pop * FULL_PEOPLE,
        people::even_fed(),
        p.pace,
        false,
    ));
    let (mut frame_year, mut frame_mask, mut frame_pop) = (f64::NEG_INFINITY, u128::MAX, 0.0f64);
    while year < span {
        s.step += 1;
        let lv = levels(s.mask);
        let top = lv.iter().copied().max().unwrap_or(0);
        let dt = (if top < 3 {
            DT_LOW
        } else if top < 7 {
            DT_MID
        } else {
            DT_HIGH
        })
        .min(span - year);
        year += dt;
        // 2. fading
        if fading.first().is_some_and(|f| f.0 <= year) {
            let before = s.mask;
            while fading.first().is_some_and(|f| f.0 <= year) {
                let (_, n) = fading.remove(0);
                s.mask &= !n.bit();
            }
            s.mask = closure(s.mask);
            s.record_gone(year, before, 1);
        }
        // 3. doom
        if !doomed && doom_at.is_some_and(|d| year >= d) {
            doomed = true;
            last_cause = 5;
            s.note(year, CivEventKind::MassExtinction, 0, 0);
        }
        let f = |t: Track| f64::from(lv[t as usize]);
        let (food, mat, energy, med, comm, trans, arms, gov, sci, comp) = (
            f(Track::Food),
            f(Track::Materials),
            f(Track::Energy),
            f(Track::Medicine),
            f(Track::Comms),
            f(Track::Transport),
            f(Track::Arms),
            f(Track::Governance),
            f(Track::Knowledge),
            f(Track::Compute),
        );
        let (fuel_on, metal_on) = (fuel > 0.02, metal > 0.02);
        let eff_energy = if fuel_on || energy < 6.0 {
            energy
        } else {
            (energy - 3.0).max(3.0)
        };
        // 5. climate wave (independent of the civilisation, addressed by wave index)
        let phase = year / CLIMATE_WAVE_YEARS;
        let low = phase.floor();
        let wave_at = |i: f64| inp.stream.unit((0u64, ch::CLIMATE, i as u64));
        let wave = math::lerp(wave_at(low), wave_at(low + 1.0), phase - low);
        let strain = (wave - 0.72).max(0.0) * 2.2;
        let carrying = (0.25 + p.fertile)
            * (1.0 + 0.42 * food + 0.2 * eff_energy + 0.12 * med)
            * (1.0 - 0.5 * strain);
        // 7. population
        if doomed {
            pop *= 0.6;
            stab = (0.9 * stab).max(0.03);
            s.lose(year, 0.35);
        } else {
            pop = people::after(pop, carrying, FREE_LAND, p.pace, dt);
        }
        // 8. resources
        let used = pop * (1.0 + eff_energy) * dt * 2.2e-6;
        if energy >= 6.0 {
            fuel = (fuel - 1.6 * used).max(0.0);
        }
        if mat >= 3.0 {
            metal = (metal - 0.5 * used).max(0.0);
        }
        if energy >= 9.0 || comp >= 10.0 {
            rare = (rare - 0.25 * used).max(0.0);
        }
        fuel = p.fuel.min(fuel + 2e-7 * dt);
        metal = p.metal.min(metal + 1e-7 * dt);
        // 9. society
        let trade = ((trans + comm) / 20.0 * stab).min(1.0);
        let surplus = (food / 8.0 + 0.5 * trade).max(0.0);
        ineq = (ineq + dt * (2.4e-5 * surplus * (1.2 - ineq) - 1.2e-5 * gov / 3.0 * ineq))
            .clamp(0.03, 0.95);
        let crowd = (pop / carrying - 0.92).max(0.0) * 2.0;
        let scarce = if energy >= 6.0 && !fuel_on { 0.25 } else { 0.0 }
            + if mat >= 4.0 && !metal_on { 0.2 } else { 0.0 };
        let stress = ineq * (0.55 - 0.025 * gov).max(0.25)
            + 0.35 * (1.0 - stab)
            + scarce
            + 0.35 * strain
            + crowd;
        stab = (stab + dt * (6e-4 * (1.0 - stab) * (0.5 + gov / 12.0) - 4e-4 * stress * stab))
            .clamp(0.03, 1.0);
        // 10. discovery
        let (cands, _) = tree::candidates(s.mask, p.tags, p.ban);
        if !cands.is_empty() {
            let w: Vec<f64> = cands
                .iter()
                .map(|(n, c)| {
                    if s.lost & n.bit() != 0 {
                        c * (LOST_BOOST + 1.5 * ruin_bonus)
                    } else {
                        *c
                    }
                })
                .collect();
            let weight: f64 = w.iter().sum();
            let power = p.drive
                * (0.35 + 0.28 * sci)
                * math::powf(pop.max(0.0), 0.35)
                * (1.0 + 2.0 * trade)
                * (0.3 + stab);
            if s.u(ch::DISCOVER, 0) < 1.0 - math::exp(-weight * power * dt) {
                let mut roll = s.u(ch::PICK, 0) * weight;
                let mut pick = cands[cands.len() - 1].0;
                for (i, (n, _)) in cands.iter().enumerate() {
                    roll -= w[i];
                    if roll <= 0.0 {
                        pick = *n;
                        break;
                    }
                }
                let blocked = (tree::NEEDS_FUEL & pick.bit() != 0 && !fuel_on)
                    || (tree::NEEDS_METAL & pick.bit() != 0 && !metal_on);
                if !blocked {
                    let was_lost = s.lost & pick.bit() != 0;
                    s.mask |= pick.bit();
                    s.ever |= pick.bit();
                    s.lost &= !pick.bit();
                    s.mark(year);
                    s.note(
                        year,
                        if was_lost {
                            CivEventKind::Rediscovery
                        } else {
                            CivEventKind::Discovery
                        },
                        pick.bit(),
                        0,
                    );
                }
            }
        }
        // 11. shocks, one at most per step
        let p_war = (dt * 1.6e-4 * p.war * (0.5 + 1.5 * ineq + (1.0 - stab))).min(0.35);
        // The germs of the time, by the law of all others: only the dead no table of life holds, for the step is longer than
        // any people needs to grow back.
        let crowd = plague::land(
            pop * FULL_PEOPLE,
            people::even_fed(),
            p.pace,
            s.mask & Node::Antibiotics.bit() != 0,
        );
        let crowd = we_body::contagion::Crowd {
            visits: crowd.visits * (1.0 + trade),
            ..crowd
        };
        let step = s.step;
        let dice = |name: &str, k: u64| inp.stream.unit((step, ch::GERM, (name, k)));
        let tolls = germs.tolls(&crowd, &[], dt, dice);
        let over: f64 = tolls.values().map(|t| t.over()).sum();
        let died = (over / crowd.people.max(1.0)).clamp(0.0, 0.6);
        pop *= 1.0 - died;
        if died > plague::OUTBREAK {
            stab *= 0.92;
            last_cause = 2;
            s.note(year, CivEventKind::Epidemic, 0, 0);
        }
        let p_climate = (dt * 2e-5 * (1.0 + 8.0 * strain)).min(0.12);
        let p_fall = (dt * 1.3e-4 * (stress - 0.5).max(0.0)).min(0.4);
        let u = s.u(ch::SHOCK, 0);
        let mut fell = false;
        if u < p_war {
            pop *= 1.0 - (0.06 + 0.2 * s.u(ch::SIZE, 0) + 0.012 * arms).min(0.6);
            stab *= 0.86;
            last_cause = 1;
            s.note(year, CivEventKind::War, 0, 0);
            if s.u(ch::SIDE, 0) < 0.08 + 0.015 * arms {
                s.lose(year, 0.18);
            }
        } else if u < p_war + p_climate {
            pop *= 0.5 + 0.4 * s.u(ch::SIZE, 0);
            stab *= 0.82;
            last_cause = 3;
            s.note(year, CivEventKind::Climate, 0, 0);
            if s.u(ch::SIDE, 0) < 0.25 {
                s.lose(year, 0.15);
            }
        } else if u < p_war + p_climate + p_fall {
            pop *= 0.25 + 0.4 * s.u(ch::SIZE, 0);
            stab = 0.25 + 0.2 * s.u(ch::SIZE, 1);
            ineq = (ineq * 0.55).max(0.03);
            c.falls += 1;
            fell = true;
            last_cause = 4;
            s.note(year, CivEventKind::Fall, 0, 0);
            let sev = 0.5 + 0.4 * s.u(ch::SIDE, 0);
            s.lose(year, sev);
        }
        // 12. extinction
        if pop < VIABLE {
            pop = 0.0;
            s.mask = 0;
            c.extinct = Some(year);
            s.note(
                year,
                CivEventKind::Extinction,
                0,
                if doomed { 5 } else { last_cause },
            );
        }
        // 13. arrivals
        arrivals.sort_by(|a, b| a.0.total_cmp(&b.0));
        while arrivals.first().is_some_and(|a| a.0 <= year) {
            let (at, kind, arg) = arrivals.remove(0);
            s.note(at, kind, 0, arg);
        }
        let held_now = |cols: &[Colony], y: f64| {
            cols.iter()
                .filter(|x| x.free.is_none() && x.start <= y && x.end > y)
                .count() as u32
        };
        if c.extinct.is_some() {
            c.years.push(year);
            c.pops.push(0.0);
            c.masks.push(M(0));
            c.stabs.push(stab);
            c.trades.push(0.0);
            c.ineqs.push(ineq);
            c.held.push(held_now(&c.colonies, year));
            break;
        }
        // 15. space (only with a target provider)
        if !inp.targets.is_empty() && (s.mask & tree::SHIPS != 0 || !c.colonies.is_empty()) {
            let held: Vec<usize> = (0..c.colonies.len())
                .filter(|i| c.colonies[*i].free.is_none() && c.colonies[*i].end > year)
                .collect();
            // Carried ships that this planet and these bodies cannot build launch nothing while they fade.
            if s.mask & s.possible & tree::SHIPS != 0
                && c.colonies.len() < MAX_COLONIES
                && s.u(ch::LAUNCH, 0) < (dt * 2.5e-4 * stab * (0.4 + pop)).min(0.5)
            {
                let star = s.mask & tree::STAR != 0;
                let speed = ((0.004 + 0.012 * (energy - 8.0).max(0.0))
                    * if star { 5.0 } else { 1.0 })
                .min(LIGHT_MAX);
                let abs = inp.start + year;
                let fit = |t: &&SpaceTarget| {
                    (star || t.same)
                        && !c.colonies.iter().any(|x| x.to == t.key)
                        && t.born <= abs
                        && abs < t.dies
                        && t.ocean.is_none_or(|o| o == p.lead_water)
                };
                let mut pool: Vec<&SpaceTarget> = if star {
                    inp.targets
                        .iter()
                        .filter(fit)
                        .filter(|t| !t.same)
                        .take(6)
                        .chain(inp.targets.iter().filter(fit).filter(|t| t.same).take(2))
                        .collect()
                } else {
                    inp.targets.iter().filter(fit).collect()
                };
                pool.truncate(8);
                if !pool.is_empty() {
                    let t = pool
                        [((s.u(ch::TARGET, 0) * pool.len() as f64) as usize).min(pool.len() - 1)];
                    let arrive = year + t.ly / (speed * 1.0).max(1e-9);
                    if t.born <= inp.start + arrive && inp.start + arrive <= t.dies {
                        let natives = (inp.minds)(t, inp.start + arrive);
                        if natives {
                            c.encounters += 1;
                            arrivals.push((arrive, CivEventKind::Contact, t.key));
                        }
                        if !natives || s.u(ch::NATIVES, 0) < 0.4 {
                            let idx = c.colonies.len() as u64;
                            let k3 = s.u(ch::COL_K, 0);
                            c.colonies.push(Colony {
                                to: t.key,
                                system: t.system,
                                ly: t.ly,
                                start: arrive,
                                end: f64::INFINITY,
                                limit: t.dies - inp.start,
                                free: None,
                                kid: p.lead,
                                r: 0.5 + s.u(ch::COL_R, 0),
                                k: 2e5 + 4e7 * k3 * k3 * k3,
                                natives,
                                speed,
                            });
                            c.reach = c.reach.max(if t.same { 1 } else { 2 });
                            arrivals.push((arrive, CivEventKind::Colony, idx));
                        }
                    }
                }
            }
            for i in 0..c.colonies.len() {
                let col = &c.colonies[i];
                if !(col.start <= year && year < col.end) {
                    continue;
                }
                if s.u(ch::COL_LOST, i as u64) < (dt * 1.5e-5 * (1.0 + 6.0 * (1.0 - stab))).min(0.3)
                {
                    c.colonies[i].end = year;
                    s.note(year, CivEventKind::ColonyLost, 0, i as u64);
                } else if col.free.is_none()
                    && s.u(ch::COL_FREE, i as u64)
                        < (dt
                            * 1.2e-5
                            * (1.0 + col.ly / (2.0 + gov))
                            * if fell { 1.5 } else { 1.0 })
                        .min(0.5)
                {
                    c.colonies[i].free = Some(year);
                    s.note(year, CivEventKind::Secession, 0, i as u64);
                }
            }
            if fell {
                for i in held {
                    if c.colonies[i].free.is_none()
                        && c.colonies[i].end > year
                        && s.u(ch::FALL_FREE, i as u64) < 0.5
                    {
                        c.colonies[i].free = Some(year);
                        s.note(year, CivEventKind::Secession, 0, i as u64);
                    }
                }
            }
            let systems: std::collections::BTreeSet<u64> = c
                .colonies
                .iter()
                .filter(|x| x.free.is_none() && x.start <= year && x.end > year)
                .map(|x| x.system)
                .collect();
            let now = systems.len() >= 3;
            if now != empire {
                empire = now;
                if now {
                    c.empires += 1;
                }
                s.note(
                    year,
                    if now {
                        CivEventKind::Empire
                    } else {
                        CivEventKind::EmpireFell
                    },
                    0,
                    0,
                );
            }
        }
        // 16. gifts
        for (gi, (age, node, _)) in inp.gifts.iter().enumerate() {
            if *age > year {
                continue;
            }
            let has = |m: Node| if s.mask & m.bit() != 0 { 1.0 } else { 0.0 };
            let tau = 200.0
                + 2800.0 * has(Node::Writing)
                + 6000.0 * has(Node::KnotArchives)
                + 17000.0 * has(Node::Printing)
                + 80000.0 * has(Node::Network);
            let mut g = gift_s[gi] * math::exp(-dt / tau);
            g += (1.0 - g) * g * (trade * dt / 800.0).min(0.4);
            let last = c.gifts[gi].last().map(|x| x.1);
            if last.is_none() {
                c.gifts[gi].push((*age, GiftStatus::Said));
            }
            if last == Some(GiftStatus::Forgotten) {
                g = 0.0; // bug C-8: a forgotten gift stays forgotten
            } else if s.mask & node.bit() != 0 {
                if last != Some(GiftStatus::Absorbed) {
                    c.gifts[gi].push((year, GiftStatus::Absorbed));
                }
                g = g.max(0.5);
            } else if last == Some(GiftStatus::Absorbed) {
                c.gifts[gi].push((year, GiftStatus::Lost));
            } else if g < 0.01 {
                c.gifts[gi].push((year, GiftStatus::Forgotten));
                g = 0.0;
            } else if p.ban & node.bit() == 0
                && node.def().need & !p.tags == 0
                && tree::ok(*node, s.mask)
                && !((tree::NEEDS_FUEL & node.bit() != 0 && !fuel_on)
                    || (tree::NEEDS_METAL & node.bit() != 0 && !metal_on))
                && s.u(ch::GIFT, gi as u64) < (g * dt / 3000.0).min(0.5)
            {
                s.mask |= node.bit();
                s.ever |= node.bit();
                s.lost &= !node.bit();
                s.mark(year);
                c.gifts[gi].push((year, GiftStatus::Absorbed));
                s.note(year, CivEventKind::GiftAbsorbed, node.bit(), gi as u64);
            }
            gift_s[gi] = g;
        }
        // 17. frame
        s.ever |= s.mask;
        if s.mask != frame_mask
            || year - frame_year >= FRAME_YEARS
            || (pop / frame_pop.max(1e-9) - 1.0).abs() > 0.3
            || year >= span
        {
            c.years.push(year);
            c.pops.push(pop);
            c.masks.push(M(s.mask));
            c.stabs.push(stab);
            c.trades.push(trade);
            c.ineqs.push(ineq);
            c.held.push(held_now(&c.colonies, year));
            frame_year = year;
            frame_mask = s.mask;
            frame_pop = pop;
        }
        c.stores = (metal, fuel, rare);
    }
    if c.years.first().is_none_or(|y| *y > 0.0) {
        let t0 = c.trades.first().copied().unwrap_or(0.0);
        c.years.insert(0, 0.0);
        c.pops.insert(0, pop0);
        c.masks.insert(0, M(mask0));
        c.stabs.insert(0, stab0);
        c.trades.insert(0, t0);
        c.ineqs.insert(0, ineq0);
        c.held.insert(0, 0);
    }
    for col in c.colonies.iter_mut() {
        if col.end.is_infinite() {
            col.end = span + (0.2 + inp.stream.unit((0u64, ch::TAIL, col.to))) * 1e6;
        }
        col.end = col.end.min(col.limit);
    }
    c.peak = c
        .masks
        .iter()
        .map(|m| tree::rung(m.0, p.cap, p.bio))
        .max()
        .unwrap_or(0);
    c.ever = M(s.ever);
    c.first = s.first;
    c.losses = s.losses;
    s.events.sort_by(|a, b| a.age.total_cmp(&b.age));
    c.events = s.events;
    c
}

impl Chronicle {
    /// Frame index: max(0, upper_bound(years, age) - 1).
    pub fn frame(&self, age: f64) -> usize {
        self.years.partition_point(|y| *y <= age).saturating_sub(1)
    }
    /// Fill at an age: geometric interpolation between frames (linear if either is <= 0).
    pub fn size(&self, age: f64) -> f64 {
        let i = self.frame(age);
        let Some(&p0) = self.pops.get(i) else {
            return 0.0;
        };
        let (Some(&p1), Some(&y1)) = (self.pops.get(i + 1), self.years.get(i + 1)) else {
            return p0;
        };
        let y0 = self.years[i];
        let w = if y1 > y0 {
            ((age - y0) / (y1 - y0)).clamp(0.0, 1.0)
        } else {
            0.0
        };
        if p0 <= 0.0 || p1 <= 0.0 {
            p0 + (p1 - p0) * w
        } else {
            math::powf(p0, 1.0 - w) * math::powf(p1, w)
        }
    }
    pub fn mask(&self, age: f64) -> KnowMask {
        self.masks.get(self.frame(age)).map_or(0, |m| m.0)
    }
    /// Capped rung at an age.
    pub fn rung(&self, age: f64) -> u8 {
        tree::rung(self.mask(age), self.cap, self.bio)
    }
    /// Settled and connected share of regions (far view).
    pub fn territory(&self, age: f64) -> f64 {
        let lv = levels(self.mask(age));
        (0.08
            + 0.05 * f64::from(lv[Track::Transport as usize])
            + 0.03 * f64::from(lv[Track::Governance as usize])
            + 0.5 * math::sqrt(self.size(age).max(0.0)))
        .min(1.0)
    }
    /// The civilisation stood higher before.
    pub fn declined(&self, age: f64) -> bool {
        let i = self.frame(age);
        self.masks
            .iter()
            .take(i + 1)
            .map(|m| tree::rung(m.0, self.cap, self.bio))
            .max()
            .unwrap_or(0)
            > self.rung(age)
    }
    pub fn count(&self, kind: CivEventKind, age: f64) -> usize {
        self.events
            .iter()
            .filter(|e| e.kind == kind && e.age <= age)
            .count()
    }
    /// External compute per individual.
    pub fn compute(&self, age: f64) -> f64 {
        if tree::has_net(self.mask(age)) {
            tree::compute_of(self.rung(age))
        } else {
            0.0
        }
    }
    /// colony_people = k (1 - exp(-(age - start) r / 4000)) + 50 inside \[start, end), else 0.
    pub fn colony_people(&self, i: usize, age: f64) -> f64 {
        match self.colonies.get(i) {
            Some(c) if age >= c.start && age < c.end => {
                c.k * (1.0 - math::exp(-(age - c.start) * c.r / 4000.0)) + 50.0
            }
            _ => 0.0,
        }
    }
    pub fn gift_status(&self, gift: usize, age: f64) -> Option<GiftStatus> {
        self.gifts
            .get(gift)?
            .iter()
            .rfind(|x| x.0 <= age)
            .map(|x| x.1)
    }
    pub fn overview(&self, age: f64) -> CivOverview {
        let i = self.frame(age);
        CivOverview {
            level: self.rung(age),
            levels: levels(self.mask(age)),
            peak: self
                .masks
                .iter()
                .take(i + 1)
                .map(|m| tree::rung(m.0, self.cap, self.bio))
                .max()
                .unwrap_or(0),
            falls: self.count(CivEventKind::Fall, age) as u32,
            live_colonies: self
                .colonies
                .iter()
                .filter(|c| c.start <= age && age < c.end)
                .count() as u32,
            held: self.held.get(i).copied().unwrap_or(0),
            empires: self.count(CivEventKind::Empire, age) as u32,
            closed_by_nature: self.stuck,
            losses: self.count(CivEventKind::Loss, age) as u32,
            size: self.size(age),
            territory: self.territory(age),
            declined: self.declined(age),
        }
    }
    /// legacy (C.3.6).
    pub fn legacy(&self) -> Heritage {
        let n = self.years.len().saturating_sub(1);
        Heritage {
            ruins: f64::from(levels(self.ever.0).iter().copied().max().unwrap_or(0)),
            ever: self.ever.0,
            last: self.masks.last().map_or(0, |m| m.0),
            langs: 1
                + self.falls
                + self.colonies.iter().filter(|c| c.free.is_some()).count() as u32,
            diaspora: self.colonies.iter().filter(|c| c.end >= self.span).count() as u32,
            lead: self.lead,
            peak: self.peak,
            carry: self.extinct.is_none(),
            pop: self.pops.get(n).copied().unwrap_or(0.0),
            stab: self.stabs.get(n).copied().unwrap_or(0.7),
            ineq: self.ineqs.get(n).copied().unwrap_or(0.15),
            stores: self.stores,
        }
    }
}

/// fade: an extinct civilisation's heritage after 'epochs' more epochs; None when the ruins are gone.
pub fn fade(h: &Heritage, epochs: u32) -> Option<Heritage> {
    let keep = math::powi(0.5, epochs as i32);
    let ruins = h.ruins * keep;
    if ruins < 0.5 {
        return None;
    }
    Some(Heritage {
        ruins,
        langs: ((f64::from(h.langs) * keep) as u32).max(1),
        diaspora: (f64::from(h.diaspora) * keep) as u32,
        carry: false,
        ..h.clone()
    })
}

#[cfg(test)]
mod tests {
    use super::super::tree::Tag;
    use super::*;
    use crate::{stream, DOM_CIV};

    const START: f64 = 3.0e6;

    /// Three bodies of the home system and three other stars, all alive all the time.
    fn sky() -> Vec<SpaceTarget> {
        (0..6u64)
            .map(|i| {
                let same = i < 3;
                SpaceTarget {
                    key: 1001 + i,
                    path: [0; 5],
                    system: if same { 0 } else { i },
                    ly: if same {
                        1e-5 * (i + 1) as f64
                    } else {
                        4.0 * i as f64
                    },
                    same,
                    born: 0.0,
                    dies: 1.0e12,
                    ocean: None,
                    minds_from: None,
                }
            })
            .collect()
    }

    /// A living civilisation that carries every reachable node of a planet with rare elements into an
    /// epoch with or without them.
    fn spacefaring(seed: u64, rare: bool, natives: bool) -> Chronicle {
        let rich = {
            let p = crate::civ::tests::earth(Some(1_000_000.0)).profile(0);
            CivProfile {
                tags: p.tags | Tag::Rare.bit(),
                ..p
            }
        };
        let know = tree::reach_mask(rich.tags, rich.ban);
        assert_ne!(know & tree::SHIPS, 0, "the heritage knows ships");
        let h = Heritage {
            ruins: 0.0,
            ever: know,
            last: know,
            langs: 1,
            diaspora: 0,
            lead: rich.lead,
            peak: 0,
            carry: true,
            pop: 0.9,
            stab: 0.9,
            ineq: 0.15,
            stores: (1.0, 1.0, 1.0),
        };
        let profile = if rare {
            rich
        } else {
            CivProfile {
                tags: rich.tags & !Tag::Rare.bit(),
                ..rich
            }
        };
        simulate(&SimInput {
            stream: stream(seed, DOM_CIV).sub((3u64, 1u32)),
            profile: &profile,
            span: 5.0e5,
            heritage: Some(&h),
            gifts: &[],
            targets: &sky(),
            minds: &|_, _| natives,
            start: START,
            doom: false,
        })
    }

    #[test]
    fn carried_ships_that_cannot_be_built_here_launch_nothing() {
        let mut founded = 0;
        for seed in 0..16 {
            let poor = spacefaring(seed, false, false);
            assert!(
                poor.stuck && poor.masks[0].0 & tree::SHIPS != 0,
                "ships are known at the start and out of reach"
            );
            assert!(poor.colonies.is_empty(), "seed {seed}: {:?}", poor.colonies);
            // The same civilisation with rare elements does launch.
            let rich = spacefaring(seed, true, false);
            assert!(!rich.stuck);
            founded += rich.colonies.len();
        }
        assert!(founded > 0);
    }

    #[test]
    fn a_contact_names_the_planet_met() {
        let sky = sky();
        let (mut met, mut founded) = (0, 0);
        for seed in 0..16 {
            let c = spacefaring(seed, true, true);
            let of = |kind: CivEventKind| c.events.iter().filter(move |e| e.kind == kind);
            for e in of(CivEventKind::Contact) {
                assert!(
                    sky.iter().any(|t| t.key == e.arg),
                    "seed {seed}: {e:?} names no target"
                );
                met += 1;
            }
            for e in of(CivEventKind::Colony) {
                let col = &c.colonies[e.arg as usize];
                assert_eq!(col.start, e.age);
                // Everybody has natives here, so the ship that founded the colony met them on arrival.
                assert!(
                    of(CivEventKind::Contact).any(|m| m.age == e.age && m.arg == col.to),
                    "seed {seed}: {col:?}"
                );
                founded += 1;
            }
        }
        assert!(
            founded > 0 && met > founded,
            "some contacts found no colony: {met} contacts, {founded} colonies"
        );
    }
}
