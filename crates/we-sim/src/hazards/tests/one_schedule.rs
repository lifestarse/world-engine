//! Tests of the one schedule: the strikes of the planet reach a site through its ledger, by day and by skip alike, its
//! sicknesses through the bodies, its famines by a roll no roof stops, and each is news with a place and a strength.

use super::*;
use we_contracts::keys::FactId;
use we_contracts::scales::MemorySource;
use we_perception::knowledge::Value;

fn query() -> QuerySite {
    hz::Site::flat(Biome::Grassland).query_site()
}

fn here(st: &WorldState) -> (f64, f64) {
    st.sites
        .get(site_a())
        .map(|s| (s.lat, s.lon))
        .expect("site")
}

/// A quake of `mw` on land at `at`, as far to the north of site a that its intensity there is between `low` and
/// `high`; no aftershocks.
fn quake_felt(
    st: &WorldState,
    at: Instant,
    mw: f64,
    (low, high): (f64, f64),
) -> (Arc<CataclysmWorld>, f64) {
    let (lat, lon) = here(st);
    let t = years_of(&st.epoch, at);
    (0..60)
        .find_map(|k| {
            let spec = ForcedEventSpec::new(Kind::Earthquake, t)
                .at(lat + 0.1 * f64::from(k), lon)
                .num("mw", mw)
                .flag("offshore", false);
            let cw = schedule_with(st, vec![spec], Some(false));
            let mmi = cw
                .nodes_at(lat, lon, t, t, query())
                .expect("nodes")
                .iter()
                .find(|n| n.channel == HazardChannel::Shaking)?
                .value;
            (mmi >= low && mmi <= high).then_some((cw, mmi))
        })
        .expect("the shaking fades with the distance")
}

/// The places the quake or the wave damaged, with the level of each.
fn struck_places(st: &WorldState, cause: hz::HazardCause) -> BTreeMap<PlaceId, u8> {
    st.sites
        .get(site_a())
        .expect("site")
        .hazards
        .damage
        .iter()
        .filter(|(_, d)| d.cause == cause)
        .map(|(p, d)| (*p, d.level))
        .collect()
}

fn dead_of(ev: &[(Instant, SimEvent)], cause: &str) -> BTreeSet<(PersonId, Instant)> {
    ev.iter()
        .filter_map(|(_, e)| {
            if let SimEvent::PersonDied { who, at, cause: c } = e {
                (c == cause).then_some((*who, *at))
            } else {
                None
            }
        })
        .collect()
}

/// A village off screen on the ground of a flat site, a few minutes before its midnight.
fn village(seed: u64) -> (WorldState, WorldOracles, Vec<PersonId>) {
    let (mut st, or, ids) = calm_village(seed);
    off_screen(&mut st);
    for pid in &ids {
        st.people.get_mut(*pid).expect("p").core.dies = minute(100 * YEAR);
    }
    (st, or, ids)
}

/// The days `days` of a village off screen, one by one.
fn day_by_day(
    st: &mut WorldState,
    or: &WorldOracles,
    days: core::ops::RangeInclusive<i64>,
) -> Vec<(Instant, SimEvent)> {
    let mut out = Vec::new();
    for d in days {
        let at = end_of(st, LocalDay(d));
        out.extend(local_day_timed(st, or, site_a(), LocalDay(d), at));
        let lived = was_lived(st, site_a(), at);
        out.extend(
            cataclysm_day(st, or, site_a(), LocalDay(d), at, lived)
                .into_iter()
                .map(|e| (at, e)),
        );
    }
    out
}

