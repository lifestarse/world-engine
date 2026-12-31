//! Tests of lost homes and ruins, a missing month climate, the place id domain and panic that breaks off acts, with event fixtures.

use super::*;

/// Review pass 4: a widow has another address than the home she still sleeps in, though she lost nothing: `ext.home`
/// names the old dwelling until the graph is rebuilt. When a quake brings that one down, the ruin is at the old address,
/// and the new one, which stands, gets no row.
#[test]
pub(super) fn a_home_that_falls_is_a_ruin_at_its_own_address_not_at_a_newer_one() {
    let mut cases = 0;
    for seed in 61..75 {
        let (mut st, mut or, [head, widow]) = couple(seed);
        rebuild_graph(&mut st, &mut or);
        let (day, old) = (today(&st), shared_address(&st, [head, widow]));
        let at = end_of(&st, day);
        let before: BTreeSet<String> = st
            .residents(site_a())
            .into_iter()
            .map(|p| dwelling_key(st.people.get(p).expect("p")))
            .collect();
        assert_ne!(readdress(&mut st, &[widow], &old), old);
        quake(&mut st, day);
        local_day(&mut st, &or, site_a(), day, at);
        let rows: BTreeSet<String> = st
            .sites
            .get(site_a())
            .expect("site")
            .wide
            .damage
            .keys()
            .cloned()
            .collect();
        assert!(
            rows.is_subset(&before),
            "seed {seed}: a ruin where nobody lived: {rows:?}, homes {before:?}"
        );
        let p = st.people.get(widow).expect("widow");
        if !p.core.alive {
            continue;
        }
        cases += 1;
        assert_eq!(
            p.ext.displaced.as_ref().map(|d| &d.from),
            Some(&old),
            "seed {seed}"
        );
        assert!(
            damage_row(&st, &old).is_some_and(|l| l >= hz::DISPLACE_LEVEL),
            "seed {seed}: {old} is a ruin"
        );
        assert!(
            p.ext
                .address
                .as_ref()
                .is_some_and(|a| !rows.contains(&a.to_string())),
            "seed {seed}: the widow lives in a ruin"
        );
    }
    assert!(
        cases > 0,
        "a widow with a new address lives through the quake"
    );
}

/// A fire in a stranger's house moves nobody who lost nothing: the widow of a dead head stays where she lives.
#[test]
pub(super) fn a_widow_keeps_her_home_when_a_strangers_house_burns() {
    let mut cases = 0;
    for seed in 61..100 {
        let (mut st, or, [head, widow]) = couple(seed);
        let (day, now, old) = (
            LocalDay(today(&st).0 + 1),
            st.now,
            shared_address(&st, [head, widow]),
        );
        let at = end_of(&st, day);
        apply_deaths(&mut st, &or, &[(head, "test".to_string())], now);
        let ev = crate::wide::house_fires(&mut st, &or, site_a(), day, at, 0.5);
        let burnt = ev.iter().any(|e| matches!(e, SimEvent::HomeDamaged { .. }));
        let p = st.people.get(widow).expect("widow");
        if !burnt || !p.core.alive || p.ext.displaced.is_some() {
            continue;
        }
        cases += 1;
        assert_eq!(p.ext.address, Some(old), "seed {seed}");
    }
    assert!(cases > 0, "a stranger's house burns and hers does not");
}

pub(super) fn damage_row(st: &WorldState, a: &Address) -> Option<u8> {
    st.sites
        .get(site_a())
        .expect("site")
        .wide
        .damage
        .get(&a.to_string())
        .map(|d| d.level)
}

/// Review pass 2: a home that falls is kept by its address too, so the loss of the next home does not
/// lead back into the first ruin, which `ext.displaced` no longer names.
#[test]
pub(super) fn a_second_lost_home_does_not_send_the_household_back_to_the_first() {
    let (mut st, or, both) = couple(61);
    let mut ruins = vec![shared_address(&st, both)];
    for home in [900, 950] {
        // the place graph names the home of the present address
        live_in(&mut st, &both, PlaceId(home));
        let ev = fall(&mut st, &or, &both, PlaceId(home));
        assert_eq!(
            ev.iter()
                .filter(|e| matches!(e, SimEvent::Displaced { .. }))
                .count(),
            2,
            "{ev:?}"
        );
        let next = shared_address(&st, both);
        assert!(
            !ruins.contains(&next),
            "home {home}: back in {next} of {ruins:?}"
        );
        for a in &ruins {
            assert_eq!(damage_row(&st, a), Some(4), "home {home}: {a} is a ruin");
        }
        ruins.push(next);
    }
}

