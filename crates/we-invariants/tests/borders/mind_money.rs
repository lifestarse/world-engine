//! we-mind and the accounts: what one pays another has, and a purchase takes the price.
use std::collections::BTreeMap;
use we_checks::dice::{DiceScope, DiceSource};
use we_contracts::effect::{net_flows, net_goods, Effect, Party};
use we_core::id::{PersonId, PlaceId, WorldSeed};
use we_core::time::LocalDay;
use we_core::units::Money;
use we_invariants::{none, Dice, Flow, Ledger};
use we_mind::agency::background::{background_day, provision, BackgroundCtx};
use we_mind::config::MindConfig;
use we_mind::effects::econ_day;
use we_mind::mind::mood::temper;
use we_mind::mind::skills::SkillSheet;
use we_mind::mind::MindState;
use we_mind::person::money::{
    good, goods, Accounts, Due, IncomeKind, Stock, PORTIONS_PER_GROCERIES,
};
use we_mind::person::work::{start_econ, StartEcon, WeekCalendar};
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

/// A day in the background and a day of a long skip pay the same: each month one wage.
#[test]
fn a_wage_is_paid_once() {
    let seed = WorldSeed(11);
    let cfg = MindConfig::default();
    let start = start_econ(
        &StartEcon {
            seed,
            pid: ME,
            day: LocalDay(0),
            day_minutes: 1440,
            median: Money(9000),
            occupation: Some("smith"),
            workplace: Some(PlaceId(60)),
            hirer: Party::World,
            landlord: Party::World,
            home: None,
            money: true,
            given: None,
        },
        &cfg.work,
    )
    .unwrap();
    let wage = start.job.as_ref().unwrap().wage;
    let (cal, dice) = (
        WeekCalendar::of_seed(seed),
        DiceSource::new(seed, DiceScope::Daily),
    );
    let (mut lived, mut skipped) = (start.clone(), start);
    let mut mind = MindState::fresh(seed, ME, 0);
    let paid = |fx: &[Effect]| -> i64 {
        fx.iter()
            .map(|e| match e {
                Effect::Money { to, amount, .. } if *to == Party::Person(ME) => amount.0,
                _ => 0,
            })
            .sum()
    };
    let (mut a, mut b) = (0, 0);
    for day in 0..90 {
        let ctx = BackgroundCtx {
            seed,
            pid: ME,
            day: LocalDay(day),
            pay_day: LocalDay(day + 1),
            end_minute: (day + 1) * 1440,
            cal: &cal,
            temper: temper(seed, ME),
            sheet: SkillSheet::base(),
            dice: &dice,
            works: true,
            pays_rent: true,
            eaten: 3,
            missed: 0,
            cfg: &cfg,
        };
        a += paid(&background_day(&mut lived, &mut mind, &ctx).effects);
        b += paid(&econ_day(&mut skipped, ME, LocalDay(day + 1)).0);
    }
    assert_eq!((a, b), (3 * wage.0, 3 * wage.0), "three months of {wage:?}");
}
