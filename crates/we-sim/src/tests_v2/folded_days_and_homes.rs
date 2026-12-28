//! Tests of folded off-screen days, roof strikes, building classes of homes, and fear of people caught by a hazard.

use super::*;

/// life:WB-12 (c): the sampled part of a very long fold (beyond `ROLLUP_EXACT_DAYS`) covers
/// jobless residents as the exact part does: a dependent's sampled groceries are paid from the
/// head's purse. Jobless residents used to be skipped, so the household's cash never moved.
#[test]
pub(super) fn wb12_the_sampled_fold_charges_a_dependents_living_to_the_purse() {
    let or = oracles(true);
    let run = |child_lives: bool| -> (i64, i64, Vec<SimEvent>) {
        let (mut st, ids) = world(42, &or);
        let (head, child) = (ids[0], ids[4]);
        let home = PlaceId(900);
        for pid in [head, child] {
            place(&mut st, &or, pid, home);
            let p = st.people.get_mut(pid).expect("p");
            p.ext.home = Some(home);
            p.econ.job = None;
            p.econ.dues.clear();
            p.econ.stock = Default::default();
            if pid == child {
                p.core.relation = Some(Relation::Son);
                p.core.head = Some(head);
                p.core.alive = child_lives;
                p.econ.wallet.cash = Money(0);
            } else {
                p.econ.wallet.cash = Money(50_000);
            }
        }
        // Only the household lives at the site.
        for pid in st.residents(site_a()) {
            if pid != head && pid != child {
                st.people.get_mut(pid).expect("p").core.alive = false;
            }
        }
        let first = LocalDay(first_day(&st, site_a()) + 1);
        let to = day_end(&st, site_a(), first.0 + 69);
        let ev = crate::daily::sampled_economy(
            &mut st,
            &or,
            site_a(),
            first,
            70,
            to,
            &Default::default(),
        );
        let cash = |pid: PersonId| st.people.get(pid).expect("p").econ.wallet.cash.0;
        (50_000 - cash(head), cash(child), ev)
    };
    let (alone, _, ev_alone) = run(false);
    let (with_child, child_cash, ev) = run(true);
    for e in ev.iter().chain(&ev_alone) {
        assert!(
            !matches!(e, SimEvent::Gap { .. }),
            "every sampled share is payable: {e:?}"
        );
    }
    assert!(
        alone > 0,
        "a jobless head lives the sampled days too: it buys its food ({alone})"
    );
    assert!(
        with_child > alone,
        "the dependent's sampled living is paid from the purse: {with_child} vs head alone {alone}"
    );
    assert_eq!(child_cash, 0, "the dependent holds no cash; the head pays");
}

/// Whether it rains at `t` in `WetSpells`.
fn wet(t: Instant) -> bool {
    t.minute().0.div_euclid(1440).rem_euclid(5) < 2
}

impl WeatherOracle for WetSpells {
    fn at(&self, lat: f64, lon: f64, at: Instant) -> Option<WeatherSample> {
        Stormy.at(lat, lon, at).map(|w| WeatherSample {
            precip_mm_h: if wet(at) { 1.0 } else { 0.0 },
            ..w
        })
    }
    fn hazard_hours(
        &self,
        lat: f64,
        lon: f64,
        start: Instant,
        hours: u32,
    ) -> Option<Vec<we_hazards::local::HazardHour>> {
        let mut rows = Stormy.hazard_hours(lat, lon, start, hours)?;
        for (h, r) in rows.iter_mut().enumerate() {
            if wet(start.saturating_add(we_core::time::Span::hours(h as i64))) {
                (r.rain_mm, r.precip_mm) = (1.0, 1.0);
            }
        }
        Some(rows)
    }
    fn month_climate(
        &self,
        lat: f64,
        lon: f64,
        at: Instant,
    ) -> Option<we_hazards::local::MonthClimate> {
        Stormy.month_climate(lat, lon, at)
    }
}

