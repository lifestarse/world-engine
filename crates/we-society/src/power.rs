//! \[NEW\] The law of power: who keeps the food feeds the armed, and the armed keep the food. The yearly history and the
//! states count by it alike. A holder takes from the houses what they have over their need, as far as the armed he can
//! send there outweigh those who would rise; the dues feed the armed with their houses, and whom nobody feeds goes off or
//! robs. An army is worth as much at a place as the way leaves of its season and of its bread. So a border, a war, a break-up
//! and the name of a rule follow from food, ways and hands. The numbers are `data/power.json` \[A\]. The steps that both
//! take, the year of the barns, the aim of a war, its season and the flight under a lord, are written once in `Realm`.
//!
//! Food is counted in needs: what a mean head needs in a year.
use crate::carriage::carriage;
use crate::geo::Near;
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
    /// \[A\] What the arms of a tier are worth against those of the first.
    pub arms: [f64; TIERS],
    /// Part of a people that would rise.
    pub risers: f64,
    /// Most that is taken of what is over the need: the rest is hidden or not grown.
    pub takes_most: f64,
    /// Years of the needs of the armed that lie in store at most.
    pub barns_y: f64,
    /// \[A\] How many times as strong who stands behind walls is. Not derived: it counts only for a town (`walls`).
    pub walls: f64,
    /// \[A\] Part of a host that falls before one side runs, and part of the runners that is cut down.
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
    /// \[A\] A land whose armed follow its seat less than this goes its own way; where the seat cannot pay, below the other.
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
    /// \[A\] Years a holder counts on what he gains; years a loss is remembered, and what a remembered loss adds to a gain.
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
/// \[NEW\] Days of work of those who go with a need of bread for each day of way, there and back, by tier. A need is what a
/// mean head eats in a year, and who marches eats `eats_day` of its days.
static CARRIERS: LazyLock<[f64; TIERS]> = LazyLock::new(|| {
    std::array::from_fn(|t| need_kg() * carriage(tier_at(t), 1.0, 0.0).hands_s / market().workday_s)
});
/// \[NEW\] Those of a people who are grown and work the land.
static HANDS: LazyLock<f64> = LazyLock::new(people::grown_part);
/// \[A\] What a grown man eats on a day of carrying, kcal.
const WALKS_KCAL: f64 = 3200.0;

/// \[NEW\] Grain in a need, kg.
pub fn need_kg() -> f64 {
    365.0 * WALKS_KCAL / rules().eats_day / makeup::kcal_per_kg("grain").max(1.0)
}

