//! Tests of cataclysms over year spans, of days settled again, and of where people stand or shelter when a hazard strikes.

use super::*;

/// goldens:G6: a node inside the window is reported once, at its own instant, over adjacent windows
/// and the days after them; the price factor is that of the end of each window and ends with the node.
#[test]
pub(super) fn a_node_of_a_year_is_reported_once_and_its_price_ends() {
    let mut or = oracles(false);
    let (mut st, _) = world(80, &or);
    grounded(&mut st);
    let start = YEAR + 432_000;
    let cw = schedule(&st, vec![mild_drought(&st, start)]);
    or.cataclysm = Some(cw.clone());
    let price = |st: &WorldState| st.sites.get(site_a()).expect("site").cataclysm_price;
    let seen = |st: &WorldState| st.sites.get(site_a()).expect("site").cataclysm_seen.len();

    let ev = cataclysm_span(&mut st, &or, site_a(), minute(YEAR), minute(2 * YEAR));
    let want = [
        (
            minute(start),
            "f0:drought/drought:drought:drought".to_string(),
        ),
        (
            minute(start + 52_596),
            "f0:drought/crop_failure:cropfailure:cropfailure".to_string(),
        ),
    ];
    assert_eq!(hazard_rows(&ev, "cataclysm"), want);
    assert_eq!(
        hazard_rows(&ev, "cataclysm_price")
            .iter()
            .map(|(t, _)| *t)
            .collect::<Vec<_>>(),
        [minute(2 * YEAR)]
    );
    assert_eq!(
        (price(&st), seen(&st)),
        (price_at(&st, &cw, 2 * YEAR, 2 * YEAR), 2)
    );
    assert!(price(&st) > 1.0);

    // the drought is over and the harvest recovers: the end of the window, not its worst day
    let late = 1_400_000;
    let ev = cataclysm_span(&mut st, &or, site_a(), minute(2 * YEAR), minute(late));
    assert!(
        hazard_rows(&ev, "cataclysm").is_empty(),
        "both nodes were reported in the year before: {ev:?}"
    );
    assert_eq!((price(&st), seen(&st)), (price_at(&st, &cw, late, late), 1));
    assert!(price(&st) > 1.0 && price(&st) < price_at(&st, &cw, 2 * YEAR, late));

    // back in detail: a day in which the crop failure goes on does not report it either
    let next = minute(late + 1440);
    let day = today(&st);
    let lived = was_lived(&st, site_a(), next);
    let ev = cataclysm_day(&mut st, &or, site_a(), day, next, lived);
    assert!(
        !ev.iter()
            .any(|e| matches!(e, SimEvent::Hazard { kind, .. } if kind == "cataclysm")),
        "{ev:?}"
    );

    let ev = cataclysm_span(&mut st, &or, site_a(), next, minute(3 * YEAR));
    assert!(hazard_rows(&ev, "cataclysm").is_empty(), "{ev:?}");
    assert_eq!(
        hazard_rows(&ev, "cataclysm_price_ended"),
        [(minute(3 * YEAR), "grain".to_string())]
    );
    assert_eq!((price(&st), seen(&st)), (1.0, 0));
    assert!(cataclysm_span(&mut st, &or, site_a(), minute(3 * YEAR), minute(4 * YEAR)).is_empty());
}

/// A node that acted before the window and was never seen is no news and gives no row; one from elsewhere is stamped
/// with its arrival at the site, not with its start at the source.
#[test]
pub(super) fn a_node_of_a_year_is_stamped_with_its_arrival() {
    let mut or = oracles(false);
    or.weather = Some(Arc::new(Calm));
    let (mut st, _) = world(81, &or);
    grounded(&mut st);
    let start = YEAR + 1000;
    or.cataclysm = Some(schedule(&st, vec![mild_drought(&st, start)]));
    let from = minute(start + 10_000);
    let ev = cataclysm_span(&mut st, &or, site_a(), from, minute(2 * YEAR));
    assert_eq!(
        hazard_rows(&ev, "cataclysm")
            .iter()
            .map(|(t, _)| *t)
            .collect::<Vec<_>>(),
        [minute(start + 52_596)]
    );

    // a harmless and a deadly epidemic, each spreading from the region in the north
    for mortality in [0.0, 0.3] {
        let (mut st, _) = world(81, &or);
        grounded(&mut st);
        let cw = schedule(&st, vec![plague(&st, start, "away", mortality)]);
        or.cataclysm = Some(cw.clone());
        let (lat, lon) = st
            .sites
            .get(site_a())
            .map(|s| (s.lat, s.lon))
            .expect("site");
        let ev = cataclysm_span(&mut st, &or, site_a(), minute(YEAR), minute(3 * YEAR));
        let rows = hazard_rows(&ev, "cataclysm");
        let (t, _) = rows
            .iter()
            .find(|(_, d)| d.starts_with("f0:pandemic/pandemic:"))
            .expect("the epidemic arrives");
        let here = |t: Instant| {
            let y = years_of(&st.epoch, t);
            cw.acting(lat, lon, y, y, Detail::Near, None)
                .expect("acting")
                .iter()
                .any(|a| a.node == "F0:pandemic/pandemic")
        };
        assert!(
            *t > minute(start + 1440),
            "mortality {mortality}: it takes time to come: {t:?}"
        );
        assert!(
            !here(t.saturating_add(Span::minutes(-1))) && here(t.saturating_add(Span::minutes(1))),
            "mortality {mortality}: {t:?}"
        );
    }
}

