//! The closed-form background day for `Lod::Background` persons (ARCHITECTURE.md 9.5 item 4): fed, paid,
//! rested, aged, with the same keyed draws the full policy would use (skill growth dice of the daily
//! scope, keyed by person and local day). [NEW] mechanic: the spec only names the outcome.
//!
//! One call per person and local day. Money and goods come back as balanced effects for
//! `person::apply_batch`; bookkeeping (pay and rent dates, dues, marks, mood) is updated in place.

use crate::config::MindConfig;
use crate::det::{det_unit, D_BACKGROUND};
use crate::mind::mood::{Emotion, Temper};
use crate::mind::skills::{derived_sheet_in, grow_on_sleep_keyed, SkillSheet};
use crate::mind::occupations::OccupationTable;
use crate::mind::MindState;
use crate::person::money::{good, goods, rent_owed, settle_income, unit_price, MONTH_DAYS};
use crate::person::work::{advance_pay, pay_due, WeekCalendar};
use crate::person::verbs::vkey;
use crate::person::Econ;
use serde::{Deserialize, Serialize};
use we_checks::dice::DiceSource;
use we_contracts::effect::{Effect, Party};
use we_core::id::{PersonId, WorldSeed};
use we_core::scale::SkillId;
use we_core::time::LocalDay;
use we_core::units::Money;

/// Meals per day of the closed form.
pub const MEALS_PER_DAY: u32 = 3;
/// Groceries bought per shop trip.
pub const BUY_UNITS: u32 = 2;

/// Inputs of one background day.
#[derive(Clone, Debug)]
pub struct BackgroundCtx<'a> {
    pub seed: WorldSeed,
    pub pid: PersonId,
    pub day: LocalDay,
    /// Minute at the end of the day (anchors of mood and stress).
    pub end_minute: i64,
    pub cal: &'a WeekCalendar,
    pub ref_income: Money,
    /// Who sells groceries (a shop place or World).
    pub shop: Party,
    pub temper: Temper,
    pub sheet: SkillSheet,
    pub dice: &'a DiceSource,
    /// Probability of a health event this day (from the body or illness model).
    pub health_p: f64,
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
    /// Keyed draw in (0, 1) and its verdict.
    pub health_u: f64,
    pub health_event: bool,
    /// Days of age added.
    pub aged_days: u32,
    pub effects: Vec<Effect>,
}

/// One closed-form day.
pub fn background_day(econ: &mut Econ, mind: &mut MindState, ctx: &BackgroundCtx<'_>) -> DaySummary {
    background_day_in(econ, mind, ctx, OccupationTable::builtin())
}

