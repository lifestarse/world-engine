//! \[NEW\] What the work of a trade brings forth, and what the wares and the food of a settlement cost: the seconds of
//! work in them. Work rates come from the recipes of the crafts, so a trade and a craft act take the same time for the
//! same thing; what comes out of the fields and the ore has its rate in `market.json` of we-contracts, the rest in
//! `data/trades.json` \[A\].
use crate::error::{MindError, MindResult};
use crate::person::money::{main_ware, SitePrices};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::sync::OnceLock;
use we_contracts::keys::SpecKey;
use we_contracts::larder::market;
use we_contracts::makeup;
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
    /// What the trade brings itself and somebody dug or reaped (`MarketData::work_s_kg`), kg for each kg made: no store
    /// holds it, but the buyer pays the work in it.
    pub brings: BTreeMap<SpecKey, f64>,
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
    wares: BTreeMap<SpecKey, Ware>,
    works: BTreeMap<SpecKey, Rate>,
    trades: BTreeMap<String, Vec<SpecKey>>,
    field: Vec<String>,
    herd: Vec<String>,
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
    wares: BTreeMap<SpecKey, Ware>,
    works: BTreeMap<SpecKey, Work>,
    trades: BTreeMap<String, Vec<Work>>,
    /// The same the other way round: who makes a thing, in the order of the trades.
    makers: BTreeMap<SpecKey, Vec<String>>,
    field: Vec<String>,
    herd: Vec<String>,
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
    let (mut takes, mut brings) = (BTreeMap::new(), BTreeMap::new());
    for input in &made.inputs {
        let any = || {
            let keys = input.mat_any.iter();
            keys.filter_map(|m| SpecKey::new(m.as_str()).ok())
        };
        let raw = &market().work_s_kg;
        if let Some(ware) = any().find(|m| wares.contains_key(m)) {
            *takes.entry(ware).or_default() += input.kg / kg;
        } else if let Some(stuff) = any().find(|m| raw.contains_key(m)) {
            *brings.entry(stuff).or_default() += input.kg / kg;
        }
    }
    Some(Work {
        makes: spec.clone(),
        kg,
        seconds: made.work_s?,
        takes,
        brings,
    })
}