/// Review pass 2: the household fires of a midnight come before its local hazards. A quake that brings
/// down the house that has just burnt hits the old address, not the one its people were given since.
#[test]
pub(super) fn a_quake_after_a_household_fire_of_the_same_night_keeps_the_new_home() {
    let (mut st, or, both, burnt) = (61..90)
        .find_map(|seed| {
            let (mut st, or, both) = couple(seed);
            let (burnt, day, at) = (shared_address(&st, both), today(&st), st.now);
            crate::wide::house_fires(&mut st, &or, site_a(), day, at, 1.0);
            // Every house burns, each at its own minute: the hosts' house must have burnt before they moved in.
            let once = |p: &crate::state::Person| {
                p.core.alive && p.ext.displaced.as_ref().is_some_and(|d| d.from == burnt)
            };
            both.iter()
                .all(|p| st.people.get(*p).is_some_and(once))
                .then_some((st, or, both, burnt))
        })
        .expect("a couple that survives the fire");
    let new = shared_address(&st, both);
    assert_ne!(new, burnt);
    let ev = fall(&mut st, &or, &both, PlaceId(900));
    assert!(
        !ev.iter().any(|e| matches!(e, SimEvent::Displaced { .. })),
        "the home is lost once: {ev:?}"
    );
    assert_eq!(shared_address(&st, both), new);
    for p in both {
        assert_eq!(
            st.people
                .get(p)
                .and_then(|p| p.ext.displaced.as_ref())
                .map(|d| d.from),
            Some(burnt)
        );
    }
    assert_eq!(
        (damage_row(&st, &burnt), damage_row(&st, &new)),
        (Some(4), None)
    );
}

/// Review pass 2: a home that was only fled may still stand: the flight is recorded, but the address is
/// no ruin.
#[test]
pub(super) fn a_home_that_was_only_fled_is_no_ruin() {
    let (mut st, or, both) = couple(61);
    let (day, at, home) = (today(&st), st.now, shared_address(&st, both));
    let displaced = hz::Displaced {
        day: day.0,
        cause: hz::HazardCause::Wildfire,
        home: Some(PlaceId(900)),
    };
    let ev = apply_world_effects(
        &mut st,
        &or,
        site_a(),
        day,
        at,
        &[WorldEffect::Fled {
            event: "wildfire_reach.test".into(),
            person: both[0],
            displaced: Some(displaced),
        }],
    );
    assert!(
        ev.iter()
            .any(|e| matches!(e, SimEvent::Displaced { who, .. } if *who == both[0])),
        "{ev:?}"
    );
    assert_eq!(
        st.people
            .get(both[0])
            .and_then(|p| p.ext.displaced.as_ref())
            .map(|d| d.from),
        Some(home)
    );
    assert_eq!(damage_row(&st, &home), None);
}

