//! Civilisation chronicle of one mind epoch (s04b C.1, C.3): population fill, stability, inequality,
//! trade, stores and the mask of known crafts, in steps of 20 to 2500 years, the shorter the more happens.
//!
//! \[NEW\] Before the machines a people lives by the laws of its settlements: its land feeds it by the very count of the map
//! (`crate::geo::Land`), the cold and the disasters are those of its planet (`super::ages`), and wars, want and falls come out
//! of the law of power (`super::order`). None of them is drawn.
//!
//! \[NEW\] Nothing is found or lost by a draw. A craft is found when those with free hours, the matter and the crafts before
//! it have tried long enough; it lives in the circles of the land by `we_mind::mind::lore` and is gone when the roads bring
//! it back more slowly than it dies out. What can be burnt and dug is counted in tonnes.
//!
//! \[NEW\] (8b-C2, bug C-4) every draw that is left (germs, colonies, the shocks of an age of machines) is addressed by
//! (step, channel, sub).

use super::ages::Ages;
use super::crafts::{asked_h, craft};
use super::order::Order;
use super::tree::{self, levels, KnowMask, Node, TagMask, Track};
use crate::geo::{Feeds, Land, FED_TIERS};
use crate::hist::par::FREE_LAND;
use crate::people;
use crate::plague::{self, Plague};
use crate::power;
use crate::tech::tier_from_rung;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use we_contracts::world::MindCard;
use we_core::math;
use we_core::rng::Stream;
use we_mind::mind::lore::{tries_h, Craft, Folk};
use we_mind::mind::skills::half_years;

/// The longest and the shortest step, years.
pub const DT_MAX: f64 = 2500.0;
pub const DT_MIN: f64 = 20.0;
/// A frame is written at least this often.
pub const FRAME_YEARS: f64 = 4000.0;
/// Horizon of ruins: an extinct civilisation's ruins halve per epoch and vanish below 0.5 (bug C-2 fix).
pub const MAX_COLONIES: usize = 32;
/// \[A\] Below this fill the people is gone: 5000 heads.
pub const VIABLE: f64 = 1.0e-5;
/// \[A\] The fill a people begins with.
const FIRST: f64 = 2.0e-4;
/// Length of an end-of-epoch mass extinction.
pub const DOOM_YEARS: f64 = 30_000.0;
/// Fastest ship, fraction of c.
pub const LIGHT_MAX: f64 = 0.2;
/// After this many events MINOR kinds are no longer recorded.
pub const MAX_EVENTS_MINOR: usize = 600;
/// \[A\] What the worst cold of its ice takes from the order of an age of machines.
const COLD_STRAIN: f64 = 0.6;
/// People of a planet whose fill is one.
const FULL_PEOPLE: f64 = 5.0e8;
/// \[A\] Land on which a people with machines lives, km2, and the way one goes to the neighbours and back in a day on foot, km.
const LAND_KM2: f64 = 1.0e8;
const CIRCLE_KM: f64 = 10.0;
/// \[A\] Free hours of a head a year where the land has room and where it is full, and what machines give back of the work.
const FREE_H: (f64, f64) = (1500.0, 450.0);
const MACHINES_FREE_H: f64 = 1000.0;
/// \[A\] The part of a people that moves from one circle to another in a year.
const MOVES: f64 = 0.01;
/// \[A\] Part of the lands that war comes to in a year when the chronicle calls it a time of wars, and the harvest that is lost
/// when it calls a disaster one.
const WAR_TIMES: f64 = 0.05;
const BLOW: f64 = 0.1;
/// \[A\] The longest step while a people grows into its land.
const DT_GROWS: f64 = 100.0;
/// \[A\] What a planet rich in it has of coal, of ore metals and of heavy ones that split, t, and what a head uses of them a
/// year among machines: coal, metal that is not melted again, heavy metal.
const COAL_T: f64 = 1.0e13;
const METAL_T: f64 = 8.0e11;
const RARE_T: f64 = 1.0e8;
const COAL_HEAD_T: f64 = 2.0;
const METAL_HEAD_T: f64 = 0.035;
const RARE_HEAD_T: f64 = 1.0e-5;
/// \[A\] The part of its store that the earth lays down anew in a year: coal over 300 million years, ores over a billion.
const COAL_GROWS: f64 = 3.0e-9;
const METAL_GROWS: f64 = 1.0e-9;
/// \[A\] Years in which a people makes a craft its own that it was told whole.
const GIFT_Y: f64 = 3000.0;
/// Below this part a store is too thin and too deep to be dug.
const SPENT: f64 = 0.02;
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
    /// The mind of the leading species and the age at which it is grown, years.
    pub mind: MindCard,
    pub grown_y: f64,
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
    /// 5 mass extinction. 0 for every other kind.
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
    pub lives: Vec<Living>,
    /// By frame and node: better ways of its craft.
    pub finer: Vec<Vec<u8>>,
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
    pub const SHOCK: u32 = 6;
    pub const SIZE: u32 = 7;
    pub const LAUNCH: u32 = 10;
    pub const TARGET: u32 = 11;
    pub const NATIVES: u32 = 12;
    pub const COL_R: u32 = 13;
    pub const COL_K: u32 = 14;
    pub const COL_LOST: u32 = 15;
    pub const COL_FREE: u32 = 16;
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
    /// What the land feeds, and what the planet does to it.
    pub land: &'a Land,
    pub ages: &'a Ages,
}

