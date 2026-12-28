//! The closed-form background day for `Lod::Background` persons (ARCHITECTURE.md 9.5 item 4): fed, paid,
//! rested, aged, with the same keyed draws the full policy would use (skill growth dice of the daily
//! scope, keyed by person and the minute the sleep starts). [NEW] mechanic: the spec only names the outcome.
//!
//! Food is provided by `provision` before the day is closed by `background_day`, one call per person and local day.
//! Money and goods come back as balanced effects for
//! `person::apply_batch`; bookkeeping (pay and rent dates, dues, marks, mood) is updated in place.

use crate::agency::schedule::{LUNCH_FREE, SUPPER_FREE, WAKE_FREE};
use crate::config::{MindConfig, MoodConfig};
use crate::mind::mood::{Emotion, Temper};
use crate::mind::occupations::OccupationTable;
use crate::mind::skills::{derived_sheet_in, grow_on_sleep_keyed, SkillSheet};
use crate::mind::MindState;
use crate::person::money::{
    good, goods, rent_owed, settle_income, MONTH_DAYS, PORTIONS_PER_GROCERIES,
};
use crate::person::verbs::vkey;
use crate::person::work::{advance_pay, pay_due, WeekCalendar};
use crate::person::Econ;
use serde::{Deserialize, Serialize};
use we_checks::dice::DiceSource;
use we_contracts::effect::{Effect, Party};
use we_core::id::{PersonId, WorldSeed};
use we_core::scale::SkillId;
use we_core::time::{LocalDay, STD_DAY_MINUTES};
use we_core::units::Money;

/// The least number of meals a local day.
pub const MEALS_PER_DAY: u32 = 3;
/// Groceries bought per shop trip.
pub const BUY_UNITS: u32 = 2;

/// \[NEW\] Local minutes, counted from the start of a local day of `day_min` minutes, at which `n` meals fall.
pub fn meal_minutes(n: u32, day_min: i64) -> Vec<i64> {
    let (first, noon, last) = (
        i64::from(WAKE_FREE),
        i64::from(LUNCH_FREE),
        i64::from(SUPPER_FREE),
    );
    let std = |i: u32| {
        if n == 1 {
            noon
        } else {
            first + (last - first) * i64::from(i) / i64::from(n - 1)
        }
    };
    (0..n).map(|i| std(i) * day_min / STD_DAY_MINUTES).collect()
}

/// \[NEW\] Of the meals at `seen` (ascending world minutes), how many nobody ate: the last meal lies more than half a gap
/// before.
pub fn meals_missed(seen: &[i64], last_meal: i64, day_min: i64) -> u32 {
    // Half of the six hours between two meals of a 24 h day.
    seen.iter()
        .filter(|m| last_meal < **m - day_min / 8)
        .count() as u32
}

/// \[NEW\] What a purse put on the table.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Table {
    pub eaten: u32,
    pub missed: u32,
    pub effects: Vec<Effect>,
}

/// \[NEW\] Portions, else cooked groceries, else bought groceries, for `meals` meals one after the other. `price` = one unit
/// of groceries.
pub fn provision(econ: &Econ, pid: PersonId, price: Money, shop: Party, meals: u32) -> Table {
    let me = Party::Person(pid);
    let (portion, groceries) = (good(goods::PORTION), good(goods::GROCERIES));
    let mut cash = econ.wallet.cash.0;
    let mut por = i64::from(econ.stock.count(&portion));
    let mut gro = i64::from(econ.stock.count(&groceries));
    let (mut eaten, mut cooked, mut bought) = (0u32, 0i64, 0i64);
    for _ in 0..meals {
        if por == 0 && gro == 0 && price.0 > 0 {
            // As many as he can pay, at most one trip's worth.
            let n = (cash / price.0).clamp(0, i64::from(BUY_UNITS));
            cash -= price.0 * n;
            gro += n;
            bought += n;
        }
        if por == 0 && gro > 0 {
            gro -= 1;
            cooked += 1;
            por += i64::from(PORTIONS_PER_GROCERIES);
        }
        // Nothing comes in between two meals.
        if por == 0 {
            break;
        }
        por -= 1;
        eaten += 1;
    }
    let mut fx = Vec::new();
    if bought > 0 {
        fx.push(Effect::Money {
            from: me,
            to: shop,
            amount: Money(bought * price.0),
        });
        fx.push(Effect::Thing {
            from: shop,
            to: me,
            good: groceries.clone(),
            count: bought as i32,
        });
    }
    if cooked > 0 {
        fx.push(Effect::Thing {
            from: me,
            to: Party::World,
            good: groceries,
            count: cooked as i32,
        });
        fx.push(Effect::Thing {
            from: Party::World,
            to: me,
            good: portion.clone(),
            count: (cooked * i64::from(PORTIONS_PER_GROCERIES)) as i32,
        });
    }
    if eaten > 0 {
        fx.push(Effect::Thing {
            from: me,
            to: Party::World,
            good: portion,
            count: eaten as i32,
        });
    }
    Table {
        eaten,
        missed: meals - eaten,
        effects: fx,
    }
}

