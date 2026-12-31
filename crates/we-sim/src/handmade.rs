//! \[NEW\] The things people have about them that no shop sells: clothes for the cold, the tools of the trades, arms, small
//! belongings. Hands made every one of them out of cloth, leather, wood and metal, so they have their place in the books of
//! the settlements (`trade`) beside the wares: the work in one, what goes into it, how many a people wears out. The rows are
//! `data/handmade.json` \[A\]; the mass is that of the thing itself (`gear::mass_kg`).
use serde::Deserialize;
use std::collections::BTreeMap;
use std::sync::OnceLock;
use we_contracts::keys::SpecKey;
use we_mind::person::trades::{self, Work};

/// Wood is no ware of this name: it comes out of the forest of the place.
const WOOD: &str = "wood";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Row {
    /// Work on one.
    hours: f64,
    /// kg for each kg of it. What takes nothing here is of stone, clay or fat: its work is to fetch it.
    #[serde(default)]
    takes: BTreeMap<SpecKey, f64>,
    /// So many each head has, and how long one lasts.
    per_head: f64,
    life_days: f64,
    /// No stone, bone or wood does instead of the metal.
    #[serde(default)]
    only_metal: bool,
    /// Herds give the stuff.
    #[serde(default)]
    herd: bool,
}

/// How a thing is made.
pub(crate) struct Handmade {
    pub work: Work,
    /// kg one head wears out in a day.
    pub use_kg_day: f64,
    /// Trunks in a kg, kg.
    pub wood: f64,
    pub only_metal: bool,
    pub herd: bool,
}

/// Every such thing.
#[allow(clippy::panic)]
pub(crate) fn rows() -> &'static BTreeMap<SpecKey, Handmade> {
    static ROWS: OnceLock<BTreeMap<SpecKey, Handmade>> = OnceLock::new();
    ROWS.get_or_init(|| {
        let text = include_str!("../data/handmade.json");
        let rows: BTreeMap<SpecKey, Row> = match serde_json::from_str(text) {
            Ok(d) => d,
            Err(e) => panic!("embedded handmade.json is invalid: {e}"),
        };
        let made = |(spec, row): (SpecKey, Row)| {
            let kg = crate::gear::mass_kg(spec.as_str())?;
            let wood = row.takes.iter().find(|(k, _)| k.as_str() == WOOD);
            let wood = wood.map_or(0.0, |(_, kg)| *kg);
            let stuffs = row.takes.into_iter().filter(|(k, _)| k.as_str() != WOOD);
            let (takes, brings) = stuffs.partition(|(k, _)| trades::ware(k.as_str()).is_some());
            let work = Work {
                makes: spec.clone(),
                kg,
                seconds: row.hours * 3600.0,
                takes,
                brings,
            };
            let thing = Handmade {
                work,
                use_kg_day: row.per_head * kg / row.life_days,
                wood,
                only_metal: row.only_metal,
                herd: row.herd,
            };
            Some((spec, thing))
        };
        rows.into_iter().filter_map(made).collect()
    })
}

/// Mass of one piece of what the masters make, ware or not; None = nobody there makes it.
pub(crate) fn piece_kg(spec: &str) -> Option<f64> {
    let ware = trades::ware(spec).map(|w| w.unit_kg);
    ware.or_else(|| {
        let key = SpecKey::new(spec).ok()?;
        rows().get(&key).map(|r| r.work.kg)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every row is a thing with a mass, and what it is made of is known.
    #[test]
    fn everything_is_made_of_something_known() {
        let text = include_str!("../data/handmade.json");
        let all: BTreeMap<SpecKey, serde_json::Value> = serde_json::from_str(text).unwrap();
        assert_eq!(all.len(), rows().len());
        for (spec, r) in rows() {
            assert!(trades::ware(spec.as_str()).is_none(), "{spec} is a ware");
            for stuff in r.work.takes.keys().chain(r.work.brings.keys()) {
                assert!(trades::work(stuff).is_some(), "{spec} of {stuff}");
            }
            assert!(r.work.seconds > 0.0 && r.use_kg_day > 0.0, "{spec}");
        }
    }
}