/// The hurt and the ill of site a live their days up to `to`, as after a skip.
pub(super) fn live_on(
    st: &mut WorldState,
    or: &WorldOracles,
    to: Instant,
) -> Vec<(Instant, SimEvent)> {
    crate::daily::settle_unwell(st, or, site_a(), to)
}

/// goldens:G6: a window over a year boundary is the two windows cut there: same rows in ascending
/// order, same sick and dead, same toll of the counted people, same state.
#[test]
pub(super) fn a_span_cut_at_a_year_boundary_is_the_same() {
    let (mut fell_ill, mut died) = (0, 0);
    for seed in 80..90 {
        let run = |cuts: &[i64]| {
            let mut or = oracles(false);
            or.weather = Some(Arc::new(Calm));
            let (mut st, _) = world(seed, &or);
            grounded(&mut st);
            off_screen(&mut st);
            or.cataclysm = Some(schedule(
                &st,
                vec![
                    mild_drought(&st, 2 * YEAR - 60_000),
                    plague(&st, YEAR + 300_000, "home", 0.5),
                ],
            ));
            let ev: Vec<(Instant, SimEvent)> = cuts
                .windows(2)
                .flat_map(|w| cataclysm_span(&mut st, &or, site_a(), minute(w[0]), minute(w[1])))
                .collect();
            let after = live_on(&mut st, &or, minute(3 * YEAR + 70));
            (ev, after, st.fingerprint().expect("fp"))
        };
        let whole = run(&[YEAR + 5000, 3 * YEAR + 70]);
        assert_eq!(
            whole,
            run(&[YEAR + 5000, 2 * YEAR, 3 * YEAR, 3 * YEAR + 70]),
            "seed {seed}"
        );
        assert!(
            whole.0.windows(2).all(|w| w[0].0 <= w[1].0),
            "seed {seed}: {:?}",
            whole.0
        );
        fell_ill += whole
            .0
            .iter()
            .filter(|(_, e)| matches!(e, SimEvent::FellIll { .. }))
            .count();
        died += whole
            .0
            .iter()
            .chain(&whole.1)
            .filter(|(_, e)| matches!(e, SimEvent::PersonDied { .. }))
            .count();
    }
    assert!(
        fell_ill > 0 && died > 0,
        "the epidemic reaches somebody and kills somebody: {fell_ill} ill, {died} dead"
    );
}