/// A great quake is a quake of the town: it takes every home at damage 3 or more, crushes and hurts by the roofs that
/// fall, and nobody dies of a roll of the schedule besides.
#[test]
fn a_great_quake_wrecks_the_town() {
    let (mut hurt, mut survivors) = (0, 0);
    for seed in 0..30 {
        let (mut st, mut or, ids) = village(seed);
        let day = LocalDay(today(&st).0 + 1);
        let homes: BTreeMap<PersonId, Option<Address>> = ids
            .iter()
            .map(|p| (*p, st.people.get(*p).and_then(|p| p.ext.address)))
            .collect();
        or.cataclysm = Some(quake_felt(&st, minute_of(&st, day, 840), 8.5, (8.6, 9.2)).0);
        let ev = day_by_day(&mut st, &or, day.0..=day.0);
        assert!(!ev.iter().any(|(_, e)| matches!(e, SimEvent::PersonDied { cause, .. } if cause.starts_with("cataclysm:"))), "seed {seed}: {ev:?}");
        for pid in ids {
            let p = st.people.get(pid).expect("p");
            if !p.core.alive {
                hurt += 1;
                continue;
            }
            hurt += usize::from(p.body.as_ref().is_some_and(|b| !b.wounds.is_empty()));
            survivors += 1;
            assert!(
                p.ext.displaced.is_some() && p.ext.address != homes[&pid],
                "seed {seed}: {pid:?} still lives there"
            );
        }
    }
    assert!(hurt > 0 && survivors > 0, "{hurt} hurt, {survivors} alive");
}

/// A skip brings the same ruins and the same dead as the days, at the same instant, however it is cut; when the site is
/// seen again, no home falls twice.
#[test]
fn a_skip_brings_the_same_ruins() {
    // The toll of the counted people is a sum over the windows: equal but for the last bits.
    let print = |st: &WorldState| {
        let mut st = st.clone();
        let losses = core::mem::take(&mut st.sites.get_mut(site_a()).expect("site").losses);
        (st.fingerprint().expect("fp"), losses)
    };
    let crushed = death_code(hz::DeathCause::CrushedInCollapse);
    let mut dead = 0;
    for seed in 0..20 {
        let (start, mut or, _) = village(seed);
        let day = today(&start).0 + 1;
        let strikes = minute_of(&start, LocalDay(day + 1), 840);
        or.cataclysm = Some(quake_felt(&start, strikes, 8.5, (8.6, 10.5)).0);
        let mut lived = start.clone();
        let by_day = day_by_day(&mut lived, &or, day..=day + 2);
        let bounds: Vec<Instant> = (day..=day + 3)
            .map(|d| clock_start(&start, LocalDay(d)))
            .collect();
        let skip = |cuts: &[Instant]| {
            let mut st = start.clone();
            let ev: Vec<(Instant, SimEvent)> = cuts
                .windows(2)
                .flat_map(|w| cataclysm_span(&mut st, &or, site_a(), w[0], w[1]))
                .collect();
            (st, ev)
        };
        let (mut skipped, ev) = skip(&[bounds[0], bounds[3]]);
        let (cut, _) = skip(&bounds);
        let ((a, whole), (b, parts)) = (print(&skipped), print(&cut));
        assert_eq!(a, b, "seed {seed}");
        assert!(
            whole.keys().eq(parts.keys())
                && whole
                    .iter()
                    .all(|(k, x)| (x.toll - parts[k].toll).abs() <= 1e-9 * x.toll),
            "seed {seed}: {whole:?} {parts:?}"
        );
        let ruins = struck_places(&skipped, hz::HazardCause::Quake);
        let damaged = |ev: &[(Instant, SimEvent)]| {
            hazard_rows(ev, "place_damaged")
                .into_iter()
                .filter(|(_, d)| d.starts_with("quake."))
                .collect::<Vec<_>>()
        };
        assert!(
            !ruins.is_empty() && damaged(&ev) == damaged(&by_day),
            "seed {seed}"
        );
        assert_eq!(
            dead_of(&ev, &crushed),
            dead_of(&by_day, &crushed),
            "seed {seed}"
        );
        dead += dead_of(&ev, &crushed).len();
        let rows = |ev: &[(Instant, SimEvent)]| {
            hazard_rows(ev, "event")
                .into_iter()
                .filter(|(_, d)| d.starts_with("quake."))
                .collect::<Vec<_>>()
        };
        assert_eq!(rows(&ev), rows(&by_day), "seed {seed}");
        assert_eq!(
            rows(&ev).iter().map(|(t, _)| *t).collect::<Vec<_>>(),
            [strikes],
            "seed {seed}: one row, at its own instant"
        );
        // back in focus
        let again = day_by_day(&mut skipped, &or, day + 1..=day + 3);
        assert!(
            rows(&again).is_empty()
                && !again
                    .iter()
                    .any(|(_, e)| matches!(e, SimEvent::Displaced { .. })),
            "seed {seed}: {again:?}"
        );
        assert!(
            struck_places(&skipped, hz::HazardCause::Quake)
                .keys()
                .eq(ruins.keys()),
            "seed {seed}"
        );
    }
    assert!(dead > 0, "a roof fell on somebody");
}

