//! Settlement card: the derived local economy and order of a settlement (s04 B.5). Pure functions of the settlement's
//! numbers and its state's condition.

use crate::culture::Authority;
use crate::geo::Reason;
use crate::rngx;
use crate::DOM_PLACE;
use serde::{Deserialize, Serialize};
use we_contracts::genesis::TechTier;
use we_contracts::keys::SpecKey;
use we_contracts::larder::market;
use we_core::math;

/// Stateless places: food 3.0 months, stability 0.35.
pub const STATELESS_FOOD: f64 = 3.0;
pub const STATELESS_STABILITY: f64 = 0.35;

#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Market {
    None,
    Weekly,
    Major,
}

/// What the card needs to know.
#[derive(Clone, Debug, PartialEq)]
pub struct CardInput<'a> {
    pub seed: u64,
    /// Dense settlement index (stream address).
    pub id: u32,
    pub urban: u64,
    pub capital: bool,
    pub stateless: bool,
    pub border_province: bool,
    pub tier: TechTier,
    pub fire: bool,
    pub reasons: &'a [Reason],
    pub roads: u32,
    /// Months of food stock of the state, 0..9.
    pub food: f64,
    /// 0..1.
    pub stability: f64,
    /// \[NEW\] The armed and the robbers of the province for each head, where the law of power says them (`crate::power`).
    pub held: Option<(f64, f64)>,
    /// \[NEW\] s04 8.6: the province grain price index of the trade solve (1 = normal).
    pub grain_index: f64,
    /// \[NEW\] s04 8.6: the province price index of iron (1 = normal).
    pub iron_index: f64,
    pub res_salt: f64,
    pub res_iron: f64,
    pub res_coal: f64,
    pub res_copper: f64,
    pub res_tin: f64,
    pub res_fertile: f64,
    pub res_fresh: f64,
}

/// s04 B.1 CRAFTS: a local resource above this level gives its craft.
pub const CRAFT_THRESHOLD: f64 = 0.3;

/// What a kg costs against a kg of grain in a normal year.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Prices {
    /// Price of grain against a normal year; what the people of the settlement pay for food follows it (we-sim `prices`).
    pub grain: f64,
    pub iron: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct SettlementCard {
    pub scarcity: f64,
    pub prices: Prices,
    pub crafts: Vec<&'static str>,
    pub market: Market,
    pub walls: bool,
    pub guard: u64,
    /// Crimes per 1000 people per year.
    pub crime_per_1000_y: f64,
    pub authority: Authority,
    pub roads: u32,
    pub port: bool,
}

/// scarcity = clamp(1 + 0.22 (4 - food), 0.65, 3.5).
pub fn scarcity(food: f64) -> f64 {
    (1.0 + 0.22 * (4.0 - food)).clamp(0.65, 3.5)
}

pub fn card(i: &CardInput<'_>) -> SettlementCard {
    let (food, stability) = if i.stateless {
        (STATELESS_FOOD, STATELESS_STABILITY)
    } else {
        (i.food, i.stability.clamp(0.0, 1.0))
    };
    let sc = scarcity(food);
    let k = rngx::key(i.seed, DOM_PLACE, ("card", i.id));
    // The work in a kg, and as much more as it lacks.
    let index = |x: f64| if x.is_finite() && x > 0.0 { x } else { 1.0 };
    let work = |spec: &str| {
        let key = SpecKey::new(spec).ok();
        key.and_then(|k| market().work_s_kg.get(&k).copied())
    };
    let iron = work("iron").zip(work("grain")).map_or(1.0, |(i, g)| i / g);
    let prices = Prices {
        grain: sc * index(i.grain_index),
        iron: iron * index(i.iron_index),
    };
    let mut crafts = Vec::new();
    let mut add = |on: bool, c: &'static str| {
        if on {
            crafts.push(c);
        }
    };
    // s04 B.1 CRAFTS by local resource (> 0.3): iron smiths, copper coppersmiths, tin bronze_casters, coal
    // colliers, salt salters, fertile_soil millers, fresh_water brewers; no metal or coal crafts without
    // fire (B.5). The tech gates on the metal and coal crafts are \[NEW\] (no smith before the Iron tier).
    let r = CRAFT_THRESHOLD;
    add(
        i.fire && i.res_iron > r && i.tier >= TechTier::Iron,
        "smiths",
    );
    add(
        i.fire && i.res_copper > r && i.tier >= TechTier::Bronze,
        "coppersmiths",
    );
    add(
        i.fire && i.res_tin > r && i.tier >= TechTier::Bronze,
        "bronze_casters",
    );
    add(
        i.fire && i.res_coal > r && i.tier >= TechTier::Industrial,
        "colliers",
    );
    add(i.res_salt > r, "salters");
    add(i.res_fertile > r, "millers");
    add(i.res_fresh > r, "brewers");
    // \[NEW\] fishers at harbours, coasts and lakes (not in the B.1 table).
    add(
        i.reasons
            .iter()
            .any(|r| matches!(r, Reason::Harbor | Reason::Coast | Reason::Lake)),
        "fishers",
    );
    add(i.urban >= 2000, "weavers");
    add(i.urban >= 2000, "carpenters");
    add(i.urban >= 2000, "potters");
    let market = if i.urban >= 10_000 {
        Market::Major
    } else if i.urban >= 800 {
        Market::Weekly
    } else {
        Market::None
    };
    let walls = i.tier >= TechTier::Bronze
        && (i.capital
            || (i.urban >= 5000
                && (i.border_province
                    || i.held.is_none() && rngx::unit(k, u64::from(i.id), 5) < 0.5)));
    let order = match i.held {
        Some((_, robbers)) => 1000.0 * DEEDS_Y * robbers.max(0.0),
        None => (1.2 + 0.9 * math::log10((i.urban as f64).max(10.0))) * (1.5 - stability),
    };
    let authority = if i.stateless {
        Authority::Elders
    } else if i.capital {
        Authority::CrownGovernor
    } else if i.urban >= 10_000 {
        Authority::TownCouncil
    } else if i.urban >= 2000 {
        Authority::AppointedReeve
    } else {
        Authority::Headman
    };
    SettlementCard {
        scarcity: sc,
        prices,
        crafts,
        market,
        walls,
        guard: guard_of(i.urban, stability, i.held.map(|x| x.0)),
        crime_per_1000_y: (order * (0.7 + 0.25 * sc)).clamp(0.2, 40.0),
        authority,
        roads: i.roads,
        port: i
            .reasons
            .iter()
            .any(|r| matches!(r, Reason::Harbor | Reason::Coast)),
    }
}

