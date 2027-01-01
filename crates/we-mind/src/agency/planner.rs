//! [NEW] s07 8.2: the needs-to-goals planner. When the chosen role cannot be satisfied directly it expands
//! one level (bounded depth 2): Eat -> `meals`: eat what is ready, else cook, else buy food if the shop is
//! open and cash and stall allow, else eat out if the cafe is open. Housing -> pay_rent. Drink, Wash, Sleep, Work,
//! Rest, Talk map to their verb. Care -> go to a healer, else bandage himself; who bleeds binds or
//! presses the wound first. Help -> bandage or press who bleeds, tend who lies unconscious. Deterministic: the expansion order is fixed and refused verbs are
//! skipped. Fixes s07 7.11 (cook, buy and pay were never chosen).

use crate::agency::choose::HelpNeed;
use crate::agency::schedule::Light;
use crate::agency::schedule::Role;
use crate::person::money::{food_price, grams_for, rent_owed, SitePrices};
use crate::person::verbs::{
    eat_out_price, in_store, is_open, shop_grams, verb, vkey, EatWhere, OpenKind, VerbArgs,
};
use crate::person::Econ;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use we_body::signs::WoundNeed;
use we_contracts::keys::{GoodId, SpecKey, VerbKey};
use we_contracts::larder::market;
use we_contracts::makeup;
use we_core::time::LocalDay;

/// \[NEW\] Dress a wound, his own or another's.
pub const BANDAGE: &str = "bandage";
/// \[NEW\] Go to a healer.
pub const SEEK_CARE: &str = "seek_care";
/// \[NEW\] Keep hands on the bleeding wounds, his own or another's.
pub const PRESS: &str = "press";
/// \[NEW\] Take off a tourniquet nothing would bleed behind any more, before the limb dies of it.
pub const RELEASE_TOURNIQUET: &str = "release_tourniquet";
/// \[NEW\] Walk to a place: to who cried for help, or to the healer to fetch him.
pub const GO_TO_PLACE: &str = "go_to_place";
/// \[NEW\] Stay with somebody unconscious and see to him.
pub const TEND: &str = "tend";

/// \[NEW\] What lies on the stall of his settlement and is not rotten.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Stall {
    /// Grams of each food.
    pub grams: BTreeMap<SpecKey, u32>,
    /// Energy of it all; a cookshop makes its dish out of it.
    pub kcal: f64,
    /// When it does not feed everybody for a day: what his household gets of it.
    pub share_kcal: Option<f64>,
}

/// What the planner reads.
#[derive(Clone, Debug)]
pub struct PlanCtx<'a> {
    pub econ: &'a Econ,
    /// The prices he will pay.
    pub prices: SitePrices,
    pub day: LocalDay,
    pub minute: u32,
    pub day_minutes: u32,
    /// \[NEW\] The part of the day the sun is up in: shops keep it.
    pub light: Light,
    /// \[NEW\] His kind never cooked: it eats raw what others put over the fire (`verbs::ready_for`).
    pub raw: bool,
    /// Minutes until the wake time (for the length of a sleep), local minutes.
    pub to_wake: Option<u32>,
    /// Minutes until the shift ends (for the length of work), local minutes.
    pub to_shift_end: Option<u32>,
    /// \[NEW\] The state of his own wounds.
    pub wound: WoundNeed,
    /// \[NEW\] He bleeds, dressed or not.
    pub bleeds: bool,
    /// \[NEW\] There is a healer he can go to; for who bleeds: one he reaches before he faints.
    pub healer: bool,
    /// \[NEW\] What the person he would help needs.
    pub help: Option<HelpNeed>,
    /// \[NEW\] A full sleep of his age, local minutes (`schedule::sleep_len`).
    pub sleep_min: u32,
    /// \[NEW\] The stall; None = not known.
    pub stall: Option<&'a Stall>,
    /// \[NEW\] What he eats at a meal, kcal.
    pub meal_kcal: f64,
    /// \[NEW\] Somebody of his household cooks now or has gone to buy food: he waits for it.
    pub coming: bool,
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

/// \[NEW\] \[unverified\] Less than this part of a meal nobody goes shopping for, or puts before a meal he can pay for.
const LEAST_PART: f64 = 0.25;

