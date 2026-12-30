//! The household economy and the social life of a person (s07 2.3, 2.5, 3.5-3.7, 3.9, 3.11-3.15).

pub mod exchange;
#[cfg(test)]
pub(crate) mod fixtures;
pub mod household;
pub mod languages;
pub mod literacy;
pub mod money;
pub mod obligations;
pub mod ties;
pub mod trades;
pub mod verbs;
pub mod work;

use crate::error::{MindError, MindResult};
use money::{Accounts, Due, Home, Stock, Wallet};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use we_contracts::effect::{net_flows, net_goods, Effect, FoodAt, Party};
use we_contracts::keys::GoodId;
use we_contracts::larder::Larder;
use we_core::id::PersonId;
use we_core::units::Money;
use work::Job;

/// The economy of one person (s07 8.1).
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct Econ {
    pub wallet: Wallet,
    #[serde(default)]
    pub stock: Stock,
    /// \[NEW\] The food of the household, as matter. Only the world moves it (`we_sim::larder`).
    #[serde(default)]
    pub larder: Larder,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub home: Option<Home>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job: Option<Job>,
    /// Non-wage recurring incomes (pension, stipend), each with a payer.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dues: Vec<Due>,
    /// Monthly income (wage or dues), the scale of the person's own spending.
    #[serde(default)]
    pub income: Money,
}

/// Read and write access to person economies (implemented by the world's person table).
pub trait EconTable {
    fn econ(&self, p: PersonId) -> Option<&Econ>;
    fn econ_mut(&mut self, p: PersonId) -> Option<&mut Econ>;
    /// Every person with an economy, in id order.
    fn ids(&self) -> Vec<PersonId>;
}

impl EconTable for BTreeMap<PersonId, Econ> {
    fn econ(&self, p: PersonId) -> Option<&Econ> {
        self.get(&p)
    }
    fn econ_mut(&mut self, p: PersonId) -> Option<&mut Econ> {
        self.get_mut(&p)
    }
    fn ids(&self) -> Vec<PersonId> {
        self.keys().copied().collect()
    }
}

/// Jobs of every person (for the hierarchy rules).
pub fn jobs_of(t: &impl EconTable) -> BTreeMap<PersonId, Job> {
    t.ids()
        .into_iter()
        .filter_map(|p| t.econ(p).and_then(|e| e.job.clone()).map(|j| (p, j)))
        .collect()
}

fn cash_of(t: &impl EconTable, acc: &Accounts, p: Party) -> MindResult<i64> {
    match p {
        Party::Person(id) => t
            .econ(id)
            .map(|e| e.wallet.cash.0)
            .ok_or_else(|| MindError::UnknownParty(id.to_string())),
        Party::World => Ok(0),
        other => Ok(acc.balance(other).0),
    }
}

fn goods_of(t: &impl EconTable, acc: &Accounts, p: Party, g: &GoodId) -> MindResult<i64> {
    match p {
        Party::Person(id) => t
            .econ(id)
            .map(|e| i64::from(e.stock.count(g)))
            .ok_or_else(|| MindError::UnknownParty(id.to_string())),
        Party::World => Ok(0),
        other => Ok(acc.goods.get(&other).map_or(0, |s| i64::from(s.count(g)))),
    }
}

fn food_party(t: &impl EconTable, at: FoodAt) -> MindResult<()> {
    match at {
        FoodAt::Of(Party::Person(id)) if t.econ(id).is_none() => {
            Err(MindError::UnknownParty(id.to_string()))
        }
        FoodAt::Of(Party::World) => Err(MindError::UnknownParty("world".to_string())),
        _ => Ok(()),
    }
}

/// Check a batch of money and goods effects as one transaction (net per party; persons, groups and places
/// may not end negative; treasuries may; World is the unbounded mint and sink). Of food only the shape is checked
/// here: whether it is there, and its way from place to place, are the world's matter. Other effects are ignored.
pub fn check_batch(effects: &[Effect], t: &impl EconTable, acc: &Accounts) -> MindResult<()> {
    for fx in effects {
        match fx {
            Effect::Money { from, to, amount } => {
                if from == to {
                    return Err(MindError::SelfTransfer);
                }
                if amount.0 <= 0 {
                    return Err(MindError::NonPositive);
                }
            }
            Effect::Thing {
                from, to, count, ..
            } => {
                if from == to {
                    return Err(MindError::SelfTransfer);
                }
                if *count <= 0 {
                    return Err(MindError::NonPositive);
                }
            }
            Effect::Food {
                from, to, grams, ..
            } => {
                if from == to {
                    return Err(MindError::SelfTransfer);
                }
                if *grams == 0 {
                    return Err(MindError::NonPositive);
                }
                food_party(t, *from)?;
                food_party(t, *to)?;
            }
            Effect::Cook { by, grams, .. } => {
                if *grams == 0 {
                    return Err(MindError::NonPositive);
                }
                food_party(t, FoodAt::Of(*by))?;
            }
            _ => {}
        }
    }
    for (p, delta) in net_flows(effects) {
        let have = cash_of(t, acc, p)?;
        if !Accounts::may_go_negative(p) && have + delta.0 < 0 {
            return Err(MindError::Overdraft {
                have,
                need: -delta.0,
            });
        }
    }
    for ((p, g), delta) in net_goods(effects) {
        let have = goods_of(t, acc, p, &g)?;
        if p != Party::World && have + delta < 0 {
            return Err(MindError::StockNegative {
                good: g.to_string(),
            });
        }
    }
    Ok(())
}

