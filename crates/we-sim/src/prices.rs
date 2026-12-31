//! What the people of a site pay: one price for the verb, the planner, the background day and the folds; and who is paid.
//! What they give for food, wares, a rent or a repair comes into the till of the settlement (`till`), and out of it come
//! the wages of all who work for it: it pays no more than it holds.
use crate::events::SimEvent;
use crate::oracles::{PolityUnavailable, WorldOracles};
use crate::state::WorldState;
use std::collections::BTreeMap;
use we_contracts::effect::{Effect, FoodAt, Party};
use we_contracts::larder::market;
use we_contracts::makeup;
use we_core::id::{PersonId, SiteId};
use we_core::math;
use we_core::time::Instant;
use we_core::units::Money;
use we_hazards::local::HazardParams;
use we_mind::person::money::{main_ware, SitePrices};
use we_mind::person::trades::work_in_kg;
use we_mind::person::work::{Job, PayMeans};

/// The market price of grain at a site in a timeline year. Ok(None) = this world has no market of grain (no
/// society model, or one that does not know prices): every year is then a normal one.
fn grain_market(
    or: &WorldOracles,
    site: SiteId,
    year: i64,
) -> Result<Option<f64>, PolityUnavailable> {
    or.polity
        .as_ref()
        .map_or(Ok(None), |p| p.site_grain(site, year))
}

/// Grain price of a site at `at` against a normal year: the market of the year, or the open shock when that is
/// larger. Never their product: the same bad harvest counts once. A market that cannot be read counts as
/// normal, which `market_gap` reports. None = no such site.
pub fn grain_price(st: &WorldState, or: &WorldOracles, site: SiteId, at: Instant) -> Option<f64> {
    st.sites.get(site)?;
    // The market steps a year with the battles and fines of the running world, so it hears of them first.
    if let Some(p) = &or.polity {
        p.hear(&st.society.outside);
    }
    let shock = crate::hazards::grain_price_factor(st, site, at);
    let market = grain_market(or, site, at.year())
        .ok()
        .flatten()
        .unwrap_or(1.0);
    Some(if shock > 1.0 {
        market.max(shock)
    } else {
        market
    })
}

/// [NEW] The part of the energy of the food people buy that is starch: what a bad harvest of grain takes away.
fn starch_part() -> f64 {
    static PART: std::sync::OnceLock<f64> = std::sync::OnceLock::new();
    *PART.get_or_init(|| {
        let of = |kind: &str| makeup::data().energy_kcal_kg.get(kind).copied();
        let sells = market().sells.iter().filter_map(|(spec, ware)| {
            let row = makeup::of(spec.as_str())?;
            let starch = row.of.get("starch").copied().unwrap_or(0.0) * of("starch")?;
            Some(ware.share * starch / makeup::kcal_per_kg(spec.as_str()))
        });
        sells.sum()
    })
}

/// \[NEW\] Food there is when so much of the usual grain grows: the other food is there as ever.
pub(crate) fn food_left(crop: f64) -> f64 {
    1.0 - starch_part() * (1.0 - crop)
}

/// [NEW] Food there is at a price of grain, against what everybody needs (1), and what a kcal of it costs then against the
/// work in it. At that price people get so much less grain (`grain_elasticity`), other food is there as ever, and by
/// the same rule the lack of the whole has its price: one harvest is not told in two ways.
pub(crate) fn food_there(or: &WorldOracles, grain: f64) -> Result<(f64, f64), String> {
    let laws = HazardParams::from_config(&or.cfg.hazards).map_err(|e| e.to_string())?;
    let e = laws.grain_elasticity;
    if !(grain > 0.0) {
        return Ok((1.0, 1.0));
    }
    let there = food_left(math::powf(grain, e));
    Ok((there, math::powf(there, 1.0 / e)))
}

