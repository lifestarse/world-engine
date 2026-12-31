//! we-mind and the accounts: what one pays another has, and a purchase takes the price.
use std::collections::BTreeMap;
use we_contracts::effect::{Effect, FoodAt, Party};
use we_contracts::larder::market;
use we_core::id::{CellId, PersonId, PlaceId, SiteId, WorldSeed};
use we_core::time::LocalDay;
use we_core::units::Money;
use we_invariants::{none, Dice, Flow, Ledger};
use we_mind::agency::background::{background_day, BackgroundCtx};
use we_mind::config::MindConfig;
use we_mind::effects::econ_day;
use we_mind::mind::MindState;
use we_mind::person::money::{good, goods, Accounts, Due, IncomeKind, Stock};
use we_mind::person::work::{start_econ, PayMeans, StartEcon};
use we_mind::person::{apply_batch, Econ};

type Table = BTreeMap<PersonId, Econ>;

const ME: PersonId = PersonId(1);

/// A hirer who can pay all he owes.
const PLENTY: PayMeans = PayMeans {
    coin: 1.0,
    food_kg: f64::INFINITY,
};

/// The market that food for work comes from.
const SHOP: FoodAt = FoodAt::Market(SiteId {
    cell: CellId(7),
    nth: 0,
});

fn econ(cash: i64, bandages: u32) -> Econ {
    let mut e: Econ =
        serde_json::from_value(serde_json::json!({"wallet": {"cash": cash}})).unwrap();
    e.stock = Stock(BTreeMap::from([
        (good(goods::BANDAGE), bandages),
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
                    let g = good([goods::BANDAGE, goods::SOAP][d.below(2) as usize]);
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
        let (fx, _) = econ_day(&mut e, ME, LocalDay(day), (&PLENTY, SHOP));
        apply_batch(&fx, &mut t, &mut acc).unwrap();
        all.extend(fx);
    }
    let after = ledger(&t, &acc);
    none("pension", &before.unbooked(&after, &flows(&all)));
    // Days 10, 40, 70 and 100, which is not reached.
    assert_eq!(t[&ME].wallet.cash, Money(270));
    assert_eq!(t[&PersonId(2)].wallet.cash, Money(10_000 - 270));
}

/// A day in the background and a day of a long skip pay the same: the work of each day once.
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
    let mut start = start;
    let job = start.job.as_mut().unwrap();
    // The work of three months, done and not paid.
    job.owed_s = 3.0 * market().month_work_s;
    let wage = job.wage;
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
            day_min: 1440,
            works: true,
            pays_rent: true,
            pay: PLENTY,
            shop: SHOP,
            eaten: 3,
            missed: 0,
            cfg: &cfg,
        };
        a += paid(&background_day(&mut lived, &mut mind, &ctx).effects);
        b += paid(&econ_day(&mut skipped, ME, LocalDay(day + 1), (&PLENTY, SHOP)).0);
    }
    // What is less than a coin stays owed (`work::pay_due`): coins and what is still owed are the three months together.
    let in_coin = market().month_work_s / wage.0 as f64;
    for (coins, econ) in [(a, &lived), (b, &skipped)] {
        let owed = econ.job.as_ref().unwrap().owed_s / in_coin;
        assert!(owed < 1.0 + 1e-6, "{owed} coins are owed and not paid");
        assert!(
            (coins as f64 + owed - 3.0 * wage.0 as f64).abs() < 1e-3,
            "{coins} coins and {owed} owed, three months of {wage:?}"
        );
    }
    assert_eq!(a, b);
}