/// Apply a batch of money and goods effects atomically (checked first; nothing changes on error). Food is checked but
/// not moved.
pub fn apply_batch(
    effects: &[Effect],
    t: &mut impl EconTable,
    acc: &mut Accounts,
) -> MindResult<()> {
    check_batch(effects, t, acc)?;
    for (p, delta) in net_flows(effects) {
        match p {
            Party::Person(id) => {
                if let Some(e) = t.econ_mut(id) {
                    e.wallet.cash = Money(e.wallet.cash.0 + delta.0);
                }
            }
            Party::World => acc.world_cash += delta.0,
            other => {
                let v = acc.cash.entry(other).or_default();
                *v = Money(v.0 + delta.0);
                if v.0 == 0 {
                    acc.cash.remove(&other);
                }
            }
        }
    }
    for ((p, g), delta) in net_goods(effects) {
        match p {
            Party::Person(id) => {
                if let Some(e) = t.econ_mut(id) {
                    e.stock.apply(&g, delta)?;
                }
            }
            Party::World => *acc.world_goods.entry(g).or_default() += delta,
            other => {
                let s = acc.goods.entry(other).or_default();
                s.apply(&g, delta)?;
                if s.0.is_empty() {
                    acc.goods.remove(&other);
                }
            }
        }
    }
    Ok(())
}

/// Total cash: persons + other parties - what World holds (constant under any applied batch, s07 8.7).
pub fn total_cash(t: &impl EconTable, acc: &Accounts) -> i128 {
    let persons: i128 = t
        .ids()
        .into_iter()
        .filter_map(|p| t.econ(p))
        .map(|e| i128::from(e.wallet.cash.0))
        .sum();
    let others: i128 = acc.cash.values().map(|m| i128::from(m.0)).sum();
    persons + others + i128::from(acc.world_cash)
}

/// Total units of one good including the World tally (constant under any applied batch).
pub fn total_goods(t: &impl EconTable, acc: &Accounts, g: &GoodId) -> i128 {
    let persons: i128 = t
        .ids()
        .into_iter()
        .filter_map(|p| t.econ(p))
        .map(|e| i128::from(e.stock.count(g)))
        .sum();
    let others: i128 = acc.goods.values().map(|s| i128::from(s.count(g))).sum();
    persons + others + i128::from(acc.world_goods.get(g).copied().unwrap_or(0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use money::good;

    #[test]
    fn double_entry_books() {
        let mut t: BTreeMap<PersonId, Econ> = BTreeMap::new();
        t.insert(
            PersonId(1),
            Econ {
                wallet: Wallet { cash: Money(100) },
                ..Econ::default()
            },
        );
        t.insert(PersonId(2), Econ::default());
        let mut acc = Accounts::default();
        let a = Party::Person(PersonId(1));
        let b = Party::Person(PersonId(2));
        let total0 = total_cash(&t, &acc);
        apply_batch(
            &[Effect::Money {
                from: a,
                to: b,
                amount: Money(40),
            }],
            &mut t,
            &mut acc,
        )
        .unwrap();
        assert_eq!(t[&PersonId(2)].wallet.cash, Money(40));
        assert_eq!(total_cash(&t, &acc), total0);
        let before = t.clone();
        assert!(apply_batch(
            &[Effect::Money {
                from: b,
                to: a,
                amount: Money(41)
            }],
            &mut t,
            &mut acc
        )
        .is_err());
        assert_eq!(t, before);
        apply_batch(
            &[Effect::Money {
                from: Party::World,
                to: b,
                amount: Money(10),
            }],
            &mut t,
            &mut acc,
        )
        .unwrap();
        assert_eq!(total_cash(&t, &acc), total0);
        let treasury = Party::Polity(we_core::id::PolityId(1));
        apply_batch(
            &[Effect::Money {
                from: treasury,
                to: a,
                amount: Money(5),
            }],
            &mut t,
            &mut acc,
        )
        .unwrap();
        assert_eq!(acc.balance(treasury), Money(-5));
        assert_eq!(total_cash(&t, &acc), total0);
        let bread = good("bread");
        apply_batch(
            &[
                Effect::Thing {
                    from: Party::World,
                    to: a,
                    good: bread.clone(),
                    count: 3,
                },
                Effect::Thing {
                    from: a,
                    to: b,
                    good: bread.clone(),
                    count: 2,
                },
            ],
            &mut t,
            &mut acc,
        )
        .unwrap();
        assert_eq!(t[&PersonId(2)].stock.count(&bread), 2);
        assert_eq!(total_goods(&t, &acc, &bread), 0);
        assert!(apply_batch(
            &[Effect::Thing {
                from: a,
                to: b,
                good: bread,
                count: 5
            }],
            &mut t,
            &mut acc
        )
        .is_err());
        assert!(apply_batch(
            &[Effect::Money {
                from: a,
                to: a,
                amount: Money(1)
            }],
            &mut t,
            &mut acc
        )
        .is_err());
        assert!(apply_batch(
            &[Effect::Money {
                from: Party::Person(PersonId(9)),
                to: a,
                amount: Money(1)
            }],
            &mut t,
            &mut acc
        )
        .is_err());
    }
}