/// The prices of a site at `at`. None = no such site.
pub fn site_prices(
    st: &WorldState,
    or: &WorldOracles,
    site: SiteId,
    at: Instant,
) -> Option<SitePrices> {
    let ref_income = st.sites.get(site)?.ref_income;
    // What lies in the barns and stores around is there or is not: that is the price.
    if let Some((food, dear)) = crate::trade::prices(st, site) {
        return Some(SitePrices {
            ref_income,
            food,
            dear,
        });
    }
    let grain = grain_price(st, or, site, at)?;
    Some(SitePrices {
        ref_income,
        dear: Default::default(),
        // An elasticity that cannot be read is reported with the food itself (`larder::fed_at`).
        food: food_there(or, grain).map_or(1.0, |(_, price)| price),
    })
}

/// [NEW] The purse of a settlement: of its stalls and shops, its landlords and its builders. Who works for nobody in
/// particular is paid out of it.
pub(crate) fn till(st: &WorldState, site: SiteId) -> Party {
    Party::Place(st.yard(site))
}

/// [NEW] What the hirers of a settlement have for its workers on a day of pay: each worker gets the same part of what he
/// is owed, and in kind the same part of what his household lacks.
#[derive(Default)]
pub(crate) struct Purses {
    /// Coin each hirer owes to those who were not paid yet today.
    owed: BTreeMap<Party, f64>,
    /// Where there is no coin: the food each household lacks until it goes shopping again, kcal, as far as the stall goes.
    lacks: BTreeMap<PersonId, f64>,
}

impl Purses {
    pub(crate) fn of(st: &WorldState, site: SiteId) -> Purses {
        let mut p = Purses::default();
        let mut in_kind = false;
        for job in st
            .residents(site)
            .into_iter()
            .filter_map(|id| st.people.get(id)?.econ.job.as_ref())
        {
            if job.wage.0 > 0 {
                *p.owed.entry(job.hirer).or_default() += coin_owed(job);
            }
            in_kind |= job.wage.0 <= 0 && job.owed_s > 0.0;
        }
        if in_kind {
            p.lacks = crate::larder::lack_kcal(st, site);
            let all: f64 = p.lacks.values().sum();
            let there = main_ware().map_or(0.0, |w| {
                crate::larder::grams_in(st, FoodAt::Market(site), w)
                    * makeup::kcal_per_kg(w.as_str())
                    / 1000.0
            });
            let part = if all > there { there / all } else { 1.0 };
            p.lacks.values_mut().for_each(|k| *k *= part);
        }
        p
    }

    /// What there is for this worker now.
    pub(crate) fn means(&mut self, st: &WorldState, pid: PersonId) -> PayMeans {
        let job = st.people.get(pid).and_then(|p| p.econ.job.as_ref());
        let Some(job) = job.filter(|j| j.owed_s > 0.0) else {
            return PayMeans::default();
        };
        if job.wage.0 > 0 {
            let has = match job.hirer {
                // Their books may go below zero.
                Party::Polity(_) | Party::World => f64::INFINITY,
                Party::Person(h) => st.people.get(h).map_or(0, |p| p.econ.wallet.cash.0) as f64,
                other => st.accounts.balance(other).0 as f64,
            };
            let Some(all) = self.owed.get_mut(&job.hirer) else {
                return PayMeans::default();
            };
            let coin = if has < *all {
                (has / *all).max(0.0)
            } else {
                1.0
            };
            *all -= coin_owed(job);
            return PayMeans { coin, food_kg: 0.0 };
        }
        let Some(ware) = main_ware() else {
            return PayMeans::default();
        };
        let home = crate::larder::holder(st, pid);
        let lack = self.lacks.get(&home).copied().unwrap_or(0.0);
        let mut food_kg = lack / makeup::kcal_per_kg(ware.as_str());
        if let Party::Person(_) = job.hirer {
            food_kg =
                food_kg.min(crate::larder::grams_in(st, FoodAt::Of(job.hirer), ware) / 1000.0);
        }
        let owed_kg = work_in_kg(ware).map_or(0.0, |s| job.owed_s / s);
        food_kg = food_kg.min(owed_kg);
        self.lacks
            .insert(home, lack - food_kg * makeup::kcal_per_kg(ware.as_str()));
        PayMeans { coin: 0.0, food_kg }
    }
}

