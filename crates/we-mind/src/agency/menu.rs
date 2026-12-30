//! [NEW] s07 8.6: the daily action menu. Every selectable verb with its role, its plan (minutes, cost,
//! opening) and the first resource law that refuses it now, so a controller (scripted AI, RL, human)
//! sees the same options and costs the built-in brain does. Ordered by verb id.

use crate::agency::schedule::Role;
use crate::person::money::{good, goods};
use crate::person::verbs::{precheck, shop_grams, OpenCtx, ResourceLaw, VerbArgs, VerbPlan};
use crate::person::Econ;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use we_contracts::keys::{GoodId, VerbKey};
use we_contracts::larder::market;

/// One menu row.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MenuEntry {
    pub verb: VerbKey,
    pub role: Role,
    pub args: VerbArgs,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<VerbPlan>,
    /// Why it is not available now (None = available).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refused: Option<ResourceLaw>,
}

/// The menu: each verb with default args (and the extra eat-out row and a row for every ware).
pub fn action_menu(
    verbs: &BTreeMap<VerbKey, Role>,
    econ: Option<&Econ>,
    exhausted: u8,
    ctx: &OpenCtx<'_>,
) -> Vec<MenuEntry> {
    let mut rows = Vec::new();
    for (verb, role) in verbs {
        let mut variants = vec![VerbArgs::default()];
        match verb.as_str() {
            "eat" => variants.push(VerbArgs {
                where_: Some(crate::person::verbs::EatWhere::Out),
                ..VerbArgs::default()
            }),
            "buy" => {
                // Food by the weight of one trip, the rest by the piece.
                variants = market()
                    .sells
                    .keys()
                    .filter_map(|spec| {
                        Some(VerbArgs {
                            good: Some(GoodId::new(spec.as_str()).ok()?),
                            grams: Some(shop_grams(
                                spec,
                                ctx.meal_kcal,
                                f64::from(ctx.day_minutes),
                            )?),
                            ..VerbArgs::default()
                        })
                    })
                    .chain([goods::SOAP, goods::WATER].map(|g| VerbArgs {
                        good: Some(good(g)),
                        count: Some(1),
                        ..VerbArgs::default()
                    }))
                    .collect();
            }
            _ => {}
        }
        for args in variants {
            let r = precheck(verb, &args, econ, exhausted, ctx);
            let (plan, refused) = match r {
                Ok(p) => (Some(p), None),
                Err(l) => (None, Some(l)),
            };
            rows.push(MenuEntry {
                verb: verb.clone(),
                role: *role,
                args,
                plan,
                refused,
            });
        }
    }
    rows
}

/// Only the available rows.
pub fn available(menu: &[MenuEntry]) -> Vec<&MenuEntry> {
    menu.iter().filter(|m| m.refused.is_none()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agency::queue::default_verbs;
    use crate::person::fixtures::{larder, SITE};
    use crate::person::money::{SitePrices, Wallet};
    use crate::person::work::WeekCalendar;
    use we_body::needs::plate_kcal;
    use we_core::id::PersonId;
    use we_core::time::LocalDay;
    use we_core::units::Money;

    #[test]
    fn menu_rows() {
        let cal = WeekCalendar { offset: 0 };
        let e = Econ {
            wallet: Wallet { cash: Money(500) },
            larder: larder(&[("groceries", 4200.0), ("portion", 1400.0)]),
            ..Econ::default()
        };
        let ctx = OpenCtx {
            who: PersonId(1),
            site: Some(SITE),
            minute: 600,
            day_minutes: 1440,
            day: LocalDay(0),
            cal: &cal,
            prices: SitePrices::normal(Money(9000)),
            meal_kcal: plate_kcal(),
        };
        let m = action_menu(&default_verbs(true), Some(&e), 0, &ctx);
        assert_eq!(m, action_menu(&default_verbs(true), Some(&e), 0, &ctx));
        let av = available(&m);
        assert!(av.iter().any(|r| r.verb.as_str() == "cook"));
        assert!(av.iter().any(|r| r.verb.as_str() == "buy"));
        assert!(m
            .iter()
            .any(|r| r.verb.as_str() == "work" && r.refused == Some(ResourceLaw::PlaceClosed)));
        assert!(m
            .iter()
            .any(|r| r.verb.as_str() == "pay_rent" && r.refused == Some(ResourceLaw::ArgsValue)));
        let none = action_menu(&default_verbs(true), None, 0, &ctx);
        assert!(none
            .iter()
            .all(|r| r.refused == Some(ResourceLaw::ActorEcon)));
    }
}
