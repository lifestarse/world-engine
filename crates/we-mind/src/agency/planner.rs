//! [NEW] s07 8.2: the needs-to-goals planner. When the chosen role cannot be satisfied directly it expands
//! one level (bounded depth 2): Eat -> eat a portion, else cook groceries, else buy groceries if the shop is
//! open and cash allows, else eat out if the cafe is open. Housing -> pay_rent. Drink, Wash, Sleep, Work,
//! Rest, Talk map to their verb. Care -> go to a healer, else bandage himself; Help -> bandage who bleeds, tend who
//! lies unconscious. Deterministic: the expansion order is fixed and refused verbs are
//! skipped. Fixes s07 7.11 (cook, buy and pay were never chosen).

use crate::agency::choose::HelpNeed;
use crate::agency::schedule::{sleep_len, Role};
use crate::person::money::{
    good, goods, meal_price, rent_owed, unit_price, SitePrices, OUTSIDE_TIMES,
};
use crate::person::verbs::{is_open, verb, vkey, EatWhere, OpenKind, VerbArgs};
use crate::person::work::WeekCalendar;
use crate::person::Econ;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use we_body::signs::WoundNeed;
use we_contracts::keys::VerbKey;
use we_core::time::LocalDay;

/// Groceries bought in one trip by the planner.
pub const BUY_GROCERIES: u32 = 2;
/// \[NEW\] Dress a wound, his own or another's.
pub const BANDAGE: &str = "bandage";
/// \[NEW\] Go to a healer.
pub const SEEK_CARE: &str = "seek_care";
/// \[NEW\] Stay with somebody unconscious and see to him.
pub const TEND: &str = "tend";

/// What the planner reads.
#[derive(Clone, Debug)]
pub struct PlanCtx<'a> {
    pub econ: &'a Econ,
    /// The prices he will pay.
    pub prices: SitePrices,
    pub day: LocalDay,
    pub minute: u32,
    pub day_minutes: u32,
    pub cal: &'a WeekCalendar,
    /// Minutes until the wake time (for the length of a sleep), local minutes.
    pub to_wake: Option<u32>,
    /// Minutes until the shift ends (for the length of work), local minutes.
    pub to_shift_end: Option<u32>,
    /// \[NEW\] The state of his own wounds.
    pub wound: WoundNeed,
    /// \[NEW\] There is a healer he can go to.
    pub healer: bool,
    /// \[NEW\] What the person he would help needs.
    pub help: Option<HelpNeed>,
}

/// A concrete step: verb and arguments.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Step {
    pub verb: VerbKey,
    pub args: VerbArgs,
    /// Expansion depth (1 = the direct verb, 2 = a sub-goal such as cook or buy).
    pub depth: u8,
}

fn step(v: &str, args: VerbArgs, depth: u8) -> Step {
    Step {
        verb: vkey(v),
        args,
        depth,
    }
}

