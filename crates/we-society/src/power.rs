//! \[NEW\] The law of power: who keeps the food feeds the armed, and the armed keep the food. The yearly history and the
//! states count by it alike. A holder takes from the houses what they have over their need, as far as the armed he can
//! send there outweigh those who would rise; the dues feed the armed with their houses, and whom nobody feeds goes off or
//! robs. An army is worth as much at a place as the way leaves of its season and of its bread. So a border, a war, a break-up
//! and the name of a rule follow from food, ways and hands. The numbers are `data/power.json` \[A\].
//!
//! Food is counted in needs: what a mean head needs in a year.
use crate::carriage::carriage;
use crate::people::{self, Siler};
use crate::tech::{machine_yield, tier_at, TIERS};
use serde::{Deserialize, Serialize};
use std::sync::{LazyLock, OnceLock};
use we_contracts::larder::market;
use we_contracts::makeup;
use we_core::math;

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rules {
    /// Days of a year in which an army can be out: there is grass, the ways are dry and the harvest does not call.
    pub season_d: f64,
    /// What a man on the march eats, needs of a mean head.
    pub eats_day: f64,
    /// Needs of an armed man with his house, those who serve it, his arms and beasts.
    pub keeps_armed: f64,
    /// Villagers with their tools that one of the armed outweighs, and villages that a band goes round in a season: they rise
    /// one by one, and the armed stand together.
    pub worth: f64,
    pub rounds: f64,
    /// What the arms of a tier are worth against those of the first.
    pub arms: [f64; TIERS],
    /// Part of a people that would rise.
    pub risers: f64,
    /// Most that is taken of what is over the need: the rest is hidden or not grown.
    pub takes_most: f64,
    /// Years of the needs of the armed that lie in store at most.
    pub barns_y: f64,
    /// What a home, its walls and its ground add to those who defend it.
    pub walls: f64,
    /// Part of a host that falls before one side runs, and part of the runners that is cut down.
    pub falls: f64,
    pub runs: f64,
    /// Part of the armed nobody feeds that goes off in a year, and part of those that lives on by arms.
    pub leaves: f64,
    pub lives_by_arms: f64,
    /// Part of the starving that takes to robbing in a year; part of the robbers that goes home in one; what an armed head
    /// in a hundred heads catches of them; the harvests of heads that a robber spoils, and whom he kills in a year.
    pub starved_robs: f64,
    pub robbers_home: f64,
    pub robbers_caught: f64,
    pub robber_spoils: f64,
    pub robber_kills: f64,
    /// Fields so near to the houses that they are tilled whoever robs there.
    pub near_home: f64,
    /// How the houses of the armed are fed: their sons want to be armed too.
    pub house_fed: f64,
    /// How fast the armed of a land come to follow the stronger, a year.
    pub follows: f64,
    /// A land whose armed follow its seat less than this goes its own way; where the seat cannot pay, below the other.
    pub breaks_off: f64,
    pub breaks_up: f64,
    /// Part of the armed unpaid over years at which a seat is no more obeyed.
    pub unpaid_ends: f64,
    /// What is left of a following when it was sworn to a dead man of another house.
    pub new_lord: f64,
    /// Years of needs in a grown man who falls.
    pub raising_y: f64,
    /// Part of the dues that is laid up while the barns are not full.
    pub lays_up: f64,
    /// Spread of the logarithm of the harvest of a land from year to year, by its weather.
    pub weather: f64,
    /// Part of the way from the armed there are to those the dues could feed that a holder goes in a year.
    pub hires: f64,
    /// Years a holder counts on what he gains; years a loss is remembered, and what a remembered loss adds to a gain.
    pub reckons_y: f64,
    pub grudge_y: f64,
    pub grudge: f64,
    /// Lands or men that one holder can keep in hand himself.
    pub span: f64,
}

#[allow(clippy::panic)]
pub fn rules() -> &'static Rules {
    static DATA: OnceLock<Rules> = OnceLock::new();
    DATA.get_or_init(
        || match serde_json::from_str(include_str!("../data/power.json")) {
            Ok(d) => d,
            Err(e) => panic!("embedded power.json is invalid: {e}"),
        },
    )
}

/// Whether the people of a tier live by this law. An age of machines has its own tables.
pub fn holds_in(tier: usize) -> bool {
    machine_yield(tier).is_none()
}