/// Review pass 2, through the whole hazard day: a quake on each of three days brings every house down,
/// and the place graph is rebuilt in between. Nobody is ever rehoused in a ruin of the days before.
#[test]
pub(super) fn a_household_never_returns_to_a_ruin_it_left() {
    let mut whole = 0;
    for seed in 61..69 {
        let (mut st, or, _) = calm_village(seed);
        let d0 = today(&st).0;
        let mut ruins: BTreeSet<Address> = BTreeSet::new();
        for k in 0..3 {
            // the rebuilt graph: a new home place for each address
            let mut homes: BTreeMap<Address, PlaceId> = BTreeMap::new();
            for pid in st.residents(site_a()) {
                let a = st
                    .people
                    .get(pid)
                    .and_then(|p| p.ext.address)
                    .expect("address");
                let new = PlaceId(1000 * (k + 1) + homes.len() as u64);
                live_in(&mut st, &[pid], *homes.entry(a).or_insert(new));
            }
            ruins.extend(homes.into_keys());
            let day = LocalDay(d0 + k as i64);
            quake(&mut st, day);
            let at = end_of(&st, day);
            local_day(&mut st, &or, site_a(), day, at);
            for pid in st.residents(site_a()) {
                let p = st.people.get(pid).expect("p");
                let (left, now) = (
                    &p.ext.displaced.as_ref().expect("displaced").from,
                    p.ext.address.as_ref().expect("address"),
                );
                assert!(
                    damage_row(&st, left).is_some_and(|l| l >= hz::DISPLACE_LEVEL),
                    "seed {seed} day {k}: {left} is a ruin"
                );
                assert!(
                    !ruins.contains(now),
                    "seed {seed} day {k}: {pid:?} is back in {now}"
                );
            }
        }
        whole += usize::from(!st.residents(site_a()).is_empty());
    }
    assert!(whole > 0, "somebody lives through all three quakes");
}

/// Review pass 3: the place graph is not rebuilt between the losses (a day shorter than the standard
/// day), however far apart they are, as long as nothing is built again. A household fire takes every first home, and
/// each later quake meets the people where they live by then: never in a ruin they left, and the next home is lost,
/// recorded and replaced as the first one.
#[test]
pub(super) fn the_next_home_is_lost_without_a_rebuilt_place_graph() {
    for (day_min, step) in [(1200, 1), (1440, 20)] {
        let mut whole = 0;
        for seed in 61..69 {
            let (mut st, or, _) = calm_village(seed);
            // Each is a household of his own: nobody is taken in by a neighbour whose house burns later that day.
            for pid in st.residents(site_a()) {
                st.people.get_mut(pid).expect("p").core.head = None;
            }
            let s = st.sites.get_mut(site_a()).expect("site");
            s.local_day = crate::time::SiteDay::unit(day_min, s.lon);
            off_screen(&mut st);
            let place_of = |a: &Address| home_place_id(st.seed, site_a(), &a.to_string());
            let live: Vec<(PersonId, PlaceId)> = st
                .people
                .iter()
                .filter_map(|(id, p)| p.ext.address.as_ref().map(|a| (id, place_of(a))))
                .collect();
            for (pid, home) in live {
                live_in(&mut st, &[pid], home);
            }
            let d0 = today(&st).0;
            let mut ruins: BTreeSet<Address> = BTreeSet::new();
            for k in 0..3 {
                let what = format!("{day_min} min, seed {seed}, loss {k}");
                let day = LocalDay(d0 + k * step);
                let at = end_of(&st, day);
                let before: BTreeMap<PersonId, Address> = st
                    .residents(site_a())
                    .into_iter()
                    .map(|p| {
                        (
                            p,
                            st.people
                                .get(p)
                                .and_then(|p| p.ext.address)
                                .expect("address"),
                        )
                    })
                    .collect();
                let mut ev = Vec::new();
                if k == 0 {
                    ev.extend(crate::wide::house_fires(
                        &mut st,
                        &or,
                        site_a(),
                        day,
                        at,
                        1.0,
                    ));
                } else {
                    quake(&mut st, day);
                }
                ev.extend(local_day(&mut st, &or, site_a(), day, at));
                ruins.extend(before.values().cloned());
                let lost: BTreeSet<PlaceId> = ruins
                    .iter()
                    .map(|a| home_place_id(st.seed, site_a(), &a.to_string()))
                    .collect();
                for pid in st.residents(site_a()) {
                    let (p, old) = (st.people.get(pid).expect("p"), &before[&pid]);
                    let home = home_place_id(st.seed, site_a(), &old.to_string());
                    let d = p.ext.displaced.as_ref().expect("displaced");
                    assert_eq!(
                        ev.iter()
                            .filter(|e| matches!(e, SimEvent::Displaced { who, .. } if *who == pid))
                            .count(),
                        1,
                        "{what}: {pid:?}"
                    );
                    assert_eq!(
                        (&d.from, d.home, p.ext.home),
                        (old, Some(home), Some(home)),
                        "{what}: {pid:?}"
                    );
                    assert!(
                        st.sites
                            .get(site_a())
                            .expect("site")
                            .hazards
                            .damage
                            .contains_key(&home),
                        "{what}: {old} was struck"
                    );
                    assert!(
                        damage_row(&st, old).is_some_and(|l| l >= hz::DISPLACE_LEVEL),
                        "{what}: {old} is a ruin"
                    );
                    let new = p.ext.address.as_ref().expect("address");
                    assert!(
                        !ruins.contains(new) && damage_row(&st, new).is_none(),
                        "{what}: {pid:?} is in {new}"
                    );
                }
                let next = site_places(&st, None, site_a(), at);
                assert!(
                    next.iter().all(|p| !lost.contains(&p.id)),
                    "{what}: a ruin is still somebody's home"
                );
            }
            whole += usize::from(!st.residents(site_a()).is_empty());
        }
        assert!(whole > 0, "somebody lives through all three losses");
    }
}