/// Candidate steps for a role, best first (refused verbs removed).
pub fn expand(role: Role, ctx: &PlanCtx<'_>, refused: &BTreeSet<VerbKey>) -> Vec<Step> {
    let e = ctx.econ;
    let mut out = Vec::new();
    let open = |k| {
        is_open(
            k,
            ctx.minute,
            ctx.day_minutes,
            e.job.as_ref(),
            ctx.cal,
            ctx.day,
        )
    };
    match role {
        Role::Eat => {
            if e.stock.count(&good(goods::PORTION)) > 0 {
                out.push(step(verb::EAT, VerbArgs::default(), 1));
            }
            if e.stock.count(&good(goods::GROCERIES)) > 0 {
                out.push(step(verb::COOK, VerbArgs::default(), 2));
            }
            let g = good(goods::GROCERIES);
            if open(OpenKind::Shop)
                && unit_price(&g, ctx.prices)
                    .is_ok_and(|p| e.wallet.cash.0 >= p.0 * i64::from(BUY_GROCERIES))
            {
                out.push(step(
                    verb::BUY,
                    VerbArgs {
                        good: Some(g.clone()),
                        count: Some(BUY_GROCERIES),
                        ..VerbArgs::default()
                    },
                    2,
                ));
            } else if open(OpenKind::Shop)
                && unit_price(&g, ctx.prices).is_ok_and(|p| e.wallet.cash.0 >= p.0)
            {
                out.push(step(
                    verb::BUY,
                    VerbArgs {
                        good: Some(g),
                        count: Some(1),
                        ..VerbArgs::default()
                    },
                    2,
                ));
            }
            if open(OpenKind::Cafe)
                && meal_price(ctx.prices).is_ok_and(|m| e.wallet.cash.0 >= OUTSIDE_TIMES * m.0)
            {
                out.push(step(
                    verb::EAT,
                    VerbArgs {
                        where_: Some(EatWhere::Out),
                        ..VerbArgs::default()
                    },
                    2,
                ));
            }
        }
        Role::Housing => {
            if e.home
                .as_ref()
                .is_some_and(|h| rent_owed(h, ctx.day).0 > 0 && e.wallet.cash >= h.rent)
            {
                out.push(step(verb::PAY_RENT, VerbArgs::default(), 1));
            }
        }
        Role::Sleep => {
            // At most 24 h of the human body in one sleep, the bound of the verb (`person::verbs`).
            // Without a wake time a full sleep of this day; 480 minutes are the default of the verb.
            let own = sleep_len(ctx.day_minutes);
            let m = ctx
                .to_wake
                .map(|w| w.clamp(30, 1440))
                .or((own != 480).then_some(own));
            out.push(step(
                verb::SLEEP,
                VerbArgs {
                    minutes: m,
                    ..VerbArgs::default()
                },
                1,
            ));
        }
        Role::Work => {
            let m = ctx.to_shift_end.map(|w| w.clamp(30, 720));
            out.push(step(
                verb::WORK,
                VerbArgs {
                    minutes: m,
                    ..VerbArgs::default()
                },
                1,
            ));
        }
        Role::Drink => out.push(step(verb::DRINK, VerbArgs::default(), 1)),
        Role::Wash => out.push(step(verb::WASH, VerbArgs::default(), 1)),
        Role::Rest => out.push(step(verb::REST, VerbArgs::default(), 1)),
        Role::Talk => out.push(step(verb::TALK, VerbArgs::default(), 1)),
        Role::Flee => out.push(step("flee", VerbArgs::default(), 1)),
        Role::Care => {
            // Who bleeds has no time for the way.
            if ctx.healer && ctx.wound != WoundNeed::Bleeding {
                out.push(step(SEEK_CARE, VerbArgs::default(), 1));
            }
            out.push(step(BANDAGE, VerbArgs::default(), 1));
        }
        Role::Help => match ctx.help {
            Some(HelpNeed::Down) => out.push(step(TEND, VerbArgs::default(), 1)),
            Some(HelpNeed::Open | HelpNeed::Bleeding) => {
                out.push(step(BANDAGE, VerbArgs::default(), 1))
            }
            None => {}
        },
    }
    // Eating out is refused apart from eating at home (refusal_key).
    out.retain(|s| !refused.contains(&refusal_key(s)));
    out
}