struct Sim<'a> {
    inp: &'a SimInput<'a>,
    step: u64,
    mask: KnowMask,
    ever: KnowMask,
    possible: KnowMask,
    /// By node: hours it has been tried, and the year its last master died.
    tried: Vec<f64>,
    lost: Vec<Option<f64>>,
    /// By node: better ways found at the work, and the hours worked since the last.
    finer: Vec<u8>,
    worked: Vec<f64>,
    /// Hands that the crafts of a circle take.
    busy: f64,
    events: Vec<CivEvent>,
    first: BTreeMap<u8, f64>,
    losses: u32,
}

/// What the crafts of a land live by.
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Living {
    pub folk: Folk,
    /// People of a circle.
    pub circle: f64,
    /// Land of a circle, km2.
    pub km2: f64,
    /// Moves to a neighbour circle in a year, for each head.
    pub roads: f64,
    /// Hands that the crafts of a circle of the land take.
    pub busy: f64,
}

/// A craft in one circle.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Turns {
    /// Hands it takes there.
    pub hands: f64,
    /// Part of such circles that has it.
    pub part: f64,
    /// How often a year a circle that has it loses it, and one without it gets it from another.
    pub lost_y: f64,
    pub comes_y: f64,
}

/// Land around a settlement from which one is there and back in a day, km2.
fn circle_km2(transport: f64) -> f64 {
    let day_km = CIRCLE_KM * (1.0 + 0.2 * transport);
    std::f64::consts::PI * day_km * day_km
}

impl Living {
    /// The life of a kind in a land filled to `full` of what it feeds, with `machines` 0..1 and the levels of its transport and
    /// its comms. Who lives there is not said yet: `circle` and `busy` are 0.
    pub fn of(
        mind: MindCard,
        grown_y: f64,
        full: f64,
        machines: f64,
        stab: f64,
        (transport, comms): (f64, f64),
    ) -> Living {
        Living {
            folk: Folk {
                card: mind,
                grown_y,
                half_y: half_years(),
                free_h: math::lerp(FREE_H.0, FREE_H.1, full) + MACHINES_FREE_H * machines,
            },
            circle: 0.0,
            km2: circle_km2(transport),
            roads: MOVES * stab * (1.0 + transport + comms),
            busy: 0.0,
        }
    }
    /// The part of the circles of so many people that has a craft which the land knows, and the hands it takes in one of them.
    pub fn spread(&self, c: &Craft, people: f64, asked_h: f64, busy: f64) -> (f64, f64) {
        let t = self.turns(c, people, asked_h, busy);
        (t.part, t.hands)
    }