/// The wave of a quake at sea reaches the harbour and not the town far from the coast, by day and by skip.
#[test]
fn a_harbour_is_reached_and_the_inland_town_is_not() {
    let run = |seed: u64, coast_km: f64, skip: bool| {
        let (mut st, mut or, _) = village(seed);
        st.sites.get_mut(site_a()).expect("site").hazard_site = Some(hz::Site {
            coast_km: Some(coast_km),
            elev_m: 2.0,
            ..hz::Site::flat(Biome::Grassland)
        });
        let day = today(&st).0 + 1;
        let (lat, lon) = here(&st);
        let t = years_of(&st.epoch, minute_of(&st, LocalDay(day), 600));
        let spec = ForcedEventSpec::new(Kind::Earthquake, t)
            .at(lat + 1.5, lon)
            .num("mw", 9.2)
            .flag("offshore", true)
            .flag("thrust", true);
        or.cataclysm = Some(schedule_with(&st, vec![spec], Some(false)));
        let ev = if skip {
            let (from, to) = (
                clock_start(&st, LocalDay(day)),
                clock_start(&st, LocalDay(day + 2)),
            );
            cataclysm_span(&mut st, &or, site_a(), from, to)
        } else {
            day_by_day(&mut st, &or, day..=day + 1)
        };
        (
            struck_places(&st, hz::HazardCause::Tsunami),
            dead_of(&ev, &death_code(hz::DeathCause::SweptByWave)).len(),
            hazard_rows(&ev, "event"),
        )
    };
    for skip in [false, true] {
        let mut swept = 0;
        for seed in 0..15 {
            let (wet, dead, rows) = run(seed, 1.0, skip);
            assert!(wet.values().all(|l| *l == 4), "seed {seed}: {wet:?}");
            assert!(
                rows.iter().any(|(_, d)| d.starts_with("tsunami.")),
                "seed {seed}: {rows:?}"
            );
            swept += dead + wet.len();
            let (wet, dead, rows) = run(seed, 400.0, skip);
            assert!(
                wet.is_empty() && dead == 0 && !rows.iter().any(|(_, d)| d.starts_with("tsunami.")),
                "seed {seed}: {rows:?}"
            );
        }
        assert!(
            swept > 0,
            "skip {skip}: the wave does nothing in the harbour"
        );
    }
}