/// \[NEW\] The feelings of a day, the only place that knows them: on screen and off screen. Meals please, hunger and
/// missed rent distress.
pub fn feel_day(
    mind: &mut MindState,
    temper: Temper,
    end_minute: i64,
    eaten: u32,
    missed: u32,
    rent_missed: bool,
    cfg: &MoodConfig,
) {
    let m = end_minute;
    if eaten > 0 {
        mind.feel(temper, m, vkey("eat"), None, 10 * eaten as i32, 0, 0, cfg);
    }
    if missed > 0 {
        let _ = mind.feel_emotion(
            temper,
            m,
            vkey("hunger"),
            None,
            Emotion::Distress,
            (2 * missed).min(10) as u8,
            cfg,
        );
    }
    if rent_missed {
        let _ = mind.feel_emotion(temper, m, vkey("rent_missed"), None, Emotion::Fear, 3, cfg);
    }
}

/// Inputs of one background day.
#[derive(Clone, Debug)]
pub struct BackgroundCtx<'a> {
    pub seed: WorldSeed,
    pub pid: PersonId,
    /// The day that ended: calendar, summary.
    pub day: LocalDay,
    /// The day that opens: wage, dues, rent.
    pub pay_day: LocalDay,
    /// Minute at the end of the day (anchors of mood and stress).
    pub end_minute: i64,
    pub cal: &'a WeekCalendar,
    pub temper: Temper,
    pub sheet: SkillSheet,
    pub dice: &'a DiceSource,
    /// His shift began off screen and nothing kept him from it.
    pub works: bool,
    /// False: he has the day on screen to pay it.
    pub pays_rent: bool,
    /// Off-screen meals of the day.
    pub eaten: u32,
    /// All missed meals of the day.
    pub missed: u32,
    pub cfg: &'a MindConfig,
}

/// The outcome of one background day.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DaySummary {
    pub pid: PersonId,
    pub day: LocalDay,
    pub worked: bool,
    pub meals: u32,
    pub hungry_meals: u32,
    pub wage: Money,
    pub income: Money,
    pub rent_paid: Money,
    pub rent_missed: bool,
    pub rested: bool,
    pub skill_gains: Vec<(SkillId, u8)>,
    /// Days of age added.
    pub aged_days: u32,
    pub effects: Vec<Effect>,
}

/// One closed-form day.
pub fn background_day(
    econ: &mut Econ,
    mind: &mut MindState,
    ctx: &BackgroundCtx<'_>,
) -> DaySummary {
    background_day_in(econ, mind, ctx, OccupationTable::builtin())
}