/// goldens:G6: the sick and the dead of a window are keyed draws: the same state has the same ones, whoever else
/// lives there; the share is that of the nodes; each dies at an instant of his own inside the time that was lived;
/// nobody is frightened, and who dies of age in the window does not die of the cataclysm.
#[test]
pub(super) fn the_dead_of_a_year_are_keyed() {
    let (from, to) = (minute(YEAR), minute(2 * YEAR));
    // the last case of the window has run its course by then
    let over = to.saturating_add(Span::std_days(30));
    // the residents of site a and whether each lives, without `gone` from the start, and the p of the year
    let run = |seed: u64, gone: Option<usize>| -> (Vec<bool>, f64) {
        let mut or = oracles(false);
        or.weather = Some(Arc::new(Calm));
        let (mut st, ids) = world(seed, &or);
        grounded(&mut st);
        off_screen(&mut st);
        let here: Vec<PersonId> = ids
            .into_iter()
            .filter(|p| st.people.get(*p).is_some_and(|p| p.is_at(site_a())))
            .collect();
        for pid in &here {
            let p = st.people.get_mut(*pid).expect("p");
            (p.ext.home, p.core.dies) = (None, minute(100 * YEAR));
        }
        // the last one dies of age in the window
        let last = *here.last().expect("resident");
        st.people.get_mut(last).expect("p").core.dies = minute(YEAR + 1000);
        if let Some(i) = gone {
            apply_deaths(&mut st, &or, &[(here[i], "test".to_string())], from);
        }
        let cw = schedule(&st, vec![plague(&st, YEAR - 1000, "home", 0.5)]);
        or.cataclysm = Some(cw.clone());
        let mut ev = cataclysm_span(&mut st, &or, site_a(), from, to);
        ev.extend(live_on(&mut st, &or, over));
        let fear = |e: &SimEvent| {
            matches!(
                e,
                SimEvent::Mind(we_mind::events::MindEvent::FearChanged(_))
            )
        };
        assert!(
            !ev.iter().any(|(_, e)| fear(e)),
            "seed {seed}: fear of a past event: {ev:?}"
        );
        for (t, e) in &ev {
            if let SimEvent::PersonDied { who, at, cause } = e {
                assert!(
                    *t > from && *t <= over && *at == *t,
                    "seed {seed}: {e:?} at {t:?}"
                );
                assert!(
                    *who != last || !cause.starts_with("cataclysm:"),
                    "seed {seed}: the lifespan settles this one: {e:?}"
                );
            }
        }
        let (lat, lon) = st
            .sites
            .get(site_a())
            .map(|s| (s.lat, s.lon))
            .expect("site");
        let site = hz::Site::flat(Biome::Grassland).query_site();
        let (t0, t1) = (years_of(&st.epoch, from), years_of(&st.epoch, to));
        // who is reached in the year and dies of it, or of what the schedule does besides
        let ill = cw
            .nodes_at(lat, lon, t0, t1, site)
            .expect("nodes")
            .iter()
            .find(|n| n.channel == HazardChannel::Disease)
            .map_or(0.0, |n| {
                let part = ((t1 - n.start) / (n.end - n.start)).min(1.0);
                (1.0 - we_core::math::exp(part * we_core::math::ln_1p(-n.value)))
                    * (n.death / n.value).min(1.0)
            });
        let other: f64 = cw
            .exposure(lat, lon, t0, t1, Some(site), &Shelter::default())
            .expect("exposure")
            .iter()
            .filter(|x| x.channel != HazardChannel::Disease)
            .map(|x| x.integrated_hazard)
            .sum();
        (
            here.iter()
                .map(|p| st.people.get(*p).expect("p").core.alive)
                .collect(),
            1.0 - (1.0 - ill) * (1.0 - p_death(other)),
        )
    };
    let (mut dead, mut all, mut p) = (0usize, 0usize, 0.0);
    for seed in 80..110 {
        let (alive, p_year) = run(seed, None);
        p = p_year;
        assert_eq!(
            alive,
            run(seed, None).0,
            "seed {seed}: the same state has the same dead"
        );
        assert_eq!(
            alive[1..],
            run(seed, Some(0)).0[1..],
            "seed {seed}: the draw of one does not hang on another"
        );
        let drawn = &alive[..alive.len() - 1];
        dead += drawn.iter().filter(|a| !**a).count();
        all += drawn.len();
    }
    let share = dead as f64 / all as f64;
    assert!(
        p > 0.1 && p < 0.9 && (share - p).abs() < 0.2,
        "{dead} of {all} dead, p {p}"
    );
}

/// The toll of the counted people does not hang on how the year is cut, and a node that kills nobody has none.
#[test]
pub(super) fn the_toll_of_a_year_is_the_sum_of_its_days() {
    let run = |spec: &dyn Fn(&WorldState) -> ForcedEventSpec, step: i64| {
        let mut or = oracles(false);
        or.weather = Some(Arc::new(Calm));
        let (mut st, ids) = world(82, &or);
        grounded(&mut st);
        off_screen(&mut st);
        for pid in ids {
            st.people.get_mut(pid).expect("p").core.dies = minute(100 * YEAR);
        }
        or.cataclysm = Some(schedule(&st, vec![spec(&st)]));
        let mut from = YEAR;
        while from < 2 * YEAR {
            let to = (from + step).min(2 * YEAR);
            cataclysm_span(&mut st, &or, site_a(), minute(from), minute(to));
            from = to;
        }
        st.sites.get(site_a()).expect("site").losses.clone()
    };
    let deadly = |st: &WorldState| plague(st, YEAR + 100_000, "home", 0.3);
    let (year, days) = (run(&deadly, YEAR), run(&deadly, 1440));
    assert!(
        !year.is_empty() && year.keys().eq(days.keys()),
        "{year:?} {days:?}"
    );
    for (node, whole) in &year {
        let parts = &days[node];
        assert_eq!(whole.start, parts.start, "{node}");
        assert!(
            (whole.toll - parts.toll).abs() <= 1e-9 * whole.toll,
            "{node}: {} and {}",
            whole.toll,
            parts.toll
        );
    }
    assert!(run(&|st: &WorldState| mild_drought(st, YEAR + 1000), YEAR).is_empty());
}

/// The roll that decides a death also dates it.
#[test]
pub(super) fn a_death_has_the_moment_its_roll_gives() {
    // -ln 0.7 = 0.35667 of the one hazard of the year
    let t = death_time(&[(1.0, 0.0, 1.0)], 0.3).expect("dies");
    assert!((t - 0.356_675).abs() < 1e-6, "{t}");
    // 0.5 is gathered by 0.5, then the rate is 1 + 2 = 3: 0.5 + (0.91629 - 0.5) / 3
    let t = death_time(&[(1.0, 0.0, 1.0), (1.0, 0.5, 1.0)], 0.6).expect("dies");
    assert!((t - 0.638_764).abs() < 1e-6, "{t}");
    let (a, b) = (minute(100), minute(200));
    assert_eq!(
        in_window(minute(150).saturating_add(Span::ms(1)), a, b),
        minute(151)
    );
    assert_eq!((in_window(minute(250), a, b), in_window(b, a, b)), (b, b));
    assert!(in_window(a, a, b) > a);
}