/// \[NEW\] What it takes to bring so many kg over so many days of way, whatever it is: the needs of grain that the carriers and
/// their beasts eat, and the days of those who go.
pub fn to_carry(tier: usize, days: f64, kg: f64) -> (f64, f64) {
    let (t, needs) = (tier.min(TIERS - 1), kg / need_kg() * days.max(0.0));
    (EATEN[t] * needs, CARRIERS[t] * needs)
}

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
    /// \[NEW\] The part of the next year's work that its people have given already: they carried bread to a host, or were shut in.
    #[serde(default)]
    pub lost_work: f64,
    /// \[NEW\] Needs that the hosts of others ate out of these barns since the last harvest.
    #[serde(default)]
    pub foes_ate: f64,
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
            lost_work: 0.0,
            foes_ate: 0.0,
        }
    }

    /// So many of `heads` have given so many days to the carrying.
    pub fn carried(&mut self, days: f64, heads: f64) {
        self.lost_work += days / (*HANDS * 365.0 * heads.max(1e-9));
    }

    /// What is won of a harvest by those who have been away for a part of the year. Nobody ploughs on the day he carries.
    pub fn worked(&mut self, won: f64) -> f64 {
        let away = std::mem::take(&mut self.lost_work);
        won * (1.0 - away.clamp(0.0, 1.0))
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

    /// \[NEW\] What of the dues of a head goes on to a seat that the land `obeys` so far: its own armed eat first.
    pub fn sends(&self, obeys: f64) -> f64 {
        obeys.clamp(0.0, 1.0) * (self.dues - rules().keeps_armed * self.armed).max(0.0)
    }

    /// The dues of a harvest that gives a head so many needs: what is over the need of a house, as far as the grip goes.
    pub fn dues_of(&self, won: f64, help: f64) -> f64 {
        (self.grip(help) * rules().takes_most * (won - 1.0).max(0.0)).min(self.asks * won.max(0.0))
    }

    /// A year. `won`: needs that a head wins; `tribute`: needs a head that come from the lands that obey; `obeys`: how far it
    /// obeys a seat elsewhere, which gets that part of what its own armed leave; `pace`: `people::pace`.
    pub fn live(&mut self, won: f64, help: f64, tribute: f64, obeys: f64, pace: f64) -> HeldYear {
        let r = rules();
        // Whoever lives by arms and is the stronger holds the land, and who held it goes about robbing: food that nobody
        // guards does not stay without a lord.
        if self.robbers > self.armed + help.max(0.0) {
            std::mem::swap(&mut self.armed, &mut self.robbers);
        }
        self.foes_ate = 0.0;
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
        let born = (people::grown(*HOUSES, pace) - 1.0).max(0.0) * self.armed;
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

    /// How little the armed of a land follow a seat with this hold when they go their own way.
    pub fn loses_below(&self) -> f64 {
        if self.unpaid >= rules().unpaid_ends {
            rules().breaks_up
        } else {
            rules().breaks_off
        }
    }
}

/// \[A\] What a head eats of its need where nothing is scarce, and the months that the barns of the houses hold.
pub const FULL_MEALS: f64 = 1.5;
pub const BARNS: f64 = 9.0;
/// Months in the food of a year.
pub const YEAR_MONTHS: f64 = 12.0;

/// Months of food in the houses after a year and what a head ate of its need. Won: what the year gave a head; usual: what a
/// common year gives. Who has enough stores the rest; a short year eats the store.
pub fn feed_year(food: f64, won: f64, usual: f64) -> (f64, f64) {
    let eats = usual.min(FULL_MEALS);
    if won >= eats {
        return ((food + YEAR_MONTHS * (won - eats)).min(BARNS), eats);
    }
    let taken = (food / YEAR_MONTHS).min(eats - won);
    ((food - YEAR_MONTHS * taken).max(0.0), won + taken)
}

/// \[NEW\] A place, a settlement with its land, that somebody holds in the land of another. Nothing less is taken: dues come from
/// a settlement.
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Piece {
    pub land: u32,
    pub at: u32,
    pub by: u32,
    /// How far its armed follow him.
    pub follows: f64,
}

/// All the pieces. Who has something in which land is counted from them.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(from = "Vec<Piece>", into = "Vec<Piece>")]
pub struct Taken {
    /// Sorted by land and place.
    all: Vec<Piece>,
    /// Where those of each land begin, and the end.
    from: Vec<u32>,
    /// Holder and land, sorted.
    by: Vec<(u32, u32)>,
}

impl From<Vec<Piece>> for Taken {
    fn from(mut all: Vec<Piece>) -> Taken {
        all.sort_by_key(|x| (x.land, x.at));
        let mut by: Vec<(u32, u32)> = all.iter().map(|x| (x.by, x.land)).collect();
        by.sort_unstable();
        by.dedup();
        let mut from = Vec::new();
        for (i, x) in all.iter().enumerate() {
            from.resize((x.land as usize + 1).max(from.len()), i as u32);
        }
        if !all.is_empty() {
            from.push(all.len() as u32);
        }
        Taken { all, from, by }
    }
}

impl From<Taken> for Vec<Piece> {
    fn from(t: Taken) -> Vec<Piece> {
        t.all
    }
}

impl Taken {
    pub fn all(&self) -> &[Piece] {
        &self.all
    }

    /// Those in a land.
    pub fn of(&self, land: u32) -> &[Piece] {
        match self.from.get(land as usize..land as usize + 2) {
            Some(&[a, b]) => &self.all[a as usize..b as usize],
            _ => &[],
        }
    }

    /// The lands where somebody holds a piece.
    pub fn lands_of(&self, by: u32) -> impl Iterator<Item = u32> + '_ {
        let rest = &self.by[self.by.partition_point(|x| x.0 < by)..];
        rest.iter().take_while(move |x| x.0 == by).map(|x| x.1)
    }

    pub fn change(&mut self, how: impl FnOnce(&mut Vec<Piece>)) {
        let mut all = std::mem::take(self).all;
        how(&mut all);
        *self = all.into();
    }

    /// The armed of a place follow its holder so far now.
    fn follow(&mut self, land: u32, at: u32, follows: f64) {
        let found = self
            .all
            .binary_search_by_key(&(land, at), |x| (x.land, x.at));
        if let Ok(i) = found {
            self.all[i].follows = follows;
        }
    }
}

/// The armed of one land whom a state can call, and the part of them that follows it.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Called {
    pub land: u32,
    pub armed: f64,
    pub follows: f64,
    pub tier: usize,
}