/// A plague of the schedule makes people sick, at an instant that hangs on the person and the node alone: u of who
/// falls ill, at the share ln(1 - u) / ln(1 - attack) of its time, the severe among them as many as it kills.
#[test]
fn a_plague_makes_people_sick() {
    let start = YEAR + 100_000;
    // the final size of an epidemic with this reproduction number is one half
    let r0 = 2.0 * core::f64::consts::LN_2;
    let (mut all, mut ill, mut severe) = (0, 0, 0);
    for seed in 0..200 {
        let (mut st, or, ids) = village(seed);
        let spec = ForcedEventSpec::new(Kind::Pandemic, years_of(&st.epoch, minute(start)))
            .num("mortality", 0.02)
            .num("r0", r0)
            .num("duration_years", 2.0)
            .text("region", "home");
        let cw = schedule(&st, vec![spec]);
        let (lat, lon) = here(&st);
        let (from, mid, to) = (minute(YEAR), minute(2 * YEAR + 777), minute(4 * YEAR));
        let node = cw
            .nodes_at(
                lat,
                lon,
                years_of(&st.epoch, from),
                years_of(&st.epoch, to),
                query(),
            )
            .expect("nodes")
            .into_iter()
            .find(|n| n.channel == HazardChannel::Disease)
            .expect("the plague");
        assert!(
            (node.value - 0.5).abs() < 1e-3 && (node.death - 0.02).abs() < 1e-9,
            "{node:?}"
        );
        let ground = hz::Site::flat(Biome::Grassland);
        let (whole, _) = infections(&mut st, &or, &cw, site_a(), &ground, (from, to));
        let (mut parts, _) = infections(&mut st, &or, &cw, site_a(), &ground, (from, mid));
        parts.extend(infections(&mut st, &or, &cw, site_a(), &ground, (mid, to)).0);
        assert_eq!(whole, parts, "seed {seed}: a cut changes nobody");
        assert!(whole.windows(2).all(|w| w[0].0 <= w[1].0));
        let s = crate::det::stream(st.seed, crate::det::D_WIDE)
            .sub("infection")
            .sub(node.node.as_str());
        for (t, pid, _) in &whole {
            let share = we_core::math::ln_1p(-s.unit(*pid)) / we_core::math::ln_1p(-node.value);
            let want = node.start + (node.end - node.start) * share;
            assert!(
                (years_of(&st.epoch, *t) - want).abs() < 1e-9,
                "seed {seed}: {pid:?}"
            );
        }
        all += ids.len();
        ill += whole.len();
        severe += whole
            .iter()
            .filter(|(_, _, i)| *i == Infection::Ill { severe: true })
            .count();
    }
    let (ill_share, severe_share) = (ill as f64 / all as f64, severe as f64 / ill as f64);
    assert!((ill_share - 0.5).abs() < 0.08, "{ill} of {all}");
    // 0.04 of the ill die, of the severe 0.95
    assert!(
        severe > 0 && (severe_share - 0.04 / 0.95).abs() < 0.04,
        "{severe} of {ill}"
    );
}

/// What the plague does to the people of a skipped site: the rows of the sick come before those of the dead, everybody
/// there knows of the plague, and its dead die of an illness and not of a roll.
#[test]
fn who_dies_of_a_plague_was_ill_of_it() {
    let (mut fell_ill, mut died) = (0, 0);
    for seed in 0..12 {
        let (mut st, mut or, _) = village(seed);
        or.cataclysm = Some(schedule(&st, vec![plague(&st, YEAR + 1000, "home", 0.5)]));
        let (from, to) = (minute(YEAR), minute(YEAR + 200_000));
        let mut ev = cataclysm_span(&mut st, &or, site_a(), from, to);
        let day = st
            .sites
            .get(site_a())
            .expect("site")
            .clock(st.epoch)
            .local(minute(YEAR + 1000))
            .day
            .0;
        let fact = FactId::new(format!("hazard.pandemic.c1n0.d{day}")).expect("fact");
        for pid in st.residents(site_a()) {
            assert!(
                st.knowledge
                    .belief(ActorId::Person(pid), &fact, to)
                    .is_some(),
                "seed {seed}: {pid:?}"
            );
        }
        ev.extend(super::year_spans_and_shelter::live_on(
            &mut st,
            &or,
            to.saturating_add(Span::std_days(30)),
        ));
        let mut sick = BTreeSet::new();
        for (_, e) in &ev {
            match e {
                SimEvent::FellIll { who, .. } => {
                    sick.insert(*who);
                    fell_ill += 1;
                }
                SimEvent::PersonDied { who, cause, .. } if !cause.starts_with("cataclysm:") => {
                    assert!(sick.contains(who), "seed {seed}: {e:?}");
                    died += 1;
                }
                SimEvent::PersonDied { cause, .. } => {
                    assert_ne!(cause, "cataclysm:pandemic", "seed {seed}")
                }
                _ => {}
            }
        }
    }
    assert!(fell_ill > 0 && died > 0, "{fell_ill} ill, {died} dead");
}

