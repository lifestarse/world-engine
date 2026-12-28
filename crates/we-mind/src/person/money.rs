//! Wallet, prices, stock counters, rent and dues, and the double-entry books (s07 3.5, 8.7; Py person/money.py,
//! things.py).
//!
//! All money is integer `Money` in minor units. Spending shares after the BLS Consumer Expenditure Survey
//! [UNVERIFIED]: food about 13 % of income, housing about 33 %. Prices are shares of the settlement
//! reference income (median wage) [NEW, fixes s07 7.6], not of one character's income.

use crate::error::{bad, MindError, MindResult};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use we_contracts::effect::{Effect, Party};
use we_contracts::keys::GoodId;
use we_core::id::PersonId;
use we_core::time::LocalDay;
use we_core::units::Money;

/// FOOD_PERMILLE = 130.
pub const FOOD_PERMILLE: i64 = 130;
/// MEALS_PER_MONTH = 90.
pub const MEALS_PER_MONTH: i64 = 90;
/// OUTSIDE_TIMES = 3: eating out costs three home meals.
pub const OUTSIDE_TIMES: i64 = 3;
/// Rent share of income, permille (housing about 33 %).
pub const RENT_PERMILLE: i64 = 330;
/// MONTH_DAYS = 30 local days (accounting month).
pub const MONTH_DAYS: i64 = 30;

/// Good keys of the household economy (Py things.GOODS + PORTION).
pub mod goods {
    pub const GROCERIES: &str = "groceries";
    pub const PORTION: &str = "portion";
    pub const SOAP: &str = "soap";
    pub const WATER: &str = "water";
    pub const BANDAGE: &str = "bandage";
    pub const TOURNIQUET: &str = "tourniquet";
}

/// A good id from a static key.
pub fn good(s: &str) -> GoodId {
    GoodId::new(s).expect("static good key")
}

/// share(income, permille) = permille == 0 ? 0 : max(1, income * permille // 1000). Negative income is an error.
pub fn share(income: Money, permille: i64) -> MindResult<Money> {
    if income.0 < 0 || permille < 0 {
        return Err(bad("income", "negative"));
    }
    if permille == 0 {
        return Ok(Money::ZERO);
    }
    Ok(Money((income.0 * permille / 1000).max(1)))
}

/// meal_price(income) = max(1, income * 130 // (1000 * 90)).
pub fn meal_price(income: Money) -> MindResult<Money> {
    if income.0 < 0 {
        return Err(bad("income", "negative"));
    }
    Ok(Money((income.0 * FOOD_PERMILLE / (1000 * MEALS_PER_MONTH)).max(1)))
}

/// Unit price of a household good at a reference income: groceries = 3 meals, soap 2 permille, water 1
/// permille, a portion = one meal. Unknown goods have no household price.
pub fn unit_price(g: &GoodId, income: Money) -> MindResult<Money> {
    match g.as_str() {
        goods::GROCERIES => Ok(Money(meal_price(income)?.0 * 3)),
        goods::PORTION => meal_price(income),
        goods::SOAP => share(income, 2),
        goods::WATER => share(income, 1),
        _ => Err(MindError::UnknownKey { scale: "Good", key: g.to_string() }),
    }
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
    /// Start stock {groceries 2, portion 2} (bandages are stocked by healers in `start_econ_in`, not
    /// in every person's pack, so ordinary packs and scene menus are unchanged).
    pub fn start() -> Stock {
        let mut s = Stock::default();
        s.0.insert(good(goods::GROCERIES), 2);
        s.0.insert(good(goods::PORTION), 2);
        s
    }
    pub fn count(&self, g: &GoodId) -> u32 {
        self.0.get(g).copied().unwrap_or(0)
    }
    /// Multiset of names, in key order (Python sorted by Russian names; key order here).
    pub fn names(&self) -> Vec<GoodId> {
        self.0.iter().flat_map(|(g, n)| std::iter::repeat_n(g.clone(), *n as usize)).collect()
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
            return Err(MindError::StockNegative { good: g.to_string() });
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
    Ok(Effect::Money { from: Party::Person(tenant), to: home.landlord, amount: owed })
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

/// [NEW] s07 8.7: balances of every party that is not a person (groups, treasuries, places) plus the
/// running net of `Party::World` (mint and burn). Person balances live in their `Econ`.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct Accounts {
    #[serde(default)]
    pub cash: BTreeMap<Party, Money>,
    #[serde(default)]
    pub goods: BTreeMap<Party, Stock>,
    /// Balance of Party::World: negative when money entered the modelled economy (mint), positive when it
    /// left (consumption, burn).
    #[serde(default)]
    pub world_cash: i64,
    #[serde(default)]
    pub world_goods: BTreeMap<GoodId, i64>,
}

impl Accounts {
    pub fn balance(&self, p: Party) -> Money {
        self.cash.get(&p).copied().unwrap_or_default()
    }
    /// Treasuries (polities) may run a debt; other non-person parties may not.
    pub fn may_go_negative(p: Party) -> bool {
        matches!(p, Party::Polity(_) | Party::World)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prices() {
        assert_eq!(meal_price(Money(9000)).unwrap(), Money(13));
        assert_eq!(meal_price(Money(10)).unwrap(), Money(1));
        assert_eq!(share(Money(1000), 330).unwrap(), Money(330));
        assert_eq!(share(Money(1000), 0).unwrap(), Money(0));
        assert!(share(Money(-1), 10).is_err());
        assert_eq!(unit_price(&good(goods::GROCERIES), Money(9000)).unwrap(), Money(39));
        assert!(unit_price(&good("gold"), Money(9000)).is_err());
        assert_eq!(round_down_10(Money(2979)), Money(2970));
        assert_eq!(round_down_10(Money(3)), Money(10));
    }

    #[test]
    fn rent_and_settle() {
        let mut h = Home { place: None, housing: Housing::Rented, rent: Money(300), paid_to: LocalDay(10), landlord: Party::World };
        assert_eq!(rent_owed(&h, LocalDay(9)), Money(0));
        assert_eq!(rent_owed(&h, LocalDay(10)), Money(300));
        assert!(pay_rent(&mut h, PersonId(1), LocalDay(10)).is_ok());
        assert_eq!(h.paid_to, LocalDay(40));
        assert!(pay_rent(&mut h, PersonId(1), LocalDay(10)).is_err());
        h.rent = Money(0);
        assert_eq!(rent_owed(&h, LocalDay(100)), Money(0));
        let mut d = vec![Due { kind: IncomeKind::Pension, day: LocalDay(5), amount: Money(100), payer: Party::World }];
        assert!(settle_income(&mut d, LocalDay(4)).is_empty());
        assert_eq!(settle_income(&mut d, LocalDay(5)).len(), 1);
        assert_eq!(d[0].day, LocalDay(35));
        assert_eq!(settle_income(&mut d, LocalDay(70)).len(), 2);
        let mut d = vec![Due { kind: IncomeKind::Pension, day: LocalDay(5), amount: Money(100), payer: Party::World }];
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
        assert_eq!(one.lacking(&[good("egg"), good("egg"), good("water")]), vec![good("egg"), good("water")]);
        assert!(one.apply(&good("egg"), -2).is_err());
        one.apply(&good("egg"), -1).unwrap();
        assert!(one.0.is_empty());
        let st = Stock::start();
        assert_eq!(st.count(&good(goods::GROCERIES)), 2);
        assert_eq!(st.count(&good(goods::PORTION)), 2);
    }
}