/// The dead of a famine have days of their own: each instant is after the blight that brought it and inside its
/// year, the rows ascend, and the clock of the dead stands at his last minute.
#[test]
pub(super) fn the_dead_of_a_year_have_their_days() {
    let (from, to) = (minute(YEAR), minute(3 * YEAR));
    let start = YEAR + 1000;
    let (mut dead, mut dates) = (0, BTreeSet::new());
    for seed in 0..60 {
        let mut or = oracles(false);
        or.weather = Some(Arc::new(Calm));
        let (mut st, ids) = world(seed, &or);
        grounded(&mut st);
        off_screen(&mut st);
        for pid in ids {
            st.people.get_mut(pid).expect("p").core.dies = minute(100 * YEAR);
        }
        // hunger kills by the roll of the year
        or.cataclysm = Some(schedule(&st, vec![famine(&st, start)]));
        let ev = cataclysm_span(&mut st, &or, site_a(), from, to);
        assert!(
            ev.windows(2).all(|w| w[0].0 <= w[1].0),
            "seed {seed}: {ev:?}"
        );
        for (t, e) in &ev {
            let SimEvent::PersonDied { who, at, cause } = e else {
                continue;
            };
            assert!(
                cause.starts_with("cataclysm:") && t == at,
                "seed {seed}: {e:?}"
            );
            assert!(*t > minute(start) && *t <= to, "seed {seed}: {t:?}");
            let p = st.people.get(*who).expect("p");
            assert_eq!((p.core.alive, p.core.dies), (false, *t), "seed {seed}");
            dead += 1;
            dates.insert(*t);
        }
    }
    assert!(
        dead > 2 && dates.len() > dead / 2,
        "{dead} dead on {} dates",
        dates.len()
    );
}

/// A blight that takes nearly all the harvest of the region for two years.
fn famine(st: &WorldState, start: i64) -> ForcedEventSpec {
    ForcedEventSpec::new(Kind::CropBlight, years_of(&st.epoch, minute(start)))
        .num("loss", 0.95)
        .num("duration_years", 2.0)
        .num("radius_km", 500.0)
        .text("region", "home")
}

/// life:WB-12: the folded days of an off-screen site run in order like the days on screen. A day that is
/// settled again, or one the ledger is already past, steps nothing twice and harms nobody; the next
/// day goes on from the ledger.
#[test]
pub(super) fn a_day_settled_again_changes_nothing() {
    let (mut st, mut or, _) = calm_village(6);
    or.weather = Some(Arc::new(Stormy));
    let d0 = today(&st).0;
    let settle = |st: &mut WorldState, k: i64| {
        let day = LocalDay(d0 + k);
        let at = end_of(st, day);
        local_day(st, &or, site_a(), day, at)
    };
    let cursor = |st: &WorldState| st.sites.get(site_a()).expect("site").hazards.drawn();
    for k in 0..5 {
        assert!(!settle(&mut st, k).is_empty(), "day {k} is stormy");
        assert_eq!(cursor(&st), Some(d0 + k));
    }
    let before = st.fingerprint().expect("fp");
    for k in [4, 1, 3] {
        let ev = settle(&mut st, k);
        assert!(ev.is_empty(), "day {k} again: {ev:?}");
    }
    assert_eq!(st.fingerprint().expect("fp"), before);
    settle(&mut st, 5);
    let days: Vec<i64> = st
        .sites
        .get(site_a())
        .expect("site")
        .hazards
        .events
        .iter()
        .map(|e| e.day)
        .collect();
    assert_eq!(cursor(&st), Some(d0 + 5));
    assert!(
        days.contains(&(d0 + 5)) && days.windows(2).all(|w| w[0] <= w[1]),
        "each day is stepped once, in order: {days:?}"
    );
}

/// Site A at the tier `lod`: a house where its people live and a field where all of them stand.
pub(super) fn in_the_field(lod: Lod) -> (WorldState, WorldOracles, Vec<PersonId>) {
    let places = vec![
        spot(HOUSE, PlaceKind::Hall, Light::Indoor),
        spot(FIELD, PlaceKind::Field, Light::Outdoor),
    ];
    let graph = PlaceGraph {
        seed: we_core::id::WorldSeed(1),
        settlement: site_a(),
        places,
        links: Vec::new(),
        doors: Vec::new(),
        home: None,
        work: None,
    };
    let mut or = WorldOracles::bare();
    or.weather = Some(Arc::new(Calm));
    or.roads = Some(Arc::new(GraphRoads {
        graphs: [(site_a(), graph)].into_iter().collect(),
        opts: Default::default(),
    }));
    let (mut st, _) = world(71, &or);
    let ids = st.residents(site_a());
    for pid in &ids {
        st.people.get_mut(*pid).expect("p").ext.home = Some(HOUSE);
        st.whereabouts
            .place(ActorId::Person(*pid), FIELD, None, None)
            .expect("placed");
    }
    st.set_site_lod(site_a(), lod).expect("lod");
    (st, or, ids)
}