/// The armed of one land who are called to a place.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Band<'a> {
    pub armed: f64,
    /// Part of them that follows the caller.
    pub follows: f64,
    pub tier: usize,
    /// How their people lie to the place.
    pub near: &'a Near,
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
    pub fn gather<'a>(bands: impl Iterator<Item = Band<'a>>) -> Host {
        let mut h = Host::default();
        for b in bands {
            let worth = b.near.worth(b.tier) * rules().arms[b.tier.min(TIERS - 1)];
            if b.home {
                h.own += b.armed * worth;
                h.home += b.armed * b.follows * worth;
            }
            h.force += b.armed * b.follows * worth;
            let come = b.armed * b.follows * b.near.part;
            h.heads += come;
            h.days += come * b.near.days;
        }
        h.days /= h.heads.max(1e-9);
        h
    }

    /// The force from elsewhere.
    pub fn others(&self) -> f64 {
        (self.force - self.home).max(0.0)
    }

    /// How far the armed of the place would follow those who come: these against them behind their `walls`.
    pub fn followed(&self, walls: f64) -> f64 {
        following(self.others() / (self.own * walls).max(1e-9))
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

/// What the walls of a place add to those who defend it: they stand around its town, and whoever lives on its land stands
/// before them.
pub fn walls(town: f64) -> f64 {
    1.0 + (rules().walls - 1.0) * town.clamp(0.0, 1.0)
}

/// \[A\] How sure of himself a ruler is: the ratio of forces from which he dares, 1 to 2, by one draw.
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

/// Years after a war in which nobody has the armed for another with the same foe: he has to hire them first.
pub fn truce_y() -> i64 {
    (1.0 / rules().hires) as i64
}

/// What a new ruler keeps of a following: where nobody of the house can lead them they fall away, and each of the other
/// grown children has followers of his own.
pub fn sworn(others: usize, nobody: bool) -> f64 {
    let split = if nobody {
        1.0
    } else {
        others as f64 / (others + 1) as f64
    };
    1.0 - split * (1.0 - rules().new_lord)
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

/// Births and deaths of a year for each head in the houses of the armed.
static HOUSES: LazyLock<(f64, f64)> = LazyLock::new(|| people::births_deaths(rules().house_fed));

/// The table of life of those who lack nothing.
pub fn rich_table() -> Siler {
    static T: LazyLock<Siler> = LazyLock::new(|| people::life_table(rules().house_fed));
    *T
}

/// Children of a holder: years after his birth and their own ages at death, by draws. A child is born to him from the age
/// at which men marry on, as often as to any fed house.
pub fn children(pace: f64, draw: impl Fn(u64) -> f64) -> Vec<(f64, f64)> {
    let of = born_to(pace, draw).into_iter();
    of.map(|(born, u)| (born, dies_at(0.0, u) / pace)).collect()
}

/// The same with the draw of each death in place of its age (`outlives`).
pub fn born_to(pace: f64, draw: impl Fn(u64) -> f64) -> Vec<(f64, f64)> {
    let (from, to) = (24.0, 48.0);
    let births = people::births_wed(rules().house_fed);
    let mut out = Vec::new();
    let mut age = from;
    let mut i = 0;
    while age < to {
        if draw(i) < births {
            out.push((age / pace, draw(i + 1000)));
        }
        age += 1.0;
        i += 1;
    }
    out
}

/// The age at which somebody who lacks nothing and has come to an age dies, by one draw, human years.
pub fn dies_at(age: f64, u: f64) -> f64 {
    let t = rich_table();
    let bar = dying_bar(age, u);
    math::bisect(|x| t.hazard_to(x) - bar, age, 120.0, 40)
}

/// Whether one born with this draw is alive at an age: `age < dies_at(0.0, u)`, which is searched for only where it is near.
pub fn outlives(age: f64, u: f64) -> bool {
    /// Far over what the search leaves open.
    const NEAR: f64 = 1e-6;
    let bar = dying_bar(0.0, u);
    let left = bar - rich_table().hazard_to(age);
    if bar > 0.0 && left.abs() > NEAR && age < 120.0 - NEAR {
        left > 0.0
    } else {
        age < dies_at(0.0, u)
    }
}

/// The hazard summed up at which one who has come to an age dies, by one draw.
fn dying_bar(age: f64, u: f64) -> f64 {
    rich_table().hazard_to(age) - math::ln(1.0 - u.clamp(0.0, 1.0 - 1e-12))
}

/// What a state can go to war for.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Aim {
    pub place: u32,
    pub land: u32,
    /// Needs that it is worth to him, and his force there against theirs.
    pub worth: f64,
    pub ratio: f64,
}

/// How a season of a war went for the one who came.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Season {
    pub battle: Battle,
    /// Months that he sat before the walls and heads that starved behind them. None = he lost the field.
    pub siege: Option<(f64, f64)>,
    pub taken: bool,
    pub bread: Bread,
}

/// \[NEW\] The needs that a host ate in a season, by whose they were.
#[derive(Copy, Clone, Debug, Default, PartialEq)]
pub struct Bread {
    /// What he found at the place, out of the barns of its people.
    pub found: f64,
    /// What was taken out of his own barns, the food of its carriers in it.
    pub sent: f64,
}