/// \[NEW\] What a household has to pay with at the stalls of a settlement: its coin, and what the till, which is seller and
/// hirer at once, owes it for work. Two debts cancel, so who has no coin buys against his own work. Where there is no
/// coin a price is the seconds of work in a thing, and nothing else pays.
pub(crate) struct Counter {
    pub(crate) prices: SitePrices,
    pub(crate) coinless: bool,
    till: Party,
    cash: i64,
    /// Whom the till owes, and what a second of his work pays; the most owed first.
    owed: Vec<(PersonId, i64, f64)>,
}

impl Counter {
    /// None = no such site.
    pub(crate) fn of(
        st: &WorldState,
        or: &WorldOracles,
        site: SiteId,
        payer: PersonId,
        at: Instant,
    ) -> Option<Counter> {
        let prices = site_prices(st, or, site, at)?;
        let coinless = prices.ref_income.0 <= 0;
        let month = market().month_work_s;
        let (till, home) = (till(st, site), crate::larder::holder(st, payer));
        let mut owed: Vec<(PersonId, i64, f64)> = st
            .people
            .living()
            .filter(|(id, p)| p.core.alive && crate::larder::holder(st, *id) == home)
            .filter_map(|(id, p)| {
                let job = p.econ.job.as_ref().filter(|j| j.hirer == till)?;
                let rate = if coinless {
                    1.0
                } else {
                    job.wage.0.max(0) as f64 / month
                };
                let worth = (job.owed_s * rate).floor() as i64;
                (worth > 0).then_some((id, worth, rate))
            })
            .collect();
        owed.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        Some(Counter {
            prices: if coinless {
                SitePrices {
                    ref_income: Money(month as i64),
                    ..prices
                }
            } else {
                prices
            },
            coinless,
            till,
            cash: if coinless {
                0
            } else {
                crate::household::pooled_econ(st, payer).map_or(0, |e| e.wallet.cash.0.max(0))
            },
            owed,
        })
    }

    /// The most it can pay.
    pub(crate) fn means(&self) -> i64 {
        (self.owed.iter()).fold(self.cash, |sum, o| sum.saturating_add(o.1))
    }

    /// The rows of money for things of these prices: coin first, and what lacks is paid out of the till against the work
    /// it owes, into the purse the household pays from. With them the seconds of work that are paid by it (`settle`).
    pub(crate) fn pay(
        &self,
        st: &WorldState,
        payer: PersonId,
        amounts: &[Money],
    ) -> (Vec<Effect>, Vec<(PersonId, f64)>) {
        let me = Party::Person(payer);
        let all = amounts.iter().fold(0i64, |s, m| s.saturating_add(m.0));
        let lacks = (all - self.cash).max(0);
        let (mut left, mut worked) = (lacks, Vec::new());
        for (who, worth, rate) in &self.owed {
            let part = left.min(*worth);
            if part > 0 {
                worked.push((*who, part as f64 / rate));
                left -= part;
            }
        }
        let mut fx = Vec::new();
        if !self.coinless {
            if lacks > left {
                fx.push(Effect::Money {
                    from: self.till,
                    to: Party::Person(crate::larder::holder(st, payer)),
                    amount: Money(lacks - left),
                });
            }
            fx.extend(amounts.iter().map(|amount| Effect::Money {
                from: me,
                to: self.till,
                amount: *amount,
            }));
        }
        (fx, worked)
    }
}

/// \[NEW\] The work a purchase has paid for is owed no more.
pub(crate) fn settle(st: &mut WorldState, worked: &[(PersonId, f64)]) {
    for (who, seconds) in worked {
        if let Some(job) = st.people.get_mut(*who).and_then(|p| p.econ.job.as_mut()) {
            job.owed_s = (job.owed_s - seconds).max(0.0);
        }
    }
}

