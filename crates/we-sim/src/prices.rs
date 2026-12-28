//! What the people of a site pay: one price for the verb, the planner, the background day and the folds.
use crate::events::SimEvent;
use crate::oracles::{PolityUnavailable, WorldOracles};
use crate::state::WorldState;
use we_core::id::SiteId;
use we_core::time::Instant;
use we_mind::person::money::SitePrices;

/// The market price of grain at a site in a timeline year. Ok(None) = this world has no market of grain (no
/// society model, or one that does not know prices): every year is then a normal one.
fn market(or: &WorldOracles, site: SiteId, year: i64) -> Result<Option<f64>, PolityUnavailable> {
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
    let market = market(or, site, at.year()).ok().flatten().unwrap_or(1.0);
    Some(if shock > 1.0 {
        market.max(shock)
    } else {
        market
    })
}

/// The prices of a site at `at`. None = no such site.
pub fn site_prices(
    st: &WorldState,
    or: &WorldOracles,
    site: SiteId,
    at: Instant,
) -> Option<SitePrices> {
    Some(SitePrices {
        ref_income: st.sites.get(site)?.ref_income,
        grain: grain_price(st, or, site, at)?,
    })
}

/// The mean prices of a stretch of years nobody lives day by day (the sampled part of a fold): the mean of
/// the market over the timeline years it touches. The shocks open at its start are left out: they last
/// months, and one price for the whole stretch would carry them over all the years.
pub fn mean_prices(
    st: &WorldState,
    or: &WorldOracles,
    site: SiteId,
    from: Instant,
    to: Instant,
) -> Option<SitePrices> {
    let ref_income = st.sites.get(site)?.ref_income;
    if let Some(p) = &or.polity {
        p.hear(&st.society.outside);
    }
    let (mut sum, mut n) = (0.0, 0u32);
    for year in from.year()..=to.year() {
        if let Ok(Some(g)) = market(or, site, year) {
            sum += g;
            n += 1;
        }
    }
    let grain = if n > 0 { sum / f64::from(n) } else { 1.0 };
    Some(SitePrices { ref_income, grain })
}