/// The home is lost at the minute it falls: the second quake of the day finds nobody in the ruin of the first, and brings
/// the next home down where the people live by then.
#[test]
pub(super) fn an_aftershock_does_not_find_him_in_the_ruin() {
    let mut met = 0;
    for seed in 61..75 {
        let (mut st, or, _) = calm_village(seed);
        off_screen(&mut st);
        let day = LocalDay(today(&st).0 + 1);
        let (morning, afternoon) = (minute_of(&st, day, 600), minute_of(&st, day, 900));
        let first: BTreeMap<PersonId, (PlaceId, Address)> = st
            .residents(site_a())
            .into_iter()
            .map(|p| {
                let x = &st.people.get(p).expect("p").ext;
                (p, (x.home.expect("home"), x.address.expect("address")))
            })
            .collect();
        quake_at(&mut st, day, 600);
        quake_at(&mut st, day, 900);
        let (gone, to) = (
            first.values().map(|x| x.0).collect::<BTreeSet<_>>(),
            clock_start(&st, day),
        );
        assert!(site_places(&st, None, site_a(), to)
            .iter()
            .all(|p| gone.contains(&p.id)));
        draw_day(&mut st, &or, site_a(), day, to);
        let before = minute_of(&st, day, 899);
        strike_due(&mut st, &or, site_a(), before, false);
        let ruins = st.sites.get(site_a()).expect("site").hazards.damage.clone();
        for pid in st.residents(site_a()) {
            let p = st.people.get(pid).expect("p");
            assert_eq!(
                p.ext.displaced.as_ref().map(|d| (d.from, d.at)),
                Some((first[&pid].1, morning)),
                "seed {seed}"
            );
            let home = home_on(st.seed, p, afternoon).expect("a next home");
            assert!(
                !gone.contains(&home),
                "seed {seed}: {pid:?} is still in the ruin"
            );
            let places = site_places(&st, None, site_a(), afternoon);
            assert!(
                matches!(stand_of(&st, None, &places, pid, afternoon, None), Stand::In(x) if x.id == home),
                "seed {seed}"
            );
        }
        let next: BTreeMap<PersonId, Address> = st
            .residents(site_a())
            .into_iter()
            .map(|p| {
                (
                    p,
                    st.people
                        .get(p)
                        .and_then(|p| p.ext.address)
                        .expect("address"),
                )
            })
            .collect();
        let end = end_of(&st, day);
        strike_due(&mut st, &or, site_a(), end, false);
        let s = st.sites.get(site_a()).expect("site");
        for (place, d) in &ruins {
            assert_eq!(
                s.hazards.damage.get(place),
                Some(d),
                "seed {seed}: a ruin does not fall twice"
            );
        }
        for pid in st.residents(site_a()) {
            let d = st
                .people
                .get(pid)
                .and_then(|p| p.ext.displaced.as_ref())
                .expect("displaced");
            assert_eq!(
                (d.from, d.at),
                (next[&pid], afternoon),
                "seed {seed}: {pid:?}"
            );
            met += 1;
        }
    }
    assert!(met > 0, "somebody lives through both");
}