/// `stormy_world` under `WetSpells` with both sites off screen. Nobody dies of age and no trees fall on
/// anybody (a fold steps only the bodies of the unwell, so a wound is not lived alike in both paths). The
/// first resident of site A bears the second a grudge: close and trust have no decay, a grudge does.
/// `len` is the length of the local day of both sites.
pub(super) fn off_screen_storms(
    seed: u64,
    max_catchup_days: u32,
    len: we_core::time::Span,
) -> (WorldState, WorldOracles) {
    use we_contracts::scales::TieScale;
    use we_core::sched::Lod;
    use we_mind::person::ties::Tie;
    let (mut st, mut or) = stormy_world(seed);
    or.weather = Some(Arc::new(WetSpells));
    or.cfg.max_catchup_days = max_catchup_days;
    for site in [site_a(), site_b()] {
        st.set_site_lod(site, Lod::Background).expect("lod");
        let s = st.sites.get_mut(site).expect("site");
        s.local_day.len = len;
        s.hazard_site.as_mut().expect("hazard site").cover = 0.0;
    }
    for (_, p) in st.people.iter_mut() {
        p.core.dies = Instant::MAX;
    }
    let ids = st.residents(site_a());
    let m = st.now.minute().0;
    let mut tie = Tie::new(0, 0, m);
    tie.sparse.insert(TieScale::Grudge, (60, m));
    st.ties.insert(ids[0], ids[1], tie);
    (st, or)
}

/// Every local day in `days` of both sites has its thunder once, stamped with an instant of that day, and
/// every weather row is stamped with the end of the day it names. Returns the days with a weather row.
pub(super) fn assert_rows_of_their_days(
    st: &WorldState,
    ev: &[(Instant, SimEvent)],
    days: std::ops::Range<i64>,
) -> Vec<(SiteId, i64)> {
    for site in [site_a(), site_b()] {
        for d in days.clone() {
            let id = format!("thunder.d{d}.all");
            let clock = st.sites.get(site).expect("site").clock(st.epoch);
            let stamps: Vec<i64> = ev.iter().filter(|(_, e)| matches!(e, SimEvent::Hazard { site: s, detail, .. } if *s == site && *detail == id)).map(|(t, _)| clock.local(*t).day.0).collect();
            assert_eq!(stamps, [d], "{site:?}: the thunder of day {d}");
        }
    }
    let mut out = Vec::new();
    for (t, e) in ev {
        if let SimEvent::Weather { site, day, .. } = e {
            assert_eq!(*t, day_end(st, *site, day.0), "{e:?}");
            out.push((*site, day.0));
        }
    }
    out
}

/// life:WB-12: a month off screen is the same month whether every day runs the whole pipeline or all of
/// them are one fold: the same weather and hazard rows on the same days, the same ties, the same cash. So it is
/// also where a local day is no whole number of minutes.
#[test]
pub(super) fn wb12_a_folded_month_is_the_month_lived_day_by_day() {
    use we_core::time::Span;
    for len in [Span::minutes(1440), Span::ms(85_364_280)] {
        a_folded_month_is_the_month_lived_day_by_day(len);
    }
}

