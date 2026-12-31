//! Food that lies in store: a few lots of matter, each a [`Lump`] that says in how many pieces it lies, and what a market
//! sells, as data (data/market.json). A lot is the same matter as a thing in a hand; only its place differs.

use crate::error::ContractError;
use crate::keys::SpecKey;
use crate::lump::{Lump, Rot, COOKED};
use crate::makeup;
use crate::validate::Errs;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::OnceLock;
use we_core::math;
use we_core::time::{LocalDay, Span};
use we_core::units::Money;

pub const MARKET_JSON: &str = include_str!("../data/market.json");

/// So many lots of one spec lie apart at most; with more the two that are most alike in rot are poured together.
const LOTS_OF_A_SPEC: usize = 4;
/// Lots born less than so many hours apart are one lot. A larder does not know how long a day of its planet is
/// \[unverified\].
const ONE_BATCH_H: i64 = 24;
/// kg that nobody weighs out: food is told in whole grams, and who wants all but half a gram gets all.
const WEIGH_EPS_KG: f64 = 5e-4;
/// Below so many kg of germs per kg two lots are alike, far under the first level of rot.
const NO_GERMS: f64 = 1e-12;
/// The shares of the wares may miss 1 by this much.
const SHARES_EPS: f64 = 1e-6;

/// Food of one spec that lies together. Its lump has no stays that are not worked out and does not burn.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Lot {
    pub spec: SpecKey,
    /// Above 0, not always whole.
    pub pieces: f64,
    /// The stuff is that of all pieces, the shape that of ONE.
    pub lump: Lump,
    /// Where it is on its curve of ageing, h; None = ask the germs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub along_h: Option<f64>,
}

impl Lot {
    /// Whether it can be eaten as it is.
    fn ready(&self) -> bool {
        makeup::of(self.spec.as_str()).is_some_and(|m| m.ready) || self.lump.has(COOKED)
    }

    /// Whether people take it first who want it ready (`raw`: raw).
    pub fn suits(&self, raw: bool) -> bool {
        self.ready() != raw && self.lump.rot() < market().throw_at
    }

    /// Whether people would pour the two together, and may: both are worked out up to the same instant. Nobody pours good
    /// food on what he would throw away.
    fn pours(&self, other: &Lot) -> bool {
        let bad = |lot: &Lot| lot.lump.rot() >= market().throw_at;
        self.spec == other.spec
            && bad(self) == bad(other)
            && self.lump.marks == other.lump.marks
            && self.lump.was == other.lump.was
            && self.lump.aged_to == other.lump.aged_to
    }

    /// Whether the two were born at about the same time.
    fn one_batch(&self, other: &Lot) -> bool {
        let (a, b) = (self.lump.born, other.lump.born);
        a.max(b).since(a.min(b)) < Span::hours(ONE_BATCH_H)
    }

    fn pour(&mut self, other: Lot) {
        self.pieces += other.pieces;
        self.lump.pour(other.lump);
        self.lump.shape = self.lump.shape.resized(self.lump.kg() / self.pieces);
        if self.along_h != other.along_h {
            self.along_h = None;
        }
    }

    /// This share of it, as so many pieces fewer of the same form.
    fn take(&mut self, share: f64) -> Lot {
        let one = self.lump.shape;
        let mut lump = self.lump.take(share, &BTreeMap::new());
        lump.shape = one;
        self.lump.shape = one;
        let pieces = self.pieces * share;
        self.pieces -= pieces;
        Lot {
            spec: self.spec.clone(),
            pieces,
            lump,
            along_h: self.along_h,
        }
    }
}

/// The food of a household or of a market, sorted by spec, then by birth.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Larder(pub Vec<Lot>);

impl Larder {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The lot of a spec that comes to hand first: what is not rotten and is ready (`raw`: is still raw), then the oldest.
    pub fn first(&self, spec: &SpecKey, raw: bool) -> Option<&Lot> {
        let lots = self.0.iter().filter(|lot| lot.spec == *spec);
        lots.filter(|lot| lot.lump.kg() >= WEIGH_EPS_KG)
            .min_by_key(|lot| (!lot.suits(raw), lot.lump.born))
    }

    pub fn kg(&self) -> f64 {
        self.0.iter().map(|lot| lot.lump.kg()).sum()
    }

    /// Grams of one spec, rounded.
    pub fn grams(&self, spec: &SpecKey) -> u32 {
        let lots = self.0.iter().filter(|lot| lot.spec == *spec);
        let kg: f64 = lots.map(|lot| lot.lump.kg()).sum();
        math::round_half_even(kg * 1000.0) as u32
    }

    /// What eaters get out of it: with `ready` only out of what can be eaten as it is, else out of all.
    pub fn kcal(&self, ready: bool) -> f64 {
        let lots = self.0.iter().filter(|lot| !ready || lot.ready());
        lots.map(|lot| lot.lump.kcal()).sum()
    }