/// Who of the people in the field is hurt by a storm that fells a tree on everybody in the open on the day after
/// the start. The day is run while the clock stands `past` minutes after its end.
pub(super) fn hurt_by_a_storm(lod: Lod, past: i64) -> Vec<bool> {
    let (mut st, or, ids) = in_the_field(lod);
    let d = today(&st).0 + 1;
    fell_trees(&mut st, d);
    let at = end_of(&st, LocalDay(d));
    st.now = at.saturating_add(Span::minutes(past));
    let ev = local_day(&mut st, &or, site_a(), LocalDay(d), at);
    assert!(
        !ev.iter()
            .any(|e| matches!(e, SimEvent::Gap { code } if code.starts_with("sim.hazards"))),
        "{ev:?}"
    );
    ids.iter().map(|pid| is_hurt(&st, *pid)).collect()
}

/// Puts a storm that fells a tree on everybody in the open on local day `d`, the first day not stepped yet.
pub(super) fn fell_trees(st: &mut WorldState, d: i64) {
    let s = st.sites.get_mut(site_a()).expect("site");
    s.hazard_site = Some(hz::Site::flat(we_planet::Biome::Grassland));
    s.hazards.state.day.get_or_insert(d - 1);
    let data = hz::HazardKind::Storm {
        gust_ms: 20.0,
        level: 0,
        trees: 1.0,
        cover: 1.0,
    };
    s.hazards.events.push(hz::HazardEvent {
        id: format!("only.x{d}"),
        day: d,
        minute: 600,
        dur_min: 60,
        near: true,
        start: d * i64::from(s.day_min()) + 600,
        data,
    });
}

pub(super) fn is_hurt(st: &WorldState, pid: PersonId) -> bool {
    let p = st.person(pid).expect("p");
    !p.core.alive || !p.body.as_ref().expect("body").wounds.is_empty()
}

/// stubs:S12: nobody acts in the days a long advance folds, though the site is Active and the days end
/// ahead of the clock: a storm on each of them spares who stood in the field when it began.
#[test]
pub(super) fn s12_the_people_of_folded_days_are_at_home() {
    let (mut st, mut or, ids) = in_the_field(Lod::Active);
    or.cfg.max_catchup_days = 5;
    let first = today(&st).0;
    for d in first..first + 30 {
        fell_trees(&mut st, d);
    }
    let until = st.now.saturating_add(Span::minutes(20 * 1440));
    crate::daily::fold_timed(&mut st, &or, until);
    assert!(today(&st).0 > first + 5, "the days were folded");
    let met = &st.sites.get(site_a()).expect("site").hazards.applied;
    for pid in ids {
        assert!(
            met.values().any(|who| who.contains(&pid)),
            "the storms came: {met:?}"
        );
        assert!(!is_hurt(&st, pid), "a tree fell on {pid:?}");
    }
}

/// DECISIONS 63: a dwelling its people left before the day is no place any more, nor are its rooms, though
/// the graph still has it. Who is registered there lives in the next home by then; anybody else who
/// stands there is in the open.
#[test]
pub(super) fn s12_a_ruin_left_before_the_day_is_no_place() {
    let (mut st, or, ids) = in_the_field(Lod::Active);
    let day = today(&st);
    let (dawn, dusk) = (clock_start(&st, day), end_of(&st, day));
    let old = Address {
        street: 1,
        house: 1,
        flat: None,
    };
    let new = Address {
        street: 1,
        house: 2,
        flat: None,
    };
    let next = home_place_id(st.seed, site_a(), &new.to_string());
    let lose = |st: &mut WorldState, on: Instant| {
        for pid in &ids {
            let x = &mut st.people.get_mut(*pid).expect("p").ext;
            x.address = Some(new);
            x.displaced = Some(crate::wide::Displaced {
                day,
                cause: "quake".to_string(),
                from: old,
                home: Some(HOUSE),
                at: on,
            });
        }
    };
    let ids_of = |st: &WorldState| -> Vec<PlaceId> {
        site_places(st, or.place_graph(site_a()), site_a(), dawn)
            .iter()
            .map(|p| p.id)
            .collect()
    };
    // lost at the end of the day itself: it was still their home
    lose(&mut st, dusk);
    assert_eq!(ids_of(&st), [HOUSE, FIELD]);
    lose(&mut st, dawn);
    let mut want = vec![FIELD, next];
    want.sort();
    assert_eq!(ids_of(&st), want);
    live_in(&mut st, &ids[..2], HOUSE);
    // the second one never lived in the ruin he stands in
    st.people.get_mut(ids[1]).expect("p").ext.home = Some(next);
    let graph = or.place_graph(site_a());
    let places = site_places(&st, graph, site_a(), dawn);
    let now = Some(st.now);
    assert!(
        matches!(stand_of(&st, graph, &places, ids[0], dawn, now), Stand::In(p) if p.id == next && p.indoor)
    );
    assert!(matches!(
        stand_of(&st, graph, &places, ids[1], dawn, now),
        Stand::Road
    ));
    assert!(
        matches!(stand_of(&st, graph, &places, ids[2], dawn, now), Stand::In(p) if p.id == FIELD && !p.indoor)
    );
}

