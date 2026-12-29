//! \[NEW\] What a shift of a trade brings forth, and what the wares of a settlement cost. Work rates come from the
//! recipes of the crafts, so a shift and a craft act take the same time for the same thing; what has no recipe has its
//! own rate in `data/trades.json` \[unverified\].
use crate::error::{MindError, MindResult};
use crate::person::money::SitePrices;
use serde::Deserialize;
use std::collections::BTreeMap;
use std::sync::OnceLock;
use we_contracts::keys::SpecKey;
use we_core::units::Money;

const TRADES_JSON: &str = include_str!("../../data/trades.json");
const RECIPES_JSON: &str = include_str!("../../../we-acts-material/data/craft_recipes.json");

/// A ware people own and wear out.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Ware {
    /// Mass of one piece as it is sold.
    pub unit_kg: f64,
    /// It is a thing of the home, not of the person.
    #[serde(default)]
    pub at_home: bool,
    /// Pieces a person has, and local days one of them lasts.
    pub per_head: f64,
    pub life_days: f64,
    /// Nobody makes it without a fire.
    #[serde(default)]
    pub fired: bool,
}

impl Ware {
    /// kg one person uses up in a day.
    pub fn use_kg_day(&self) -> f64 {
        self.per_head * self.unit_kg / self.life_days
    }
}

/// One work of a trade.
#[derive(Clone, Debug, PartialEq)]
pub struct Work {
    pub makes: SpecKey,
    /// So many kg in so many seconds.
    pub kg: f64,
    pub seconds: f64,
    /// Wares it takes, kg for each kg made. What is no ware the trade brings itself.
    pub takes: BTreeMap<SpecKey, f64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Rate {
    kg: Option<f64>,
    seconds: Option<f64>,
    #[serde(default)]
    takes: BTreeMap<SpecKey, f64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TradesFile {
    store_days: f64,
    month_work_s: f64,
    wares: BTreeMap<SpecKey, Ware>,
    works: BTreeMap<SpecKey, Rate>,
    trades: BTreeMap<String, Vec<SpecKey>>,
    field: Vec<String>,
}

#[derive(Deserialize)]
struct RecipeInput {
    mat_any: Vec<String>,
    kg: f64,
}

#[derive(Deserialize)]
struct Recipe {
    #[serde(default)]
    inputs: Vec<RecipeInput>,
    from: Option<String>,
    #[serde(rename = "yield")]
    share: Option<f64>,
    mass_kg: Option<f64>,
    work_s: Option<f64>,
}

#[derive(Deserialize)]
struct Recipes {
    recipes: BTreeMap<String, Recipe>,
}

struct Trades {
    store_days: f64,
    month_work_s: f64,
    wares: BTreeMap<SpecKey, Ware>,
    works: BTreeMap<SpecKey, Work>,
    trades: BTreeMap<String, Vec<Work>>,
    field: Vec<String>,
}

/// The rate of a craft recipe: that of the thing itself, or of what is fired to become it.
fn by_recipe(
    spec: &SpecKey,
    wares: &BTreeMap<SpecKey, Ware>,
    recipes: &BTreeMap<String, Recipe>,
) -> Option<Work> {
    let row = recipes.get(spec.as_str())?;
    let (made, share) = match &row.from {
        Some(from) => (recipes.get(from)?, row.share?),
        None => (row, 1.0),
    };
    let kg = made.mass_kg? * share;
    let mut takes: BTreeMap<SpecKey, f64> = BTreeMap::new();
    for input in &made.inputs {
        let ware = input
            .mat_any
            .iter()
            .filter_map(|m| SpecKey::new(m.as_str()).ok())
            .find(|m| wares.contains_key(m));
        if let Some(ware) = ware {
            *takes.entry(ware).or_default() += input.kg / kg;
        }
    }
    Some(Work {
        makes: spec.clone(),
        kg,
        seconds: made.work_s?,
        takes,
    })
}

fn parse() -> Result<Trades, String> {
    let f: TradesFile = serde_json::from_str(TRADES_JSON).map_err(|e| e.to_string())?;
    let r: Recipes = serde_json::from_str(RECIPES_JSON).map_err(|e| e.to_string())?;
    let mut works = BTreeMap::new();
    for (spec, rate) in f.works {
        let work = match (rate.kg, rate.seconds) {
            (Some(kg), Some(seconds)) => Some(Work {
                makes: spec.clone(),
                kg,
                seconds,
                takes: rate.takes,
            }),
            _ => by_recipe(&spec, &f.wares, &r.recipes),
        }
        .filter(|w| w.kg > 0.0 && w.seconds > 0.0)
        .ok_or_else(|| format!("{spec}: no rate"))?;
        works.insert(spec, work);
    }
    for (spec, w) in &f.wares {
        if !(w.unit_kg > 0.0 && w.life_days > 0.0) || !works.contains_key(spec) {
            return Err(format!("{spec}: a bad ware"));
        }
    }
    let mut trades = BTreeMap::new();
    for (trade, makes) in f.trades {
        let list: Option<Vec<Work>> = makes.iter().map(|m| works.get(m).cloned()).collect();
        let list = list.ok_or_else(|| format!("{trade}: a work without a rate"))?;
        trades.insert(trade, list);
    }
    Ok(Trades {
        store_days: f.store_days,
        month_work_s: f.month_work_s,
        wares: f.wares,
        works,
        trades,
        field: f.field,
    })
}

#[allow(clippy::panic)]
fn data() -> &'static Trades {
    static DATA: OnceLock<Trades> = OnceLock::new();
    DATA.get_or_init(|| match parse() {
        Ok(d) => d,
        Err(e) => panic!("embedded trades are invalid: {e}"),
    })
}

/// Every ware with its row, in the order of the keys.
pub fn wares() -> &'static BTreeMap<SpecKey, Ware> {
    &data().wares
}