fn a_folded_month_is_the_month_lived_day_by_day(len: we_core::time::Span) {
    use we_core::time::Span;
    const DAYS: i64 = 30;
    let start = off_screen_storms(44, 400, len).0;
    let run = |max_catchup_days: u32, steps: i64| {
        let (mut st, or) = off_screen_storms(44, max_catchup_days, len);
        let mut ev = Vec::new();
        for _ in 0..steps {
            let until = st.now.saturating_add(Span::std_days(DAYS / steps));
            ev.extend(
                crate::daily::advance_timed(&mut st, &or, &mut NoExecutor, until).expect("advance"),
            );
        }
        (st, ev)
    };
    let (daily, ev_daily) = run(400, DAYS);
    // With no day of catch-up the fold ends on the target: nothing is left for the pipeline.
    let (folded, ev_folded) = run(0, 1);
    assert_eq!(folded.now, daily.now);
    let rolled = |ev: &[(Instant, SimEvent)]| -> Vec<u32> {
        ev.iter()
            .filter_map(|(_, e)| {
                if let SimEvent::RolledUp { days, .. } = e {
                    Some(*days)
                } else {
                    None
                }
            })
            .collect()
    };
    // The local days that ended in these thirty standard ones.
    let ended = [site_a(), site_b()].map(|site| {
        let clock = start.sites.get(site).expect("site").clock(start.epoch);
        (clock.local(daily.now).day.0 - clock.local(start.now).day.0) as u32
    });
    assert_eq!(
        (rolled(&ev_daily), rolled(&ev_folded)),
        (vec![], ended.to_vec()),
        "one run is all days, the other one fold of each site"
    );

    for kind in ["sim.weather", "sim.hazard"] {
        let rows = |ev: &[(Instant, SimEvent)]| -> Vec<(Instant, SimEvent)> {
            ev.iter()
                .filter(|(_, e)| e.kind() == kind)
                .cloned()
                .collect()
        };
        assert_eq!(rows(&ev_folded), rows(&ev_daily), "{kind}");
    }
    let weather = assert_rows_of_their_days(&start, &ev_folded, 0..DAYS);
    for site in [site_a(), site_b()] {
        assert!(
            weather.iter().filter(|(s, _)| *s == site).count() >= 10,
            "{site:?}: {weather:?}"
        );
    }

    // values and anchors, also those of the fading grudge
    assert_eq!(folded.ties, daily.ties);
    for site in [site_a(), site_b()] {
        for pid in start.residents(site) {
            assert!(
                folded.ties.of(pid).any(|(_, t)| t.close > 0),
                "{pid:?} talked to somebody"
            );
        }
    }

    let cash = |st: &WorldState| -> Vec<(PersonId, i64)> {
        st.people
            .iter()
            .map(|(id, p)| (id, p.econ.wallet.cash.0))
            .collect()
    };
    assert_eq!(cash(&folded), cash(&daily));
    assert_ne!(cash(&folded), cash(&start), "the month was paid and spent");
}

/// life:WB-12, the gap it names: the folded first 330 days of a two-year skip had no weather, hazard or
/// tie at all. Each of these days has its rows now, stamped with the day and not with the end of the
/// fold, in time order, also where the first simulated days follow the fold.
#[test]
pub(super) fn wb12_the_folded_days_of_a_two_year_skip_have_weather_hazards_and_ties() {
    use we_core::time::Span;
    const FOLDED: i64 = 330;
    let start = off_screen_storms(45, FOLDED as u32, Span::minutes(1440)).0;
    let (mut st, or) = off_screen_storms(45, FOLDED as u32, Span::minutes(1440));
    // The fold ends on the grid of `max_catchup_days`: one block of the 730 days lies behind the horizon.
    let end = start.now.saturating_add(Span::std_days(FOLDED));
    let mut ev = crate::daily::fold_timed(
        &mut st,
        &or,
        start.now.saturating_add(Span::std_days(2 * 365)),
    );
    assert_eq!(st.now, end);
    let rolled: Vec<u32> = ev
        .iter()
        .filter_map(|(_, e)| {
            if let SimEvent::RolledUp { days, .. } = e {
                Some(*days)
            } else {
                None
            }
        })
        .collect();
    assert_eq!(rolled, [FOLDED as u32; 2]);

    let weather = assert_rows_of_their_days(&start, &ev, 0..FOLDED);
    for site in [site_a(), site_b()] {
        for month in 0..FOLDED / 30 {
            let n = weather
                .iter()
                .filter(|(s, d)| *s == site && d.div_euclid(30) == month)
                .count();
            assert!(n >= 10, "{site:?}: {n} weather rows in month {month}");
        }
        // The talks of a fold are not logged one by one: their result is the tie, with its last change.
        for pid in start.residents(site) {
            let talked = st.ties.of(pid).any(|(_, t)| {
                t.close > 0 && t.last_m > start.now.minute().0 && t.last_m < end.minute().0
            });
            assert!(talked, "{pid:?} talked to somebody in the fold");
        }
    }

    // The skip goes on day by day from the end of the fold, without a hole and without a day twice.
    let until = end.saturating_add(Span::std_days(3));
    ev.extend(crate::daily::advance_timed(&mut st, &or, &mut NoExecutor, until).expect("advance"));
    assert_rows_of_their_days(&start, &ev, 0..FOLDED + 3);
    assert!(
        ev.windows(2).all(|w| w[0].0 <= w[1].0),
        "the rows never go back in time"
    );
}