/// States and their lands: the yearly history and the states of the map keep them each in its own way, and live by the same
/// steps.
pub trait Realm {
    fn lands(&self, state: u32) -> impl Iterator<Item = u32> + '_;
    fn seat(&self, state: u32) -> u32;
    fn hold(&self, land: u32) -> &Hold;
    fn hold_mut(&mut self, land: u32) -> &mut Hold;
    fn heads(&self, land: u32) -> f64;
    fn tier(&self, land: u32) -> usize;
    /// The state that holds a land.
    fn holder(&self, land: u32) -> Option<u32>;
    /// The places of a land, and the chief one of them.
    fn places(&self, land: u32) -> &[u32];
    fn chief(&self, land: u32) -> u32;
    fn land_of(&self, place: u32) -> u32;
    /// The part of the people of its land who live at a place, and the part of these in its town.
    fn part(&self, place: u32) -> f64;
    fn town(&self, place: u32) -> f64;
    /// Who comes to a place, sorted by land.
    fn comes(&self, place: u32) -> &[Near];
    /// What of the lands is held by others than their state.
    fn taken(&self) -> &Taken;
    fn taken_mut(&mut self) -> &mut Taken;
    /// How far the armed of a land follow its state.
    fn follows(&self, land: u32) -> f64;
    fn set_follows(&mut self, land: u32, part: f64);
    fn same_faith(&self, state: u32, land: u32) -> bool;
    /// The ratio of forces from which the ruler of a state dares.
    fn dares(&self, state: u32) -> f64;
    /// Whether a state lost a land within memory.
    fn wants_back(&self, state: u32, land: u32) -> bool;
    /// Months of food in the houses of a land of a state.
    fn larder(&self, state: u32, land: u32) -> f64;
    /// So many of the armed of a land are dead people too.
    fn bury(&mut self, state: u32, land: u32, dead: f64);
    /// Part of those at a place starves; how many that is.
    fn starve(&mut self, state: u32, place: u32, part: f64) -> f64;

    /// How the people of a land lie to the chief place of another. None = nobody of them gets there in time.
    fn way(&self, from: u32, to: u32) -> Option<&Near> {
        self.way_to(from, self.chief(to))
    }

    /// The same to any place.
    fn way_to(&self, from: u32, place: u32) -> Option<&Near> {
        let row = self.comes(place);
        let at = row.binary_search_by_key(&from, |x| x.prov).ok()?;
        row.get(at)
    }

    fn days(&self, from: u32, to: u32) -> f64 {
        self.way(from, to).map_or(f64::INFINITY, |x| x.days)
    }

    /// The pieces of a land.
    fn pieces(&self, land: u32) -> &[Piece] {
        self.taken().of(land)
    }

    /// Who holds a place.
    fn holds_place(&self, place: u32) -> Option<u32> {
        let land = self.land_of(place);
        let piece = self.pieces(land).iter().find(|x| x.at == place);
        piece.map(|x| x.by).or_else(|| self.holder(land))
    }

    /// The part of a land that its own state holds.
    fn kept(&self, land: u32) -> f64 {
        let gone: f64 = self.pieces(land).iter().map(|x| self.part(x.at)).sum();
        (1.0 - gone).max(0.0)
    }

    /// The part of the armed of a land, and of what lies in its barns, that a state disposes of.
    fn heeds(&self, state: u32, land: u32) -> f64 {
        let (mut gone, mut held) = (0.0, 0.0);
        for x in self.pieces(land) {
            let part = self.part(x.at);
            gone += part;
            if x.by == state {
                held += part * x.follows;
            }
        }
        if self.holder(land) == Some(state) {
            held += (1.0 - gone).max(0.0) * self.follows(land);
        }
        held
    }