/// A roof keeps off radiation and not hunger.
#[test]
fn a_roof_does_not_feed() {
    let p = |c: HazardChannel, indoor: f64| p_death(met(&[(c, 0.1)], indoor));
    assert!((p(HazardChannel::Hunger, 1.0) - 0.095_163).abs() < 1e-6);
    assert!((p(HazardChannel::Radiation, 1.0) - 0.067_606).abs() < 1e-6);
    for c in [HazardChannel::Hunger, HazardChannel::Radiation] {
        assert!((p(c, 0.0) - 0.095_163).abs() < 1e-6);
    }
    // half a day under the roof
    assert!(
        (met(
            &[(HazardChannel::Radiation, 0.1), (HazardChannel::Cold, 0.1)],
            0.5
        ) - 0.185)
            .abs()
            < 1e-12
    );
}

/// The ash of an eruption is one event of the ledger, and the harvest it buries makes grain dear on the same day.
#[test]
fn the_ash_of_an_eruption_makes_grain_dear() {
    let (mut st, mut or, _) = village(5);
    let day = today(&st).0 + 1;
    let (lat, lon) = here(&st);
    let t = years_of(&st.epoch, minute_of(&st, LocalDay(day), 600));
    let spec = ForcedEventSpec::new(Kind::Volcano, t)
        .at(lat + 0.9, lon)
        .num("vei", 6.0);
    or.cataclysm = Some(schedule(&st, vec![spec]));
    day_by_day(&mut st, &or, day..=day);
    let s = st.sites.get(site_a()).expect("site");
    let ash: Vec<f64> = s
        .hazards
        .events
        .iter()
        .filter_map(|e| {
            if let hz::HazardKind::Eruption { ash_m, .. } = e.data {
                Some(ash_m)
            } else {
                None
            }
        })
        .collect();
    assert_eq!(ash.len(), 1, "one eruption, not two: {ash:?}");
    assert!(ash[0] > 0.02 && ash[0] < 0.3, "{ash:?}");
    assert!(s.cataclysm_price > 1.0, "{}", s.cataclysm_price);
}

/// The drought of the ledger and that of the schedule are one harvest: the dearer of the two prices counts.
#[test]
fn two_droughts_are_one_harvest() {
    let (mut st, mut or, _) = village(69);
    or.cfg.hazards.grain_demand_elasticity = Some(-0.6);
    // today began before the world did
    let day = LocalDay(today(&st).0 + 1);
    // 0.5173^(1 / -0.6) = 3
    push_event(
        &mut st,
        site_a(),
        day,
        0,
        1440,
        "test",
        hz::HazardKind::Drought {
            loss: 1.0 - we_core::math::powf(3.0, -0.6),
            spi3: -2.0,
        },
    );
    let at = end_of(&st, day);
    local_day(&mut st, &or, site_a(), day, at);
    let season = at.saturating_add(Span::std_days(120));
    for (schedule, want) in [(1.0, 3.0), (2.0, 3.0), (4.0, 4.0)] {
        st.sites.get_mut(site_a()).expect("site").cataclysm_price = schedule;
        let f = grain_price_factor(&st, site_a(), season);
        assert!((f - want).abs() < 1e-6, "{schedule}: {f}");
    }
}

/// Puts a quake that brings nothing down at `minute` of `day` into the ledger.
fn tremor(st: &mut WorldState, day: LocalDay, minute: i64, mmi: f64) {
    push_event(
        st,
        site_a(),
        day,
        minute,
        1,
        "tremor",
        hz::HazardKind::Quake {
            mw: 5.0,
            dist_km: 30.0,
            mmi,
            collapse: 0.0,
            main: true,
            level: 0,
        },
    );
}