/// DECISIONS 65: the place graph is rebuilt in the middle of a local day, and the day is judged by the new
/// one. Who was in his registered home before the rebuild, and has another one in the new graph, is under the
/// roof of that one all day: he lost the old home, or two since the last graph, or only got a new address.
/// Nobody walked, so his trail has no movement. A guest in a dwelling the new graph lacks is in no known place.
#[test]
pub(super) fn a_new_home_in_a_rebuilt_graph_is_no_movement() {
    let (mut st, or, ids) = in_the_field(Lod::Active);
    let day = LocalDay(today(&st).0 + 1);
    let (from, to) = (clock_start(&st, day), end_of(&st, day));
    let (old, between) = (PlaceId(900), PlaceId(901));
    let from_address = Address {
        street: 1,
        house: 1,
        flat: None,
    };
    let lost = |home: PlaceId| {
        Some(crate::wide::Displaced {
            day: LocalDay(day.0 - 1),
            cause: "quake".to_string(),
            from: from_address,
            home: Some(home),
            at: from,
        })
    };
    // The home `ext.home` names and the last loss: lost, moved without a loss, lost twice, and a guest.
    let cases = [
        (old, lost(old)),
        (old, None),
        (between, lost(between)),
        (HOUSE, None),
    ];
    let graph = or.place_graph(site_a());
    for (pid, (named, displaced)) in ids.iter().zip(cases) {
        let registered = if named == HOUSE { HOUSE } else { old };
        let ext = &mut st.people.get_mut(*pid).expect("p").ext;
        (ext.home, ext.displaced) = (Some(named), displaced);
        st.whereabouts
            .relocate(ActorId::Person(*pid), old, None, from);
        // The graph in use is the new one: it has HOUSE and neither of the others.
        register_home(&mut st, *pid, Some(registered), Some(HOUSE), |h| {
            graph.is_some_and(|g| g.place(h).is_ok())
        });
        assert_eq!(st.people.get(*pid).expect("p").ext.home, Some(HOUSE));
    }
    let places = site_places(&st, graph, site_a(), from);
    let morning = Some(from.saturating_add(Span::minutes(42)));
    for pid in &ids[..3] {
        assert!(
            matches!(stand_of(&st, graph, &places, *pid, from, morning), Stand::In(p) if p.id == HOUSE && p.indoor),
            "{pid:?}"
        );
        assert_eq!(
            shelter_over(&st, graph, &places, *pid, from, Some((from, to))),
            (1.0, false),
            "{pid:?}"
        );
        assert_eq!(
            st.whereabouts.bound_for(ActorId::Person(*pid)),
            Some(HOUSE),
            "{pid:?}"
        );
        assert!(
            st.whereabouts
                .moves_between(ActorId::Person(*pid), from, to)
                .is_empty(),
            "{pid:?}"
        );
    }
    assert!(matches!(
        stand_of(&st, graph, &places, ids[3], from, morning),
        Stand::Unknown
    ));
}

/// DECISIONS 65, through the whole hazard day: a couple got another address, though they lost nothing, and the place
/// graph is rebuilt inside the next day. A storm before the rebuild meets them at home: no gap, and no tree falls on
/// them.
#[test]
pub(super) fn who_moves_without_a_loss_is_at_home_before_the_rebuild_too() {
    for seed in 61..65 {
        let (mut st, mut or, both) = couple(seed);
        rebuild_graph(&mut st, &mut or);
        let (day, old) = (today(&st), shared_address(&st, both));
        let midnight = end_of(&st, day);
        readdress(&mut st, &both, &old);
        let next = LocalDay(day.0 + 1);
        let end = end_of(&st, next);
        fell_trees(&mut st, next.0);
        // The storm begins at minute 600 of the day, the graph is rebuilt an hour later.
        st.now = midnight.saturating_add(Span::minutes(660));
        assert!(st.now < end, "the rebuild is inside the day");
        rebuild_graph(&mut st, &mut or);
        let left = home_place_id(st.seed, site_a(), &old.to_string());
        assert!(
            or.place_graph(site_a())
                .is_some_and(|g| g.place(left).is_err()),
            "seed {seed}: nobody lives at {old} now"
        );
        let ev: Vec<SimEvent> = local_day_as(&mut st, &or, site_a(), next, end, true)
            .into_iter()
            .map(|(_, e)| e)
            .collect();
        assert!(!has_gap(&ev, NO_PLACE_GAP), "seed {seed}: {ev:?}");
        let met = &st.sites.get(site_a()).expect("site").hazards.applied;
        for pid in st.residents(site_a()) {
            assert!(
                met.values().any(|who| who.contains(&pid)),
                "seed {seed}: the storm came: {met:?}"
            );
            assert!(!is_hurt(&st, pid), "seed {seed}: a tree fell on {pid:?}");
        }
    }
}