/// \[A\] Deeds a year of one who lives by robbing that people get to know of.
const DEEDS_Y: f64 = 1.0;

/// Guards of a settlement: the armed that its dues feed (`armed`, for each head), one at least where there are any people of
/// the town; with machines floor(urban x (0.004 + 0.004 x stability)) of s04 B.5, stability clamped to 0..1.
pub fn guard_of(urban: u64, stability: f64, armed: Option<f64>) -> u64 {
    if let Some(a) = armed {
        return (urban as f64 * a.max(0.0)).round() as u64;
    }
    let s = if stability.is_finite() {
        stability.clamp(0.0, 1.0)
    } else {
        0.0
    };
    (urban as f64 * (0.004 + 0.004 * s)).floor() as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input(urban: u64) -> CardInput<'static> {
        CardInput {
            seed: 1,
            id: 7,
            urban,
            capital: false,
            stateless: false,
            border_province: true,
            tier: TechTier::Medieval,
            fire: true,
            reasons: &[Reason::Harbor],
            roads: 3,
            food: 4.0,
            stability: 0.6,
            held: None,
            grain_index: 1.0,
            iron_index: 1.0,
            res_salt: 0.5,
            res_iron: 0.6,
            res_coal: 0.0,
            res_copper: 0.0,
            res_tin: 0.0,
            res_fertile: 0.0,
            res_fresh: 0.0,
        }
    }

    #[test]
    fn cards() {
        let c = card(&input(12_000));
        assert_eq!(c, card(&input(12_000)));
        assert_eq!(
            (c.market, c.walls, c.authority, c.port, c.guard),
            (Market::Major, true, Authority::TownCouncil, true, 76)
        );
        assert_eq!(c.scarcity, 1.0);
        assert_eq!(c.prices.grain, 1.0);
        assert!(c.prices.iron > 5.0 && c.crafts.contains(&"smiths"));
        assert!(c.crafts.contains(&"weavers"));
        let v = card(&input(300));
        assert_eq!(
            (v.market, v.walls, v.authority, v.guard),
            (Market::None, false, Authority::Headman, 1)
        );
        let hungry = card(&CardInput {
            food: 0.0,
            ..input(12_000)
        });
        assert!(
            hungry.prices.grain > 1.5 * c.prices.grain
                && hungry.crime_per_1000_y > c.crime_per_1000_y
        );
        assert_eq!(
            card(&CardInput {
                stateless: true,
                ..input(300)
            })
            .authority,
            Authority::Elders
        );
        // By the law of power the guard is what the dues feed, and the robbers make the crime.
        let held = |armed, robbers| {
            card(&CardInput {
                held: Some((armed, robbers)),
                ..input(12_000)
            })
        };
        assert_eq!(held(0.02, 0.004).guard, 240);
        assert!(held(0.02, 0.01).crime_per_1000_y > held(0.02, 0.004).crime_per_1000_y);
        assert!(!card(&CardInput {
            fire: false,
            ..input(12_000)
        })
        .crafts
        .contains(&"smiths"));
        // B.1 CRAFTS table at the 0.3 threshold.
        let rich_in = CardInput {
            res_copper: 0.31,
            res_tin: 0.31,
            res_coal: 0.31,
            res_fertile: 0.31,
            res_fresh: 0.31,
            res_salt: 0.31,
            tier: TechTier::Industrial,
            ..input(300)
        };
        let rich = card(&rich_in);
        for c in [
            "smiths",
            "coppersmiths",
            "bronze_casters",
            "colliers",
            "salters",
            "millers",
            "brewers",
        ] {
            assert!(
                rich.crafts.contains(&c),
                "{c} missing from {:?}",
                rich.crafts
            );
        }
        let poor = card(&CardInput {
            res_copper: 0.3,
            res_tin: 0.3,
            res_fertile: 0.3,
            res_fresh: 0.3,
            res_salt: 0.3,
            res_iron: 0.3,
            ..input(300)
        });
        assert!([
            "smiths",
            "coppersmiths",
            "bronze_casters",
            "salters",
            "millers",
            "brewers"
        ]
        .iter()
        .all(|c| !poor.crafts.contains(c)));
        let cold = card(&CardInput {
            fire: false,
            ..rich_in
        });
        assert!(
            ["smiths", "coppersmiths", "bronze_casters", "colliers"]
                .iter()
                .all(|c| !cold.crafts.contains(c))
                && cold.crafts.contains(&"millers")
        );
    }
}