impl WeatherOracle for OddDaysWithoutMonth {
    fn at(&self, lat: f64, lon: f64, at: Instant) -> Option<WeatherSample> {
        Mild.at(lat, lon, at)
    }
    fn hazard_hours(
        &self,
        lat: f64,
        lon: f64,
        start: Instant,
        hours: u32,
    ) -> Option<Vec<HazardHour>> {
        Stormy.hazard_hours(lat, lon, start, hours)
    }
    fn month_climate(&self, lat: f64, lon: f64, at: Instant) -> Option<MonthClimate> {
        if at.minute().0.div_euclid(1440) % 2 != 0 {
            return None;
        }
        Stormy.month_climate(lat, lon, at)
    }
}

/// Review pass 1: a day without month climate is a gap and is not stepped, neither as a missed day
/// (it used to take the month of the settled day) nor as the settled one.
#[test]
pub(super) fn a_day_without_month_climate_is_a_gap() {
    let run = |wx: Arc<dyn WeatherOracle>| {
        let (mut st, mut or, _) = calm_village(6);
        or.weather = Some(wx);
        let mut d0 = today(&st).0;
        if clock_start(&st, LocalDay(d0)).minute().0.div_euclid(1440) % 2 != 0 {
            d0 += 1;
        }
        let mut settle = |d: i64| {
            let at = end_of(&st, LocalDay(d));
            local_day(&mut st, &or, site_a(), LocalDay(d), at)
        };
        settle(d0);
        let caught_up = settle(d0 + 2);
        let settled = settle(d0 + 3);
        let stepped = st
            .sites
            .get(site_a())
            .expect("site")
            .hazards
            .events
            .iter()
            .any(|e| e.day == d0 + 1);
        let gap = |ev: &[SimEvent], end: &str| {
            ev.iter().any(|e| matches!(e, SimEvent::Gap { code } if code.starts_with("sim.hazards.no_month_climate:") && code.ends_with(end)))
        };
        let missed = gap(&caught_up, &format!(":d{}", d0 + 1));
        assert!(
            !has_gap(&caught_up, "sim.hazards.no_hourly_weather")
                && !has_gap(&settled, "sim.hazards.no_hourly_weather")
        );
        (missed, stepped, gap(&settled, ""))
    };
    assert_eq!(
        run(Arc::new(Stormy)),
        (false, true, false),
        "every day has its month"
    );
    assert_eq!(run(Arc::new(OddDaysWithoutMonth)), (true, false, true));
}

/// Puts a person in the street, away from home, busy and asleep until minute `until`.
pub(super) fn asleep_in_the_street(
    st: &mut WorldState,
    or: &WorldOracles,
    pid: PersonId,
    until: i64,
) {
    let street = we_contracts::effect::Location {
        place: PlaceId(80),
        pos: None,
    };
    let at = st.now;
    apply_effects(
        st,
        or,
        &[Effect::Move {
            who: ActorId::Person(pid),
            to: street,
        }],
        None,
        at,
    )
    .expect("move");
    let p = st.people.get_mut(pid).expect("p");
    (p.plan.busy_until, p.ext.woke) = (until, until);
}

/// The minutes at which the action and the sleep of a person end.
pub(super) fn plan_ends(st: &WorldState, pid: PersonId) -> (i64, i64) {
    let p = st.people.get(pid).expect("p");
    (p.plan.busy_until, p.ext.woke)
}

/// Review pass 3: a threat no stronger than the fear a person still has is no news to them: no
/// second fear save, no event, no broken-off action. A stronger one frightens them more.
#[test]
pub(super) fn a_weaker_threat_does_not_frighten_the_frightened_again() {
    let (mut st, or, ids) = calm_village(71);
    let at = st.now;
    let now = at.minute().0;
    let late = now + 600;
    for pid in &ids {
        asleep_in_the_street(&mut st, &or, *pid, late);
        st.people.get_mut(*pid).expect("p").mind.fear =
            we_mind::mind::morale::FearAnchor { m: now, v: 50.0 };
    }
    for k in 0..40 {
        for x in [10.0, 50.0] {
            let ev = frighten(
                &mut st,
                &or,
                at,
                &format!("k{k}"),
                ids.iter().map(|p| (*p, x)),
            );
            assert!(ev.is_empty(), "threat {x}: {ev:?}");
        }
    }
    for pid in &ids {
        assert_eq!(
            (fear_at(&st, &or, *pid, at), plan_ends(&st, *pid)),
            (50.0, (late, late)),
            "{pid:?}"
        );
    }
    let ev = frighten(&mut st, &or, at, "stronger", ids.iter().map(|p| (*p, 60.0)));
    let changed = ev
        .iter()
        .filter(|e| {
            matches!(
                e,
                SimEvent::Mind(we_mind::events::MindEvent::FearChanged(_))
            )
        })
        .count();
    assert_eq!(changed, ids.len(), "{ev:?}");
    for pid in &ids {
        let fear = fear_at(&st, &or, *pid, at);
        assert!(fear == 60.0 || fear == 90.0, "{pid:?}: {fear}");
    }
    assert_eq!(
        plan_ends(&st, ids[0]),
        (now, now),
        "who may flee now decides again"
    );
}