    /// Takes so many kg of one spec, the oldest first, or all there is. What is taken and what is left add up to what
    /// was, to the grain.
    pub fn take(&mut self, spec: &SpecKey, kg: f64) -> Vec<Lot> {
        let mut out = Vec::new();
        let mut want = kg;
        for lot in self.0.iter_mut().filter(|lot| lot.spec == *spec) {
            if !(want > 0.0) {
                break;
            }
            let have = lot.lump.kg();
            let share = if want >= have - WEIGH_EPS_KG {
                1.0
            } else {
                want / have
            };
            let got = lot.take(share);
            want -= have * share;
            if !got.lump.stuff.is_empty() {
                out.push(got);
            }
        }
        self.0.retain(|lot| !lot.lump.stuff.is_empty());
        out
    }

    /// Lays a lot in: to one of the same spec, marks and batch, else beside the others. Lots are poured together only
    /// when they have the same marks and are worked out up to the same instant, so those already here come first.
    pub fn put(&mut self, lot: Lot) {
        debug_assert!(
            lot.lump.past.is_empty() && lot.lump.alight == 0.0,
            "a lot is worked out and does not burn"
        );
        if lot.lump.stuff.is_empty() {
            return;
        }
        let spec = lot.spec.clone();
        let near = |have: &Lot| have.pours(&lot) && have.one_batch(&lot);
        match self.0.iter().position(near) {
            Some(at) => self.0[at].pour(lot),
            None => self.0.push(lot),
        }
        while self.0.iter().filter(|lot| lot.spec == spec).count() > LOTS_OF_A_SPEC {
            let Some((a, b)) = self.most_alike(&spec) else {
                break;
            };
            let other = self.0.remove(b);
            self.0[a].pour(other);
        }
        self.0
            .sort_by(|a, b| (&a.spec, a.lump.born).cmp(&(&b.spec, b.lump.born)));
    }

    /// The places of the two lots of a spec that may be poured together and are nearest in rot, the first below the second.
    fn most_alike(&self, spec: &SpecKey) -> Option<(usize, usize)> {
        let level = |lot: &Lot| math::ln(lot.lump.grown_per_kg().max(NO_GERMS));
        let mut best: Option<(f64, usize, usize)> = None;
        for (a, one) in self.0.iter().enumerate() {
            if one.spec != *spec {
                continue;
            }
            for (b, other) in self.0.iter().enumerate().skip(a + 1) {
                if !one.pours(other) {
                    continue;
                }
                let apart = (level(one) - level(other)).abs();
                if best.is_none_or(|(least, _, _)| apart < least) {
                    best = Some((apart, a, b));
                }
            }
        }
        best.map(|(_, a, b)| (a, b))
    }

    /// All lots; nothing stays.
    pub fn drain(&mut self) -> Vec<Lot> {
        core::mem::take(&mut self.0)
    }

    /// Every broken rule, under the name of the field that holds the larder.
    pub fn errors(&self, field: &'static str) -> Vec<ContractError> {
        let mut e = Errs::new();
        for lot in &self.0 {
            for error in lot.lump.errors(field) {
                e.push(error);
            }
            e.positive(field, lot.pieces);
            e.opt_nonneg(field, lot.along_h);
            e.rule(
                !makeup::is_food(lot.spec.as_str()),
                field,
                "a lot is of food",
            );
            e.rule(
                !lot.lump.past.is_empty(),
                field,
                "a lot has no stays that are not worked out",
            );
            e.rule(lot.lump.alight != 0.0, field, "a lot does not burn");
        }
        e.rule(
            self.0
                .windows(2)
                .any(|w| (&w[0].spec, w[0].lump.born) > (&w[1].spec, w[1].lump.born)),
            field,
            "lots are sorted by spec, then by birth",
        );
        e.finish()
    }
}

/// The stall of a site.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Market {
    pub larder: Larder,
    /// The last day on which it was filled.
    pub filled: LocalDay,
}

/// One ware of the stall.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Ware {
    /// Share of the energy that the stall holds.
    pub share: f64,
}

/// What markets sell and how households buy.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MarketData {
    /// For so many days a household buys.
    pub shop_days: f64,
    /// For so many days the stall holds food.
    pub stall_days: f64,
    /// Food at this level and beyond is thrown away.
    pub throw_at: Rot,
    pub sells: BTreeMap<SpecKey, Ware>,
    /// What is served to who eats out.
    pub cookshop: SpecKey,
    /// Media of makeup.json, the one people take first in front.
    pub cook_way: Vec<String>,
    /// \[A\] The work of a month, s: 22 days of `workday_s`.
    pub month_work_s: f64,
    /// \[A\] The work of a day, s.
    pub workday_s: f64,
    /// \[A\] Seconds of work in a kg of what comes out of the fields and out of the ore. Grain: the hoe, the sickle and
    /// the flail of `land_classes.json` on what a square metre gives over its seed. A metal: its ore, the charcoal it
    /// takes and the hammer; copper has the poorer ore.
    pub work_s_kg: BTreeMap<SpecKey, f64>,
    pub coin: Coin,
    pub house: HouseWork,
}