/// life:WB-05: the lightning roof-strike roll of a big town with a handful of materialised
/// residents is made for the disc of their plots (`sim_footprint_km`), not for the disc of the
/// whole town (110 km2 for 330 000 people at `SETTLED_PER_KM2`): the chance of a strike in a
/// thunder hour is 1 - exp(-flashes per km2 x disc area x 0.2), about 70 % for the whole-town disc
/// and about 2e-5 for the footprint of five plots. The whole-town disc is stepped beside the
/// site over the same days, weather and dice as the positive control: it does roll strikes.
#[test]
pub(super) fn wb05_roof_strikes_are_rolled_for_the_simulated_footprint() {
    use we_hazards::local as hz;
    let mut or = WorldOracles::bare();
    or.weather = Some(Arc::new(SomeThunder));
    let (mut st, _) = world(42, &or);
    {
        let s = st.sites.get_mut(site_a()).expect("site");
        s.population = 330_000;
        s.hazard_site = Some(we_hazards::local::Site::flat(we_planet::Biome::Grassland));
    }
    for (i, pid) in st.residents(site_a()).into_iter().enumerate() {
        st.people.get_mut(pid).expect("p").ext.home = Some(PlaceId(900 + i as u64));
    }
    let d0 = first_day(&st, site_a());
    // Positive control: the day stepper with the whole-town radius on the same kind of site.
    let hsite = hz::Site::flat(we_planet::Biome::Grassland);
    let (lat, lon, day_min) = st
        .sites
        .get(site_a())
        .map(|s| (s.lat, s.lon, s.day_min()))
        .expect("site");
    let clock = st.sites.get(site_a()).expect("site").clock(st.epoch);
    let tables = hz::tables_for(&hsite, f64::from(day_min));
    let dice = crate::hazards::site_dice(st.seed, site_a());
    let params = hz::HazardParams::default();
    let town_km = (330_000.0 / crate::hazards::SETTLED_PER_KM2 / core::f64::consts::PI).sqrt();
    let mut town = hz::new_state();
    let mut town_strikes = 0usize;
    let mut strikes = 0usize;
    let mut thunder_days = 0usize;
    for d in d0..d0 + 365 {
        let at = day_end(&st, site_a(), d);
        if st
            .sites
            .get(site_a())
            .expect("site")
            .clock(st.epoch)
            .day_start(LocalDay(d))
            .minute()
            .0
            .div_euclid(1440)
            % 6
            == 0
        {
            thunder_days += 1;
        }
        for e in crate::hazards::local_day(&mut st, &or, site_a(), LocalDay(d), at) {
            if matches!(&e, SimEvent::Hazard { kind, detail, .. } if kind == "event" && detail.starts_with("lightning_fire"))
            {
                strikes += 1;
            }
        }
        let start = clock.day_start(LocalDay(d));
        let rows = crate::oracles::hours_between(
            &SomeThunder,
            lat,
            lon,
            start,
            clock.day_start(LocalDay(d + 1)),
        )
        .expect("hourly rows");
        let month = SomeThunder.month_climate(lat, lon, start).expect("month");
        let evs = hz::step_day(
            &mut town,
            &hsite,
            &tables,
            &rows,
            &month,
            d,
            i64::from(day_min),
            town_km,
            &dice,
            &params,
        );
        town_strikes += evs
            .iter()
            .filter(|e| matches!(e.data, hz::HazardKind::LightningFire { .. }))
            .count();
    }
    let residents = st.residents(site_a()).len();
    assert!(thunder_days > 50, "{thunder_days} thunder days");
    // pi r^2 of the footprint is residents / SETTLED_PER_KM2 km2.
    let r = crate::hazards::sim_footprint_km(residents);
    let area = core::f64::consts::PI * r * r;
    assert!((area - residents as f64 / crate::hazards::SETTLED_PER_KM2).abs() < 1e-12);
    assert!(
        strikes * 10 < thunder_days,
        "{strikes} roof strikes rolled on {thunder_days} thunder days for {residents} residents"
    );
    // The same roll over the whole town breaks that limit by far (about 0.7 x the dry thunder days),
    // so few strikes above mean a small disc, not wet roofs or a roll that never fires.
    assert!(
        town_strikes * 3 > thunder_days,
        "the whole-town disc rolls only {town_strikes} roof strikes on {thunder_days} thunder days"
    );
}

