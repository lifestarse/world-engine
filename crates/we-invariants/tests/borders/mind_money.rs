//! we-mind and the accounts: what one pays another has, and a purchase takes the price.
use std::collections::BTreeMap;
use we_contracts::effect::{net_flows, net_goods, Effect, Party};
use we_core::id::PersonId;
use we_core::time::LocalDay;
use we_core::units::Money;
use we_invariants::{none, Dice, Flow, Ledger};
use we_mind::agency::background::provision;
use we_mind::effects::econ_day;
use we_mind::person::money::{
    good, goods, Accounts, Due, IncomeKind, Stock, PORTIONS_PER_GROCERIES,
};
use we_mind::person::{apply_batch, Econ};

type Table = BTreeMap<PersonId, Econ>;

const ME: PersonId = PersonId(1);

fn econ(cash: i64, groceries: u32) -> Econ {
    let mut e: Econ =
        serde_json::from_value(serde_json::json!({"wallet": {"cash": cash}})).unwrap();
    e.stock = Stock(BTreeMap::from([
        (good(goods::GROCERIES), groceries),
        (good(goods::SOAP), 2),
    ]));
    e
}

fn ledger(t: &Table, acc: &Accounts) -> Ledger {
    let mut l = Ledger::new();
    for (p, e) in t {
        l.add(
            "cash",
            format!("{:?}", Party::Person(*p)),
            e.wallet.cash.0.into(),
        );
        for (g, n) in &e.stock.0 {
            l.add(g.as_str(), format!("{:?}", Party::Person(*p)), (*n).into());
        }
    }
    for (p, m) in &acc.cash {
        l.add("cash", format!("{p:?}"), m.0.into());
    }
    for (p, s) in &acc.goods {
        for (g, n) in &s.0 {
            l.add(g.as_str(), format!("{p:?}"), (*n).into());
        }
    }
    l.add("cash", "World", acc.world_cash.into());
    for (g, n) in &acc.world_goods {
        l.add(g.as_str(), "World", (*n).into());
    }
    l
}

fn flows(fx: &[Effect]) -> Vec<Flow> {
    fx.iter()
        .filter_map(|e| {
            let (what, from, to, amount) = match e {
                Effect::Money { from, to, amount } => {
                    ("cash".to_string(), from, to, i128::from(amount.0))
                }
                Effect::Thing {
                    from,
                    to,
                    good,
                    count,
                } => (good.as_str().to_string(), from, to, i128::from(*count)),
                _ => return None,
            };
            Some(Flow {
                what,
                from: format!("{from:?}"),
                to: format!("{to:?}"),
                amount,
            })
        })
        .collect()
}

/// Random payments and gifts, many of them more than the payer has.
#[test]
fn every_batch_moves_what_it_says_or_nothing() {
    let mut d = Dice(21);
    let mut t: Table = (1..=5).map(|i| (PersonId(i), econ(300, 4))).collect();
    let mut acc = Accounts::default();
    let party = |d: &mut Dice| match d.below(6) {
        0 => Party::World,
        n => Party::Person(PersonId(n)),
    };
    let (mut done, mut refused) = (0, 0);
    for round in 0..600 {
        let fx: Vec<Effect> = (0..1 + d.below(4))
            .map(|_| {
                let (from, to) = (party(&mut d), party(&mut d));
                if d.below(2) == 0 {
                    Effect::Money {
                        from,
                        to,
                        amount: Money(1 + d.below(250) as i64),
                    }
                } else {
                    let g = good([goods::GROCERIES, goods::SOAP][d.below(2) as usize]);
                    Effect::Thing {
                        from,
                        to,
                        good: g,
                        count: 1 + d.below(3) as i32,
                    }
                }
            })
            .collect();
        let before = ledger(&t, &acc);
        let booked = if apply_batch(&fx, &mut t, &mut acc).is_ok() {
            done += 1;
            flows(&fx)
        } else {
            refused += 1;
            Vec::new()
        };
        let after = ledger(&t, &acc);
        none(
            &format!("round {round}: {fx:?}"),
            &before.unbooked(&after, &booked),
        );
        none(&format!("round {round}"), &before.unbalanced(&after, 0));
        none(
            &format!("round {round}"),
            &after.overdrawn(|h| h == "World"),
        );
    }
    assert!(done > 50 && refused > 50, "{done} done, {refused} refused");
}

/// Meals come out of the pantry or out of the purse: bought food is paid, cooked food is used up.
#[test]
fn food_is_bought_for_its_price() {
    let price = Money(7);
    for cash in [0, 6, 7, 50, 10_000] {
        for groceries in [0, 1, 5] {
            for meals in [1, 3, 21] {
                let e = econ(cash, groceries);
                let table = provision(&e, ME, price, Party::World, meals);
                let at = format!("{cash} coins, {groceries} groceries, {meals} meals");
                assert_eq!(table.eaten + table.missed, meals, "{at}");
                let mut t = Table::from([(ME, e)]);
                let mut acc = Accounts::default();
                let before = ledger(&t, &acc);
                apply_batch(&table.effects, &mut t, &mut acc)
                    .unwrap_or_else(|x| panic!("{at}: {x:?}"));
                let after = ledger(&t, &acc);
                none(&at, &before.unbalanced(&after, 0));
                none(&at, &after.overdrawn(|h| h == "World"));
                let paid = net_flows(&table.effects)
                    .get(&Party::World)
                    .map_or(0, |m| m.0);
                let gross = |to_me: bool, g: &str| -> i64 {
                    table
                        .effects
                        .iter()
                        .filter_map(|x| match x {
                            Effect::Thing {
                                to, good, count, ..
                            } if good.as_str() == g && (*to == Party::Person(ME)) == to_me => {
                                Some(i64::from(*count))
                            }
                            _ => None,
                        })
                        .sum()
                };
                let (bought, cooked) = (
                    gross(true, goods::GROCERIES),
                    gross(false, goods::GROCERIES),
                );
                assert_eq!(paid, bought * price.0, "{at}: {:?}", table.effects);
                let net = net_goods(&table.effects);
                let portions = net
                    .get(&(Party::Person(ME), good(goods::PORTION)))
                    .copied()
                    .unwrap_or(0);
                assert_eq!(
                    portions,
                    cooked * i64::from(PORTIONS_PER_GROCERIES) - i64::from(table.eaten),
                    "{at}"
                );
            }
        }
    }
}

/// A pension has a payer, every month of it once.
#[test]
fn income_comes_from_its_payer() {
    let mut e = econ(0, 0);
    e.dues = vec![Due {
        kind: IncomeKind::Pension,
        day: LocalDay(10),
        amount: Money(90),
        payer: Party::Person(PersonId(2)),
    }];
    let mut t = Table::from([(ME, e.clone()), (PersonId(2), econ(10_000, 0))]);
    let mut acc = Accounts::default();
    let before = ledger(&t, &acc);
    let mut all = Vec::new();
    for day in 0..100 {
        let (fx, _) = econ_day(&mut e, ME, LocalDay(day));
        apply_batch(&fx, &mut t, &mut acc).unwrap();
        all.extend(fx);
    }
    let after = ledger(&t, &acc);
    none("pension", &before.unbooked(&after, &flows(&all)));
    // Days 10, 40, 70 and 100, which is not reached.
    assert_eq!(t[&ME].wallet.cash, Money(270));
    assert_eq!(t[&PersonId(2)].wallet.cash, Money(10_000 - 270));
}