/// What a person believes of the quakes of `day`: how he knows it, how surely, how much it matters and how strong it was.
fn quake_belief(
    st: &WorldState,
    pid: PersonId,
    day: LocalDay,
) -> Option<(MemorySource, f64, f64, String)> {
    let fact = FactId::new(format!("hazard.quake.c1n0.d{}", day.0)).expect("fact");
    let b = st
        .knowledge
        .belief(ActorId::Person(pid), &fact, end_of(st, day))?;
    let Value::Map(m) = b.value else {
        panic!("a map")
    };
    let Some(Value::Str(strength)) = m.get("strength") else {
        panic!("a strength: {m:?}")
    };
    Some((
        b.record.source,
        b.record.conf,
        b.record.imp,
        strength.to_string(),
    ))
}

/// A light tremor of the night wakes nobody: who slept has only heard of it, who is away has not. A stronger one wakes.
#[test]
fn who_slept_has_only_heard() {
    for (minute, mmi, source, conf) in [
        (180, 4.5, MemorySource::Heard, 0.6),
        (840, 4.5, MemorySource::Seen, 0.9),
        (180, 6.0, MemorySource::Seen, 0.9),
    ] {
        let (mut st, or, ids) = village(66);
        // a soldier of a place without a camp is not there
        st.people.get_mut(ids[4]).expect("p").ext.squad = Some(crate::polity::SquadMembership {
            unit: "ten".to_string(),
            rank: crate::polity::Rank::Private,
            leader: ids[4],
            enemy: we_core::id::PolityId(1),
            kit: false,
        });
        let day = LocalDay(today(&st).0 + 1);
        tremor(&mut st, day, minute, mmi);
        let at = end_of(&st, day);
        local_day(&mut st, &or, site_a(), day, at);
        for pid in &ids[..4] {
            let (s, c, ..) = quake_belief(&st, *pid, day).expect("he knows of it");
            assert_eq!((s, c), (source, conf), "MMI {mmi} at {minute}: {pid:?}");
        }
        assert_eq!(
            quake_belief(&st, ids[4], day),
            None,
            "MMI {mmi} at {minute}: who is away"
        );
    }
}

/// Two quakes of a day are one fact, and it is the stronger that is remembered, whichever comes first.
#[test]
fn the_stronger_quake_of_the_day_is_remembered() {
    for [first, second] in [[5.0, 8.5], [8.5, 5.0]] {
        let (mut st, or, _) = village(66);
        let day = LocalDay(today(&st).0 + 1);
        tremor(&mut st, day, 480, first);
        tremor(&mut st, day, 900, second);
        let at = end_of(&st, day);
        local_day(&mut st, &or, site_a(), day, at);
        let key = format!("hazard.quake.c1n0.d{}", day.0);
        let told = &st.sites.get(site_a()).expect("site").wide.told;
        assert_eq!(told.iter().filter(|t| t.key == key).count(), 1, "{told:?}");
        for pid in st.residents(site_a()) {
            let (_, _, imp, strength) = quake_belief(&st, pid, day).expect("he knows of it");
            assert_eq!(
                (imp, strength.as_str()),
                (0.9, "terrible"),
                "{first} then {second}: {pid:?}"
            );
        }
    }
}