/// Part of a load of grain that its carriers and beasts eat for each day of way, there and back, by tier.
static EATEN: LazyLock<[f64; TIERS]> = LazyLock::new(|| {
    let per_kg = makeup::kcal_per_kg("grain").max(1.0);
    std::array::from_fn(|t| {
        let c = carriage(tier_at(t), 1.0, 0.0);
        c.feed_kg + c.hands_s / market().workday_s * WALKS_KCAL / per_kg
    })
});
/// \[A\] What a grown man eats on a day of carrying, kcal.
const WALKS_KCAL: f64 = 3200.0;

/// Part of a load of grain eaten over so many days of way.
pub fn eaten(tier: usize, days: f64) -> f64 {
    (EATEN[tier.min(TIERS - 1)] * days.max(0.0)).min(1.0)
}

/// What an army of a tier is worth so many days of way from its bread: the way there and back is lost to its season, and
/// the carriers eat with it.
pub fn at_hand(tier: usize, days: f64) -> f64 {
    let left = 1.0 - 2.0 * days.max(0.0) / rules().season_d;
    left.max(0.0) / (1.0 + EATEN[tier.min(TIERS - 1)] * days.max(0.0))
}

/// Needs that a host of so many eats in a season, so many days off.
pub fn campaign(tier: usize, heads: f64, days: f64) -> f64 {
    let r = rules();
    let way = 1.0 + EATEN[tier.min(TIERS - 1)] * days.max(0.0);
    heads * r.eats_day * r.season_d / 365.0 * way
}

/// The armed of a land, what lies in their barns and who robs there. All of it for each head of the people.
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Hold {
    pub armed: f64,
    /// Needs in store.
    pub store: f64,
    pub robbers: f64,
    /// Needs taken as dues in the last year, and the part of the armed that nobody could feed, over some years.
    pub dues: f64,
    pub unpaid: f64,
    /// The most of a harvest that its holder asks for: 1 = all he can get.
    pub asks: f64,
}

/// What a year of holding did to a people.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct HeldYear {
    /// What a head ate of its need.
    pub fed: f64,
    /// Part of the people left by the robbers.
    pub spared: f64,
    /// Needs a head sent to the seat.
    pub sent: f64,
}

impl Hold {
    /// A land as it stands when nobody has fought for long.
    pub fn settled() -> Hold {
        Hold {
            armed: 0.02,
            store: 0.1,
            robbers: 0.01,
            dues: 0.1,
            unpaid: 0.0,
            asks: 1.0,
        }
    }

    /// Part of the fields that is tilled and reaped in spite of the robbers.
    pub fn order(&self) -> f64 {
        (1.0 - rules().robber_spoils * self.robbers).max(rules().near_home)
    }

    /// How far those who hold a land outweigh those who would rise against them, 0..1. `help`: armed from elsewhere who
    /// could come, for each head.
    pub fn grip(&self, help: f64) -> f64 {
        let r = rules();
        let force = r.worth * r.rounds * (self.armed + help.max(0.0));
        force / (force + r.risers)
    }

    /// A land that has never had a lord: hardly anybody lives there by his arms.
    pub fn free() -> Hold {
        Hold {
            armed: 0.0005,
            store: 0.0,
            dues: 0.0,
            ..Hold::settled()
        }
    }

    /// The dues of a harvest that gives a head so many needs: what is over the need of a house, as far as the grip goes.
    pub fn dues_of(&self, won: f64, help: f64) -> f64 {
        (self.grip(help) * rules().takes_most * (won - 1.0).max(0.0)).min(self.asks * won.max(0.0))
    }

    /// A year. `won`: needs that a head wins; `tribute`: needs a head that come from the lands that obey; `obeys`: how far it
    /// obeys a seat elsewhere, which gets that part of what its own armed leave; `pace`: `people::pace`.
    pub fn live(&mut self, won: f64, help: f64, tribute: f64, obeys: f64, pace: f64) -> HeldYear {
        let r = rules();
        self.dues = self.dues_of(won, help);
        let fed = won - self.dues;
        let got = self.dues + tribute;
        let need = r.keeps_armed * self.armed;
        let paid = need.min(got + self.store);
        let unfed = if need > 0.0 { 1.0 - paid / need } else { 0.0 };
        let sent = obeys.clamp(0.0, 1.0) * (got - need).max(0.0);
        self.store = (self.store + got - paid - sent).clamp(0.0, r.barns_y * need);
        self.unpaid += 0.2 * (unfed - self.unpaid);
        let gone = self.armed * unfed * r.leaves;
        self.armed -= gone;
        // Well fed houses have many sons. Those for whom there is bread stay, the others go; a holder with food left takes on
        // more, and lays up a part while his barns are not full.
        let full = self.store >= 0.99 * r.barns_y * need;
        let free = if full { 1.0 } else { 1.0 - r.lays_up };
        let room = (((got - sent) * free / r.keeps_armed - self.armed) * r.hires).max(0.0);
        let born = (people::growth(r.house_fed, pace) - 1.0).max(0.0) * self.armed;
        let turned = (born - room).max(0.0);
        self.armed += if unfed > 0.0 { 0.0 } else { room };
        let gone = gone + turned;
        let caught = r.robbers_caught * (self.armed + help.max(0.0));
        self.robbers *= math::exp(-(r.robbers_home * fed.min(1.0) + caught));
        let new = gone * r.lives_by_arms + r.starved_robs * people::starving(fed);
        self.robbers += new * (1.0 - self.robbers).max(0.0);
        HeldYear {
            fed,
            spared: math::exp(-r.robber_kills * self.robbers),
            sent,
        }
    }