/// \[NEW\] What he buys to eat, for the days until the next trip as far as his money and the stall go: the ware people buy
/// most of; when his money does not do for that, the one that feeds him cheapest.
fn food_to_buy(
    cash: i64,
    prices: SitePrices,
    stall: Option<&Stall>,
    meal: f64,
    day_min: f64,
) -> Option<VerbArgs> {
    let data = market();
    // What lies there, by the energy in it; unseen, what is sold as a rule.
    let there: Vec<(&SpecKey, f64)> = match stall {
        Some(s) => {
            let kcal = |(k, g): (&SpecKey, &u32)| makeup::kcal_per_kg(k.as_str()) * f64::from(*g);
            s.grams.iter().map(|w| (w.0, kcal(w))).collect()
        }
        None => data.sells.iter().map(|(k, w)| (k, w.share)).collect(),
    };
    // Every ware for the same energy, so its price tells which is cheap.
    let mut wares: Vec<(&SpecKey, f64, u32, i64)> = there
        .into_iter()
        .filter_map(|(spec, share)| {
            let full = shop_grams(spec, meal, day_min)?;
            Some((spec, share, full, food_price(spec, full, prices).ok()?.0))
        })
        .collect();
    wares.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(b.0)));
    if wares.first().is_some_and(|w| w.3 > cash) {
        wares.sort_by(|a, b| a.3.cmp(&b.3).then_with(|| a.0.cmp(b.0)));
    }
    let bags: Vec<(&SpecKey, u32, f64)> = wares
        .into_iter()
        .filter_map(|(spec, _, full, price)| {
            // The price goes with the weight.
            let paid = if cash >= price {
                full
            } else {
                u32::try_from(i128::from(full) * i128::from(cash.max(0)) / i128::from(price))
                    .ok()?
            };
            let there = stall.map_or(u32::MAX, |s| s.grams.get(spec).copied().unwrap_or(0));
            let share = stall
                .and_then(|s| s.share_kcal)
                .and_then(|kcal| grams_for(spec, kcal.max(meal)))
                .unwrap_or(u32::MAX);
            let grams = paid.min(there).min(share);
            let kcal = makeup::kcal_per_kg(spec.as_str()) * f64::from(grams) / 1000.0;
            (grams > 0 && kcal >= LEAST_PART * meal).then_some((spec, grams, kcal))
        })
        .collect();
    let (spec, grams, _) = bags
        .iter()
        .find(|b| b.2 + 1.0 >= meal)
        .or_else(|| bags.iter().max_by(|a, b| a.2.total_cmp(&b.2)))?;
    Some(VerbArgs {
        good: Some(GoodId::new(spec.as_str()).ok()?),
        grams: Some(*grams),
        ..VerbArgs::default()
    })
}

/// \[NEW\] The ways to a meal, best first: what is ready, what he can cook, what he can buy, a cookshop; remnants that
/// make no meal when nothing better is to be had, and rotten food last of all.
fn meals(ctx: &PlanCtx<'_>, shop: bool, cafe: bool) -> Vec<Step> {
    let e = ctx.econ;
    let meal = ctx.meal_kcal;
    // Who eats it raw has it ready.
    let store = |bad: bool| {
        let (done, raw) = (
            in_store(&e.larder, false, bad),
            in_store(&e.larder, true, bad),
        );
        if ctx.raw {
            (done + raw, 0.0)
        } else {
            (done, raw)
        }
    };
    let (cooked, raw) = store(false);
    let eat = || step(verb::EAT, VerbArgs::default(), 1);
    let cook = || step(verb::COOK, VerbArgs::default(), 2);
    let mut out = Vec::new();
    if cooked >= meal {
        out.push(eat());
    }
    if ctx.coming {
        return out;
    }
    if raw > 0.0 && raw + cooked >= meal {
        out.push(cook());
    }
    if shop {
        let day_min = f64::from(ctx.day_minutes);
        let args = food_to_buy(e.wallet.cash.0, ctx.prices, ctx.stall, meal, day_min);
        out.extend(args.map(|args| step(verb::BUY, args, 2)));
    }
    let remnants = |out: &mut Vec<Step>| {
        if cooked > 0.0 && cooked < meal {
            out.push(eat());
        }
        if raw > 0.0 && raw + cooked < meal {
            out.push(cook());
        }
    };
    let some = raw + cooked >= LEAST_PART * meal;
    if some {
        remnants(&mut out);
    }
    if cafe
        && eat_out_price(ctx.prices, meal).is_ok_and(|m| e.wallet.cash >= m)
        && ctx.stall.is_none_or(|s| s.kcal >= meal)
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
    if !some {
        remnants(&mut out);
    }
    if cooked + raw <= 0.0 {
        let (cooked, raw) = store(true);
        if cooked > 0.0 {
            out.push(eat());
        }
        if raw > 0.0 {
            out.push(cook());
        }
    }
    out
}