/// spec-body-env:SPEC5-05: the daily hazard graph gives each home the building class of its
/// housing at the site's tech level, so the same storm brings down the wattle houses of a
/// stone-age village and leaves the concrete flats of a modern town standing.
#[test]
pub(super) fn spec5_05_homes_get_their_building_class() {
    use we_hazards::local::{BuildingClass, HazardEvent, HazardKind};
    use we_hazards::physics::volcano::RoofClass;
    let grass = we_hazards::local::Site::flat(we_planet::Biome::Grassland);
    assert_eq!(
        crate::hazards::building_class(we_contracts::genesis::TechTier::Modern, &grass, true),
        (BuildingClass::Concrete, RoofClass::RcOld)
    );
    assert_eq!(
        crate::hazards::building_class(we_contracts::genesis::TechTier::Industrial, &grass, false),
        (BuildingClass::Masonry, RoofClass::Sap)
    );
    let collapsed = |tech: we_contracts::genesis::TechTier, urban: bool| {
        let (mut st, or) = stormy_world(33);
        // town housing: flats at addresses with a flat number (w1 3.18.1)
        st.sites.get_mut(site_a()).expect("site").urban_share = if urban { 1.0 } else { 0.0 };
        for pid in st.residents(site_a()) {
            let p = st.people.get_mut(pid).expect("p");
            p.core.in_town = urban;
            p.ext.address = None;
        }
        crate::homes::assign(&mut st);
        for (i, pid) in st.residents(site_a()).into_iter().enumerate() {
            st.people.get_mut(pid).expect("p").ext.home = Some(PlaceId(900 + i as u64));
        }
        let d0 = first_day(&st, site_a());
        let day_min = i64::from(st.sites.get(site_a()).expect("site").day_min());
        let storm = HazardEvent {
            id: "storm.test".into(),
            day: d0,
            minute: 600,
            dur_min: 60,
            near: true,
            start: d0 * day_min + 600,
            data: HazardKind::Storm {
                gust_ms: 70.0,
                level: 4,
                trees: 0.0,
                cover: 0.0,
            },
        };
        {
            let s = st.sites.get_mut(site_a()).expect("site");
            s.tech = tech;
            s.hazards.events.push(storm);
        }
        let at = day_end(&st, site_a(), d0);
        crate::hazards::local_day(&mut st, &or, site_a(), LocalDay(d0), at)
            .iter()
            .filter(|e| matches!(e, SimEvent::Hazard { kind, detail, .. } if kind == "place_damaged" && detail.starts_with("storm.test:") && detail.ends_with(":4")))
            .count()
    };
    let (old, modern) = (
        collapsed(we_contracts::genesis::TechTier::Neolithic, false),
        collapsed(we_contracts::genesis::TechTier::Modern, true),
    );
    assert!(
        old >= 3 && modern == 0,
        "70 m/s gust: {old} stone-age houses down, {modern} modern flats down"
    );
}