pub fn ware(spec: &str) -> Option<&'static Ware> {
    data().wares.get(&SpecKey::new(spec).ok()?)
}

/// A settlement keeps the use of so many days in store.
pub fn store_days() -> f64 {
    data().store_days
}

/// What a trade makes; empty for those who serve, and for work in the fields (`in_fields`).
pub fn works(occupation: &str) -> &'static [Work] {
    data().trades.get(occupation).map_or(&[], Vec::as_slice)
}

/// Whether the shift of this trade is work in the fields.
pub fn in_fields(occupation: &str) -> bool {
    data().field.iter().any(|f| f == occupation)
}

/// Seconds of work in a kg, with those in what it takes.
fn work_in_kg(spec: &SpecKey, deep: u8) -> f64 {
    let Some(w) = data().works.get(spec).filter(|_| deep > 0) else {
        return 0.0;
    };
    let own = w.seconds / w.kg;
    own + w
        .takes
        .iter()
        .map(|(i, kg)| kg * work_in_kg(i, deep - 1))
        .sum::<f64>()
}

/// Works that go into a ware lie at most so deep in one another.
const DEEP: u8 = 6;

/// Price of so many pieces: the work in them as a part of a paid month. At least 1.
pub fn ware_price(spec: &str, count: u32, p: SitePrices) -> MindResult<Money> {
    let unknown = || MindError::UnknownKey {
        scale: "Good",
        key: spec.to_string(),
    };
    let row = ware(spec).ok_or_else(unknown)?;
    let key = SpecKey::new(spec).map_err(|_| unknown())?;
    let work = work_in_kg(&key, DEEP) * row.unit_kg * f64::from(count);
    let price = p.ref_income.0.max(0) as f64 * work / data().month_work_s;
    Ok(Money((price.ceil() as i64).max(1)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_table_holds_and_a_ware_costs_the_work_in_it() {
        assert!(!works("weaver").is_empty() && works("priest").is_empty());
        assert!(in_fields("farmer"));
        let p = SitePrices::normal(Money(9000));
        let price = |s: &str| ware_price(s, 1, p).unwrap().0;
        assert!(price("cloak") > price("cloth") && price("cloth") > price("firewood"));
        assert!(ware_price("gold", 1, p).is_err());
    }
}
