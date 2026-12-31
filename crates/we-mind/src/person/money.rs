//! Wallet, prices, stock counters, rent and dues, and the double-entry books (s07 3.5, 8.7; Py person/money.py,
//! things.py).
//!
//! All money is integer `Money` in minor units: metal by weight (`market().coin`). A price is the work in a thing
//! (`trades::work_in_kg`) against the work a month's pay buys, whoever pays it; food is dearer by as much as it lacks
//! at the place (`SitePrices`).

use crate::error::{bad, MindError, MindResult};
use crate::person::trades::{ware_price, work_in_kg, work_price};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use we_body::needs::plate_kcal;
use we_contracts::effect::{Effect, Party};
use we_contracts::keys::{GoodId, SpecKey};
use we_contracts::larder::market;
use we_contracts::makeup;
use we_core::id::PersonId;
use we_core::time::LocalDay;
use we_core::units::Money;

/// MONTH_DAYS = 30 local days (accounting month).
pub const MONTH_DAYS: i64 = 30;

/// \[NEW\] What each ware costs against the work in it, in the order of `trades::wares`: more where it lacks.
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Dear([f32; WARES_MOST]);

/// A table of wares has at most so many rows.
pub(crate) const WARES_MOST: usize = 32;

impl Default for Dear {
    fn default() -> Dear {
        Dear([1.0; WARES_MOST])
    }
}

impl Dear {
    /// The factors of all wares, in their order.
    pub fn of(rows: impl Iterator<Item = f64>) -> Dear {
        let mut out = Dear::default();
        for (to, x) in out.0.iter_mut().zip(rows) {
            *to = x as f32;
        }
        out
    }
    pub fn price_of(&self, ware: &str) -> f64 {
        let at = crate::person::trades::wares()
            .keys()
            .position(|k| k.as_str() == ware);
        at.and_then(|i| self.0.get(i))
            .map_or(1.0, |x| f64::from(*x))
    }
}

/// \[NEW\] What prices at a settlement are made of.
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SitePrices {
    /// What a month of work brings.
    pub ref_income: Money,
    /// Price of food against the work in it: 1 = everybody gets what he needs, more = it lacks.
    pub food: f64,
    /// The same for wares.
    #[serde(default)]
    pub dear: Dear,
}

impl SitePrices {
    /// The prices of a normal year.
    pub fn normal(ref_income: Money) -> SitePrices {
        SitePrices {
            ref_income,
            food: 1.0,
            dear: Dear::default(),
        }
    }
}

/// Good keys of the household economy. Food is no counter: it lies in the larder.
pub mod goods {
    pub const SOAP: &str = "soap";
    pub const WATER: &str = "water";
    pub const BANDAGE: &str = "bandage";
    pub const TOURNIQUET: &str = "tourniquet";
}

/// \[A\] A piece of soap and a jug of water as they are sold.
const SOAP_KG: f64 = 0.1;
const WATER_KG: f64 = 1.0;

/// A good id from a static key.
pub fn good(s: &str) -> GoodId {
    GoodId::new(s).expect("static good key")
}

/// \[NEW\] The rent of a month for this part of a dwelling: the work that wears off it in that time, whoever lives there.
pub fn home_rent(month: Money, part: f64) -> MindResult<Money> {
    if month.0 < 0 {
        return Err(bad("income", "negative"));
    }
    let worn = month.0 as f64 * market().house_share(MONTH_DAYS as f64) * part;
    Ok(round_down_10(Money(worn as i64)))
}

/// The price of a served plate (`plate_kcal`): the food, the fire and the hands of the cook.
pub fn meal_price(p: SitePrices) -> MindResult<Money> {
    let dish = &market().cookshop;
    let grams = grams_for(dish, plate_kcal()).ok_or_else(|| bad("cookshop", "feeds nobody"))?;
    food_price(dish, grams, p)
}

/// \[NEW\] Grams of fresh food of this spec that hold so many kcal. None when it is no food or feeds nobody.
pub fn grams_for(spec: &SpecKey, kcal: f64) -> Option<u32> {
    let per_kg = makeup::kcal_per_kg(spec.as_str());
    if !makeup::is_food(spec.as_str()) || per_kg <= 0.0 {
        return None;
    }
    let grams = (kcal / per_kg * 1000.0).ceil();
    (grams >= 1.0 && grams <= f64::from(u32::MAX)).then_some(grams as u32)
}