/// The gap of a year whose market cannot be read. The log keeps a gap once per site and reason.
pub fn market_gap(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    at: Instant,
) -> Option<SimEvent> {
    let why = market(or, site, at.year()).err()?;
    st.gap("sim.prices.market_unavailable", format!("{site:?}: {why}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::action::{self, NoExecutor};
    use crate::daily::DailySystem;
    use crate::oracles::{PolityFacts, PolityOracle};
    use crate::tests::{oracles, req, site_a, with_args, world};
    use std::collections::BTreeMap;
    use std::sync::Arc;
    use we_contracts::keys::PolityId;
    use we_core::id::PersonId;
    use we_core::sched::Lod;
    use we_core::time::{LocalDay, MINUTES_PER_YEAR};
    use we_core::units::Money;
    use we_hazards::local as hz;
    use we_mind::person::money::{good, goods, unit_price, Stock};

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
        econ.dues.clear();
        econ.wallet.cash = Money(cash);
    }

    fn cash(st: &WorldState, who: PersonId) -> i64 {
        st.people.get(who).expect("person").econ.wallet.cash.0
    }

    fn groceries(p: SitePrices) -> i64 {
        unit_price(&good(goods::GROCERIES), p).expect("price").0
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
        let ev = DailySystem::Economy.run(st, or, site_a(), day, clock.day_start(day));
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
        for (market, shock, grain, two) in [
            (Some(1.88), None, 1.88, 102),
            (Some(1.88), Some(3.1748), 3.1748, 144),
            (Some(4.0), Some(3.1748), 4.0, 168),
            (Some(0.7), None, 0.7, 66),
            (None, None, 1.0, 78),
        ] {
            let or = market.map_or_else(|| oracles(false), |g| with_market(&[(0, g)]));
            let (mut st, _) = alone(&or, 0);
            if let Some(f) = shock {
                drought(&mut st, f);
            }
            let p = site_prices(&st, &or, site_a(), st.now).expect("prices");
            assert_eq!(p.grain, grain, "{market:?} {shock:?}");
            assert_eq!(2 * groceries(p), two, "{market:?} {shock:?}");
        }
    }

    #[test]
    fn a_drought_is_paid_on_screen() {
        let or = oracles(false);
        for (coins, bought) in [(360, true), (359, false)] {
            let (mut st, me) = alone(&or, coins);
            drought(&mut st, 10.0794);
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
                assert_eq!(v.cost.as_ref().map(|c| c.money), Some(Money(360)), "{v:?}");
            }
            let (out, _) = action::run(&mut st, &or, &mut NoExecutor, &buy, None);
            assert_eq!(out.done, bought, "{:?}", out.verdict);
            let stock = st
                .people
                .get(me)
                .expect("me")
                .econ
                .stock
                .count(&good(goods::GROCERIES));
            assert_eq!(
                (cash(&st, me), stock),
                if bought { (0, 2) } else { (359, 0) }
            );
            if !bought {
                assert_eq!(out.code().map(|c| c.as_str()), Some("cost.money"));
            }
        }
    }

    #[test]
    fn a_drought_is_paid_off_screen_and_the_poor_go_hungry() {
        let or = oracles(false);
        for (shock, coins, meals, left) in [
            (None, 179, 3, 101),
            (Some(10.0794), 179, 0, 179),
            (Some(10.0794), 360, 3, 0),
        ] {
            let (mut st, me) = alone(&or, coins);
            st.sites.get_mut(site_a()).expect("site").lod = Lod::Background;
            if let Some(f) = shock {
                drought(&mut st, f);
            }
            let day = LocalDay(st.clock_of(me).local(st.now).day.0 + 2);
            let (had, _) = live(&mut st, &or, me, day);
            assert_eq!(
                (had, cash(&st, me)),
                (vec![meals], left),
                "{shock:?} {coins}"
            );
        }
    }

    /// A day is paid at the prices of the year it began in.
    #[test]
    fn the_day_across_new_year_costs_what_it_did_when_it_began() {
        let or = with_market(&[(0, 1.0), (1, 10.0794)]);
        let (mut st, me) = alone(&or, 360);
        st.sites.get_mut(site_a()).expect("site").lod = Lod::Background;
        let new_year = st
            .clock_of(me)
            .local(Instant::at_minute(MINUTES_PER_YEAR))
            .day;
        live(&mut st, &or, me, LocalDay(new_year.0 + 1));
        assert_eq!(cash(&st, me), 282);
        purse(&mut st, me, 360);
        live(&mut st, &or, me, LocalDay(new_year.0 + 2));
        assert_eq!(cash(&st, me), 0);
    }

    #[test]
    fn a_long_fold_pays_the_mean_of_its_years() {
        let or = with_market(&[(0, 1.0), (1, 3.0)]);
        let (mut st, _) = alone(&or, 0);
        let (from, to) = (st.now, Instant::at_minute(MINUTES_PER_YEAR + 10));
        for shock in [None, Some(10.0794)] {
            if let Some(f) = shock {
                drought(&mut st, f);
            }
            let p = mean_prices(&st, &or, site_a(), from, to).expect("prices");
            assert_eq!((p.grain, groceries(p)), (2.0, 54), "{shock:?}");
        }
        let spent = |grain: f64| {
            let or = with_market(&[(0, grain)]);
            let (mut st, me) = alone(&or, 50_000);
            st.sites.get_mut(site_a()).expect("site").lod = Lod::Background;
            let clock = st.clock_of(me);
            let first = clock.local(st.now).day.0 + 2;
            crate::daily::sampled_economy(
                &mut st,
                &or,
                site_a(),
                LocalDay(first),
                70,
                clock.day_start(LocalDay(first + 69)),
                &Default::default(),
            );
            50_000 - cash(&st, me)
        };
        let (normal, dear) = (spent(1.0), spent(10.0794));
        assert!(
            normal > 0 && dear > normal,
            "{dear} in a dearth, {normal} in a normal year"
        );
    }

    #[test]
    fn a_market_that_cannot_be_read_is_a_gap() {
        let or = with_market(&[]);
        let (mut st, me) = alone(&or, 1000);
        st.sites.get_mut(site_a()).expect("site").lod = Lod::Background;
        let p = site_prices(&st, &or, site_a(), st.now).expect("prices");
        assert_eq!(2 * groceries(p), 78, "the price of a normal year");
        let day = st.clock_of(me).local(st.now).day.0;
        let mut gaps = 0;
        for d in [day + 2, day + 3] {
            let (_, ev) = live(&mut st, &or, me, LocalDay(d));
            gaps += ev.iter().filter(|e| matches!(e, SimEvent::Gap { code } if code.starts_with("sim.prices.market_unavailable"))).count();
        }
        assert_eq!(gaps, 1, "once for the site");
    }
}