/// Candidate steps for a role, best first (refused verbs removed).
pub fn expand(role: Role, ctx: &PlanCtx<'_>, refused: &BTreeSet<VerbKey>) -> Vec<Step> {
    let e = ctx.econ;
    let mut out = Vec::new();
    let open = |k| is_open(k, ctx.minute, ctx.day_minutes, e.job.as_ref(), ctx.light);
    match role {
        Role::Eat => out = meals(ctx, open(OpenKind::Shop), open(OpenKind::Cafe)),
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
            let own = ctx.sleep_min;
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
            let now = ctx.wound == WoundNeed::Bleeding;
            // Who bleeds binds the wound first; without cloth he goes, his hand on it, to a healer he can reach in
            // time, else he presses it where he is. A dressed wound that still bleeds is only pressed.
            if now {
                out.push(step(BANDAGE, VerbArgs::default(), 1));
            }
            if ctx.healer && (now || (!ctx.bleeds && ctx.wound == WoundNeed::Open)) {
                out.push(step(SEEK_CARE, VerbArgs::default(), 1));
            }
            if ctx.bleeds {
                out.push(step(PRESS, VerbArgs::default(), 1));
            }
            if !now && ctx.wound == WoundNeed::Open {
                out.push(step(BANDAGE, VerbArgs::default(), 1));
            }
            if ctx.wound == WoundNeed::Tourniquet {
                out.push(step(RELEASE_TOURNIQUET, VerbArgs::default(), 1));
            }
        }
        Role::Help => {
            let verbs = ctx.help.map_or(&[][..], help_verbs);
            out.extend(verbs.iter().map(|v| step(v, VerbArgs::default(), 1)));
        }
    }
    // Eating out is refused apart from eating at home (refusal_key).
    out.retain(|s| !refused.contains(&refusal_key(s)));
    out
}