/// \[NEW\] The food the market sells most of.
pub fn main_ware() -> Option<&'static SpecKey> {
    market()
        .sells
        .iter()
        .max_by(|a, b| a.1.share.total_cmp(&b.1.share).then_with(|| b.0.cmp(a.0)))
        .map(|(spec, _)| spec)
}

/// \[NEW\] Price of so many grams of any food: the work in them, and the more the less food there is. Rounded up, at
/// least 1. Error for what nobody eats.
pub fn food_price(spec: &SpecKey, grams: u32, p: SitePrices) -> MindResult<Money> {
    let unknown = || MindError::UnknownKey {
        scale: "Ware",
        key: spec.to_string(),
    };
    if grams == 0 {
        return Err(MindError::NonPositive);
    }
    if p.ref_income.0 < 0 {
        return Err(bad("income", "negative"));
    }
    if !p.food.is_finite() || p.food <= 0.0 {
        return Err(bad("food", "not a price"));
    }
    let eaten = Some(spec).filter(|s| makeup::is_food(s.as_str()));
    let work = eaten.and_then(work_in_kg).ok_or_else(unknown)?;
    let seconds = work * f64::from(grams) / 1000.0;
    Ok(work_price(seconds * p.food, p.ref_income))
}

/// Unit price of a household good at the prices of a settlement: the work in it. A ware goes by the piece, soap and
/// water by the kg of the table of make-ups. Unknown goods have no household price; food has `food_price`.
pub fn unit_price(g: &GoodId, p: SitePrices) -> MindResult<Money> {
    let kg = match g.as_str() {
        goods::SOAP => SOAP_KG,
        goods::WATER => WATER_KG,
        other => return ware_price(other, 1, p),
    };
    let work = SpecKey::new(g.as_str()).ok().as_ref().and_then(work_in_kg);
    let work = work.ok_or_else(|| MindError::UnknownKey {
        scale: "Good",
        key: g.to_string(),
    })?;
    Ok(work_price(work * kg, p.ref_income))
}

/// Round down to a multiple of 10 (at least 10 when positive).
pub fn round_down_10(m: Money) -> Money {
    if m.0 <= 0 {
        Money::ZERO
    } else {
        Money((m.0 / 10 * 10).max(10))
    }
}

/// The cash a person holds (>= 0: the engine refuses an overdraft).
#[derive(Copy, Clone, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Wallet {
    pub cash: Money,
}

/// Counters of goods; zero entries are removed.
#[derive(Clone, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Stock(pub BTreeMap<GoodId, u32>);

impl Stock {
    pub fn count(&self, g: &GoodId) -> u32 {
        self.0.get(g).copied().unwrap_or(0)
    }
    /// Multiset of names, in key order (Python sorted by Russian names; key order here).
    pub fn names(&self) -> Vec<GoodId> {
        self.0
            .iter()
            .flat_map(|(g, n)| std::iter::repeat_n(g.clone(), *n as usize))
            .collect()
    }
    /// The missing part of a needed multiset, sorted.
    pub fn lacking(&self, needed: &[GoodId]) -> Vec<GoodId> {
        let mut want: BTreeMap<&GoodId, u32> = BTreeMap::new();
        for g in needed {
            *want.entry(g).or_default() += 1;
        }
        let mut out = Vec::new();
        for (g, n) in want {
            let have = self.count(g);
            for _ in have..n {
                out.push(g.clone());
            }
        }
        out
    }
    /// Add or remove units; error if the result would be negative.
    pub fn apply(&mut self, g: &GoodId, delta: i64) -> MindResult<u32> {
        let v = i64::from(self.count(g)) + delta;
        if v < 0 {
            return Err(MindError::StockNegative {
                good: g.to_string(),
            });
        }
        let v = u32::try_from(v).map_err(|_| bad("stock", "overflow"))?;
        if v == 0 {
            self.0.remove(g);
        } else {
            self.0.insert(g.clone(), v);
        }
        Ok(v)
    }
}

/// Owned or rented housing.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Housing {
    Owned,
    Rented,
}

/// A home.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Home {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<we_core::id::PlaceId>,
    pub housing: Housing,
    /// Per rent period (30 days); 0 if owned.
    pub rent: Money,
    /// Rent is owed when day >= paid_to.
    pub paid_to: LocalDay,
    /// Who receives the rent.
    pub landlord: Party,
}

/// rent_owed(home, day) = rent > 0 && day >= paid_to ? rent : 0.
pub fn rent_owed(home: &Home, day: LocalDay) -> Money {
    if home.rent.0 > 0 && day >= home.paid_to {
        home.rent
    } else {
        Money::ZERO
    }
}