    /// How a circle of so many people comes to a craft which the land knows and loses it again. All crafts of such a circle
    /// ask for `asked_h` hours a year of a head and take `busy` hands. A master who moves brings it to where it is gone.
    pub fn turns(&self, c: &Craft, people: f64, asked_h: f64, busy: f64) -> Turns {
        let f = &self.folk;
        let hands = c.hands(people, asked_h, f);
        let c = Craft {
            asked_h: c.asked_h * (f.free_h / asked_h).min(1.0),
            ..*c
        };
        let roads = self.roads * c.masters(people, f);
        let lost_y = c.lost_y(people, busy.max(hands), f);
        // It comes with whom one meets from where it is.
        let part = (1.0 - lost_y / roads.max(1e-12)).max(0.0);
        Turns {
            hands,
            part,
            lost_y,
            comes_y: roads * part,
        }
    }

    /// Which of the `known` crafts a circle of so many people holds, each with its better ways, `finer`: first what it asks for
    /// most, as long as it has the hands to teach one more. A craft that a part of such circles would keep is held by this one
    /// if its place in their row, `rank`, is within the part.
    pub fn held(
        &self,
        known: KnowMask,
        finer: &[u8],
        people: f64,
        rank: impl Fn(Node) -> f64,
    ) -> KnowMask {
        let asked = asked_h(known);
        let better = |n: Node| craft(n).finer(finer.get(n.index()).copied().unwrap_or(0));
        let mut wanted: Vec<Node> = Node::ALL
            .into_iter()
            .filter(|n| known & n.bit() != 0)
            .collect();
        wanted.sort_by(|a, b| craft(*b).asked_h.total_cmp(&craft(*a).asked_h));
        let (mut mask, mut busy) = (known & tree::BASE, 0.0);
        for n in wanted.into_iter().filter(|n| tree::BASE & n.bit() == 0) {
            let c = better(n);
            let hands = c.hands(people, asked, &self.folk);
            if self.spread(&c, people, asked, busy + hands).0 > rank(n) {
                mask |= n.bit();
                busy += hands;
            }
        }
        mask
    }
}

/// What a land gives to its crafts in a step.
struct Ground {
    people: f64,
    living: Living,
    fuel: bool,
    metal: bool,
    rare: bool,
}