/// spec-body-env:SPEC5-05 (DECISIONS 29): flat or house comes from the address of the living
/// residents, not from the share of townspeople of the site, which only decides for a place nobody lives in.
/// A modern town and a modern village hold the same flats and houses here: the class of a home
/// (`home_places`) follows the address in both, and the daily pass ruins exactly the same homes in both,
/// the brick houses by their own wind curve (about 0.62 at 70 m/s) and next to no concrete flat.
#[test]
pub(super) fn spec5_05_the_address_decides_flat_or_house_not_the_urban_flag() {
    use we_contracts::genesis::TechTier;
    use we_hazards::local::{BuildingClass, HazardEvent, HazardKind};
    // The flats and the houses of the site, and those of them the storm brought down.
    let storm = |seed: u64, urban: bool| -> (Vec<PlaceId>, Vec<PlaceId>, Vec<PlaceId>) {
        let (mut st, or) = stormy_world(seed);
        {
            let s = st.sites.get_mut(site_a()).expect("site");
            s.urban_share = if urban { 1.0 } else { 0.0 };
            s.tech = TechTier::Modern;
        }
        let (mut flats, mut houses) = (Vec::new(), Vec::new());
        for (i, pid) in st.residents(site_a()).into_iter().enumerate() {
            let home = PlaceId(900 + i as u64);
            let flat = (i % 2 == 0).then_some(1 + i as u32);
            let p = st.people.get_mut(pid).expect("p");
            p.ext.home = Some(home);
            p.ext.address = Some(Address {
                street: 0,
                house: 1 + i as u32,
                flat,
            });
            if flat.is_some() {
                flats.push(home);
            } else {
                houses.push(home);
            }
        }
        let hsite = st
            .sites
            .get(site_a())
            .and_then(|s| s.hazard_site.clone())
            .expect("hazard site");
        let places = crate::hazards::home_places(
            &st,
            or.place_graph(site_a()),
            site_a(),
            TechTier::Modern,
            &hsite,
        );
        for (homes, class) in [
            (&flats, BuildingClass::Concrete),
            (&houses, BuildingClass::Masonry),
        ] {
            for h in homes {
                assert_eq!(
                    places.iter().find(|p| p.id == *h).map(|p| p.class),
                    Some(class),
                    "urban={urban} {h:?}"
                );
            }
        }
        let d0 = first_day(&st, site_a());
        let day_min = i64::from(st.sites.get(site_a()).expect("site").day_min());
        st.sites
            .get_mut(site_a())
            .expect("site")
            .hazards
            .events
            .push(HazardEvent {
                id: "storm.test".into(),
                day: d0,
                minute: 600,
                dur_min: 60,
                near: true,
                start: d0 * day_min + 600,
                data: HazardKind::Storm {
                    gust_ms: 70.0,
                    level: 4,
                    trees: 0.0,
                    cover: 0.0,
                },
            });
        let at = day_end(&st, site_a(), d0);
        let ev = crate::hazards::local_day(&mut st, &or, site_a(), LocalDay(d0), at);
        let fell = |h: &PlaceId| {
            let want = format!("storm.test:{h:?}:4");
            ev.iter().any(|e| matches!(e, SimEvent::Hazard { kind, detail, .. } if kind == "place_damaged" && *detail == want))
        };
        let down = flats.iter().chain(&houses).copied().filter(fell).collect();
        (flats, houses, down)
    };
    let (mut flats, mut houses, mut flats_down, mut houses_down) = (0, 0, 0, 0);
    for seed in 60..80 {
        let (f, h, down) = storm(seed, false);
        assert_eq!(
            storm(seed, true).2,
            down,
            "seed {seed}: the share of townspeople changes nothing for lived-in homes"
        );
        flats += f.len();
        houses += h.len();
        flats_down += down.iter().filter(|p| f.contains(p)).count();
        houses_down += down.iter().filter(|p| h.contains(p)).count();
    }
    assert!(
        flats_down * 20 <= flats,
        "{flats_down} of {flats} concrete flats down"
    );
    assert!(
        houses_down * 3 > houses && houses_down < houses,
        "{houses_down} of {houses} brick houses down"
    );
}