/// Review pass 3: a panic settled for an instant the clock has already left never sends a person
/// back in time: one that has faded by now breaks nothing off, one that has not ends the action now.
#[test]
pub(super) fn a_panic_of_a_past_instant_breaks_off_at_the_clock() {
    use we_core::time::Span;
    let run = |ago_min: i64| {
        let (mut st, or, ids) = calm_village(72);
        let (me, now) = (ids[0], st.now.minute().0);
        asleep_in_the_street(&mut st, &or, me, now + 600);
        let at = st.now.saturating_add(Span::minutes(-ago_min));
        frighten(&mut st, &or, at, "test", [(me, 100.0)]);
        assert_eq!(
            fear_at(&st, &or, me, at),
            100.0,
            "a panic at its own instant"
        );
        let (busy, woke) = plan_ends(&st, me);
        (busy - now, woke - now)
    };
    assert_eq!(run(2 * 1440), (600, 600), "faded two days ago");
    assert_eq!(run(1), (0, 0), "still a panic a minute later");
}

/// Review pass 4: a site that was Statistical comes back into focus minutes after its local midnight,
/// and the quake of the last minutes of the day it missed is settled in the next advance. The missed day comes before
/// the turns of the NPCs, so a panic sends nobody back over hours they have lived already, and the
/// result does not depend on the length of the advance (w1 6.1).
#[test]
pub(super) fn a_panic_of_a_missed_day_repeats_no_hour_already_lived() {
    use we_core::sched::Lod;
    use we_core::time::Span;
    let run = |seed: u64, steps: &[i64]| {
        let (mut st, mut or, ids) = calm_village(seed);
        rebuild_graph(&mut st, &mut or);
        let day = today(&st);
        let back = end_of(&st, day).saturating_add(Span::minutes(2));
        st.set_site_lod(site_a(), Lod::Statistical).expect("lod");
        crate::daily::advance(&mut st, &or, &mut NoExecutor, back).expect("skip");
        // two minutes before midnight, so that a panic still lasts when the clock goes on
        quake_at(&mut st, day, 1438);
        st.set_site_lod(site_a(), Lod::Active).expect("lod");
        for pid in ids {
            let home = st.people.get(pid).and_then(|p| p.ext.home).expect("home");
            let to = we_contracts::effect::Location {
                place: home,
                pos: None,
            };
            apply_effects(
                &mut st,
                &or,
                &[Effect::Move {
                    who: ActorId::Person(pid),
                    to,
                }],
                None,
                back,
            )
            .expect("move");
        }
        let mut ev = Vec::new();
        for m in steps {
            ev.extend(
                crate::daily::advance_minutes(&mut st, &or, &mut NoExecutor, *m).expect("advance"),
            );
        }
        (st, ev, back)
    };
    let mut fled = 0;
    for seed in 40..60 {
        let (long, ev, back) = run(seed, &[600]);
        let mut free: BTreeMap<ActorId, (Instant, Instant)> = BTreeMap::new();
        for e in &ev {
            if let SimEvent::Action {
                actor, verb, start, ..
            } = e
            {
                assert!(*start >= back, "seed {seed}: {actor:?} starts {verb:?} at {start:?}, before the return at {back:?}");
            }
            let SimEvent::Action {
                actor,
                verb,
                done: true,
                start,
                end,
                ..
            } = e
            else {
                continue;
            };
            let last = free.get(actor).copied();
            // A cry for help breaks off what he is at (`care::cry_for_help`): in the hours it was to take he sees to another.
            let called = last.is_some_and(|(since, until)| {
                ev.iter().any(|e| {
                    matches!(e, SimEvent::Care { by, whom, at, .. }
                        if ActorId::Person(*by) == *actor && by != whom && (since..until).contains(at))
                })
            });
            assert!(
                called || last.is_none_or(|(_, t)| *start >= t),
                "seed {seed}: {actor:?} starts {verb:?} at {start:?}, busy {last:?}"
            );
            free.insert(*actor, (*start, *end));
            fled += usize::from(verb.as_str() == crate::action::FLEE && *start == back);
        }
        let (short, _, _) = run(seed, &[10; 60]);
        assert_eq!(long.act.n, short.act.n, "seed {seed}: actions taken");
        assert_eq!(
            long.fingerprint().expect("fp"),
            short.fingerprint().expect("fp"),
            "seed {seed}"
        );
    }
    assert!(fled > 0, "somebody still panics when the clock goes on");
}