/// pay_rent: the transfer plus paid_to += 30. Error when nothing is owed.
pub fn pay_rent(home: &mut Home, tenant: PersonId, day: LocalDay) -> MindResult<Effect> {
    let owed = rent_owed(home, day);
    if owed.0 <= 0 {
        return Err(bad("pay_rent", "nothing owed"));
    }
    home.paid_to = LocalDay(home.paid_to.0 + MONTH_DAYS);
    Ok(Effect::Money {
        from: Party::Person(tenant),
        to: home.landlord,
        amount: owed,
    })
}

/// Kind of a recurring income.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IncomeKind {
    Wage,
    Pension,
    Stipend,
    RentIncome,
    Other,
}

/// A recurring income with a payer (s07 7.5: no money from nothing; pensions are paid by a treasury) [NEW payer].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Due {
    pub kind: IncomeKind,
    pub day: LocalDay,
    pub amount: Money,
    pub payer: Party,
}

/// settle(dues, day): for each due, while day >= due.day pay and move it 30 days on (missed months are
/// all paid). Returns (kind, payer, amount) per payment.
pub fn settle_income(dues: &mut [Due], day: LocalDay) -> Vec<(IncomeKind, Party, Money)> {
    let mut out = Vec::new();
    for d in dues.iter_mut() {
        while d.amount.0 > 0 && day >= d.day {
            out.push((d.kind, d.payer, d.amount));
            d.day = LocalDay(d.day.0 + MONTH_DAYS);
        }
    }
    out
}

/// \[NEW\] Serde form of a table by party: a map whose keys are the canonical JSON of the party (`{"polity":3}`), as
/// those of `ActorId` and `SiteId` are; `world` stands bare. `Party` itself is no map key of `we_core::canon`.
mod by_party {
    use super::Party;
    use serde::de::{Error as _, MapAccess, Visitor};
    use serde::ser::Error as _;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};
    use std::collections::BTreeMap;
    use std::marker::PhantomData;
    use we_core::canon;

    fn text(p: &Party) -> Result<String, canon::CanonError> {
        match canon::to_value(p)? {
            serde_json::Value::String(s) => Ok(s),
            v => canon::to_canon_string(&v),
        }
    }

    struct Key(Party);

    impl<'de> Deserialize<'de> for Key {
        fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Key, D::Error> {
            canon::from_key_or_value(d).map(Key)
        }
    }

    struct Table<V>(PhantomData<V>);

    impl<'de, V: Deserialize<'de>> Visitor<'de> for Table<V> {
        type Value = BTreeMap<Party, V>;
        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("a map by party with distinct keys")
        }
        fn visit_map<A: MapAccess<'de>>(self, mut a: A) -> Result<Self::Value, A::Error> {
            let mut out = BTreeMap::new();
            while let Some((Key(p), v)) = a.next_entry()? {
                if out.insert(p, v).is_some() {
                    return Err(A::Error::custom(format!("party {p:?} stands twice")));
                }
            }
            Ok(out)
        }
    }

    pub fn serialize<S: Serializer, V: Serialize>(
        m: &BTreeMap<Party, V>,
        s: S,
    ) -> Result<S::Ok, S::Error> {
        let rows: Vec<(String, &V)> = m
            .iter()
            .map(|(p, v)| Ok((text(p).map_err(S::Error::custom)?, v)))
            .collect::<Result<_, S::Error>>()?;
        s.collect_map(rows)
    }

    pub fn deserialize<'de, D: Deserializer<'de>, V: Deserialize<'de>>(
        d: D,
    ) -> Result<BTreeMap<Party, V>, D::Error> {
        d.deserialize_map(Table(PhantomData))
    }
}

/// [NEW] s07 8.7: balances of every party that is not a person (groups, treasuries, places) plus the
/// running net of `Party::World` (mint and burn). Person balances live in their `Econ`.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct Accounts {
    #[serde(default, with = "by_party")]
    pub cash: BTreeMap<Party, Money>,
    #[serde(default, with = "by_party")]
    pub goods: BTreeMap<Party, Stock>,
    /// Balance of Party::World: negative when money entered the modelled economy (mint), positive when it
    /// left (consumption, burn).
    #[serde(default)]
    pub world_cash: i64,
    #[serde(default)]
    pub world_goods: BTreeMap<GoodId, i64>,
}