/// \[NEW\] The money of all lands: metal by weight. It is worth the work in it, as any other ware.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Coin {
    /// A key of `work_s_kg`.
    pub metal: SpecKey,
    /// \[A\] The least piece, one unit of `Money`: the weight of a barleycorn, the least a balance tells.
    pub unit_kg: f64,
}

/// \[NEW\] A dwelling as a ware: the work in it wears off with the years.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HouseWork {
    /// \[A\] The work to build it, s: 300 days.
    pub work_s: f64,
    /// \[A\] It stands for so many days with nobody mending it.
    pub life_days: f64,
}

/// Err with the name of the number when the rule does not hold (NaN breaks every rule).
fn ask(holds: bool, what: &str) -> Result<(), String> {
    if holds {
        Ok(())
    } else {
        Err(format!("{what} is out of range"))
    }
}

fn above_zero(x: f64) -> bool {
    x.is_finite() && x > 0.0
}

impl MarketData {
    fn parse(json: &str) -> Result<MarketData, String> {
        let file: MarketData = serde_json::from_str(json).map_err(|e| e.to_string())?;
        file.check()?;
        Ok(file)
    }

    fn check(&self) -> Result<(), String> {
        ask(above_zero(self.shop_days), "shop_days")?;
        ask(above_zero(self.stall_days), "stall_days")?;
        for (spec, ware) in &self.sells {
            let feeds = makeup::is_food(spec.as_str()) && makeup::kcal_per_kg(spec.as_str()) > 0.0;
            ask(feeds, &format!("sells.{spec}: its row of food"))?;
            ask(above_zero(ware.share), &format!("sells.{spec}.share"))?;
        }
        let sum: f64 = self.sells.values().map(|ware| ware.share).sum();
        ask(
            (sum - 1.0).abs() <= SHARES_EPS,
            "sells: the sum of the shares",
        )?;
        ask(
            makeup::is_food(self.cookshop.as_str()),
            "cookshop: its row of food",
        )?;
        ask(above_zero(self.workday_s), "workday_s")?;
        ask(self.month_work_s >= self.workday_s, "month_work_s")?;
        for (spec, s) in &self.work_s_kg {
            ask(above_zero(*s), &format!("work_s_kg.{spec}"))?;
        }
        ask(above_zero(self.coin.unit_kg), "coin.unit_kg")?;
        ask(self.month_pay().0 > 0, "coin.metal: the work in it")?;
        ask(above_zero(self.house.work_s), "house.work_s")?;
        ask(above_zero(self.house.life_days), "house.life_days")?;
        let media = &makeup::data().media;
        ask(
            !self.cook_way.is_empty() && self.cook_way.iter().all(|way| media.contains_key(way)),
            "cook_way",
        )
    }
}

impl MarketData {
    /// \[NEW\] The coin with as much work in it as a month has.
    pub fn month_pay(&self) -> Money {
        let in_kg = self.work_s_kg.get(&self.coin.metal).copied();
        let in_unit = in_kg.unwrap_or(0.0) * self.coin.unit_kg;
        if in_unit > 0.0 {
            Money((self.month_work_s / in_unit).floor() as i64)
        } else {
            Money::ZERO
        }
    }
    /// \[NEW\] The part of a month's work that wears off a dwelling in so many days.
    pub fn house_share(&self, days: f64) -> f64 {
        self.house.work_s / self.house.life_days * days / self.month_work_s
    }
}

static MARKET: OnceLock<Result<MarketData, String>> = OnceLock::new();

/// The embedded table, checked once.
#[allow(clippy::panic)]
pub fn market() -> &'static MarketData {
    match MARKET.get_or_init(|| MarketData::parse(MARKET_JSON)) {
        Ok(d) => d,
        Err(e) => panic!("the embedded market table is invalid: {e}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lump::{Grain, GERMS};
    use we_core::time::Instant;

    /// \[NEW\] However many lots lie there, the rotten one is poured to none that is good.
    #[test]
    fn nobody_pours_good_food_on_rotten() {
        let lot = |hours: i64, germs: f64| {
            let now = Instant::at_minute(60 * 24 * 30);
            let mut lump = Lump::of_spec("groceries", 1.0, Some(290.0), now).unwrap();
            lump.born = Instant::at_minute(60 * hours);
            lump.stuff
                .insert(GERMS.into(), Grain::from_kg(germs).unwrap());
            Lot {
                spec: SpecKey::new("groceries").unwrap(),
                pieces: 1.0,
                lump,
                along_h: None,
            }
        };
        let mut larder = Larder::default();
        // The two worst are the most alike, one on each side of the line.
        for (day, germs) in [4e-4, 2.9e-4, 2e-5, 2e-6, 1e-8].into_iter().enumerate() {
            larder.put(lot(48 * day as i64, germs));
        }
        let bad = |l: &&Lot| l.lump.rot() >= market().throw_at;
        let kg: f64 = larder.0.iter().filter(bad).map(|l| l.lump.kg()).sum();
        assert_eq!(larder.0.len(), LOTS_OF_A_SPEC);
        assert!((kg - 1.0).abs() < 0.01, "{kg} kg rotten");
    }
}