/// \[NEW\] Coin a hirer owes to all who work for him at a site.
pub(crate) fn wages_owed(st: &WorldState, site: SiteId, hirer: Party) -> f64 {
    let jobs = st
        .people
        .living()
        .filter(|(_, p)| p.core.alive && p.is_at(site));
    let jobs = jobs.filter_map(|(_, p)| p.econ.job.as_ref());
    jobs.filter(|j| j.hirer == hirer).map(coin_owed).sum()
}

/// The coin for the work a hirer has not paid yet.
fn coin_owed(job: &Job) -> f64 {
    job.owed_s * job.wage.0 as f64 / market().month_work_s
}

/// The gap of a year whose market cannot be read. The log keeps a gap once per site and reason.
pub fn market_gap(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    at: Instant,
) -> Option<SimEvent> {
    let why = grain_market(or, site, at.year()).err()?;
    st.gap("sim.prices.market_unavailable", format!("{site:?}: {why}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::action::{self, NoExecutor};
    use crate::daily::DailySystem;
    use crate::oracles::{PolityFacts, PolityOracle};
    use crate::tests::{oracles, req, site_a, with_args, world};
    use std::sync::Arc;
    use we_contracts::keys::PolityId;
    use we_contracts::keys::SpecKey;
    use we_core::sched::Lod;
    use we_core::time::{LocalDay, MINUTES_PER_YEAR};
    use we_core::units::Money;
    use we_hazards::local as hz;
    use we_mind::person::money::{food_price, Stock};

    /// The price of grain by year; a year without a row is not recorded.
    struct Market(BTreeMap<i64, f64>);
    impl PolityOracle for Market {
        fn facts(&self, _: PolityId, _: i64) -> Result<PolityFacts, PolityUnavailable> {
            Err(PolityUnavailable::NotRecorded)
        }
        fn site_guard(&self, _: SiteId, _: i64) -> Result<u64, PolityUnavailable> {
            Err(PolityUnavailable::NotRecorded)
        }
        fn site_grain(&self, _: SiteId, year: i64) -> Result<Option<f64>, PolityUnavailable> {
            self.0
                .get(&year)
                .copied()
                .map(Some)
                .ok_or(PolityUnavailable::NotRecorded)
        }
    }

    fn with_market(rows: &[(i64, f64)]) -> WorldOracles {
        let mut or = oracles(false);
        or.polity = Some(Arc::new(Market(rows.iter().copied().collect())));
        or
    }

    /// A shock of today in the hazard ledger of site A.
    fn drought(st: &mut WorldState, factor: f64) {
        let (epoch, now) = (st.epoch, st.now);
        let s = st.sites.get_mut(site_a()).expect("site");
        let since = s.ledger_minute(epoch, now);
        s.hazards.prices.insert(
            hz::Good::Grain,
            hz::PriceShock {
                good: hz::Good::Grain,
                from: factor,
                factor,
                since,
            },
        );
    }

    /// One grown-up of site A alone in the world, without work, dues and home, with `cash` coins and an empty larder.
    fn alone(or: &WorldOracles, cash: i64) -> (WorldState, PersonId) {
        let (mut st, ids) = world(5, or);
        let me = ids[2];
        for id in ids {
            let p = st.people.get_mut(id).expect("person");
            p.core.alive = id == me;
        }
        st.sites.get_mut(site_a()).expect("site").ref_income = Money(9000);
        // Nobody dies of age in the years of these tests.
        st.people.get_mut(me).expect("me").core.dies = Instant::at_minute(60 * MINUTES_PER_YEAR);
        purse(&mut st, me, cash);
        (st, me)
    }

    fn purse(st: &mut WorldState, who: PersonId, cash: i64) {
        let econ = &mut st.people.get_mut(who).expect("person").econ;
        (econ.job, econ.home, econ.stock) = (None, None, Stock::default());
        econ.larder = Default::default();
        econ.dues.clear();
        econ.wallet.cash = Money(cash);
    }

    fn cash(st: &WorldState, who: PersonId) -> i64 {
        st.people.get(who).expect("person").econ.wallet.cash.0
    }

    /// The day that ends at the midnight of `day` is lived off screen from its start: the meals he had.
    fn live(
        st: &mut WorldState,
        or: &WorldOracles,
        who: PersonId,
        day: LocalDay,
    ) -> (Vec<u32>, Vec<SimEvent>) {
        let clock = st.clock_of(who);
        st.people.get_mut(who).expect("person").cursor = clock.day_start(LocalDay(day.0 - 1));
        // The table is laid before the day is paid, as in the pipeline.
        let mut ev = DailySystem::Table.run(st, or, site_a(), day, clock.day_start(day));
        ev.extend(DailySystem::Economy.run(st, or, site_a(), day, clock.day_start(day)));
        let meals = ev
            .iter()
            .filter_map(|e| {
                if let SimEvent::Background { who: w, meals, .. } = e {
                    (*w == who).then_some(*meals)
                } else {
                    None
                }
            })
            .collect();
        (meals, ev)
    }

    /// The drought is in the market of its year and in the ledger of the site: people pay for the larger, not for both.
    #[test]
    fn one_bad_harvest_counts_once() {
        let mut last = 0.0;
        for (market, shock, grain) in [
            (Some(0.7), None, 0.7),
            (None, None, 1.0),
            (Some(1.88), None, 1.88),
            (Some(1.88), Some(3.1748), 3.1748),
            (Some(4.0), Some(3.1748), 4.0),
        ] {
            let or = market.map_or_else(|| oracles(false), |g| with_market(&[(0, g)]));
            let (mut st, _) = alone(&or, 0);
            if let Some(f) = shock {
                drought(&mut st, f);
            }
            let p = site_prices(&st, &or, site_a(), st.now).expect("prices");
            let (there, price) = food_there(&or, grain).expect("a harvest");
            assert_eq!(p.food, price, "{market:?} {shock:?}");
            // Food follows grain, but there is other food too.
            assert!(
                price > last && (price < grain) == (grain > 1.0),
                "{grain}: {price}"
            );
            assert_eq!(there < 1.0, grain > 1.0);
            last = price;
        }
    }

    #[test]
    fn a_drought_is_paid_on_screen() {
        let or = oracles(false);
        let spec = SpecKey::new("groceries").expect("spec");
        for bought in [true, false] {
            let (mut st, me) = alone(&or, 0);
            let normal = site_prices(&st, &or, site_a(), st.now).expect("prices");
            drought(&mut st, 10.0794);
            let prices = site_prices(&st, &or, site_a(), st.now).expect("prices");
            let cost = food_price(&spec, 3000, prices).expect("price").0;
            // Food is dearer by what the lack of grain makes it, less than grain itself: the other food is there as ever.
            let (_, dearer) = food_there(&or, 10.0794).expect("a harvest");
            let usual = food_price(&spec, 3000, normal).expect("price").0 as f64;
            assert!(
                dearer > 2.0 && (cost as f64 - dearer * usual).abs() <= dearer + 1.0,
                "{cost} for {usual}, {dearer} times as dear"
            );
            let coins = if bought { cost } else { cost - 1 };
            purse(&mut st, me, coins);
            crate::larder::stock(&mut st, FoodAt::Market(site_a()), &[("groceries", 30.0)]);
            let clock = st.clock_of(me);
            let shop_open = clock
                .day_start(LocalDay(clock.local(st.now).day.0 + 1))
                .saturating_add(we_core::time::Span::minutes(16 * 60));
            st.people.get_mut(me).expect("me").plan.busy_until = shop_open.minute().0;
            let buy = with_args(
                req(me, "buy"),
                serde_json::json!({"good": "groceries", "count": 2}),
            );
            let v = action::judge(&st, &or, &buy);
            if bought {
                assert_eq!(v.cost.as_ref().map(|c| c.money), Some(Money(cost)), "{v:?}");
            }
            let (out, _) = action::run(&mut st, &or, &mut NoExecutor, &buy, None);
            assert_eq!(out.done, bought, "{:?}", out.verdict);
            let grams = st.people.get(me).expect("me").econ.larder.grams(&spec);
            assert_eq!(
                (cash(&st, me), grams),
                if bought { (0, 3000) } else { (coins, 0) }
            );
            if !bought {
                assert_eq!(out.code().map(|c| c.as_str()), Some("cost.money"));
            }
        }
    }

    #[test]
    fn a_drought_is_paid_off_screen_and_the_poor_go_hungry() {
        let or = oracles(false);
        // What he lays in costs is known from the first of them. The poor has half of it: that feeds him on the cheapest
        // food (`larder::basket`), and in the drought not even on that. In a scarce year nobody lays in for days ahead, so
        // it is the price of a kcal that is compared.
        let mut dear: Vec<f64> = Vec::new();
        let mut spent: Vec<i64> = Vec::new();
        for (shock, coins, fed) in [
            (None, Some(10_000), true),
            (Some(10.0794), Some(10_000), true),
            (None, None, true),
            (Some(10.0794), None, false),
        ] {
            let coins = coins.unwrap_or_else(|| spent[0] / 2);
            let (mut st, me) = alone(&or, coins);
            st.sites.get_mut(site_a()).expect("site").lod = Lod::Background;
            if let Some(f) = shock {
                drought(&mut st, f);
            }
            let day = LocalDay(st.clock_of(me).local(st.now).day.0 + 2);
            let (had, _) = live(&mut st, &or, me, day);
            assert_eq!(had.len(), 1);
            assert_eq!(had[0] >= 3, fed, "{shock:?} {coins}: {had:?}");
            spent.push(coins - cash(&st, me));
            let p = st.people.get(me).expect("me");
            let bought = p.econ.larder.kcal(false) + f64::from(p.ext.off.kcal);
            dear.push((coins - cash(&st, me)) as f64 / bought);
        }
        assert!(
            dear[0] > 0.0 && dear[1] > 2.0 * dear[0],
            "the drought is paid: {dear:?}"
        );
    }

    /// A day is paid at the prices of the year it began in.
    #[test]
    fn the_day_across_new_year_costs_what_it_did_when_it_began() {
        let spent = |next_year: f64| {
            let or = with_market(&[(0, 1.0), (1, next_year)]);
            let (mut st, me) = alone(&or, 10_000);
            st.sites.get_mut(site_a()).expect("site").lod = Lod::Background;
            let new_year = st
                .clock_of(me)
                .local(Instant::at_minute(MINUTES_PER_YEAR))
                .day;
            [1, 2].map(|d| {
                purse(&mut st, me, 10_000);
                let fed = |st: &WorldState| {
                    let p = st.people.get(me).expect("me");
                    p.econ.larder.kcal(false) + f64::from(p.ext.off.kcal)
                };
                let before = fed(&st);
                live(&mut st, &or, me, LocalDay(new_year.0 + d));
                let coins = 10_000 - cash(&st, me);
                (coins, coins as f64 / (fed(&st) - before))
            })
        };
        let (same, dear) = (spent(1.0), spent(10.0794));
        assert!(same[0].0 > 0 && same[1].0 > 0, "{same:?}");
        assert_eq!(dear[0], same[0], "the day that began in the old year");
        // In the bad year he buys for a day and lays nothing in, so it is the price of a kcal that tells.
        assert!(dear[1].1 > 2.0 * same[1].1, "{dear:?} {same:?}");
    }

    #[test]
    fn a_market_that_cannot_be_read_is_a_gap() {
        let or = with_market(&[]);
        let (mut st, me) = alone(&or, 1000);
        st.sites.get_mut(site_a()).expect("site").lod = Lod::Background;
        let p = site_prices(&st, &or, site_a(), st.now).expect("prices");
        assert_eq!(p.food, 1.0, "the price of a normal year");
        let day = st.clock_of(me).local(st.now).day.0;
        let mut gaps = 0;
        for d in [day + 2, day + 3] {
            let (_, ev) = live(&mut st, &or, me, LocalDay(d));
            gaps += ev.iter().filter(|e| matches!(e, SimEvent::Gap { code } if code.starts_with("sim.prices.market_unavailable"))).count();
        }
        assert_eq!(gaps, 1, "once for the site");
    }
}