impl Accounts {
    /// What a party that is not a person holds; of `Party::World` its running net (`world_cash`).
    pub fn balance(&self, p: Party) -> Money {
        match p {
            Party::World => Money(self.world_cash),
            other => self.cash.get(&other).copied().unwrap_or_default(),
        }
    }
    /// \[NEW\] Books cash and goods that enter the modelled economy from `Party::World`.
    pub fn issue(&mut self, cash: Money, goods: &Stock) {
        self.world_cash -= cash.0;
        for (g, n) in &goods.0 {
            *self.world_goods.entry(g.clone()).or_default() -= i64::from(*n);
        }
    }
    /// Treasuries (polities) may run a debt; other non-person parties may not.
    pub fn may_go_negative(p: Party) -> bool {
        matches!(p, Party::Polity(_) | Party::World)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::person::fixtures::spec;

    fn two_soaps() -> Stock {
        let mut s = Stock::default();
        s.apply(&good(goods::SOAP), 2).unwrap();
        s
    }

    #[test]
    fn prices() {
        let normal = |m: i64| SitePrices::normal(Money(m));
        assert_eq!(meal_price(normal(10)).unwrap(), Money(1));
        assert!(meal_price(normal(-1)).is_err());
        // The whole pay of a month buys the work of a month.
        let month = market().month_pay();
        let kg = market().month_work_s / work_in_kg(&spec("groceries")).unwrap();
        let price = food_price(&spec("groceries"), (kg * 1000.0) as u32, normal(month.0)).unwrap();
        assert!((price.0 - month.0).abs() <= 1, "{price:?} of {month:?}");
        // A plate at home is cheaper than the same plate served.
        let plate = grams_for(&spec("groceries"), plate_kcal()).unwrap();
        let home = food_price(&spec("groceries"), plate, normal(month.0)).unwrap();
        assert!(home < meal_price(normal(month.0)).unwrap());
        // Whatever is eaten has a price.
        for ware in [
            "peas", "turnip", "nuts", "berries", "meat", "milk", "portion",
        ] {
            assert!(
                food_price(&spec(ware), 1000, normal(month.0)).unwrap().0 > 1,
                "{ware}"
            );
        }
        assert!(food_price(&spec("groceries"), 0, normal(9000)).is_err());
        assert!(food_price(&spec("firewood"), 100, normal(9000)).is_err());
        assert!(unit_price(&good("groceries"), normal(9000)).is_err());
        assert!(unit_price(&good("gold"), normal(9000)).is_err());
        assert_eq!(round_down_10(Money(2979)), Money(2970));
        assert_eq!(round_down_10(Money(3)), Money(10));
    }

    #[test]
    fn food_that_lacks_is_dear_and_soap_is_not() {
        let at = |food: f64| SitePrices {
            food,
            ..SitePrices::normal(Money(90_000))
        };
        let price = |food: f64| food_price(&spec("groceries"), 10_000, at(food)).unwrap().0;
        for food in [0.7, 1.9, 3.0, 40.0] {
            let want = price(1.0) as f64 * food;
            assert!((price(food) as f64 - want).abs() <= food + 1.0, "{food}");
            let soap = |p: SitePrices| unit_price(&good(goods::SOAP), p).unwrap();
            assert_eq!(soap(at(food)), soap(at(1.0)));
        }
        for food in [0.0, -1.0, f64::NAN, f64::INFINITY] {
            assert!(food_price(&spec("groceries"), 100, at(food)).is_err());
        }
    }

    #[test]
    fn a_rent_is_the_work_that_wears_off_a_house() {
        let month = market().month_pay();
        let whole = home_rent(month, 1.0).unwrap();
        assert!(
            whole.0 > 0 && whole.0 * 10 < month.0,
            "{whole:?} of {month:?}"
        );
        assert!(home_rent(month, 0.25).unwrap().0 * 3 < whole.0);
        assert_eq!(home_rent(Money::ZERO, 1.0).unwrap(), Money::ZERO);
        assert!(home_rent(Money(-1), 1.0).is_err());
    }

    #[test]
    fn what_enters_the_economy_is_booked_against_the_world() {
        let mut a = Accounts::default();
        a.issue(Money(500), &two_soaps());
        a.issue(Money(100), &Stock::default());
        assert_eq!(a.world_cash, -600);
        assert_eq!(a.world_goods[&good(goods::SOAP)], -2);
        assert!(a.cash.is_empty() && a.goods.is_empty());
    }

    /// One party of every kind. A new kind of party stops the build here: add it to the list.
    fn parties() -> Vec<Party> {
        use we_core::id::{GroupId, PlaceId, PolityId};
        let all = vec![
            Party::Person(PersonId(1)),
            Party::Person(PersonId(u64::MAX)),
            Party::Group(GroupId(2)),
            Party::Polity(PolityId(3)),
            Party::Place(PlaceId(4)),
            Party::World,
        ];
        for p in &all {
            match p {
                Party::Person(_)
                | Party::Group(_)
                | Party::Polity(_)
                | Party::Place(_)
                | Party::World => {}
            }
        }
        all
    }

    #[test]
    fn the_accounts_of_every_party_are_saved_and_read_back() {
        use we_core::canon;
        let mut a = Accounts::default();
        for (i, p) in parties().into_iter().enumerate() {
            a.cash.insert(p, Money(7 - 5 * i as i64));
            let mut s = two_soaps();
            s.apply(&good("grain"), i as i64).unwrap();
            a.goods.insert(p, s);
        }
        a.issue(Money(500), &two_soaps());
        let bytes = canon::to_canon_bytes(&a).unwrap();
        let back: Accounts = canon::from_json_bytes(&bytes).unwrap();
        assert_eq!(back, a);
        assert_eq!(canon::to_canon_bytes(&back).unwrap(), bytes);
        // Plain JSON and a JSON value read the same tables.
        let json = serde_json::to_string(&a).unwrap();
        assert_eq!(serde_json::from_str::<Accounts>(&json).unwrap(), a);
        let value = serde_json::to_value(&a).unwrap();
        assert_eq!(serde_json::from_value::<Accounts>(value).unwrap(), a);
    }

    #[test]
    fn empty_accounts_are_written_as_before_and_a_key_has_one_text() {
        use we_core::canon;
        let text = canon::to_canon_string(&Accounts::default()).unwrap();
        assert_eq!(
            text,
            r#"{"cash":{},"goods":{},"world_cash":0,"world_goods":{}}"#
        );
        let mut a = Accounts::default();
        a.cash
            .insert(Party::Polity(we_core::id::PolityId(3)), Money(9));
        a.cash.insert(Party::World, Money(1));
        assert_eq!(
            canon::to_canon_string(&a).unwrap(),
            r#"{"cash":{"world":1,"{\"polity\":3}":9},"goods":{},"world_cash":0,"world_goods":{}}"#
        );
        for bad in [
            r#"{"cash":{"world":1,"world":2}}"#,
            r#"{"cash":{"{\"polity\":3}":1,"{\"polity\": 3}":2}}"#,
            r#"{"cash":{"nobody":1}}"#,
        ] {
            assert!(serde_json::from_str::<Accounts>(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn rent_and_settle() {
        let mut h = Home {
            place: None,
            housing: Housing::Rented,
            rent: Money(300),
            paid_to: LocalDay(10),
            landlord: Party::World,
        };
        assert_eq!(rent_owed(&h, LocalDay(9)), Money(0));
        assert_eq!(rent_owed(&h, LocalDay(10)), Money(300));
        assert!(pay_rent(&mut h, PersonId(1), LocalDay(10)).is_ok());
        assert_eq!(h.paid_to, LocalDay(40));
        assert!(pay_rent(&mut h, PersonId(1), LocalDay(10)).is_err());
        h.rent = Money(0);
        assert_eq!(rent_owed(&h, LocalDay(100)), Money(0));
        let mut d = vec![Due {
            kind: IncomeKind::Pension,
            day: LocalDay(5),
            amount: Money(100),
            payer: Party::World,
        }];
        assert!(settle_income(&mut d, LocalDay(4)).is_empty());
        assert_eq!(settle_income(&mut d, LocalDay(5)).len(), 1);
        assert_eq!(d[0].day, LocalDay(35));
        assert_eq!(settle_income(&mut d, LocalDay(70)).len(), 2);
        let mut d = vec![Due {
            kind: IncomeKind::Pension,
            day: LocalDay(5),
            amount: Money(100),
            payer: Party::World,
        }];
        assert_eq!(settle_income(&mut d, LocalDay(70)).len(), 3);
        assert_eq!(d[0].day, LocalDay(95));
    }

    #[test]
    fn stock_ops() {
        let mut s = Stock::default();
        s.apply(&good("egg"), 2).unwrap();
        s.apply(&good("water"), 1).unwrap();
        assert_eq!(s.names(), vec![good("egg"), good("egg"), good("water")]);
        let mut one = Stock::default();
        one.apply(&good("egg"), 1).unwrap();
        assert_eq!(
            one.lacking(&[good("egg"), good("egg"), good("water")]),
            vec![good("egg"), good("water")]
        );
        assert!(one.apply(&good("egg"), -2).is_err());
        one.apply(&good("egg"), -1).unwrap();
        assert!(one.0.is_empty());
    }
}