fn parse() -> Result<Trades, String> {
    let f: TradesFile = serde_json::from_str(TRADES_JSON).map_err(|e| e.to_string())?;
    let r: Recipes = serde_json::from_str(RECIPES_JSON).map_err(|e| e.to_string())?;
    let raw = market().work_s_kg.iter().map(|(spec, seconds)| {
        let work = Work {
            makes: spec.clone(),
            kg: 1.0,
            seconds: *seconds,
            takes: BTreeMap::new(),
            brings: BTreeMap::new(),
        };
        (spec.clone(), work)
    });
    let mut works: BTreeMap<SpecKey, Work> = raw.collect();
    for (spec, rate) in f.works {
        let work = match (rate.kg, rate.seconds) {
            (Some(kg), Some(seconds)) => Some(Work {
                makes: spec.clone(),
                kg,
                seconds,
                takes: rate.takes,
                brings: BTreeMap::new(),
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
    if f.wares.len() > crate::person::money::WARES_MOST {
        return Err("too many wares".into());
    }
    let mut trades = BTreeMap::new();
    for (trade, makes) in f.trades {
        let list: Option<Vec<Work>> = makes.iter().map(|m| works.get(m).cloned()).collect();
        let list = list.ok_or_else(|| format!("{trade}: a work without a rate"))?;
        trades.insert(trade, list);
    }
    let mut makers: BTreeMap<SpecKey, Vec<String>> = BTreeMap::new();
    for (trade, list) in &trades {
        for w in list {
            let of = makers.entry(w.makes.clone()).or_default();
            if of.last() != Some(trade) {
                of.push(trade.clone());
            }
        }
    }
    Ok(Trades {
        store_days: f.store_days,
        wares: f.wares,
        works,
        trades,
        makers,
        field: f.field,
        herd: f.herd,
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

/// What a trade makes; empty for those who serve, and for work in the fields and with the beasts (`in_fields`,
/// `in_herds`).
pub fn works(occupation: &str) -> &'static [Work] {
    data().trades.get(occupation).map_or(&[], Vec::as_slice)
}

/// \[NEW\] The trades that make a thing (`works`), in their order.
pub fn makers(spec: &SpecKey) -> &'static [String] {
    data().makers.get(spec).map_or(&[], Vec::as_slice)
}

/// \[NEW\] How a ware or a stuff is made; None = nobody knows.
pub fn work(spec: &SpecKey) -> Option<&'static Work> {
    data().works.get(spec)
}

/// \[NEW\] Whether the day of this trade goes into the beasts of the settlement: they give what they have, no rate does.
pub fn in_herds(occupation: &str) -> bool {
    data().herd.iter().any(|f| f == occupation)
}

/// Whether the shift of this trade is work in the fields.
pub fn in_fields(occupation: &str) -> bool {
    data().field.iter().any(|f| f == occupation)
}

/// \[NEW\] The trade of the field that everybody in the country can have a part of.
pub fn main_field() -> Option<&'static str> {
    data().field.first().map(String::as_str)
}

/// Seconds of work in a kg, with those in what it takes. A food without a rate of its own takes the work of as much
/// energy in the food people buy most: nobody gives more for it, and nobody who has it gives it for less.
pub fn work_in_kg(spec: &SpecKey) -> Option<f64> {
    fn deep(spec: &SpecKey, left: u8) -> Option<f64> {
        let w = data().works.get(spec).filter(|_| left > 0)?;
        let parts = w.takes.iter().chain(&w.brings);
        let taken = parts.map(|(i, kg)| kg * deep(i, left - 1).unwrap_or(0.0));
        Some(w.seconds / w.kg + taken.sum::<f64>())
    }
    deep(spec, DEEP).or_else(|| {
        let feeds = |s: &SpecKey| makeup::kcal_per_kg(s.as_str());
        let main = main_ware().filter(|_| makeup::is_food(spec.as_str()) && feeds(spec) > 0.0)?;
        Some(deep(main, DEEP)? * feeds(spec) / feeds(main))
    })
}

/// Works that go into a ware lie at most so deep in one another.
const DEEP: u8 = 8;

/// \[NEW\] The coin for so many seconds of work where a month of it brings `month`. At least 1.
pub fn work_price(seconds: f64, month: Money) -> Money {
    let price = month.0.max(0) as f64 * seconds / market().month_work_s;
    Money((price.ceil() as i64).max(1))
}

/// Price of so many pieces: the work in them. At least 1.
pub fn ware_price(spec: &str, count: u32, p: SitePrices) -> MindResult<Money> {
    let unknown = || MindError::UnknownKey {
        scale: "Good",
        key: spec.to_string(),
    };
    let row = ware(spec).ok_or_else(unknown)?;
    let key = SpecKey::new(spec).map_err(|_| unknown())?;
    let work = work_in_kg(&key).ok_or_else(unknown)? * row.unit_kg * f64::from(count);
    let work = work * p.dear.price_of(spec);
    Ok(work_price(work, p.ref_income))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_table_holds_and_a_ware_costs_the_work_in_it() {
        assert!(!works("weaver").is_empty() && works("priest").is_empty());
        assert!(in_fields("farmer"));
        assert!(in_herds("herder") && works("herder").is_empty());
        let p = SitePrices::normal(Money(9000));
        let price = |s: &str| ware_price(s, 1, p).unwrap().0;
        assert!(price("cloak") > price("cloth") && price("cloth") > price("firewood"));
        assert!(ware_price("gold", 1, p).is_err());
        // The buyer of a knife pays the iron in it too.
        let knife = &works("smith")[0];
        let own = knife.seconds / knife.kg;
        assert!(work_in_kg(&knife.makes).unwrap() > 1.5 * own && !knife.brings.is_empty());
    }

    #[test]
    fn every_food_costs_the_work_in_it() {
        let of = |s: &str| work_in_kg(&SpecKey::new(s).unwrap()).unwrap();
        let feeds = |s: &str| of(s) / makeup::kcal_per_kg(s);
        for spec in makeup::data().specs.keys() {
            if makeup::is_food(spec) && makeup::kcal_per_kg(spec) > 0.0 {
                assert!(of(spec) > 0.0, "{spec}");
            }
        }
        // What is made of a food costs more than the food in it; meat is dearer to eat than grain.
        assert!(of("flour") > of("grain") && of("butter") > 20.0 * of("milk"));
        assert!(feeds("meat") > 2.0 * feeds("grain") && feeds("portion") > feeds("groceries"));
        // The coin of a month has the work of a month in it.
        let coin = &market().coin;
        let month = market().month_pay();
        let work = month.0 as f64 * coin.unit_kg * of(coin.metal.as_str());
        assert!((work / market().month_work_s - 1.0).abs() < 1e-3);
    }
}
