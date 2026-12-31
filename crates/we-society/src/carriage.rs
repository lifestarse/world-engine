//! \[NEW\] What it takes to bring a kg from one settlement to another: the hours of those who go there and back, and the grain
//! their beasts eat on the way. Who carries is paid by the difference of the prices, so a thing goes as far as that lasts:
//! cloth over a continent, grain some days of road, firewood to the next village. The means are `data/carriage.json` \[A\].
//! How long a day of road is, over what heights, is in the days of the road map (`crate::geo::Road`).
use serde::Deserialize;
use std::collections::BTreeMap;
use std::sync::OnceLock;
use we_contracts::genesis::TechTier;
use we_contracts::keys::SpecKey;
use we_contracts::larder::market;
use we_mind::person::trades::work_in_kg;

/// A way to carry things.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
struct Way {
    load_kg: f64,
    /// Those who go with a load.
    hands: f64,
    /// What its beasts eat in a day beside what grows at the road, kg.
    #[serde(default)]
    feed_kg_day: f64,
    from_tier: usize,
    #[serde(default)]
    water: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Ways {
    /// What the beasts are fed with.
    feed: SpecKey,
    ways: BTreeMap<String, Way>,
}

#[allow(clippy::panic)]
fn data() -> &'static Ways {
    static DATA: OnceLock<Ways> = OnceLock::new();
    DATA.get_or_init(
        || match serde_json::from_str(include_str!("../data/carriage.json")) {
            Ok(d) => d,
            Err(e) => panic!("embedded carriage.json is invalid: {e}"),
        },
    )
}

/// What a kg takes on its way, there and back.
#[derive(Copy, Clone, Debug, Default, PartialEq)]
pub struct Carriage {
    /// Seconds of those who go.
    pub hands_s: f64,
    /// Grain for the beasts, kg.
    pub feed_kg: f64,
    /// All of it as seconds of work.
    pub work_s: f64,
}

/// A kg over so many days of way, this part of them on water, by the best means of a tier. They come back empty.
pub fn carriage(tier: TechTier, days: f64, by_water: f64) -> Carriage {
    let d = data();
    let grain_s = work_in_kg(&d.feed).unwrap_or(0.0);
    let best = |water: bool| {
        let ways = d.ways.values();
        ways.filter(|w| w.water == water && w.from_tier <= tier.index())
            .map(|w| {
                let (hands_s, feed_kg) = (
                    w.hands * market().workday_s / w.load_kg,
                    w.feed_kg_day / w.load_kg,
                );
                Carriage {
                    hands_s,
                    feed_kg,
                    work_s: hands_s + feed_kg * grain_s,
                }
            })
            .min_by(|a, b| a.work_s.total_cmp(&b.work_s))
            .unwrap_or_default()
    };
    let (land, water) = (best(false), best(true));
    let wet = by_water.clamp(0.0, 1.0);
    let mix =
        |f: fn(&Carriage) -> f64| 2.0 * days.max(0.0) * (f(&land) * (1.0 - wet) + f(&water) * wet);
    Carriage {
        hands_s: mix(|c| c.hands_s),
        feed_kg: mix(|c| c.feed_kg),
        work_s: mix(|c| c.work_s),
    }
}

/// What the way leaves of the worth of a thing, 1 at the door to 0 where the way eats all of it.
pub fn left_of_worth(tier: TechTier, days: f64, by_water: f64, spec: &SpecKey) -> f64 {
    let worth = work_in_kg(spec).unwrap_or(0.0);
    if worth > 0.0 {
        (1.0 - carriage(tier, days, by_water).work_s / worth).max(0.0)
    } else {
        0.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dear_things_go_farther_and_water_carries_them() {
        let left = |days: f64, s: &str| {
            left_of_worth(TechTier::Medieval, days, 0.0, &SpecKey::new(s).unwrap())
        };
        assert_eq!(left(0.0, "grain"), 1.0);
        assert!(left(2.0, "firewood") == 0.0 && left(2.0, "grain") > 0.5);
        assert!(left(30.0, "grain") == 0.0 && left(30.0, "cloth") > 0.9);
        let on = |tier, wet| carriage(tier, 10.0, wet).work_s;
        assert!(on(TechTier::Medieval, 1.0) < 0.5 * on(TechTier::Medieval, 0.0));
        assert!(on(TechTier::Neolithic, 0.0) > 5.0 * on(TechTier::Medieval, 0.0));
    }
}