/// space-place-graph#0: the exposure of a cataclysm is an integral over the day, so a roof shelters for the
/// hours somebody was under it. Between two sites there is none; on a day nobody lived all are at home.
#[test]
pub(super) fn a_cataclysm_shelters_for_the_hours_under_a_roof() {
    let (mut st, or, ids) = in_the_field(Lod::Active);
    let day = LocalDay(today(&st).0 + 1);
    let (from, to) = (clock_start(&st, day), end_of(&st, day));
    let quarter = from.saturating_add(Span::ms(to.since(from).as_ms() / 4));
    // The first goes home after a quarter of the day, the second leaves for another site then.
    st.whereabouts
        .relocate(ActorId::Person(ids[0]), HOUSE, None, quarter);
    st.whereabouts
        .depart(ActorId::Person(ids[1]), quarter)
        .expect("he stood in the field");
    let graph = or.place_graph(site_a());
    let places = site_places(&st, graph, site_a(), from);
    let shelter = |pid: PersonId, window: Option<(Instant, Instant)>| {
        shelter_over(&st, graph, &places, pid, from, window)
    };
    let (part, unknown) = shelter(ids[0], Some((from, to)));
    assert!((part - 0.75).abs() < 1e-9 && !unknown, "{part}");
    assert_eq!(shelter(ids[0], Some((quarter, to))), (1.0, false));
    assert_eq!(shelter(ids[1], Some((from, to))), (0.0, false));
    assert_eq!(shelter(ids[2], Some((from, to))), (0.0, false));
    assert_eq!(shelter(ids[2], None), (1.0, false));
}

/// stubs:S12: who stood in the field when his site left the focus is at home on the days nobody steps
/// him: a storm some days later hurts nobody there.
#[test]
pub(super) fn s12_people_of_a_site_out_of_focus_are_at_home() {
    assert_eq!(
        hurt_by_a_storm(Lod::Active, LIVED),
        [true; 5],
        "stepped people are where they stand"
    );
    assert_eq!(
        hurt_by_a_storm(Lod::Background, LIVED),
        [false; 5],
        "the others are at home"
    );
}

/// stubs:S12: a day the clock passed before it was run (a site back from the Statistical tier) was lived by
/// nobody: the place where people stand now, at an Active site, is not where its storm met them.
#[test]
pub(super) fn s12_a_day_caught_up_later_finds_people_at_home() {
    for past in [0, 1, 300 * 1440] {
        assert_eq!(
            hurt_by_a_storm(Lod::Active, past),
            [false; 5],
            "{past} minutes after the day"
        );
    }
}

/// Off the focus a scene still knows where its people are, and who has no home is in no known place.
#[test]
pub(super) fn s12_who_is_not_stepped_stands_at_home_unless_a_scene_holds_him() {
    let (mut st, or, ids) = in_the_field(Lod::Background);
    st.people.get_mut(ids[1]).expect("held").scene_held = Some(we_core::id::SceneId(1));
    st.people.get_mut(ids[2]).expect("homeless").ext.home = None;
    let stands = |st: &WorldState, at: Instant| -> Vec<Option<PlaceId>> {
        let (graph, by) = (or.place_graph(site_a()), clock_start(st, today(st)));
        let places = site_places(st, graph, site_a(), by);
        ids[..3]
            .iter()
            .map(|pid| {
                match stand_of(
                    st,
                    graph,
                    &places,
                    *pid,
                    by,
                    was_lived(st, site_a(), at).then_some(at),
                ) {
                    Stand::In(p) => Some(p.id),
                    Stand::Road | Stand::Away | Stand::Unknown => None,
                }
            })
            .collect()
    };
    let ahead = st.now.saturating_add(Span::minutes(1));
    assert_eq!(stands(&st, ahead), [Some(HOUSE), Some(FIELD), None]);
    st.set_site_lod(site_a(), Lod::Active).expect("lod");
    assert_eq!(stands(&st, ahead), [Some(FIELD); 3]);
    assert_eq!(
        stands(&st, st.now),
        [Some(HOUSE), Some(FIELD), None],
        "a day caught up"
    );
}