/// Review pass 4: the place id domain is this crate's, so its `DOMAINS` lists it (the workspace
/// uniqueness check reads only those lists), under the string stored place ids were derived from.
#[test]
pub(super) fn the_place_id_domain_is_listed_by_its_owner() {
    assert_eq!(DOMAIN_PLACES.0, "world.places");
    assert_eq!(
        crate::DOMAINS
            .iter()
            .filter(|d| d.0 == DOMAIN_PLACES.0)
            .count(),
        1
    );
}

/// Fear breaks off the action of the people the NPC loop decides for and of a controlled person, who is asked whether
/// he has somewhere to run or not; never of who is in a scene, a squad or custody, and of nobody when fear has no
/// role in the agency.
#[test]
pub(super) fn fear_breaks_off_the_npc_and_the_controlled() {
    use crate::state::ControlKind;
    let run = |fear_role: bool| {
        let (mut st, mut or, ids) = calm_village(69);
        or.mind.agency.fear_role = fear_role;
        let at = st.now;
        let late = at.minute().0 + 600;
        let [npc, player, stray, soldier, captive] = ids[..] else {
            panic!("five people")
        };
        for (i, pid) in ids[1..].iter().enumerate() {
            st.set_control(
                *pid,
                ControlKind::External(we_contracts::keys::ControllerId(1 + i as u64)),
            )
            .expect("control");
        }
        for pid in &ids {
            asleep_in_the_street(&mut st, &or, *pid, late);
        }
        let x = &mut st.people.get_mut(stray).expect("p").ext;
        (x.home, x.address) = (None, None);
        st.people.get_mut(soldier).expect("p").ext.squad = Some(crate::polity::SquadMembership {
            unit: "ten".to_string(),
            rank: crate::polity::Rank::Private,
            leader: soldier,
            enemy: we_core::id::PolityId(1),
            kit: false,
        });
        st.society
            .captives
            .insert(captive, crate::law::law_custody(captive, at));
        frighten(&mut st, &or, at, "test", ids.iter().map(|p| (*p, 100.0)));
        for pid in &ids {
            assert!(fear_at(&st, &or, *pid, at) >= or.mind.morale.flee_threshold);
        }
        assert!(
            crate::action::flee_target(&st, &or, npc, at).is_some(),
            "he has a home to run to"
        );
        assert!(
            crate::action::flee_target(&st, &or, stray, at).is_none(),
            "he has none"
        );
        // minutes from now to the end of the action and of the sleep
        [npc, player, stray, soldier, captive].map(|pid| {
            let (busy, woke) = plan_ends(&st, pid);
            (busy - at.minute().0, woke - at.minute().0)
        })
    };
    let (stopped, goes_on) = ((0, 0), (600, 600));
    assert_eq!(run(true), [stopped, stopped, stopped, goes_on, goes_on]);
    assert_eq!(run(false), [goes_on; 5]);
}