    /// Part of the armed falls.
    pub fn lose(&mut self, part: f64) {
        self.armed *= 1.0 - part.clamp(0.0, 1.0);
    }
}

/// The armed of one land who are called to a place.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Band {
    pub armed: f64,
    /// Part of them that follows the caller.
    pub follows: f64,
    pub tier: usize,
    pub days: f64,
    /// It is their own land.
    pub home: bool,
}

/// The armed of a state at a place.
#[derive(Copy, Clone, Debug, Default, PartialEq)]
pub struct Host {
    /// What those who come are worth there, in armed of the first tier standing at home.
    pub force: f64,
    /// What all the armed of the place itself are worth, and those of them who follow.
    pub own: f64,
    pub home: f64,
    pub heads: f64,
    /// Mean days of way of a head.
    pub days: f64,
}

impl Host {
    pub fn gather(bands: impl Iterator<Item = Band>) -> Host {
        let mut h = Host::default();
        for b in bands {
            let there = at_hand(b.tier, b.days);
            if !(there > 0.0) {
                continue;
            }
            let arms = rules().arms[b.tier.min(TIERS - 1)];
            let come = b.armed * b.follows;
            if b.home {
                h.own += b.armed * arms;
                h.home += come * arms;
            }
            h.force += come * there * arms;
            h.heads += come;
            h.days += come * b.days;
        }
        h.days /= h.heads.max(1e-9);
        h
    }

    /// The force from elsewhere.
    pub fn others(&self) -> f64 {
        (self.force - self.home).max(0.0)
    }

    /// How far the armed of the place would follow those who come: these against them behind their walls.
    pub fn followed(&self) -> f64 {
        following(self.others() / (self.own * rules().walls).max(1e-9))
    }
}

/// How a battle went for the one who came.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Battle {
    pub won: bool,
    /// Parts of the two hosts that fell.
    pub fell: (f64, f64),
}

/// The chance of the one who came with `ratio` times the force of the other.
pub fn chance(ratio: f64) -> f64 {
    if ratio.is_finite() {
        ratio * ratio / (1.0 + ratio * ratio)
    } else {
        1.0
    }
}

/// A battle by one draw. Who is stronger loses fewer, as the square of the ratio (Lanchester 1916), until one side runs.
pub fn battle(ratio: f64, u: f64) -> Battle {
    let r = rules();
    let won = u < chance(ratio);
    let part = |x: f64, beaten: bool| {
        let stood = r.falls * (1.0 / (x * x).max(1e-6)).min(1.0);
        stood + if beaten { r.runs } else { 0.0 }
    };
    Battle {
        won,
        fell: (part(ratio, !won), part(1.0 / ratio.max(1e-6), won)),
    }
}

/// What makes somebody go to war.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Quarrel {
    /// Force of the one against the other at the place.
    pub ratio: f64,
    /// Needs a year that the land would bring, and needs there that can be carried off at once.
    pub dues: f64,
    pub loot: f64,
    /// Heads of the host, its tier and days of way.
    pub host: f64,
    pub tier: usize,
    pub days: f64,
    /// Part of his own armed that he cannot feed: who lacks bread counts bread for more.
    pub lack: f64,
    /// The other took land from him within memory, or owes him dues.
    pub grudge: bool,
}

impl Quarrel {
    /// Needs that the war is worth to him beyond what it costs. Below 0 he stays at home.
    pub fn worth(&self) -> f64 {
        let r = rules();
        let win = chance(self.ratio);
        let left = 1.0 - eaten(self.tier, self.days);
        let mut gain = r.reckons_y * self.dues * left + self.loot * left;
        gain *= 1.0 + self.lack.clamp(0.0, 1.0);
        if self.grudge {
            gain *= r.grudge;
        }
        let near = battle(self.ratio, 0.0).fell.0;
        let far = battle(self.ratio, 1.0).fell.0;
        let dead = self.host * (win * near + (1.0 - win) * far);
        win * gain - campaign(self.tier, self.host, self.days) - dead * r.raising_y
    }
}