    /// The lands of a state and those where it holds something, sorted.
    fn reach(&self, state: u32) -> impl Iterator<Item = u32> + '_ {
        let mut own = self.lands(state).peekable();
        let over = self.taken().lands_of(state);
        let over = over.filter(move |p| self.holder(*p) != Some(state));
        let mut over = over.peekable();
        std::iter::from_fn(move || match (own.peek(), over.peek()) {
            (Some(a), Some(b)) if b < a => over.next(),
            (Some(_), _) => own.next(),
            _ => over.next(),
        })
    }

    /// Those of the armed of a state that follow it to a place, its own or another's.
    fn host_at(&self, state: u32, place: u32) -> Host {
        self.host_of(self.called(state), place)
    }

    /// Whom a state can call at all.
    fn called(&self, state: u32) -> impl Iterator<Item = Called> + '_ {
        self.reach(state).map(move |p| Called {
            land: p,
            armed: self.hold(p).armed * self.heads(p),
            follows: self.heeds(state, p),
            tier: self.tier(p),
        })
    }

    /// Those of the `called` who come to a place.
    fn host_of(&self, called: impl Iterator<Item = Called>, place: u32) -> Host {
        let (to, row) = (self.land_of(place), self.comes(place));
        Host::gather(called.filter_map(|c| {
            let at = row.binary_search_by_key(&c.land, |x| x.prov).ok()?;
            Some(Band {
                armed: c.armed,
                follows: c.follows,
                tier: c.tier,
                near: &row[at],
                home: c.land == to,
            })
        }))
    }

    /// The same at the chief place of a land.
    fn host(&self, state: u32, land: u32) -> Host {
        self.host_at(state, self.chief(land))
    }

    /// What the walls of the chief place of a land add.
    fn chief_walls(&self, land: u32) -> f64 {
        walls(self.town(self.chief(land)))
    }

    /// The place of a land that the people of another come to first, of those that are `open`.
    fn nearest(&self, from: u32, land: u32, open: impl Fn(u32) -> bool) -> Option<u32> {
        let places = self.places(land).iter().filter(|x| open(**x));
        let near = places.filter_map(|x| Some((self.way_to(from, *x)?.days, *x)));
        let near = near.min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        near.map(|x| x.1)
    }

    /// Needs a year that the lands of a state bring to the gates of its seat, those apart who live inside; what their own armed
    /// eat stays there, and the way takes its part.
    fn bread_of_seat(&self, state: u32, inside: f64) -> f64 {
        let seat = self.seat(state);
        let fed = self.reach(state).filter(|p| holds_in(self.tier(*p)));
        let brings = |p: u32| {
            let (hold, heads) = (self.hold(p), self.heads(p));
            if p == seat {
                hold.dues * (heads * self.kept(p) - inside).max(0.0)
            } else {
                let left = 1.0 - eaten(self.tier(p), self.days(p, seat));
                hold.sends(self.heeds(state, p)) * heads * left
            }
        };
        fed.map(brings).sum()
    }

    /// What a state brings behind the walls of a place.
    fn behind_walls(&self, state: u32, place: u32) -> f64 {
        self.host_at(state, place).force * walls(self.town(place))
    }

    /// How far the armed of a land would follow those who come, whatever state it belongs to.
    fn would_heed(&self, host: &Host, land: u32) -> f64 {
        let r = rules();
        let tier = self.tier(land);
        let there = self.way(land, land).map_or(0.0, |x| x.worth(tier));
        let own = self.hold(land).armed * self.heads(land) * there * r.arms[tier];
        following(host.force / (own * self.chief_walls(land)).max(1e-9))
    }

    /// People of another faith follow less.
    fn of_faith(&self, state: u32, land: u32) -> f64 {
        if self.same_faith(state, land) {
            1.0
        } else {
            crate::hist::par::FAITH_PEN
        }
    }

    /// How far the armed of a land come to follow the state that holds it.
    fn would_follow(&self, state: u32, land: u32) -> f64 {
        if self.seat(state) == land {
            return 1.0;
        }
        let walls = self.chief_walls(land);
        self.host(state, land).followed(walls) * self.of_faith(state, land)
    }

    /// The force of the armed who live at a place, all of them at home.
    fn own_of(&self, place: u32) -> f64 {
        let land = self.land_of(place);
        let arms = rules().arms[self.tier(land)];
        self.hold(land).armed * self.heads(land) * self.part(place) * arms
    }

    /// How far the armed of a place come to follow a state that is not that of their land: its others against them behind
    /// their walls.
    fn piece_follows(&self, state: u32, place: u32) -> f64 {
        let (land, own) = (self.land_of(place), self.own_of(place));
        let mine = self.pieces(land).iter();
        let mine = mine.filter(|x| x.at == place && x.by == state);
        let mine: f64 = mine.map(|x| x.follows).sum();
        let there = self
            .way_to(land, place)
            .map_or(0.0, |x| x.worth(self.tier(land)));
        let others = (self.host_at(state, place).force - own * mine * there).max(0.0);
        following(others / (own * walls(self.town(place))).max(1e-9)) * self.of_faith(state, land)
    }

    /// A state takes a place. True when the whole land goes with it: it is the chief place, or the armed of the rest follow
    /// the taker rather than their seat.
    fn seize(&mut self, state: u32, place: u32) -> bool {
        let land = self.land_of(place);
        let follows = self.piece_follows(state, place);
        let own = self.holder(land) == Some(state);
        self.taken_mut().change(|all| {
            all.retain(|x| x.at != place);
            if !own {
                all.push(Piece {
                    land,
                    at: place,
                    by: state,
                    follows,
                });
            }
        });
        if own || place == self.chief(land) {
            return !own;
        }
        let rest = self.hold(land).armed * self.heads(land) * self.kept(land);
        let rest = rest * rules().arms[self.tier(land)] * self.chief_walls(land);
        let heeds = following(self.host(state, land).force / rest.max(1e-9));
        heeds >= rules().breaks_up && heeds > self.follows(land)
    }

    /// The pieces that are not `good`, and those of a land that are more than all of it or are held twice.
    fn wrong_pieces(&self, good: impl Fn(&&Piece) -> bool) -> impl Iterator<Item = Piece> {
        let all = self.taken().all();
        let twice = all.windows(2).filter(|x| x[0].at == x[1].at).map(|x| &x[0]);
        let more = |x: &&Piece| {
            let parts = self.pieces(x.land).iter().map(|x| self.part(x.at));
            parts.sum::<f64>() > 1.0 + 1e-9
        };
        let wrong = all.iter().filter(|x| !good(x) || more(x));
        wrong.chain(twice).copied().collect::<Vec<_>>().into_iter()
    }

    /// The pieces that are not `held` any more go back to the states of their lands.
    fn let_go(&mut self, held: impl Fn(&Self, &Piece) -> bool) {
        if self.taken().all().iter().all(|x| held(self, x)) {
            return;
        }
        let mut all: Vec<Piece> = std::mem::take(self.taken_mut()).into();
        all.retain(|x| held(self, x));
        *self.taken_mut() = all.into();
    }

    /// A year of what a state holds in the lands of others: their armed come to follow it or fall away from it.
    fn hold_on(&mut self, state: u32) {
        if !holds_in(self.tier(self.seat(state))) {
            return;
        }
        let r = rules();
        let lands = self.taken().lands_of(state);
        let mine = lands.flat_map(|p| self.pieces(p));
        let mine: Vec<Piece> = mine.filter(|x| x.by == state).copied().collect();
        for x in mine {
            let to = self.piece_follows(state, x.at);
            let follows = x.follows + r.follows * (to - x.follows);
            self.taken_mut().follow(x.land, x.at, follows);
            if follows < r.breaks_off {
                self.taken_mut().change(|all| all.retain(|y| y.at != x.at));
            }
        }
    }

    /// Needs in the barns that follow a state.
    fn barns(&self, state: u32) -> f64 {
        let lands = self.reach(state);
        lands
            .map(|p| self.hold(p).store * self.heads(p) * self.heeds(state, p))
            .sum()
    }

    /// So many needs of bread go from the barns of a state to its host, so many days of way: the carriers eat of it, and their
    /// days are lost to the fields. Returns what left the barns.
    fn send_bread(&mut self, state: u32, needs: f64, tier: usize, days: f64) -> f64 {
        let way = 1.0 + EATEN[tier.min(TIERS - 1)] * days.max(0.0);
        let part = needs * way / self.barns(state).max(1e-9);
        let mut sent = 0.0;
        let lands: Vec<u32> = self.reach(state).collect();
        for p in lands {
            let (heads, out) = (self.heads(p), (part * self.heeds(state, p)).min(1.0));
            let fed = holds_in(self.tier(p));
            let h = self.hold_mut(p);
            let gone = h.store * out;
            h.store -= gone;
            sent += gone * heads;
            if fed {
                let (_, carry) = to_carry(tier, days, gone / way * need_kg());
                h.carried(carry, 1.0);
            }
        }
        sent
    }

    /// A year of the armed and the barns of a state: what it did to every land, what a common year would have left a head there
    /// after its dues, and the needs that came to the seat. `won`: needs that a head wins in a land, and in a common year. What the obeying lands send goes to the seat, and what the seat has left to that of
    /// the `lord` it has sworn to, less what the carriers eat.
    fn year_of_dues(
        &mut self,
        state: u32,
        lord: Option<u32>,
        pace: f64,
        won: impl Fn(&Self, u32) -> (f64, f64),
    ) -> (Vec<(u32, HeldYear, f64)>, f64) {
        self.hold_on(state);
        let seat = self.seat(state);
        let mut lands: Vec<u32> = (self.lands(state))
            .filter(|p| holds_in(self.tier(*p)))
            .collect();
        lands.sort_unstable_by_key(|p| (*p == seat, *p));
        let mut came = 0.0;
        let mut out = Vec::with_capacity(lands.len());
        let mut sends: Vec<(f64, u32)> = Vec::new();
        for p in lands {
            let (heads, tier) = (self.heads(p), self.tier(p));
            let host = self.host(state, p);
            let help = host.others() / rules().arms[tier] / heads.max(1.0);
            let to = if p == seat {
                self.set_follows(p, 1.0);
                let own = (host.force * self.chief_walls(p)).max(1e-9);
                lord.map(|o| (following(self.host(o, p).force / own), self.seat(o)))
            } else {
                let f = self.follows(p);
                let to = host.followed(self.chief_walls(p)) * self.of_faith(state, p);
                let f = f + rules().follows * (to - f);
                self.set_follows(p, f);
                Some((f, seat))
            };
            let tribute = if p == seat {
                came / heads.max(1.0)
            } else {
                0.0
            };
            let (wins, usual) = won(self, p);
            let wins = self.hold_mut(p).worked(wins);
            let common = usual - self.hold(p).dues_of(usual, help);
            // Each place sends to whom it obeys.
            sends.clear();
            sends.extend(to.map(|(f, to)| (f.clamp(0.0, 1.0) * self.kept(p), to)));
            for x in self.pieces(p) {
                sends.push((x.follows * self.part(x.at), self.seat(x.by)));
            }
            let obeys: f64 = sends.iter().map(|x| x.0).sum();
            let y = self.hold_mut(p).live(wins, help, tribute, obeys, pace);
            for (part, to) in sends.iter().copied() {
                let there = y.sent * part / obeys.clamp(1e-300, 1.0);
                let there = there * heads * (1.0 - eaten(tier, self.days(p, to)));
                if to == seat {
                    came += there;
                } else {
                    let theirs = self.heads(to).max(1.0);
                    self.hold_mut(to).store += there / theirs;
                }
            }
            out.push((p, y, common));
        }
        (out, came)
    }

    /// The best of some places to go to war for, if the ruler dares and has the bread for it. `stands`: the force against him
    /// there; `gone`: how the war has gone so far moves the ratio.
    fn best_aim(
        &self,
        state: u32,
        places: impl Iterator<Item = u32>,
        stands: impl Fn(&Self, u32) -> f64,
        gone: f64,
    ) -> Option<Aim> {
        let seat = self.seat(state);
        let (tier, lack) = (self.tier(seat), self.hold(seat).unpaid);
        let mut places = places.peekable();
        places.peek()?;
        let dares = self.dares(state);
        let gone = math::exp(gone);
        let called: Vec<Called> = self.called(state).collect();
        let lies = |c: &Called| self.hold(c.land).store * self.heads(c.land) * c.follows;
        let barns: f64 = called.iter().map(lies).sum();
        let mut best: Option<Aim> = None;
        for place in places {
            let land = self.land_of(place);
            let host = self.host_of(called.iter().copied(), place);
            if barns < campaign(tier, host.heads, host.days) {
                continue;
            }
            let ratio = host.force / stands(self, place).max(1e-9) * gone;
            if ratio < dares {
                continue;
            }
            // A place that would not follow him pays him nothing.
            let own = self.own_of(place) * walls(self.town(place));
            let heeds = following(host.force / own.max(1e-9));
            let pays = if heeds < rules().breaks_off {
                0.0
            } else {
                heeds
            };
            let (hold, heads) = (self.hold(land), self.heads(land) * self.part(place));
            let worth = Quarrel {
                ratio,
                dues: hold.dues * heads * pays,
                loot: hold.store * heads,
                host: host.heads,
                tier,
                days: host.days,
                lack,
                grudge: self.holder(land) == Some(state) || self.wants_back(state, land),
            }
            .worth();
            if worth > 0.0 && best.is_none_or(|x| worth > x.worth) {
                best = Some(Aim {
                    place,
                    land,
                    worth,
                    ratio,
                });
            }
        }
        best
    }

    /// Part of those who followed a state to a place fall there.
    fn fall(&mut self, state: u32, at: u32, part: f64) {
        if !holds_in(self.tier(self.seat(state))) {
            return;
        }
        let lands: Vec<u32> = self.reach(state).collect();
        for p in lands {
            let came = self.way_to(p, at).map_or(0.0, |x| x.part);
            let part = part * came * self.heeds(state, p);
            if part <= 0.0 {
                continue;
            }
            self.bury(state, p, self.hold(p).armed * self.heads(p) * part);
            self.hold_mut(p).lose(part);
        }
    }

    /// What lies in the barns of a place goes home with the victor.
    fn carry_off(&mut self, state: u32, place: u32) {
        let (seat, land) = (self.seat(state), self.land_of(place));
        let loot = self.hold(land).store * self.part(place);
        self.hold_mut(land).store -= loot;
        let home = loot * self.heads(land) * (1.0 - eaten(self.tier(land), self.days(land, seat)));
        let theirs = self.heads(seat).max(1.0);
        self.hold_mut(seat).store += home / theirs;
    }

    /// A season of a war of one state with another for a place. There is a battle; the host of who won it eats first what lies
    /// before the walls there, and only then its own, and sits as long as its bread lasts longer than that inside. What he
    /// takes stays where it lies, in his hands.
    fn season(&mut self, state: u32, foe: u32, place: u32, ratio: f64, u: f64) -> Season {
        let r = rules();
        let (host, land) = (self.host_at(state, place), self.land_of(place));
        let tier = self.tier(self.seat(state));
        let eats = campaign(tier, host.heads, 0.0);
        let battle = battle(ratio, u);
        self.fall(state, place, battle.fell.0);
        self.fall(foe, place, battle.fell.1);
        let mut bread = Bread::default();
        if !battle.won {
            bread.sent = self.send_bread(state, eats, tier, host.days);
            return Season {
                battle,
                siege: None,
                taken: false,
                bread,
            };
        }
        let heads = self.heads(land).max(1e-9);
        let lies = self.hold(land).store * heads * self.part(place) * (1.0 - self.town(place));
        bread.found = lies.min(eats);
        bread.sent = self.send_bread(state, eats - bread.found, tier, host.days);
        let inside = self.larder(foe, land).max(0.0);
        let month = (eats * 365.0 / r.season_d / YEAR_MONTHS).max(1e-9);
        let way = campaign(tier, host.heads, host.days) / eats.max(1e-9);
        let lasts = self.barns(state) / (month * way.max(1.0)) + (lies - bread.found) / month;
        let months = inside.min(lasts).min(11.0).ceil().max(1.0);
        // Who sits there longer than the season eats on.
        let over = (months - r.season_d / 365.0 * YEAR_MONTHS).max(0.0) * month;
        let more = (lies - bread.found).min(over);
        bread.found += more;
        bread.sent += self.send_bread(state, over - more, tier, host.days);
        // Who is shut in starves by the month, and his fields lie.
        let part = months / YEAR_MONTHS;
        let shut = part * self.part(place);
        let fed = holds_in(self.tier(land));
        let h = self.hold_mut(land);
        h.store = (h.store - bread.found / heads).max(0.0);
        h.foes_ate += bread.found / heads;
        if fed {
            h.lost_work += shut;
        }
        let starved = people::births_deaths(1.0 - part).1 * part;
        let dead = self.starve(foe, place, starved.clamp(0.0, 0.25));
        Season {
            battle,
            siege: Some((months, dead)),
            taken: lasts >= inside,
            bread,
        }
    }

    /// Under whom the ruler of a state would put himself, and from whom: a third could take his seat for certain, one neighbour
    /// is strong enough to hold it with him, and that one he would have to follow anyway sooner than most. `force`: what a state
    /// brings to a place.
    fn shelter(
        &self,
        state: u32,
        near: impl Iterator<Item = u32>,
        force: impl Fn(&Self, u32, u32) -> f64,
        friend: impl Fn(&Self, u32) -> bool,
    ) -> Option<Shelter> {
        let seat = self.seat(state);
        let own = force(self, state, self.chief(seat)) * self.chief_walls(seat);
        let come = near.map(|o| (o, force(self, o, self.chief(seat))));
        let come: Vec<(u32, f64)> = come.collect();
        let strongest = |x: &(u32, f64), y: &(u32, f64)| x.1.total_cmp(&y.1).then(y.0.cmp(&x.0));
        let (from, foe) = come.iter().copied().max_by(strongest)?;
        if foe < 2.0 * own {
            return None;
        }
        let holds = |x: &(u32, f64)| x.0 != from && own + x.1 >= foe && friend(self, x.0);
        let (under, theirs) = come.iter().copied().filter(holds).max_by(strongest)?;
        (following(theirs / own.max(1e-9)) >= rules().breaks_up).then_some(Shelter {
            under,
            from,
            fear: foe / own.max(1e-9),
        })
    }
}