/// [`background_day`] with a data-driven occupation table (s07 8.8): the work skill marked on a workday
/// is the first skill of the job's occupation row in `table`.
pub fn background_day_in(econ: &mut Econ, mind: &mut MindState, ctx: &BackgroundCtx<'_>, table: &OccupationTable) -> DaySummary {
    let me = Party::Person(ctx.pid);
    let mut fx = Vec::new();
    let mut cash = econ.wallet.cash.0;
    let mood = &ctx.cfg.mood;
    // Work and wage.
    let workday = econ.job.as_ref().is_some_and(|j| j.employed() && j.shift.is_some() && ctx.cal.is_workday(ctx.day, j.workdays));
    let mut wage = Money::ZERO;
    if let Some(job) = econ.job.as_mut() {
        for e in pay_due(job, ctx.day) {
            if let Effect::Money { amount, .. } = &e {
                wage = Money(wage.0 + amount.0);
                cash += amount.0;
            }
            fx.push(e);
        }
        advance_pay(job, ctx.day);
        if workday {
            if let Some(s) = table.get(&job.occupation).and_then(|r| r.skills.first()) {
                // Built-in skills only reach the table (validated); a failure leaves the mark out.
                let _ = mind.mark_used(*s, ctx.end_minute);
            }
        }
    }
    // Other incomes (each from its payer).
    let mut income = Money::ZERO;
    for (_, payer, amt) in settle_income(&mut econ.dues, ctx.day) {
        if payer != me {
            fx.push(Effect::Money { from: payer, to: me, amount: amt });
            income = Money(income.0 + amt.0);
            cash += amt.0;
        }
    }
    // Food: portions, else cook groceries, else buy groceries.
    let (portion, groceries) = (good(goods::PORTION), good(goods::GROCERIES));
    let mut por = i64::from(econ.stock.count(&portion));
    let mut gro = i64::from(econ.stock.count(&groceries));
    let (mut eaten, mut cooked, mut bought) = (0i64, 0i64, 0i64);
    let price = unit_price(&groceries, ctx.ref_income).map(|m| m.0).unwrap_or(i64::MAX);
    let mut meals = 0u32;
    for _ in 0..MEALS_PER_DAY {
        if por == 0 && gro == 0 && cash >= price * i64::from(BUY_UNITS) {
            cash -= price * i64::from(BUY_UNITS);
            gro += i64::from(BUY_UNITS);
            bought += i64::from(BUY_UNITS);
        } else if por == 0 && gro == 0 && cash >= price {
            cash -= price;
            gro += 1;
            bought += 1;
        }
        if por == 0 && gro > 0 {
            gro -= 1;
            cooked += 1;
            por += 3;
        }
        if por > 0 {
            por -= 1;
            eaten += 1;
            meals += 1;
        }
    }
    if bought > 0 {
        fx.push(Effect::Money { from: me, to: ctx.shop, amount: Money(bought * price) });
        fx.push(Effect::Thing { from: ctx.shop, to: me, good: groceries.clone(), count: bought as i32 });
    }
    if cooked > 0 {
        fx.push(Effect::Thing { from: me, to: Party::World, good: groceries.clone(), count: cooked as i32 });
        fx.push(Effect::Thing { from: Party::World, to: me, good: portion.clone(), count: (cooked * 3) as i32 });
    }
    if eaten > 0 {
        fx.push(Effect::Thing { from: me, to: Party::World, good: portion.clone(), count: eaten as i32 });
    }
    let hungry = MEALS_PER_DAY - meals;
    // Rent.
    let mut rent_paid = Money::ZERO;
    let mut rent_missed = false;
    if let Some(h) = econ.home.as_mut() {
        let owed = rent_owed(h, ctx.day);
        if owed.0 > 0 {
            if cash >= owed.0 {
                cash -= owed.0;
                rent_paid = owed;
                h.paid_to = LocalDay(h.paid_to.0 + MONTH_DAYS);
                fx.push(Effect::Money { from: me, to: h.landlord, amount: owed });
            } else {
                rent_missed = true;
            }
        }
    }
    let _ = cash;
    // Mood of the day: meals please, hunger and missed rent distress.
    let m = ctx.end_minute;
    if meals > 0 {
        mind.feel(ctx.temper, m, vkey("eat"), None, 10 * meals as i32, 0, 0, mood);
    }
    if hungry > 0 {
        let _ = mind.feel_emotion(ctx.temper, m, vkey("hunger"), None, Emotion::Distress, (2 * hungry).min(10) as u8, mood);
    }
    if rent_missed {
        let _ = mind.feel_emotion(ctx.temper, m, vkey("rent_missed"), None, Emotion::Fear, 3, mood);
    }
    // Sleep: growth from the day's marks with the keyed dice of the full policy.
    let gains = grow_on_sleep_keyed(&mut mind.marks, &mut mind.learned, &ctx.sheet, ctx.dice, ctx.pid, ctx.day);
    // [NEW, optional] s07 8.10: unused learned levels above the derived level decay toward it (a no-op
    // unless `cfg.skills.decay`). Run after growth, so a skill grown tonight (marked, hence used at
    // end_minute) is spared. The derived sheet is the job's occupation and tenure without the learned
    // overlay; bad tenure leaves the pass out.
    let (occ, years) = econ.job.as_ref().map_or((None, None), |j| (Some(j.occupation.as_str()), j.years));
    if let Ok(derived) = derived_sheet_in(table, ctx.seed, ctx.pid, occ, years) {
        mind.decay_skills(&derived, ctx.end_minute, ctx.cfg);
    }
    let u = det_unit(ctx.seed, D_BACKGROUND, (ctx.pid, ctx.day, "health"));
    DaySummary {
        pid: ctx.pid,
        day: ctx.day,
        worked: workday,
        meals,
        hungry_meals: hungry,
        wage,
        income,
        rent_paid,
        rent_missed,
        rested: true,
        skill_gains: gains,
        health_u: u,
        health_event: u < ctx.health_p,
        aged_days: 1,
        effects: fx,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mind::mood::temper;
    use crate::person::money::Accounts;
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
            let s = StartEcon { seed, pid: PersonId(i), day: LocalDay(0), day_minutes: 1440, median: Money(9000), occupation: Some("smith"), workplace: Some(PlaceId(60)), hirer, landlord: Party::World, home: None };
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
        let run = |people: &mut BTreeMap<PersonId, Econ>, minds: &mut BTreeMap<PersonId, MindState>, acc: &mut Accounts| {
            let mut out = Vec::new();
            for d in 0..30 {
                for i in 1..=5u64 {
                    let pid = PersonId(i);
                    let ctx = BackgroundCtx { seed, pid, day: LocalDay(d), end_minute: (d + 1) * 1440, cal: &cal, ref_income: Money(9000), shop, temper: temper(seed, pid), sheet: SkillSheet::base(), dice: &dice, health_p: 0.01, cfg: &cfg };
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
        assert_eq!(total_goods(&people, &acc, &good(goods::GROCERIES)) - gro0, 0);
        assert!(a.iter().all(|s| s.meals == 3));
        assert!(a.iter().any(|s| s.wage.0 > 0));
        assert!(a.iter().filter(|s| s.worked).count() > 50);
        assert!(a.iter().any(|s| !s.skill_gains.is_empty()));
        assert!(people.values().all(|e| e.home.as_ref().unwrap().paid_to.0 > 30 || e.home.as_ref().unwrap().rent.0 == 0));
        // determinism
        let mut p2: BTreeMap<PersonId, Econ> = BTreeMap::new();
        let mut m2: BTreeMap<PersonId, MindState> = BTreeMap::new();
        for i in 1..=5u64 {
            let s = StartEcon { seed, pid: PersonId(i), day: LocalDay(0), day_minutes: 1440, median: Money(9000), occupation: Some("smith"), workplace: Some(PlaceId(60)), hirer, landlord: Party::World, home: None };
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
        let ctx = BackgroundCtx { seed, pid, day: LocalDay(3), end_minute: 4 * 1440, cal: &cal, ref_income: Money(9000), shop: Party::World, temper: temper(seed, pid), sheet: SkillSheet::base(), dice: &dice, health_p: 0.0, cfg: &cfg };
        let s = background_day(&mut e, &mut m, &ctx);
        assert_eq!(s.meals, 0);
        assert_eq!(s.hungry_meals, 3);
        assert!(m.stress_at(4 * 1440, &cfg.mood) > 0);
        assert!(!s.health_event);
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
            let ctx = BackgroundCtx { seed, pid, day: LocalDay(5 * 365), end_minute: 5 * year, cal: &cal, ref_income: Money(9000), shop: Party::World, temper: temper(seed, pid), sheet: SkillSheet::base(), dice: &dice, health_p: 0.0, cfg };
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