/// Refusal key of a step (eating out is tracked apart from eating at home).
pub fn refusal_key(s: &Step) -> VerbKey {
    if s.verb.as_str() == verb::EAT && s.args.where_ == Some(EatWhere::Out) {
        vkey("eat_out")
    } else {
        s.verb.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::person::money::{Home, Housing, Stock, Wallet};
    use we_contracts::effect::Party;
    use we_core::units::Money;

    fn ctx<'a>(e: &'a Econ, cal: &'a WeekCalendar, minute: u32) -> PlanCtx<'a> {
        PlanCtx {
            econ: e,
            prices: SitePrices::normal(Money(9000)),
            day: LocalDay(20),
            minute,
            day_minutes: 1440,
            cal,
            to_wake: Some(400),
            to_shift_end: None,
            wound: WoundNeed::None,
            healer: false,
            help: None,
        }
    }

    #[test]
    fn eat_chain() {
        let cal = WeekCalendar { offset: 0 };
        let mut e = Econ {
            wallet: Wallet { cash: Money(1000) },
            stock: Stock::start(),
            ..Econ::default()
        };
        let none = BTreeSet::new();
        assert_eq!(
            expand(Role::Eat, &ctx(&e, &cal, 600), &none)[0]
                .verb
                .as_str(),
            "eat"
        );
        e.stock.apply(&good(goods::PORTION), -2).unwrap();
        assert_eq!(
            expand(Role::Eat, &ctx(&e, &cal, 600), &none)[0]
                .verb
                .as_str(),
            "cook"
        );
        e.stock = Stock::default();
        let s = expand(Role::Eat, &ctx(&e, &cal, 600), &none);
        assert_eq!(s[0].verb.as_str(), "buy");
        assert_eq!(s[1].args.where_, Some(EatWhere::Out));
        let night = expand(Role::Eat, &ctx(&e, &cal, 60), &none);
        assert!(night.is_empty());
        let mut r = BTreeSet::new();
        r.insert(vkey("buy"));
        let s = expand(Role::Eat, &ctx(&e, &cal, 600), &r);
        assert_eq!(refusal_key(&s[0]).as_str(), "eat_out");
        r.insert(vkey("eat_out"));
        assert!(expand(Role::Eat, &ctx(&e, &cal, 600), &r).is_empty());
        e.wallet.cash = Money(0);
        assert!(expand(Role::Eat, &ctx(&e, &cal, 600), &none).is_empty());
    }

    #[test]
    fn the_planner_knows_the_price_it_will_pay() {
        let cal = WeekCalendar { offset: 0 };
        let steps = |cash: i64| {
            let e = Econ {
                wallet: Wallet { cash: Money(cash) },
                ..Econ::default()
            };
            let c = PlanCtx {
                prices: SitePrices {
                    ref_income: Money(9000),
                    grain: 10.0794,
                },
                ..ctx(&e, &cal, 600)
            };
            expand(Role::Eat, &c, &BTreeSet::new())
        };
        // Groceries cost 180 and a meal out 180 (39 each in a normal year).
        let s = steps(360);
        assert_eq!((s[0].verb.as_str(), s[0].args.count), ("buy", Some(2)));
        let s = steps(200);
        assert_eq!((s[0].verb.as_str(), s[0].args.count), ("buy", Some(1)));
        assert_eq!(s[1].args.where_, Some(EatWhere::Out));
        assert!(steps(179).is_empty());
    }

    #[test]
    fn care_first_binds_what_bleeds() {
        let cal = WeekCalendar { offset: 0 };
        let e = Econ::default();
        let verbs =
            |role: Role, wound: WoundNeed, healer: bool, help: Option<HelpNeed>| -> Vec<String> {
                let c = PlanCtx {
                    wound,
                    healer,
                    help,
                    ..ctx(&e, &cal, 600)
                };
                expand(role, &c, &BTreeSet::new())
                    .iter()
                    .map(|s| s.verb.as_str().to_string())
                    .collect()
            };
        assert_eq!(
            verbs(Role::Care, WoundNeed::Open, true, None),
            [SEEK_CARE, BANDAGE]
        );
        assert_eq!(
            verbs(Role::Care, WoundNeed::Bleeding, true, None),
            [BANDAGE]
        );
        assert_eq!(verbs(Role::Care, WoundNeed::Open, false, None), [BANDAGE]);
        assert_eq!(
            verbs(Role::Help, WoundNeed::None, true, Some(HelpNeed::Down)),
            [TEND]
        );
        assert_eq!(
            verbs(Role::Help, WoundNeed::None, true, Some(HelpNeed::Bleeding)),
            [BANDAGE]
        );
        assert!(verbs(Role::Help, WoundNeed::None, true, None).is_empty());
    }

    #[test]
    fn housing_and_direct() {
        let cal = WeekCalendar { offset: 0 };
        let e = Econ {
            wallet: Wallet { cash: Money(1000) },
            home: Some(Home {
                place: None,
                housing: Housing::Rented,
                rent: Money(300),
                paid_to: LocalDay(10),
                landlord: Party::World,
            }),
            ..Econ::default()
        };
        assert_eq!(
            expand(Role::Housing, &ctx(&e, &cal, 600), &BTreeSet::new())[0]
                .verb
                .as_str(),
            "pay_rent"
        );
        assert_eq!(
            expand(Role::Sleep, &ctx(&e, &cal, 600), &BTreeSet::new())[0]
                .args
                .minutes,
            Some(400)
        );
        let mut r = BTreeSet::new();
        r.insert(vkey("wash"));
        assert!(expand(Role::Wash, &ctx(&e, &cal, 600), &r).is_empty());
    }
}