/// Who is on the way when the storm comes is in the open, whoever sets out a minute later is still at home.
#[test]
pub(super) fn the_walker_is_in_the_open() {
    use we_space::transport::TransportMode;
    let (mut st, or, ids) = in_the_field(Lod::Active);
    let day = LocalDay(today(&st).0 + 1);
    let now = st.now;
    for (pid, set_out) in [(ids[0], 590), (ids[1], 601), (ids[2], 570)] {
        st.whereabouts
            .relocate(ActorId::Person(pid), HOUSE, None, now);
        let t = minute_of(&st, day, set_out);
        st.whereabouts
            .start_move(
                ActorId::Person(pid),
                FIELD,
                t,
                Some(20.0),
                TransportMode::Walk,
            )
            .expect("sets out");
    }
    // the third has arrived ten minutes before the storm
    let there = minute_of(&st, day, 590);
    st.whereabouts.settle(there);
    fell_trees(&mut st, day.0);
    let at = end_of(&st, day);
    local_day_as(&mut st, &or, site_a(), day, at, true);
    assert_eq!([0, 1, 2].map(|i| is_hurt(&st, ids[i])), [true, false, true]);
}

/// A wound begins at the hour of the storm, not at the midnight that settles the day.
#[test]
pub(super) fn a_wound_is_as_old_as_its_hour() {
    let (mut st, or, ids) = in_the_field(Lod::Active);
    let day = LocalDay(today(&st).0 + 1);
    fell_trees(&mut st, day.0);
    let at = end_of(&st, day);
    local_day(&mut st, &or, site_a(), day, at);
    let mut seen = 0;
    for pid in ids {
        crate::daily::catch_up_person(&mut st, &or, pid, at);
        let p = st.people.get(pid).expect("p");
        if !p.core.alive {
            continue;
        }
        let w = p
            .body
            .as_ref()
            .and_then(|b| b.wounds.last())
            .expect("a tree fell on him");
        assert!(
            (w.age_s - 14.0 * 3600.0).abs() < 1.0,
            "{pid:?}: {}",
            w.age_s
        );
        seen += 1;
    }
    assert!(seen > 0);
}

/// A soldier stands in the camp of the settlement and not in his burning home: the fire takes his home and does not
/// touch him. Without a camp he is away, which is no gap.
#[test]
pub(super) fn a_soldier_stands_in_the_camp_and_not_in_his_burning_home() {
    let camp = Place {
        key: "field".to_string(),
        ..spot(FIELD, PlaceKind::Field, Light::Outdoor)
    };
    let graph = PlaceGraph {
        seed: we_core::id::WorldSeed(1),
        settlement: site_a(),
        places: vec![spot(HOUSE, PlaceKind::Hall, Light::Indoor), camp],
        links: Vec::new(),
        doors: Vec::new(),
        home: None,
        work: None,
    };
    let mut met = 0;
    for seed in 71..90 {
        let (mut st, mut or, ids) = calm_village(seed);
        off_screen(&mut st);
        or.roads = Some(Arc::new(GraphRoads {
            graphs: [(site_a(), graph.clone())].into_iter().collect(),
            opts: Default::default(),
        }));
        let [soldier, host] = [ids[0], ids[1]];
        let address = st.people.get(soldier).and_then(|p| p.ext.address);
        for pid in &ids {
            live_in(&mut st, &[*pid], HOUSE);
            st.people.get_mut(*pid).expect("p").ext.address = address;
        }
        st.people.get_mut(soldier).expect("p").ext.squad = Some(crate::polity::SquadMembership {
            unit: "ten".to_string(),
            rank: crate::polity::Rank::Private,
            leader: soldier,
            enemy: we_core::id::PolityId(1),
            kit: false,
        });
        let day = LocalDay(today(&st).0 + 1);
        let (from, at) = (clock_start(&st, day), end_of(&st, day));
        let spots = site_places(&st, or.place_graph(site_a()), site_a(), from);
        assert!(
            matches!(stand_of(&st, or.place_graph(site_a()), &spots, soldier, from, None), Stand::In(p) if p.id == FIELD)
        );
        assert!(
            matches!(stand_of(&st, or.place_graph(site_a()), &spots, host, from, None), Stand::In(p) if p.id == HOUSE)
        );
        let bare = site_places(&st, None, site_a(), from);
        assert!(matches!(
            stand_of(&st, None, &bare, soldier, from, None),
            Stand::Away
        ));
        let ev = crate::wide::house_fires(&mut st, &or, site_a(), day, at, 1.0);
        let p = st.people.get(soldier).expect("p");
        assert!(
            p.core.alive && p.body.as_ref().is_some_and(|b| b.wounds.is_empty()),
            "seed {seed}: {ev:?}"
        );
        assert!(
            p.ext.displaced.is_some(),
            "seed {seed}: his home burnt all the same"
        );
        let feared = |who: PersonId| {
            ev.iter().any(|e| matches!(e, SimEvent::Mind(we_mind::events::MindEvent::FearChanged(f)) if f.pid == who))
        };
        assert!(!feared(soldier), "seed {seed}: {ev:?}");
        met += usize::from(feared(host) || !st.people.get(host).is_some_and(|p| p.core.alive));
    }
    assert!(met > 0, "who is in the house meets the fire");
}