impl Ground {
    /// Whether the matter and the power a node lives by are at hand.
    fn bears(&self, n: Node, mask: KnowMask) -> bool {
        let of = |m: KnowMask| m & n.bit() != 0;
        (self.fuel || !of(tree::NEEDS_FUEL))
            && (self.metal || !of(tree::NEEDS_METAL))
            && (self.rare || !of(tree::NEEDS_RARE))
            && (!of(tree::NEEDS_POWER) || tree::power(mask, self.fuel, self.rare))
    }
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
    fn record_gone(&mut self, age: f64, before: KnowMask) {
        let gone = before & !self.mask;
        if gone != 0 {
            for n in Node::ALL.iter().filter(|n| gone & n.bit() != 0) {
                self.lost[n.index()] = Some(age);
                self.tried[n.index()] = 0.0;
                (self.finer[n.index()], self.worked[n.index()]) = (0, 0.0);
            }
            self.losses += gone.count_ones();
            self.note(age, CivEventKind::Loss, gone, 0);
        }
    }
    /// Those who live by a craft find better ways of it at their work, as many as can still be handed on.
    fn refine(&mut self, dt: f64, land: &Ground, asked: f64) {
        let l = &land.living;
        let told = tries_h(land.people, &l.folk) / l.folk.free_h * (l.folk.free_h / asked).min(1.0);
        for n in Node::ALL.into_iter().filter(|n| self.mask & n.bit() != 0) {
            let (i, c) = (n.index(), craft(n));
            self.worked[i] += told * c.asked_h * dt;
            if self.worked[i] < c.finer_h(n.def().tier, self.finer[i]) {
                continue;
            }
            let next = self.finer[i].saturating_add(1);
            if l.spread(&c.finer(next), l.circle, asked, self.busy).0 > 0.0 {
                (self.finer[i], self.worked[i]) = (next, 0.0);
            }
        }
    }
    /// The crafts of a land over `dt` years up to `age`. Returns the years until the next find, were all to stay as it is.
    fn live(&mut self, age: f64, dt: f64, land: &Ground) -> f64 {
        let before = self.mask;
        let (asked, busy, circle) = (asked_h(before), self.busy, land.living.circle);
        let spread = |c: &Craft, asked: f64, busy: f64| land.living.spread(c, circle, asked, busy);
        // What the kind was born to is learned by living, not in lessons; its better ways are not.
        let born = tree::BASE & self.possible;
        let mut hands_now = 0.0;
        for n in Node::ALL.into_iter().filter(|n| before & n.bit() != 0) {
            let i = n.index();
            let (part, hands) = spread(&craft(n).finer(self.finer[i]), asked, busy);
            if born & n.bit() == 0 {
                hands_now += part * hands;
            }
            let bears = self.possible & n.bit() != 0 && land.bears(n, before);
            if bears && part <= 0.0 && self.finer[i] > 0 {
                self.finer[i] -= 1;
            } else if !bears || part <= 0.0 && born & n.bit() == 0 {
                self.mask &= !n.bit();
            }
        }
        self.record_gone(age, before);
        // A generation or two until the hands have moved to where they are asked for.
        self.busy = math::lerp(busy, hands_now, 0.5);
        self.refine(dt, land, asked);
        // Who has free hours tries what he lacks, the more the more it is asked for.
        let asked = asked_h(self.mask);
        // It is found for good where hands are left that can hand it on.
        let holds = |c: &Craft| {
            let asked = asked + c.asked_h;
            let hands = c.hands(circle, asked, &land.living.folk);
            spread(c, asked, busy + hands).0 > 0.0
        };
        let open: Vec<Node> = Node::ALL
            .into_iter()
            .filter(|n| {
                (self.mask | !self.possible) & n.bit() == 0
                    && tree::ok(*n, self.mask)
                    && land.bears(*n, self.mask | n.bit())
                    && holds(craft(*n))
            })
            .collect();
        let lack: f64 = open.iter().map(|n| craft(*n).asked_h).sum();
        let hours_y = tries_h(land.people, &land.living.folk) * tree::remembers(self.mask);
        let mut next = f64::INFINITY;
        for n in open {
            let (i, c) = (n.index(), craft(n));
            let since = self.lost[i].map(|y| age - y);
            let a_year = hours_y * c.asked_h / lack * c.told_by_things(since);
            let need = c.find_h(n.def().tier);
            self.tried[i] += a_year * dt;
            if self.tried[i] < need {
                next = next.min((need - self.tried[i]) / a_year.max(1e-9));
                continue;
            }
            self.mask |= n.bit();
            self.ever |= n.bit();
            self.mark(age);
            let kind = if since.is_some() {
                CivEventKind::Rediscovery
            } else {
                CivEventKind::Discovery
            };
            self.note(age, kind, n.bit(), 0);
            next = 0.0;
        }
        next
    }
}