/// \[NEW\] What one does for somebody in this need, the best first; the next one when that cannot be done.
pub fn help_verbs(need: HelpNeed) -> &'static [&'static str] {
    match need {
        HelpNeed::Down | HelpNeed::Labour => &[TEND],
        HelpNeed::Tourniquet => &[RELEASE_TOURNIQUET],
        HelpNeed::Open => &[BANDAGE],
        HelpNeed::Bleeding => &[BANDAGE, PRESS],
    }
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
    use crate::person::fixtures::{larder, spec};
    use crate::person::money::{Home, Housing, Wallet};
    use we_body::needs::plate_kcal;
    use we_contracts::effect::Party;
    use we_core::units::Money;

    fn ctx(e: &Econ, minute: u32) -> PlanCtx<'_> {
        PlanCtx {
            econ: e,
            prices: SitePrices::normal(Money(9000)),
            day: LocalDay(20),
            minute,
            day_minutes: 1440,
            light: crate::agency::schedule::EVEN_LIGHT,
            raw: false,
            to_wake: Some(400),
            to_shift_end: None,
            wound: WoundNeed::None,
            bleeds: false,
            healer: false,
            help: None,
            sleep_min: 480,
            stall: None,
            meal_kcal: plate_kcal(),
            coming: false,
        }
    }

    #[test]
    fn eat_chain() {
        let mut e = Econ {
            wallet: Wallet { cash: Money(1000) },
            larder: larder(&[("portion", 1400.0), ("groceries", 2100.0)]),
            ..Econ::default()
        };
        let none = BTreeSet::new();
        assert_eq!(
            expand(Role::Eat, &ctx(&e, 600), &none)[0].verb.as_str(),
            "eat"
        );
        e.larder = larder(&[("groceries", 2100.0)]);
        assert_eq!(
            expand(Role::Eat, &ctx(&e, 600), &none)[0].verb.as_str(),
            "cook"
        );
        e.larder = larder(&[]);
        let s = expand(Role::Eat, &ctx(&e, 600), &none);
        assert_eq!(s[0].verb.as_str(), "buy");
        assert_eq!(s[1].args.where_, Some(EatWhere::Out));
        let night = expand(Role::Eat, &ctx(&e, 60), &none);
        assert!(night.is_empty());
        let mut r = BTreeSet::new();
        r.insert(vkey("buy"));
        let s = expand(Role::Eat, &ctx(&e, 600), &r);
        assert_eq!(refusal_key(&s[0]).as_str(), "eat_out");
        r.insert(vkey("eat_out"));
        assert!(expand(Role::Eat, &ctx(&e, 600), &r).is_empty());
        e.wallet.cash = Money(0);
        assert!(expand(Role::Eat, &ctx(&e, 600), &none).is_empty());
    }

    #[test]
    fn the_planner_knows_the_price_it_will_pay() {
        let dear = SitePrices {
            ref_income: Money(9000),
            food: 10.0,
            dear: Default::default(),
        };
        let steps = |cash: i64| {
            let e = Econ {
                wallet: Wallet { cash: Money(cash) },
                ..Econ::default()
            };
            let c = PlanCtx {
                prices: dear,
                ..ctx(&e, 600)
            };
            expand(Role::Eat, &c, &BTreeSet::new())
        };
        let two_days = shop_grams(&spec("groceries"), plate_kcal(), 1440.0).unwrap();
        let all = food_price(&spec("groceries"), two_days, dear).unwrap().0;
        let out = eat_out_price(dear, plate_kcal()).unwrap().0;
        let s = steps(all);
        assert_eq!(
            (s[0].args.good.as_ref().map(GoodId::as_str), s[0].args.grams),
            (
                Some("groceries"),
                shop_grams(&spec("groceries"), plate_kcal(), 1440.0)
            )
        );
        // Who cannot pay for that buys the cheaper ware, as much of it as he can pay for.
        let s = steps(all / 2);
        assert_eq!(s[0].args.good.as_ref().map(GoodId::as_str), Some("grain"));
        let paid = food_price(&spec("grain"), s[0].args.grams.unwrap(), dear).unwrap();
        assert!(paid.0 <= all / 2 && paid.0 * 10 > all / 2 * 9, "{paid:?}");
        assert_eq!(s[1].args.where_, Some(EatWhere::Out));
        assert!(steps(out - 1)
            .iter()
            .all(|s| s.args.where_ != Some(EatWhere::Out)));
        assert!(steps(0).is_empty());
    }

    /// One pot and one errand feed a household: who is hungry meanwhile eats what is ready or waits.
    #[test]
    fn nobody_cooks_or_buys_beside_who_does_it_already() {
        let steps = |ready: &str, coming: bool| {
            let e = Econ {
                wallet: Wallet { cash: Money(1000) },
                larder: larder(&[(ready, 2100.0)]),
                ..Econ::default()
            };
            let c = PlanCtx {
                coming,
                ..ctx(&e, 600)
            };
            expand(Role::Eat, &c, &BTreeSet::new())
                .into_iter()
                .map(|s| s.verb.as_str().to_string())
                .collect::<Vec<_>>()
        };
        assert!(steps("groceries", false).contains(&"cook".to_string()));
        assert!(steps("groceries", true).is_empty());
        assert_eq!(steps("portion", true), ["eat"]);
    }

    /// What lies in the larder is a meal for a small eater and none for a large one.
    #[test]
    fn a_meal_is_of_the_size_of_the_eater() {
        let e = Econ {
            larder: larder(&[("portion", 600.0)]),
            wallet: Wallet { cash: Money(1000) },
            ..Econ::default()
        };
        let first = |meal_kcal: f64| {
            let c = PlanCtx {
                meal_kcal,
                ..ctx(&e, 600)
            };
            let s = expand(Role::Eat, &c, &BTreeSet::new());
            (s[0].verb.as_str().to_string(), s[0].args.grams)
        };
        assert_eq!(first(100.0).0, "eat");
        let (verb, large) = first(1500.0);
        assert_eq!(verb, "buy");
        assert!(large > first(700.0).1);
    }

    #[test]
    fn care_first_binds_what_bleeds() {
        let e = Econ::default();
        let verbs =
            |role: Role, wound: WoundNeed, healer: bool, help: Option<HelpNeed>| -> Vec<String> {
                let c = PlanCtx {
                    wound,
                    healer,
                    help,
                    ..ctx(&e, 600)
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
            [BANDAGE, SEEK_CARE],
            "without cloth he goes to the healer, his hand on it"
        );
        assert_eq!(
            verbs(Role::Care, WoundNeed::Bleeding, false, None),
            [BANDAGE]
        );
        assert_eq!(verbs(Role::Care, WoundNeed::Open, false, None), [BANDAGE]);
        assert_eq!(
            verbs(Role::Help, WoundNeed::None, true, Some(HelpNeed::Down)),
            [TEND]
        );
        assert_eq!(
            verbs(Role::Help, WoundNeed::None, true, Some(HelpNeed::Bleeding)),
            [BANDAGE, PRESS]
        );
        assert!(verbs(Role::Help, WoundNeed::None, true, None).is_empty());
    }

    #[test]
    fn housing_and_direct() {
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
            expand(Role::Housing, &ctx(&e, 600), &BTreeSet::new())[0]
                .verb
                .as_str(),
            "pay_rent"
        );
        assert_eq!(
            expand(Role::Sleep, &ctx(&e, 600), &BTreeSet::new())[0]
                .args
                .minutes,
            Some(400)
        );
        let mut r = BTreeSet::new();
        r.insert(vkey("wash"));
        assert!(expand(Role::Wash, &ctx(&e, 600), &r).is_empty());
    }
}