/// A house that burns at night is seen by its people and heard of by the town; the fact names the address, and two
/// fires on one day are two facts.
#[test]
fn whose_house_burnt() {
    let (mut saw, mut heard) = (0, 0);
    for seed in 61..75 {
        let (mut st, or, ids) = village(seed);
        let day = LocalDay(today(&st).0 + 1);
        let address = |st: &WorldState, p: PersonId| {
            st.people
                .get(p)
                .and_then(|p| p.ext.address)
                .expect("address")
        };
        let a = address(&st, ids[2]);
        let Some(other) = ids.iter().copied().find(|p| address(&st, *p) != a) else {
            continue;
        };
        let b = address(&st, other);
        for (pid, minute) in [(ids[2], 120), (other, 150)] {
            let place = st.people.get(pid).and_then(|p| p.ext.home).expect("home");
            push_event(
                &mut st,
                site_a(),
                day,
                minute,
                60,
                "test",
                hz::HazardKind::HouseFire { place },
            );
        }
        let at = end_of(&st, day);
        local_day(&mut st, &or, site_a(), day, at);
        let told: Vec<String> = st
            .sites
            .get(site_a())
            .expect("site")
            .wide
            .told
            .iter()
            .map(|t| t.key.clone())
            .collect();
        let key = |x: &Address| {
            told.iter()
                .find(|k| k.ends_with(&format!(".c1n0.d{}.{x}", day.0)))
                .cloned()
                .unwrap_or_else(|| panic!("seed {seed}: no news of {x}: {told:?}"))
        };
        assert_ne!(key(&a), key(&b), "seed {seed}");
        let fact = FactId::new(key(&a)).expect("fact");
        for pid in st.residents(site_a()) {
            let belief = st
                .knowledge
                .belief(ActorId::Person(pid), &fact, at)
                .expect("the town knows");
            let Value::Map(m) = &belief.value else {
                panic!("a map")
            };
            assert_eq!(
                m.get("address"),
                Some(&Value::text(a.to_string())),
                "seed {seed}"
            );
            if pid == ids[2] {
                assert_eq!(belief.record.source, MemorySource::Seen, "seed {seed}");
                saw += 1;
            } else if pid == other {
                assert_eq!(belief.record.source, MemorySource::Heard, "seed {seed}");
                heard += 1;
            }
        }
    }
    assert!(saw > 0 && heard > 0, "{saw} saw it, {heard} heard of it");
}

/// The floods of two towns on one day are two facts: who carries the one of his town to the other brings news there.
#[test]
fn two_floods_in_two_towns_are_two_facts() {
    let or = oracles(false);
    let (mut st, _) = world(66, &or);
    let (a, b) = (site_a(), crate::tests::site_b());
    let day = LocalDay(6);
    let news = News {
        kind: "flood",
        day,
        happened: st.now,
        strength: None,
        address: None,
        reach: Reach::Slow,
    };
    let now = st.now;
    for site in [a, b] {
        assert!(wide::tell(&mut st, &or, site, &news, now, false).is_empty());
    }
    let knows = |st: &WorldState, pid: PersonId, town: &str| {
        st.knowledge
            .belief(
                ActorId::Person(pid),
                &FactId::new(format!("hazard.flood.{town}.d6")).expect("fact"),
                now,
            )
            .is_some()
    };
    for (site, own, other) in [(a, "c1n0", "c2n0"), (b, "c2n0", "c1n0")] {
        for pid in st.residents(site) {
            assert!(
                knows(&st, pid, own) && !knows(&st, pid, other),
                "{pid:?} of {own}"
            );
        }
    }
}

/// What acted already before the first look is no news and gives no row, but its price is there.
#[test]
fn what_acts_already_is_no_news() {
    let (mut st, mut or, _) = village(80);
    // the drought is over by then and the harvest still fails
    or.cataclysm = Some(schedule(&st, vec![mild_drought(&st, YEAR)]));
    let at = minute(2 * YEAR);
    let day = LocalDay(
        st.sites
            .get(site_a())
            .expect("site")
            .clock(st.epoch)
            .local(at)
            .day
            .0
            - 1,
    );
    let lived = was_lived(&st, site_a(), at);
    let ev = cataclysm_day(&mut st, &or, site_a(), day, at, lived);
    assert!(
        !ev.iter()
            .any(|e| matches!(e, SimEvent::Hazard { kind, .. } if kind == "cataclysm")),
        "{ev:?}"
    );
    let s = st.sites.get(site_a()).expect("site");
    assert!(s.wide.told.is_empty(), "{:?}", s.wide.told);
    assert!(
        s.cataclysm_price > 1.0 && s.cataclysm_seen.len() == 1,
        "{} {:?}",
        s.cataclysm_price,
        s.cataclysm_seen
    );
}