/// The years from one cosmic year to another, piece by piece: how many, what part of the harvest they lose and what part of the
/// people a disaster kills in them.
fn spells(ages: &Ages, from: f64, to: f64) -> Vec<(f64, f64, f64)> {
    let mut out = Vec::new();
    let mut at = from;
    for h in ages.hard(from, to) {
        let (a, b) = (h.from.max(from), h.to.min(to));
        out.push((a - at, 0.0, 0.0));
        let part = (b - a) / (h.to - h.from);
        out.push((b - a, h.lost, 1.0 - math::powf(1.0 - h.died, part)));
        at = b;
    }
    out.push((to - at, 0.0, 0.0));
    out.retain(|x| x.0 > 0.0);
    out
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
        possible: tree::reach_mask(p.tags, p.ban),
        tried: vec![0.0; Node::ALL.len()],
        lost: vec![None; Node::ALL.len()],
        finer: vec![0; Node::ALL.len()],
        worked: vec![0.0; Node::ALL.len()],
        busy: 0.0,
        events: Vec::new(),
        first: BTreeMap::new(),
        losses: 0,
    };
    s.ever = s.mask;
    if let Some(h) = inp.heritage {
        // The things of those before lie since their end, one epoch and more ago: only the ruins that last tell anything.
        for n in Node::ALL.iter().filter(|n| h.ever & n.bit() != 0) {
            s.lost[n.index()] = Some(if h.carry { 0.0 } else { -BIO_EPOCH });
        }
    }
    let (mut pop, mut stab, mut ineq) = (FIRST, 0.7, 0.15);
    let (mut metal, mut fuel, mut rare) = (p.metal, p.fuel, p.rare);
    let mut changed = false;
    if let Some(h) = inp.heritage {
        // What was dug is gone, whoever dug it.
        metal = metal.min(h.stores.0);
        fuel = fuel.min(h.stores.1);
        rare = rare.min(h.stores.2);
    }
    if let Some(h) = inp.heritage.filter(|h| h.carry) {
        s.mask = h.last;
        s.ever |= s.mask;
        pop = h.pop;
        stab = h.stab;
        ineq = h.ineq;
        changed = h.lead != p.lead;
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
        lives: vec![],
        finer: vec![],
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
    let (mut next_find, mut carrying_was) = (0.0f64, f64::INFINITY);
    let mut arrivals: Vec<(f64, CivEventKind, u64)> = Vec::new();
    let (mut year, mut doomed, mut last_cause, mut empire) = (0.0f64, false, 0u64, false);
    let mut germs = Plague::settled(&plague::land(
        pop * FULL_PEOPLE,
        people::even_fed(),
        p.pace,
        false,
    ));
    let mut order = match inp.heritage.filter(|h| h.carry) {
        Some(h) => Order::after(h.stab),
        None => Order::free(),
    };
    let (mut by_hand, mut fed) = (true, people::even_fed());
    let mut pop_was = 0.0;
    let mut begun = inp.heritage.is_some_and(|h| h.carry);
    let (mut frame_year, mut frame_mask, mut frame_pop) = (f64::NEG_INFINITY, u128::MAX, 0.0f64);
    while year < span {
        s.step += 1;
        let lv = levels(s.mask);
        let (fuel_on, metal_on, rare_on) = (fuel > SPENT, metal > SPENT, rare > SPENT);
        let power = tree::power(s.mask, fuel_on, rare_on);
        // Machines eat their coal in a few hundred years.
        let burnt_y = if power && fuel_on {
            fuel * COAL_T / (pop * FULL_PEOPLE * COAL_HEAD_T) / 8.0
        } else {
            DT_MAX
        };
        let grows = if by_hand {
            pop > 1.05 * pop_was
        } else {
            pop < 0.9 * carrying_was
        };
        pop_was = pop;
        let dt = next_find
            .min(burnt_y)
            .min(if grows { DT_GROWS } else { DT_MAX })
            .clamp(DT_MIN, DT_MAX)
            .min(span - year);
        year += dt;
        // 3. doom
        if !doomed && doom_at.is_some_and(|d| year >= d) {
            doomed = true;
            last_cause = 5;
            s.note(year, CivEventKind::MassExtinction, 0, 0);
        }
        let f = |t: Track| f64::from(lv[t as usize]);
        let (food, mat, energy, med, comm, trans, arms, gov) = (
            f(Track::Food),
            f(Track::Materials),
            f(Track::Energy),
            f(Track::Medicine),
            f(Track::Comms),
            f(Track::Transport),
            f(Track::Arms),
            f(Track::Governance),
        );
        let eff_energy = if power { energy } else { energy.min(5.0) };
        // 5. the ice of the planet and what its land feeds by the ways its people knows
        let now = inp.start + year;
        let cold = inp.ages.cold(now - 0.5 * dt);
        let tier = tier_from_rung(s.rung()).index();
        let way = if s.mask & tree::SOWS == 0 {
            0
        } else {
            1 + tier.min(FED_TIERS - 1)
        };
        let mut land = inp.land.feeds(way, cold);
        let strain = COLD_STRAIN * cold;
        if !by_hand && power::holds_in(tier) {
            order = Order::after(stab);
        }
        by_hand = power::holds_in(tier);
        if !by_hand {
            fed = people::even_fed();
            let fills = (0.25 + p.fertile)
                * tree::feeds(s.mask, power)
                * (1.0 + 0.05 * med)
                * (1.0 - 0.5 * strain);
            land = Feeds {
                keeps: land.keeps.max(fills * FULL_PEOPLE),
                most: FREE_LAND,
                near: 1.0 / LAND_KM2,
            };
        }
        let carrying = land.keeps / FULL_PEOPLE;
        carrying_was = carrying;
        // No kind comes to minds where nothing feeds it: the first of them wait for the ice to go.
        begun |= carrying > 2.0 * FIRST;
        if !begun {
            continue;
        }
        // 7. population
        let (mut fell, was_whole, was_war) = (false, order.whole, order.wars);
        if doomed {
            pop *= 0.6;
            stab = (0.9 * stab).max(0.03);
        } else if by_hand {
            for (years, lost, died) in spells(inp.ages, now - dt, now) {
                if lost >= BLOW || died >= BLOW {
                    last_cause = 3;
                    let part = (1000.0 * lost.max(died)).round() as u64;
                    s.note(year, CivEventKind::Climate, 0, part);
                }
                let heads = pop * FULL_PEOPLE * (1.0 - died);
                let y = order.live(heads, &land, 1.0 - lost, (tier, p.pace), years);
                (pop, fed) = (y.people / FULL_PEOPLE, y.fed);
            }
            stab = order.calm().clamp(0.03, 1.0);
            ineq = order.hold.dues.clamp(0.03, 0.95);
            if order.wars >= WAR_TIMES && was_war < WAR_TIMES {
                last_cause = 1;
                s.note(year, CivEventKind::War, 0, 0);
            }
            let apart = power::rules().breaks_up;
            if order.whole < apart && was_whole >= apart {
                (fell, last_cause) = (true, 4);
                c.falls += 1;
                s.note(year, CivEventKind::Fall, 0, 0);
            }
        } else {
            pop = people::after(pop, carrying, FREE_LAND, p.pace, dt);
        }
        // 8. resources
        let used = |head_t: f64, all_t: f64| pop * FULL_PEOPLE * head_t * dt / all_t;
        if power {
            fuel = (fuel - used(COAL_HEAD_T, COAL_T)).max(0.0);
        }
        if s.mask & tree::NEEDS_METAL != 0 {
            metal = (metal - used(METAL_HEAD_T, METAL_T)).max(0.0);
        }
        if s.mask & tree::NEEDS_RARE != 0 {
            rare = (rare - used(RARE_HEAD_T, RARE_T)).max(0.0);
        }
        fuel = p.fuel.min(fuel + COAL_GROWS * dt);
        metal = p.metal.min(metal + METAL_GROWS * dt);
        // 9. society
        let trade = ((trans + comm) / 20.0 * stab).min(1.0);
        let mut stress = 0.0;
        if !by_hand {
            let surplus = (food / 8.0 + 0.5 * trade).max(0.0);
            ineq = (ineq + dt * (2.4e-5 * surplus * (1.2 - ineq) - 1.2e-5 * gov / 3.0 * ineq))
                .clamp(0.03, 0.95);
            let crowd = (pop / carrying - 0.92).max(0.0) * 2.0;
            let scarce = if energy >= 6.0 && !fuel_on { 0.25 } else { 0.0 }
                + if mat >= 4.0 && !metal_on { 0.2 } else { 0.0 };
            stress = ineq * (0.55 - 0.025 * gov).max(0.25)
                + 0.35 * (1.0 - stab)
                + scarce
                + 0.35 * strain
                + crowd;
            stab = (stab + dt * (6e-4 * (1.0 - stab) * (0.5 + gov / 12.0) - 4e-4 * stress * stab))
                .clamp(0.03, 1.0);
        }
        // 10. crafts
        let full = (pop / carrying.max(1e-9)).min(1.0);
        let machines = ((eff_energy - 5.0) / 4.0).clamp(0.0, 1.0);
        let living = Living {
            circle: pop * FULL_PEOPLE * land.near * circle_km2(trans),
            busy: s.busy,
            ..Living::of(p.mind, p.grown_y, full, machines, stab, (trans, comm))
        };
        next_find = s.live(
            year,
            dt,
            &Ground {
                people: pop * FULL_PEOPLE,
                living,
                fuel: fuel_on,
                metal: metal_on,
                rare: rare_on,
            },
        );
        // 11. the germs of the time, by the law of all others: only the dead no table of life holds, for the step is longer than
        // any people needs to grow back.
        let crowd = plague::land(
            pop * FULL_PEOPLE,
            fed,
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
        // The shocks of an age of machines, one at most per step.
        if !by_hand {
            let p_war = (dt * 1.6e-4 * p.war * (0.5 + 1.5 * ineq + (1.0 - stab))).min(0.35);
            let p_climate = (dt * 2e-5 * (1.0 + 8.0 * strain)).min(0.12);
            let p_fall = (dt * 1.3e-4 * (stress - 0.5).max(0.0)).min(0.4);
            let u = s.u(ch::SHOCK, 0);
            if u < p_war {
                pop *= 1.0 - (0.06 + 0.2 * s.u(ch::SIZE, 0) + 0.012 * arms).min(0.6);
                stab *= 0.86;
                last_cause = 1;
                s.note(year, CivEventKind::War, 0, 0);
            } else if u < p_war + p_climate {
                pop *= 0.5 + 0.4 * s.u(ch::SIZE, 0);
                stab *= 0.82;
                last_cause = 3;
                s.note(year, CivEventKind::Climate, 0, 0);
            } else if u < p_war + p_climate + p_fall {
                pop *= 0.25 + 0.4 * s.u(ch::SIZE, 0);
                stab = 0.25 + 0.2 * s.u(ch::SIZE, 1);
                ineq = (ineq * 0.55).max(0.03);
                c.falls += 1;
                fell = true;
                last_cause = 4;
                s.note(year, CivEventKind::Fall, 0, 0);
            }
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
            c.lives.push(living);
            c.finer.push(s.finer.clone());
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
                    s.note(year, CivEventKind::GiftAbsorbed, node.bit(), gi as u64);
                }
                g = g.max(0.5);
            } else if last == Some(GiftStatus::Absorbed) {
                c.gifts[gi].push((year, GiftStatus::Lost));
            } else if g < 0.01 {
                c.gifts[gi].push((year, GiftStatus::Forgotten));
                g = 0.0;
            } else {
                // Who has been told so much of it need not try that part himself.
                let tries = &mut s.tried[node.index()];
                *tries += g * dt / GIFT_Y * craft(*node).find_h(node.def().tier);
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
            c.lives.push(living);
            c.finer.push(s.finer.clone());
            frame_year = year;
            frame_mask = s.mask;
            frame_pop = pop;
        }
        c.stores = (metal, fuel, rare);
    }
    if c.years.is_empty() {
        // It never went.
        (pop, c.extinct) = (0.0, Some(0.0));
    }
    if c.years.first().is_none_or(|y| *y > 0.0) {
        let pop0 = if c.years.is_empty() { pop } else { pop0 };
        let t0 = c.trades.first().copied().unwrap_or(0.0);
        c.years.insert(0, 0.0);
        c.pops.insert(0, pop0);
        c.masks.insert(0, M(mask0));
        c.stabs.insert(0, stab0);
        c.trades.insert(0, t0);
        c.ineqs.insert(0, ineq0);
        c.held.insert(0, 0);
        if let Some(first) = c.lives.first().copied() {
            c.lives.insert(0, first);
        }
        c.finer.insert(0, s.finer.iter().map(|_| 0).collect());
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
            let p = crate::civ::tests::earth(Some(1_000_000.0)).profile();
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
            land: &crate::geo::fixtures::even_land(),
            ages: &Ages::default(),
        })
    }

    #[test]
    fn carried_ships_that_cannot_be_built_here_launch_nothing() {
        let mut founded = 0;
        for seed in 0..16 {
            let poor = spacefaring(seed, false, false);
            let gone = poor.events.iter().filter(|e| e.kind == CivEventKind::Loss);
            let gone = gone.fold(0, |m, e| m | e.nodes);
            assert!(
                poor.stuck && gone & tree::SHIPS != 0,
                "what cannot be built here is forgotten"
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