/// [`background_day`] with a data-driven occupation table (s07 8.8): the work skill marked on a workday
/// is the first skill of the job's occupation row in `table`.
pub fn background_day_in(
    econ: &mut Econ,
    mind: &mut MindState,
    ctx: &BackgroundCtx<'_>,
    table: &OccupationTable,
) -> DaySummary {
    let me = Party::Person(ctx.pid);
    let mut fx = Vec::new();
    let mut cash = econ.wallet.cash.0;
    // Work and wage.
    let workday = ctx.works
        && econ.job.as_ref().is_some_and(|j| {
            j.employed() && j.shift.is_some() && ctx.cal.is_workday(ctx.day, j.workdays)
        });
    let mut wage = Money::ZERO;
    if let Some(job) = econ.job.as_mut() {
        for e in pay_due(job, ctx.pay_day) {
            if let Effect::Money { amount, .. } = &e {
                wage = Money(wage.0 + amount.0);
                cash += amount.0;
            }
            fx.push(e);
        }
        advance_pay(job, ctx.pay_day);
        if workday {
            // Built-in skills only reach the table (validated); a failure leaves the mark out.
            let _ = mind.practise(table, &job.occupation, ctx.end_minute);
        }
    }
    // Other incomes (each from its payer).
    let mut income = Money::ZERO;
    for (_, payer, amt) in settle_income(&mut econ.dues, ctx.pay_day) {
        if payer != me {
            fx.push(Effect::Money {
                from: payer,
                to: me,
                amount: amt,
            });
            income = Money(income.0 + amt.0);
            cash += amt.0;
        }
    }
    // Rent.
    let mut rent_paid = Money::ZERO;
    let mut rent_missed = false;
    if let Some(h) = econ.home.as_mut() {
        if ctx.pays_rent {
            let owed = rent_owed(h, ctx.pay_day);
            if owed.0 > 0 {
                if cash >= owed.0 {
                    rent_paid = owed;
                    h.paid_to = LocalDay(h.paid_to.0 + MONTH_DAYS);
                    fx.push(Effect::Money {
                        from: me,
                        to: h.landlord,
                        amount: owed,
                    });
                } else {
                    rent_missed = true;
                }
            }
        } else {
            // Due on the day that ended, and he did not pay it on screen.
            rent_missed = rent_owed(h, ctx.day).0 > 0;
        }
    }
    feel_day(
        mind,
        ctx.temper,
        ctx.end_minute,
        ctx.eaten,
        ctx.missed,
        rent_missed,
        &ctx.cfg.mood,
    );
    // Sleep: growth from the day's marks with the keyed dice of the full policy.
    let gains = grow_on_sleep_keyed(
        &mut mind.marks,
        &mut mind.learned,
        &ctx.sheet,
        ctx.dice,
        ctx.pid,
        ctx.end_minute,
    );
    // [NEW, optional] s07 8.10: unused learned levels above the derived level decay toward it (a no-op
    // unless `cfg.skills.decay`). Run after growth, so a skill grown tonight (marked, hence used at
    // end_minute) is spared. The derived sheet is the job's occupation and tenure without the learned
    // overlay; bad tenure leaves the pass out.
    let (occ, years) = econ
        .job
        .as_ref()
        .map_or((None, None), |j| (Some(j.occupation.as_str()), j.years));
    if let Ok(derived) = derived_sheet_in(table, ctx.seed, ctx.pid, occ, years) {
        mind.decay_skills(&derived, ctx.end_minute, ctx.cfg);
    }
    DaySummary {
        pid: ctx.pid,
        day: ctx.day,
        worked: workday,
        meals: ctx.eaten,
        hungry_meals: ctx.missed,
        wage,
        income,
        rent_paid,
        rent_missed,
        rested: true,
        skill_gains: gains,
        aged_days: 1,
        effects: fx,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mind::mood::temper;
    use crate::person::money::{Accounts, Stock, Wallet};
    use crate::person::work::{start_econ, StartEcon};
    use crate::person::{apply_batch, total_cash, total_goods};
    use std::collections::BTreeMap;
    use we_core::id::PlaceId;

    #[test]
    fn a_month_in_background() {
        let cfg = MindConfig::default();
        let seed = WorldSeed(11);
        let cal = WeekCalendar::of_seed(seed);
        let dice = DiceSource::new(seed, we_checks::DiceScope::Daily);
        let shop = Party::Place(PlaceId(50));
        let hirer = Party::Place(PlaceId(60));
        let mut people: BTreeMap<PersonId, Econ> = BTreeMap::new();
        let mut minds: BTreeMap<PersonId, MindState> = BTreeMap::new();
        for i in 1..=5u64 {
            let s = StartEcon {
                seed,
                pid: PersonId(i),
                day: LocalDay(0),
                day_minutes: 1440,
                median: Money(9000),
                occupation: Some("smith"),
                workplace: Some(PlaceId(60)),
                hirer,
                landlord: Party::World,
                home: None,
                money: true,
                given: None,
            };
            people.insert(PersonId(i), start_econ(&s, &cfg.work).unwrap());
            minds.insert(PersonId(i), MindState::fresh(seed, PersonId(i), 0));
        }
        let mut acc = Accounts::default();
        acc.cash.insert(hirer, Money(1_000_000));
        acc.goods.insert(shop, {
            let mut s = crate::person::money::Stock::default();
            s.apply(&good(goods::GROCERIES), 1000).unwrap();
            s
        });
        let cash0 = total_cash(&people, &acc);
        let gro0 = total_goods(&people, &acc, &good(goods::GROCERIES));
        let run = |people: &mut BTreeMap<PersonId, Econ>,
                   minds: &mut BTreeMap<PersonId, MindState>,
                   acc: &mut Accounts| {
            let mut out = Vec::new();
            for d in 0..30 {
                for i in 1..=5u64 {
                    let pid = PersonId(i);
                    let table = provision(&people[&pid], pid, Money(39), shop, MEALS_PER_DAY);
                    apply_batch(&table.effects, people, acc).unwrap();
                    let ctx = BackgroundCtx {
                        seed,
                        pid,
                        day: LocalDay(d),
                        pay_day: LocalDay(d + 1),
                        end_minute: (d + 1) * 1440,
                        cal: &cal,
                        temper: temper(seed, pid),
                        sheet: SkillSheet::base(),
                        dice: &dice,
                        works: true,
                        pays_rent: true,
                        eaten: table.eaten,
                        missed: table.missed,
                        cfg: &cfg,
                    };
                    let mut e = people[&pid].clone();
                    let mut m = minds[&pid].clone();
                    let sum = background_day(&mut e, &mut m, &ctx);
                    let fx = sum.effects.clone();
                    let wallet = e.wallet;
                    let stock = e.stock.clone();
                    // bookkeeping from the day, balances from the books.
                    let real = people.get_mut(&pid).unwrap();
                    *real = Econ { wallet, stock, ..e };
                    minds.insert(pid, m);
                    apply_batch(&fx, people, acc).unwrap();
                    out.push(sum);
                }
            }
            out
        };
        let a = run(&mut people, &mut minds, &mut acc);
        assert_eq!(total_cash(&people, &acc), cash0);
        assert_eq!(
            total_goods(&people, &acc, &good(goods::GROCERIES)) - gro0,
            0
        );
        assert!(a.iter().all(|s| s.meals == 3));
        assert!(a.iter().any(|s| s.wage.0 > 0));
        assert!(a.iter().filter(|s| s.worked).count() > 50);
        assert!(a.iter().any(|s| !s.skill_gains.is_empty()));
        assert!(people.values().all(
            |e| e.home.as_ref().unwrap().paid_to.0 > 30 || e.home.as_ref().unwrap().rent.0 == 0
        ));
        // determinism
        let mut p2: BTreeMap<PersonId, Econ> = BTreeMap::new();
        let mut m2: BTreeMap<PersonId, MindState> = BTreeMap::new();
        for i in 1..=5u64 {
            let s = StartEcon {
                seed,
                pid: PersonId(i),
                day: LocalDay(0),
                day_minutes: 1440,
                median: Money(9000),
                occupation: Some("smith"),
                workplace: Some(PlaceId(60)),
                hirer,
                landlord: Party::World,
                home: None,
                money: true,
                given: None,
            };
            p2.insert(PersonId(i), start_econ(&s, &cfg.work).unwrap());
            m2.insert(PersonId(i), MindState::fresh(seed, PersonId(i), 0));
        }
        let mut acc2 = Accounts::default();
        acc2.cash.insert(hirer, Money(1_000_000));
        acc2.goods.insert(shop, {
            let mut s = crate::person::money::Stock::default();
            s.apply(&good(goods::GROCERIES), 1000).unwrap();
            s
        });
        let b = run(&mut p2, &mut m2, &mut acc2);
        assert_eq!(a, b);
        assert_eq!(minds, m2);
    }

    #[test]
    fn poor_person_goes_hungry() {
        let cfg = MindConfig::default();
        let seed = WorldSeed(2);
        let cal = WeekCalendar::of_seed(seed);
        let dice = DiceSource::new(seed, we_checks::DiceScope::Daily);
        let pid = PersonId(1);
        let mut e = Econ::default();
        let mut m = MindState::fresh(seed, pid, 0);
        let table = provision(&e, pid, Money(39), Party::World, 3);
        assert_eq!(
            table,
            Table {
                eaten: 0,
                missed: 3,
                effects: vec![]
            }
        );
        let ctx = BackgroundCtx {
            seed,
            pid,
            day: LocalDay(3),
            pay_day: LocalDay(4),
            end_minute: 4 * 1440,
            cal: &cal,
            temper: temper(seed, pid),
            sheet: SkillSheet::base(),
            dice: &dice,
            works: true,
            pays_rent: true,
            eaten: table.eaten,
            missed: table.missed,
            cfg: &cfg,
        };
        let s = background_day(&mut e, &mut m, &ctx);
        assert_eq!(s.meals, 0);
        assert_eq!(s.hungry_meals, 3);
        assert!(m.stress_at(4 * 1440, &cfg.mood) > 0);
    }

    /// Where there is no money a farmer lives on the food his work brings in.
    #[test]
    fn a_farmer_without_money_eats_what_he_grows() {
        let cfg = MindConfig::default();
        let seed = WorldSeed(4);
        let cal = WeekCalendar::of_seed(seed);
        let dice = DiceSource::new(seed, we_checks::DiceScope::Daily);
        let pid = PersonId(1);
        let s = StartEcon {
            seed,
            pid,
            day: LocalDay(0),
            day_minutes: 1440,
            median: Money(9000),
            occupation: Some("farmer"),
            workplace: None,
            hirer: Party::World,
            landlord: Party::World,
            home: None,
            money: false,
            given: None,
        };
        let mut e = start_econ(&s, &cfg.work).unwrap();
        e.stock = Stock::default();
        // The food of the first day.
        let first = pay_due(e.job.as_ref().unwrap(), LocalDay(1));
        advance_pay(e.job.as_mut().unwrap(), LocalDay(1));
        let mut people: BTreeMap<PersonId, Econ> = [(pid, e)].into_iter().collect();
        let mut acc = Accounts::default();
        let gro0 = total_goods(&people, &acc, &good(goods::GROCERIES));
        apply_batch(&first, &mut people, &mut acc).unwrap();
        let mut mind = MindState::fresh(seed, pid, 0);
        for d in 1..31 {
            let table = provision(&people[&pid], pid, Money(39), Party::World, 3);
            apply_batch(&table.effects, &mut people, &mut acc).unwrap();
            let ctx = BackgroundCtx {
                seed,
                pid,
                day: LocalDay(d),
                pay_day: LocalDay(d + 1),
                end_minute: (d + 1) * 1440,
                cal: &cal,
                temper: temper(seed, pid),
                sheet: SkillSheet::base(),
                dice: &dice,
                works: true,
                pays_rent: true,
                eaten: table.eaten,
                missed: table.missed,
                cfg: &cfg,
            };
            let sum = background_day(people.get_mut(&pid).unwrap(), &mut mind, &ctx);
            assert_eq!(
                (sum.meals, sum.hungry_meals, sum.wage),
                (3, 0, Money::ZERO),
                "day {d}"
            );
            apply_batch(&sum.effects, &mut people, &mut acc).unwrap();
        }
        assert_eq!(total_goods(&people, &acc, &good(goods::GROCERIES)), gro0);
        assert_eq!(people[&pid].wallet.cash, Money::ZERO);
    }

    #[test]
    fn a_day_kept_from_work_leaves_no_mark() {
        let cfg = MindConfig::default();
        let seed = WorldSeed(11);
        let cal = WeekCalendar::of_seed(seed);
        let dice = DiceSource::new(seed, we_checks::DiceScope::Daily);
        let pid = PersonId(1);
        let s = StartEcon {
            seed,
            pid,
            day: LocalDay(0),
            day_minutes: 1440,
            median: Money(9000),
            occupation: Some("smith"),
            workplace: Some(PlaceId(60)),
            hirer: Party::Place(PlaceId(60)),
            landlord: Party::World,
            home: None,
            money: true,
            given: None,
        };
        let econ = start_econ(&s, &cfg.work).unwrap();
        let day = (0..7)
            .map(LocalDay)
            .find(|d| cal.is_workday(*d, econ.job.as_ref().unwrap().workdays))
            .unwrap();
        let run = |works: bool| {
            let (mut e, mut m) = (econ.clone(), MindState::fresh(seed, pid, 0));
            let ctx = BackgroundCtx {
                seed,
                pid,
                day,
                pay_day: LocalDay(day.0 + 1),
                end_minute: (day.0 + 1) * 1440,
                cal: &cal,
                temper: temper(seed, pid),
                sheet: SkillSheet::base(),
                dice: &dice,
                works,
                pays_rent: true,
                eaten: 3,
                missed: 0,
                cfg: &cfg,
            };
            let sum = background_day(&mut e, &mut m, &ctx);
            (
                sum.worked,
                sum.skill_gains.is_empty(),
                m.used.contains_key(&SkillId::CRAFT),
            )
        };
        assert_eq!(run(false), (false, true, false));
        let (worked, _, used) = run(true);
        assert!(worked && used);
    }

    #[test]
    fn a_dearth_empties_the_table_of_the_poor() {
        let pid = PersonId(1);
        let me = Party::Person(pid);
        let with = |cash: i64| Econ {
            wallet: Wallet { cash: Money(cash) },
            ..Econ::default()
        };
        let at = |cash: i64, price: i64| provision(&with(cash), pid, Money(price), Party::World, 3);
        let paid = |t: &Table| {
            t.effects.iter().find_map(|e| {
                if let Effect::Money { from, amount, .. } = e {
                    (*from == me).then_some(amount.0)
                } else {
                    None
                }
            })
        };
        let normal = at(179, 39);
        assert_eq!(
            (normal.eaten, normal.missed, paid(&normal)),
            (3, 0, Some(78))
        );
        assert_eq!(
            at(179, 180),
            Table {
                eaten: 0,
                missed: 3,
                effects: vec![]
            }
        );
        let last = at(180, 180);
        assert_eq!((last.eaten, last.missed, paid(&last)), (3, 0, Some(180)));
    }

    #[test]
    fn meals_fall_in_the_day_and_can_be_missed() {
        assert_eq!(meal_minutes(3, 1440), [420, 780, 1140]);
        assert_eq!(meal_minutes(1, 1440), [780]);
        assert_eq!(meal_minutes(3, 2880), [840, 1560, 2280]);
        assert!(meal_minutes(0, 1440).is_empty());
        for (last, missed) in [(960, 0), (959, 1), (600, 1), (599, 2), (239, 3)] {
            assert_eq!(
                meals_missed(&[420, 780, 1140], last, 1440),
                missed,
                "last meal at {last}"
            );
        }
    }

    /// s07 8.10 is wired into the background day: with the switch on, a learned level left unused for one
    /// half-life (5 years) halves its excess over the derived level; with the default (off) it stays.
    #[test]
    fn background_day_runs_skill_decay_when_enabled() {
        let seed = WorldSeed(2);
        let cal = WeekCalendar::of_seed(seed);
        let dice = DiceSource::new(seed, we_checks::DiceScope::Daily);
        let pid = PersonId(1);
        let year = we_core::time::STD_YEAR_MIN;
        let base = SkillSheet::base().level(SkillId::MELEE);
        let day = |cfg: &MindConfig| {
            let mut e = Econ::default();
            let mut m = MindState::fresh(seed, pid, 0);
            m.learned.insert(SkillId::MELEE, base + 40);
            let ctx = BackgroundCtx {
                seed,
                pid,
                day: LocalDay(5 * 365),
                end_minute: 5 * year,
                pay_day: LocalDay(5 * 365 + 1),
                cal: &cal,
                temper: temper(seed, pid),
                sheet: SkillSheet::base(),
                dice: &dice,
                works: true,
                pays_rent: true,
                eaten: 0,
                missed: 3,
                cfg,
            };
            background_day(&mut e, &mut m, &ctx);
            m
        };
        let off = MindConfig::default();
        assert!(!off.skills.decay);
        let m = day(&off);
        assert_eq!(m.learned[&SkillId::MELEE], base + 40);
        let mut on = MindConfig::default();
        on.skills.decay = true;
        let m = day(&on);
        assert_eq!(m.learned[&SkillId::MELEE], base + 20);
        assert_eq!(m.skills_m, 5 * year);
    }
}