/// How sure of himself a ruler is: the ratio of forces from which he dares, 1 to 2, by one draw.
pub fn dares_from(u: f64) -> f64 {
    1.0 + u.clamp(0.0, 1.0)
}

/// How far the armed of a land follow a seat whose force there is so many times their own.
pub fn following(ratio: f64) -> f64 {
    if ratio.is_finite() {
        ratio.max(0.0) / (1.0 + ratio.max(0.0))
    } else {
        1.0
    }
}

/// Steps from the one at the top to a village: each holder has so many others in hand.
pub fn steps(lands: usize) -> i64 {
    let (mut n, mut k) = (1, rules().span);
    while (lands as f64) > k && n < 9 {
        n += 1;
        k *= rules().span;
    }
    if lands > 1 {
        n + 1
    } else {
        1
    }
}

/// The table of life of those who lack nothing.
pub fn rich_table() -> Siler {
    static T: LazyLock<Siler> = LazyLock::new(|| people::life_table(rules().house_fed));
    *T
}

/// Children of a holder: years after his birth and their own ages at death, by draws. A child is born to him from the age
/// at which men marry on, as often as to any fed house.
pub fn children(pace: f64, draw: impl Fn(u64) -> f64) -> Vec<(f64, f64)> {
    let (from, to) = (24.0, 48.0);
    let births = people::births_wed(rules().house_fed);
    let mut out = Vec::new();
    let mut age = from;
    let mut i = 0;
    while age < to {
        if draw(i) < births {
            out.push((age / pace, dies_at(0.0, draw(i + 1000)) / pace));
        }
        age += 1.0;
        i += 1;
    }
    out
}

/// The age at which somebody who lacks nothing and has come to an age dies, by one draw, human years.
pub fn dies_at(age: f64, u: f64) -> f64 {
    let t = rich_table();
    let bar = t.hazard_to(age) - math::ln(1.0 - u.clamp(0.0, 1.0 - 1e-12));
    math::bisect(|x| t.hazard_to(x) - bar, age, 120.0, 40)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_army_is_worth_less_the_farther_it_is() {
        assert_eq!(at_hand(3, 0.0), 1.0);
        assert!(at_hand(3, 10.0) > at_hand(0, 10.0) && at_hand(3, 10.0) > 2.0 * at_hand(3, 45.0));
        assert_eq!(at_hand(3, rules().season_d), 0.0);
        assert!(campaign(3, 100.0, 20.0) > campaign(3, 100.0, 0.0));
    }

    #[test]
    fn nobody_takes_from_the_hungry_and_the_unfed_go() {
        let mut h = Hold::settled();
        assert_eq!(h.dues_of(0.9, 0.0), 0.0);
        assert!(h.dues_of(1.5, 0.05) > h.dues_of(1.5, 0.0));
        h.store = 0.0;
        let (armed, robbers) = (h.armed, h.robbers);
        h.live(0.8, 0.0, 0.0, 0.0, 1.0);
        assert!(h.armed < armed && h.robbers > robbers && h.unpaid > 0.0);
    }

    #[test]
    fn the_stronger_wins_more_often_and_loses_fewer() {
        assert!(chance(2.0) == 0.8 && chance(f64::INFINITY) == 1.0);
        let b = battle(2.0, 0.0);
        assert!(b.won && b.fell.0 < b.fell.1);
        let q = Quarrel {
            ratio: 1.5,
            dues: 1000.0,
            loot: 0.0,
            host: 500.0,
            tier: 3,
            days: 5.0,
            lack: 0.0,
            grudge: false,
        };
        assert!(q.worth() > 0.0);
        assert!(Quarrel { lack: 1.0, ..q }.worth() > q.worth());
        assert!(Quarrel { dues: 1.0, ..q }.worth() < 0.0);
    }

    #[test]
    fn a_life_ends_later_than_it_has_come() {
        assert!(dies_at(40.0, 0.5) > 40.0 && dies_at(0.0, 0.9) > dies_at(0.0, 0.3));
        let c = children(1.0, |i| (i as f64 * 0.37) % 1.0);
        assert!(!c.is_empty() && c.len() < 15);
        assert_eq!((steps(1), steps(5), steps(20)), (1, 2, 3));
    }
}