/// spec-mind-perc:F4: a hazard strikes at its own minute, and a person it catches is frightened then:
/// a quake that brings the houses down and a house fire raise the fear of everyone caught who survives.
#[test]
pub(super) fn f4_a_person_caught_by_a_hazard_is_frightened() {
    use we_hazards::local::{HazardEvent, HazardKind};
    let (mut st, or) = stormy_world(34);
    let st0 = st.clone();
    let residents = st.residents(site_a());
    for (i, pid) in residents.iter().enumerate() {
        st.people.get_mut(*pid).expect("p").ext.home = Some(PlaceId(900 + i as u64));
        place(&mut st, &or, *pid, PlaceId(900 + i as u64));
    }
    let d0 = first_day(&st, site_a());
    let day_min = i64::from(st.sites.get(site_a()).expect("site").day_min());
    let ev = |id: &str, minute: i64, dur: i64, data: HazardKind| HazardEvent {
        id: id.into(),
        day: d0,
        minute,
        dur_min: dur,
        near: true,
        start: d0 * day_min + minute,
        data,
    };
    st.sites
        .get_mut(site_a())
        .expect("site")
        .hazards
        .events
        .extend([
            ev(
                "quake.test",
                600,
                1,
                HazardKind::Quake {
                    mw: 7.5,
                    dist_km: 5.0,
                    mmi: 10.0,
                    collapse: 1.0,
                    main: true,
                    level: 4,
                },
            ),
            ev(
                "house_fire.test",
                700,
                60,
                HazardKind::HouseFire {
                    place: PlaceId(900),
                },
            ),
        ]);
    let at = day_end(&st, site_a(), d0);
    // The fear halves every ten minutes: it is read at the minute of the event.
    let struck = |minute: i64| {
        day_end(&st0, site_a(), d0 - 1).saturating_add(we_core::time::Span::minutes(minute))
    };
    let out = crate::hazards::local_day_timed(&mut st, &or, site_a(), LocalDay(d0), at);
    let mut frightened = 0;
    for pid in &residents {
        let p = st.people.get(*pid).expect("p");
        if !p.core.alive {
            continue;
        }
        let fear = out
            .iter()
            .filter_map(|(t, e)| match e {
                SimEvent::Mind(we_mind::events::MindEvent::FearChanged(f))
                    if f.pid == *pid && *t == struck(600) =>
                {
                    Some(f.fear)
                }
                _ => None,
            })
            .fold(0.0, f64::max);
        assert!(
            fear >= 100.0 * we_hazards::physics::quake::COLLAPSE_LETHALITY,
            "{pid:?} caught in a collapse: fear {fear}"
        );
        frightened += 1;
    }
    assert!(frightened > 0, "someone survived the quake");
    // A house fire alone frightens its residents too.
    let (mut st2, or2) = stormy_world(35);
    let res2 = st2.residents(site_a());
    for (i, pid) in res2.iter().enumerate() {
        st2.people.get_mut(*pid).expect("p").ext.home = Some(PlaceId(900 + i as u64));
        place(&mut st2, &or2, *pid, PlaceId(900 + i as u64));
    }
    st2.sites
        .get_mut(site_a())
        .expect("site")
        .hazards
        .events
        .push(ev(
            "house_fire.test",
            700,
            60,
            HazardKind::HouseFire {
                place: PlaceId(900),
            },
        ));
    let out = crate::hazards::local_day_timed(&mut st2, &or2, site_a(), LocalDay(d0), at);
    let feared = |p: PersonId| {
        out.iter().any(|(t, e)| *t == struck(700) && matches!(e, SimEvent::Mind(we_mind::events::MindEvent::FearChanged(f)) if f.pid == p))
    };
    assert!(
        feared(res2[0]) || !st2.people.get(res2[0]).expect("p").core.alive,
        "the resident of the burning house is frightened"
    );
    assert!(!feared(res2[1]), "the neighbour is not");
}