/// Who takes a state under him, and out of whose way it goes: his force against its own.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Shelter {
    pub under: u32,
    pub from: u32,
    pub fear: f64,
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
    fn walls_help_where_they_stand() {
        assert_eq!((walls(0.0), walls(1.0)), (1.0, rules().walls));
        assert!(walls(0.2) < 1.0 + 0.3 * (rules().walls - 1.0));
    }

    /// A land whose armed are gone comes under the strongest of those who rob there, as many heads as they were, and its fields
    /// are tilled again. Where others come to help against them, they do not.
    #[test]
    fn no_land_stays_without_a_lord() {
        let lost = Hold {
            armed: 0.0,
            store: 0.0,
            robbers: 0.08,
            ..Hold::settled()
        };
        let mut h = lost;
        for _ in 0..40 {
            h.live(1.6 * h.order(), 0.0, 0.0, 0.0, 1.0);
            assert!(h.armed + h.robbers < 0.1 && h.armed > h.robbers);
        }
        assert!(h.armed > 0.005 && h.order() > 0.9, "{h:?}");
        let mut h = lost;
        h.live(1.6 * h.order(), 0.1, 0.0, 0.0, 1.0);
        assert!(h.armed < 0.03 && h.robbers < 0.04, "{h:?}");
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
        for i in 0..=2000 {
            let u = f64::from(i) / 2000.0;
            let end = dies_at(0.0, u);
            for age in [
                0.0,
                0.3,
                31.0,
                77.7,
                119.9,
                121.0,
                end - 1e-3,
                end - 1e-9,
                end,
                end + 1e-9,
                end + 1e-3,
            ] {
                assert_eq!(outlives(age, u), age < end, "{age} {u}");
            }
        }
        assert_eq!((steps(1), steps(5), steps(20)), (1, 2, 3));
    }
}