/// The same for who is in a scene: its fear is the scene's.
#[test]
pub(super) fn fear_leaves_who_is_in_a_scene_alone() {
    let (mut st, or, ids) = calm_village(69);
    let (me, at) = (ids[0], st.now);
    let late = at.minute().0 + 600;
    st.set_control(
        me,
        crate::state::ControlKind::External(we_contracts::keys::ControllerId(1)),
    )
    .expect("control");
    asleep_in_the_street(&mut st, &or, me, late);
    st.people.get_mut(me).expect("p").scene_held = Some(we_core::id::SceneId(1));
    frighten(&mut st, &or, at, "test", [(me, 100.0)]);
    assert_eq!(plan_ends(&st, me), (late, late));
}

pub(super) fn minute(m: i64) -> Instant {
    Instant::at_minute(m)
}

/// A planet with next to no cataclysms but `forced`: all sea and no plates or volcanoes, the region
/// "home" around site a and "away" two degrees to the north.
pub(super) fn schedule(st: &WorldState, forced: Vec<ForcedEventSpec>) -> Arc<CataclysmWorld> {
    schedule_with(st, forced, None)
}

/// `schedule` with or without the aftershocks of its quakes (None = as by default, with them).
pub(super) fn schedule_with(
    st: &WorldState,
    forced: Vec<ForcedEventSpec>,
    aftershocks: Option<bool>,
) -> Arc<CataclysmWorld> {
    let (lat, lon) = st
        .sites
        .get(site_a())
        .map(|s| (s.lat, s.lon))
        .expect("site");
    let mut planet = PlanetInput::earthlike(vec![
        Region::new("home", lat, lon, 1e6),
        Region::new("away", lat + 2.0, lon, 1e6),
    ]);
    planet.ocean_fraction = 1.0;
    planet.volcanism_index = 0.0;
    let impact = Some(PowerLaw {
        coeff: 1e-12,
        slope: 1.0,
    });
    let rates = RateInjection {
        impact,
        flare_factor: Some(0.0),
        stellar: Some(Vec::new()),
    };
    let options = WorldOptions {
        rates,
        aftershocks,
        ..WorldOptions::default()
    };
    Arc::new(
        CataclysmWorld::with_options(3, planet, vec![], forced, options).expect("cataclysm world"),
    )
}

/// A drought too mild to kill, from minute `start` for half a year; the harvest fails from a tenth of a
/// year (52 596 min) after its start for one year.
pub(super) fn mild_drought(st: &WorldState, start: i64) -> ForcedEventSpec {
    ForcedEventSpec::new(Kind::Drought, years_of(&st.epoch, minute(start)))
        .num("deficit", 0.1)
        .num("duration_years", 0.5)
        .num("radius_km", 500.0)
        .text("region", "home")
}

pub(super) fn plague(st: &WorldState, start: i64, region: &str, mortality: f64) -> ForcedEventSpec {
    ForcedEventSpec::new(Kind::Pandemic, years_of(&st.epoch, minute(start)))
        .num("mortality", mortality)
        .num("r0", 2.5)
        .num("duration_years", 2.0)
        .text("region", region)
}

/// The instants and details of the hazard rows of one kind.
pub(super) fn hazard_rows(ev: &[(Instant, SimEvent)], want: &str) -> Vec<(Instant, String)> {
    ev.iter()
        .filter_map(|(t, e)| {
            if let SimEvent::Hazard { kind, detail, .. } = e {
                (kind == want).then(|| (*t, detail.clone()))
            } else {
                None
            }
        })
        .collect()
}

/// The price factor of the highest food level that acts in `[m0, m1]`.
pub(super) fn price_at(st: &WorldState, cw: &CataclysmWorld, m0: i64, m1: i64) -> f64 {
    let (lat, lon) = st
        .sites
        .get(site_a())
        .map(|s| (s.lat, s.lon))
        .expect("site");
    let acting = cw
        .acting(
            lat,
            lon,
            years_of(&st.epoch, minute(m0)),
            years_of(&st.epoch, minute(m1)),
            Detail::Near,
            Some(hz::Site::flat(Biome::Grassland).query_site()),
        )
        .expect("acting");
    cataclysm_grain_factor(
        acting
            .iter()
            .filter(|a| is_food_channel(a.channel))
            .map(|a| a.level)
            .fold(0.0, f64::max),
    )
}
