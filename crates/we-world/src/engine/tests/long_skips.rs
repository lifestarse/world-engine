//! Tests of long and far skips and their new generations, and of link gaps, the fingerprint and a save without body state.

use super::*;

/// Who moved since the last standard midnight lives at the new home from the first day of a long
/// skip, folded days included: brothers who moved in with the head eat from his purse in the fold, and when one of them
/// freezes there the others are beside him and know it at once.
#[test]
pub(super) fn a_fold_starts_with_the_homes_of_its_first_day() {
    let run = |refreshed: bool| {
        let (mut e, people) = penniless_brothers(74, false);
        e.or.cfg.max_catchup_days = 40;
        let (head, kin) = people.split_first().expect("residents");
        let address = e.st.people.get(*head).expect("head").ext.address;
        assert!(address.is_some(), "the head has an address");
        for pid in kin {
            e.st.people.get_mut(*pid).expect("brother").ext.address = address;
        }
        assert!(
            e.graphs != e.graphs_of_state(),
            "the graphs still have the old homes"
        );
        if refreshed {
            e.refresh_places();
        }
        e.advance(Span::std_days(100)).expect("advance");
        let folded: Vec<i64> = e
            .god()
            .events_of::<SimEvent>()
            .expect("events")
            .into_iter()
            .filter_map(|ev| match ev {
                SimEvent::RolledUp { net_cash, .. } => Some(net_cash),
                _ => None,
            })
            .collect();
        // How they live, not the whole world: the things of the old homes are carried over at another minute, and what they lie
        // with is aged up to that minute.
        let all: Vec<_> =
            e.st.people
                .iter()
                .map(|(id, p)| (id, serde_json::to_value(p).expect("a person")))
                .collect();
        (folded, all, e.st.ties.clone())
    };
    let late = run(false);
    assert_eq!(late.0.len(), 1, "one fold: {:?}", late.0);
    assert!(late == run(true));
}

/// A household that moves together inside a long skip shares its purse from that day on. Penniless brothers of a rich
/// head live in houses of their own and keep their own larders, for which they work (`prices::Counter`), until a quake
/// inside the skip brings every house down and the head takes them in. From the minute of the quake on each of them eats out
/// of his larder, as the log tells bite by bite, and a month of days nobody lived later it is stocked for all of them.
#[test]
pub(super) fn a_household_that_moves_together_inside_a_skip_shares_its_purse_from_that_day() {
    use we_contracts::effect::{Effect, FoodAt, Party};
    use we_contracts::lump::Sink;
    use we_mind::events::MindEvent;
    let mut fed = (0, 0);
    for seed in 74..75 {
        let run = |shaken: bool, days: i64| {
            let (mut e, people) = penniless_brothers(seed, true);
            let quake = 5 + if shaken { quakes(&mut e, &[5]) } else { 0 };
            e.advance(Span::std_days(quake + days)).expect("advance");
            let evs = e.god().events_of::<SimEvent>().expect("events");
            // The lowest id is rehoused first (`homes::plan`), so the others find the head at home.
            let kin: Vec<PersonId> = (people[1..].iter().copied())
                .filter(|p| e.st.people.get(*p).is_some_and(|p| p.core.alive))
                .collect();
            (e, quake, people[0], kin, evs)
        };
        // Who ate, and out of whose larder: the row of the meal stands right before that of its food.
        let bites = |evs: &[SimEvent]| -> Vec<(PersonId, PersonId)> {
            let mut eater = None;
            let mut out = Vec::new();
            for ev in evs {
                match ev {
                    SimEvent::Mind(MindEvent::Memory(m)) if m.ev.kind.as_str() == "eat" => {
                        eater = Some(m.pid);
                    }
                    SimEvent::Applied { effect, .. } => {
                        if let Effect::Food {
                            from: FoodAt::Of(Party::Person(whose)),
                            to: FoodAt::Out(Sink::Eaten),
                            ..
                        } = **effect
                        {
                            out.push((eater.expect("who eats"), whose));
                        }
                    }
                    _ => {}
                }
            }
            out
        };
        let ate = |bites: &[(PersonId, PersonId)], who: PersonId| {
            let his: BTreeSet<PersonId> = (bites.iter())
                .filter(|(eater, _)| *eater == who)
                .map(|(_, whose)| *whose)
                .collect();
            his.into_iter().collect::<Vec<_>>()
        };
        let (_, _, head, kin, evs) = run(false, 1);
        for pid in [head].iter().chain(&kin) {
            assert_eq!(ate(&bites(&evs), *pid), [*pid], "seed {seed}: his own");
        }
        // The day of the quake is over; then a month later.
        for days in [1, 40] {
            let (e, quake, head, kin, evs) = run(true, days);
            let kg = |e: &Engine<MemStore>, p| {
                let p = e.st.people.get(p).filter(|p| p.core.alive);
                p.map(|p| p.econ.larder.kg())
            };
            let Some(stock) = kg(&e, head) else { continue };
            let struck = evs
                .iter()
                .position(|ev| matches!(ev, SimEvent::Hazard { kind, .. } if kind == "event"));
            let since = bites(&evs[struck.expect("the quake")..]);
            // Nobody journals the bites of the days that nobody lived: then it is the larder that tells for how many it is kept.
            if days > 1 {
                let (alone, ..) = run(false, days);
                let mouths = kin.len() as f64 + 1.0;
                let one = kg(&alone, head).expect("the head lives");
                assert!(
                    stock > one * mouths / 2.0,
                    "seed {seed}: {stock} kg for {mouths}, {one} for one"
                );
            }
            for pid in kin {
                assert_eq!(kg(&e, pid), Some(0.0), "seed {seed}: {pid:?}, {days} days");
                if days == 1 {
                    // So short a time is lived day by day, and has no summary of its days.
                    assert_eq!(ate(&since, pid), [head], "seed {seed}: {pid:?}");
                    fed.0 += 1;
                    continue;
                }
                let meals: Vec<(i64, u32)> = evs
                    .iter()
                    .filter_map(|ev| match ev {
                        SimEvent::Background {
                            who, day, meals, ..
                        } if *who == pid && day.0 >= quake => Some((day.0, *meals)),
                        _ => None,
                    })
                    .collect();
                assert_eq!(meals.len() as i64, days, "seed {seed}: {pid:?} {meals:?}");
                assert!(
                    meals.iter().all(|(_, meals)| *meals > 0),
                    "seed {seed}: {pid:?}, quake on day {quake}: {meals:?}"
                );
                fed.1 += 1;
            }
        }
    }
    assert!(
        fed.0 > 0 && fed.1 > 0,
        "a head and a brother live through the quake, and the month after it: {fed:?}"
    );
}

/// goldens:G6: a far skip outlives everybody. At its end a new generation lives in the home settlement,
/// and it did not live the days before it came: the missed days of the last year are settled first. The
/// generation belongs to the save: a snapshot, a replay and a rollback bring back the right one.
#[test]
pub(super) fn a_far_skip_ends_with_a_new_generation_that_the_save_keeps() {
    // After 110 years all of the start are dead. Few people leave no heirs and more of them do.
    let ends = [6, 20].map(generation_after_a_far_skip);
    assert!(ends.iter().any(|(heirs, _)| *heirs > 0), "{ends:?}");
    assert!(ends.iter().any(|(_, came)| *came > 0), "{ends:?}");
}

/// The far skip of `a_far_skip_ends_with_a_new_generation_that_the_save_keeps`; how many heirs and how many newcomers live after it.
fn generation_after_a_far_skip(persons: u32) -> (usize, usize) {
    let mut e = bare(74, persons);
    let home = e.info.home_site;
    let first = e.roster().epoch.clone();
    assert_eq!(first.generation, 0);
    let sp = e.save_point().expect("save point");
    let young = e.fingerprint().expect("fingerprint");

    let back =
        e.st.now
            .saturating_add(Span::years(110).expect("110 years"));
    e.advance(back.since(e.st.now)).expect("skip");
    assert_eq!(e.st.now, back);
    let epoch = e.roster().epoch.clone();
    assert_eq!((epoch.generation, epoch.at), (1, back));
    let living: BTreeSet<PersonId> = e.st.residents(home).into_iter().collect();
    assert!(!living.is_empty(), "somebody lives in the settlement");
    for pid in &living {
        let core = &e.st.people.get(*pid).expect("resident").core;
        // The descendants of those who lived there, whom they wed out of the town (`we_sim::vital`), and the
        // newcomers in the places they leave open.
        assert!(
            ["gen.1.hh.", "born.", "town."]
                .iter()
                .any(|k| core.natural.starts_with(k)),
            "{}",
            core.natural
        );
    }
    let heirs = living
        .iter()
        .filter(|p| {
            !e.st
                .people
                .get(**p)
                .expect("resident")
                .core
                .natural
                .starts_with("gen.1.")
        })
        .count();
    assert_eq!(
        epoch.base as usize, heirs,
        "the generation is planned around them"
    );
    let s = e.st.sites.get(home).expect("home site");
    assert_eq!(s.lod, Lod::Active);
    assert!(
        back.since(s.daily_done) < Span::std_days(1),
        "no missed day is left for the newcomers"
    );

    // The tail of the log is replayed, the skip included; then the same from a snapshot.
    let fp = e.fingerprint().expect("fingerprint");
    let replayed = Engine::open(e.record.store().clone(), None).expect("replay");
    assert_eq!(replayed.rosters, e.rosters);
    assert_eq!(replayed.fingerprint().expect("fingerprint"), fp);
    e.close().expect("close");
    let mut again = Engine::open(e.record.store().clone(), None).expect("open");
    assert_eq!(again.rosters, e.rosters);
    assert_eq!(again.fingerprint().expect("fingerprint"), fp);

    e.advance(Span::hours(1)).expect("advance");
    again.advance(Span::hours(1)).expect("advance");
    assert_eq!(
        again.fingerprint().expect("fingerprint"),
        e.fingerprint().expect("fingerprint")
    );
    let newcomers: BTreeSet<PersonId> = living
        .iter()
        .copied()
        .filter(|p| {
            e.st.people
                .get(*p)
                .is_some_and(|p| p.core.natural.starts_with("gen.1."))
        })
        .collect();
    let lived =
        |ev: &SimEvent| matches!(ev, SimEvent::Background { who, .. } if newcomers.contains(who));
    let evs = e.god().events_of::<SimEvent>().expect("events");
    assert!(
        !evs.iter().any(lived),
        "a newcomer lived days before it came"
    );

    e.rollback(sp).expect("rollback");
    assert_eq!(e.roster().epoch, first);
    assert_eq!(e.fingerprint().expect("fingerprint"), young);
    (heirs, newcomers.len())
}

/// DECISIONS 60: a far skip that ends between the last local midnight of a year and the next one leaves
/// no missed day. The local hazards before that midnight are settled all the same before the new
/// generation comes: they hit those who still live there, and no newcomer at the next daily pass.
#[test]
pub(super) fn newcomers_are_not_hit_by_the_hazards_before_the_last_midnight_of_a_far_skip() {
    for years in [7, 60] {
        let mut e = bare(74, 20);
        let home = e.info.home_site;
        // The ledger is in use before the skip, as in a world that has run for some days.
        quakes(&mut e, &[]);
        e.advance(Span::std_days(2)).expect("advance");
        let s = e.st.sites.get(home).expect("home site");
        assert!(s.hazards.state.day.is_some(), "the daily pass has run");

        let clock = s.clock(e.st.epoch);
        let next_year = Instant::at_minute((e.st.now.year() + years + 1) * MINUTES_PER_YEAR);
        let last = clock.local(next_year.saturating_add(Span::ms(-1))).day;
        let midnight = clock.day_start(last);
        let hit_day = last.0 - 1;
        let today = clock.local(e.st.now).day.0;
        quakes(&mut e, &[hit_day - today]);
        let quake = format!("quake.d{hit_day}.test");
        let back = midnight.saturating_add(Span::hours(10));
        e.advance(back.since(e.st.now)).expect("skip");
        assert_eq!(e.st.now, back);
        let skips = e.god().events_of::<WorldEvent>().expect("events");
        assert!(
            skips
                .iter()
                .any(|w| matches!(w, WorldEvent::LongSkip { far: true, .. })),
            "{years} years"
        );

        let s = e.st.sites.get(home).expect("home site");
        assert_eq!(
            s.daily_done, midnight,
            "{years} years: no missed day after the yearly step"
        );
        assert_eq!(s.hazards.state.day, Some(hit_day), "{years} years");
        assert!(s.hazards.done.contains(&quake), "{years} years");
        let newcomers: Vec<PersonId> =
            e.st.residents(home)
                .into_iter()
                .filter(|p| {
                    e.st.people
                        .get(*p)
                        .expect("resident")
                        .core
                        .natural
                        .starts_with("gen.1.")
                })
                .collect();

        // Over the next local midnight, the first daily pass the newcomers live through.
        let next = clock.day_start(we_core::time::LocalDay(last.0 + 1));
        e.advance(next.since(back) + Span::minutes(1))
            .expect("advance");
        let s = e.st.sites.get(home).expect("home site");
        assert_eq!(s.hazards.state.day, Some(last.0), "{years} years");
        let met = s.hazards.applied.get(&quake).cloned().unwrap_or_default();
        for pid in &newcomers {
            assert!(
                !met.contains(pid),
                "{years} years: {pid:?} met a quake from before it came"
            );
            let lost =
                e.st.people
                    .get(*pid)
                    .expect("newcomer")
                    .ext
                    .displaced
                    .as_ref();
            assert!(
                lost.is_none_or(|d| d.cause != "quake"),
                "{years} years: {pid:?} lost a home to it"
            );
        }
        if years == 60 {
            assert!(!newcomers.is_empty(), "a new generation came");
        } else {
            assert!(
                !met.is_empty(),
                "the quake hits those who lived through the skip"
            );
        }
    }
}

/// far-skip-rollup#1, DECISIONS 66: a run over more than `MAX_RUN_YEARS` is refused before anything
/// happens; the limit itself is not.
#[test]
pub(super) fn a_run_longer_than_the_limit_is_refused_and_changes_nothing() {
    let mut e = bare(74, 4);
    let state = |e: &Engine<MemStore>| (e.st.now, e.events, e.fingerprint().expect("fingerprint"));
    let before = state(&e);
    let limit = MAX_RUN_YEARS * MINUTES_PER_YEAR;
    for defers in [true, false] {
        let span = Span::minutes(limit + 1);
        let r = if defers {
            e.advance(span)
        } else {
            e.run_until_decision(span)
        };
        assert!(
            matches!(
                r,
                Err(EngineError::SpanTooLong {
                    max_years: MAX_RUN_YEARS
                })
            ),
            "{r:?}"
        );
        assert_eq!(state(&e), before);
    }
    // A world that has ended stops at once, so the limit is asked without living it.
    e.cfg.skip_threshold_days = limit;
    e.ended = true;
    let r = e
        .advance(Span::minutes(limit))
        .expect("the limit is allowed");
    assert_eq!((r.stopped, r.now), (StopReason::WorldEnded, before.0));
}

/// The households of a new generation that nobody has observed yet are the same people in the saved
/// world and in the one opened from the save: only the epoch in the snapshot tells who they are.
#[test]
pub(super) fn a_save_after_a_far_skip_materialises_the_same_newcomers() {
    use crate::control::ControlMode;
    // More people than the window holds; six years are a far skip already.
    let mut e = bare(74, 150);
    e.advance(Span::years(6).expect("6 years")).expect("skip");
    e.close().expect("close");
    let mut again = Engine::open(e.record.store().clone(), None).expect("open");
    let known: BTreeSet<PersonId> = e.st.people.keys().collect();
    // Controlling the last materialised household brings in the households after it.
    let place = |p: &we_sim::Person| -> Option<u32> {
        p.core
            .natural
            .strip_prefix("gen.1.hh.")?
            .strip_suffix(".head")?
            .parse()
            .ok()
    };
    let last =
        e.st.people
            .iter()
            .filter(|(_, p)| p.core.alive)
            .filter_map(|(id, p)| Some((place(p)?, id)))
            .max();
    let (_, last) = last.expect("a household of the new generation");
    let newcomers = |e: &mut Engine<MemStore>| -> Vec<(PersonId, String, Option<String>)> {
        e.attach(last, ControlMode::External).expect("attach");
        e.st.people
            .iter()
            .filter(|(id, _)| !known.contains(id))
            .map(|(id, p)| (id, p.core.natural.clone(), p.core.name.clone()))
            .collect()
    };
    let came = newcomers(&mut e);
    assert!(
        !came.is_empty(),
        "households beyond the window are still to come"
    );
    assert!(
        came.iter()
            .all(|(_, natural, _)| natural.starts_with("gen.1.hh.")),
        "{came:?}"
    );
    assert_eq!(newcomers(&mut again), came);
    assert_eq!(
        again.fingerprint().expect("fingerprint"),
        e.fingerprint().expect("fingerprint")
    );
}

/// A generation that cannot be planned is reported in the log and does not replace the roster.
#[test]
pub(super) fn a_generation_that_cannot_be_planned_is_a_logged_gap() {
    let mut e = bare(74, 4);
    let (before, site) = (e.rosters.clone(), e.info.home_site);
    e.take_generation(site, 1, Err(GenesisError::Sim("no household job".into())));
    assert_eq!(e.rosters, before);
    e.commit(false, false).expect("commit");
    let gaps: Vec<Option<String>> = e
        .god()
        .events_of::<we_core::event::GapReported>()
        .expect("events")
        .into_iter()
        .filter(|g| g.code == "world.residents.generation")
        .map(|g| g.subject)
        .collect();
    let why = GenesisError::Sim("no household job".into());
    assert_eq!(gaps, [Some(format!("{site:?}, generation 1: {why}"))]);
}

/// A controlled person who dies in a far skip: the death is logged at an instant of the skip, the
/// run reports it once, and the controller can leave. A replay of the log ends in the same world,
/// before and after the controller left.
#[test]
pub(super) fn a_controlled_death_in_a_far_skip_is_reported_once_and_replayed() {
    let mut e = bare(74, 4);
    let head = e.info.head.expect("head");
    let c = e
        .attach(head, crate::control::ControlMode::External)
        .expect("attach");
    // Without the autopilot the engine waits for the controller instead of skipping.
    e.set_autopilot(c, true).expect("autopilot");
    let from = e.st.now;
    let back = from.saturating_add(Span::years(200).expect("200 years"));
    let r = e.advance(back.since(from)).expect("skip");
    assert_eq!(
        (r.now, r.stopped),
        (back, StopReason::ControlledPersonDied(c))
    );
    assert!(
        r.waiting.is_empty(),
        "nobody decides for the dead: {:?}",
        r.waiting
    );
    assert_eq!(e.roster().epoch.generation, 1);
    assert!(
        !e.st.residents(e.info.home_site).is_empty(),
        "life goes on around the dead"
    );
    let died: Vec<Instant> = e
        .god()
        .events(EventSeq(1), EventSeq(u64::MAX))
        .expect("events")
        .into_iter()
        .filter(|(_, ev)| {
            matches!(ev.decode::<SimEvent>(), Ok(Some(SimEvent::PersonDied { who, .. })) if who == head)
        })
        .map(|(_, ev)| ev.at)
        .collect();
    assert!(
        matches!(died[..], [at] if from < at && at < back),
        "{died:?}"
    );
    let same = |e: &Engine<MemStore>| {
        let replayed = Engine::open(e.record.store().clone(), None).expect("replay");
        assert_eq!(replayed.sessions, e.sessions);
        assert_eq!(
            replayed.fingerprint().expect("fingerprint"),
            e.fingerprint().expect("fingerprint")
        );
    };
    same(&e);

    e.detach(c).expect("detach");
    let r = e.advance(Span::hours(1)).expect("advance");
    assert_eq!(
        r.stopped,
        StopReason::BudgetSpent,
        "the death was reported already"
    );
    assert!(e.sessions.is_empty() && e.reported_dead.is_empty());
    same(&e);
}

/// Who lives through a far skip stays, and the new generation takes the free places only.
#[test]
pub(super) fn a_new_generation_leaves_the_places_of_the_survivors() {
    let mut e = bare(74, 20);
    let home = e.info.home_site;
    e.advance(Span::std_days(2200)).expect("skip");
    assert_eq!(e.roster().epoch.generation, 1);
    let living = e.st.residents(home);
    let survivors = living
        .iter()
        .filter(|p| {
            !e.st
                .people
                .get(**p)
                .expect("resident")
                .core
                .natural
                .starts_with("gen.1.")
        })
        .count() as u32;
    assert!(survivors > 0, "six years do not empty a settlement");
    assert_eq!(e.roster().epoch.base, survivors);
    assert_eq!(
        e.roster().persons(),
        e.roster().epoch.want.saturating_sub(survivors)
    );
}

/// With `max_catchup_days` 0 the fold of a long skip ends on the target and leaves no daily slice.
/// The links daily of the days it covered and the family effects that fell due in it are still done
/// by the end of the skip.
#[test]
pub(super) fn a_long_skip_folded_to_its_end_runs_the_links_daily_and_the_due_effects() {
    let mut e = bare(74, 4);
    e.or.cfg.max_catchup_days = 0;
    let target = e.st.now.saturating_add(Span::std_days(45));
    let clock =
        e.st.sites
            .get(e.info.home_site)
            .expect("home site")
            .clock(e.st.epoch);
    let due = e.st.now.saturating_add(Span::std_days(10));
    e.acts_ext
        .router
        .queue
        .push(we_acts_material::route::Deferred {
            due_s: crate::dispatch::clock_s(due),
            seq: 1,
            k: 0,
            actor: ActorId::Person(e.info.head.expect("head")),
            class: we_contracts::keys::ClassId::new("food.thaw").unwrap(),
            attend: false,
            effects: Vec::new(),
        });
    assert_eq!(e.link.last_daily, None);
    e.advance(Span::std_days(45)).expect("advance");
    assert_eq!(e.st.now, target);
    assert_eq!(e.link.last_daily, Some(clock.local(target).day.0));
    assert_eq!(
        e.acts_ext.router.pending(),
        0,
        "the effect due in the skip has landed"
    );
}

/// The daily slices of a long skip do not replace its fold: the days before the catch-up horizon
/// of the whole skip are rolled up once, and only the rest runs day by day.
#[test]
pub(super) fn a_long_skip_over_the_catch_up_horizon_still_folds() {
    let mut e = bare(74, 4);
    e.or.cfg.max_catchup_days = 40;
    let target = e.st.now.saturating_add(Span::std_days(100));
    e.advance(Span::std_days(100)).expect("advance");
    assert_eq!(e.st.now, target);
    let folded: Vec<u32> = e
        .god()
        .events_of::<SimEvent>()
        .expect("events")
        .into_iter()
        .filter_map(|ev| match ev {
            SimEvent::RolledUp { days, .. } => Some(days),
            _ => None,
        })
        .collect();
    // The fold ends on a grid of blocks of 40 days, at least one block before the target.
    assert_eq!(folded.len(), 1, "one site, folded once: {folded:?}");
    assert!((19..=61).contains(&folded[0]), "{folded:?}");
}

/// A year is lived whether its days are long or short.
#[test]
pub(super) fn a_year_of_short_days_is_lived() {
    let mut e = bare(74, 4);
    let site = e.info.home_site;
    assert_eq!(e.or.cfg.max_catchup_days, 400);
    for (day_min, most_days) in [(1440, 400), (600, 400), (60, 400)] {
        e.st.sites.get_mut(site).expect("home site").local_day =
            we_sim::time::SiteDay::unit(day_min, 0.0);
        assert!(!e.is_far(Span::std_days(most_days)), "{day_min}");
        assert!(e.is_far(Span::std_days(most_days + 1)), "{day_min}");
    }
}

/// DECISIONS 60: nobody is stepped during a skip, so at its end everybody stands where the hour has him: a worker of
/// the day shift who was in the field when it began is at home at three in the night and at work in the middle of the
/// hours that are asked of him (`we_sim::lacks::set_day`: they may be over by noon), and the attendance of that shift is not judged. A soldier and a prisoner stay where they are.
#[test]
pub(super) fn after_a_skip_people_stand_where_the_hour_has_them() {
    use we_mind::person::work::on_shift;
    let mut seen = (0, 0);
    // A night, and twice the middle of the longest hours of work that day has.
    let mut busy = 0;
    for (seed, night, days) in [(74, true, 40), (74, false, 40), (74, false, 43)] {
        let minute = if night { 180 } else { busy };
        let mut e = bare(seed, 12);
        let site = e.info.home_site;
        let clock = e.st.sites.get(site).expect("home site").clock(e.st.epoch);
        let field = e.graphs[&site].keys["field"];
        for pid in e.st.residents(site) {
            assert!(put(&mut e.st, ActorId::Person(pid), field));
        }
        let from = e.st.now;
        let day = we_core::time::LocalDay(clock.local(from).day.0 + days);
        let end = clock.day_start(day).saturating_add(Span::minutes(minute));
        e.advance(end.since(from)).expect("skip");
        let skips = e.god().events_of::<WorldEvent>().expect("events");
        assert!(
            skips
                .iter()
                .any(|w| matches!(w, WorldEvent::LongSkip { far: false, .. })),
            "one long skip"
        );
        let evs = e.god().events_of::<SimEvent>().expect("events");
        if night {
            let hours = e.st.people.values();
            let hours = hours.filter_map(|p| p.econ.job.as_ref()?.shift);
            let long = hours.max_by_key(|h| h.len(1440)).expect("work");
            busy = i64::from(long.start + long.len(1440) / 2);
        }
        for pid in e.st.residents(site) {
            let p = e.st.people.get(pid).expect("resident");
            let free =
                p.ext.squad.is_none() && !p.on_road() && !we_sim::law::in_custody(&e.st, pid);
            if !p.core.alive || !free {
                continue;
            }
            let home = e.graphs[&site].home_of[&pid];
            let lt = clock.local(end);
            let job = p
                .econ
                .job
                .as_ref()
                .filter(|j| on_shift(j, lt.minute, lt.day_minutes));
            let work = job.and_then(|j| j.place).filter(|w| *w != home);
            let stands = e.st.whereabouts.bound_for(ActorId::Person(pid));
            if let Some(work) = work.filter(|_| !e.cannot_walk(ActorId::Person(pid), end)) {
                assert_eq!(
                    stands,
                    Some(work),
                    "seed {seed}, minute {minute}: {pid:?} is at work"
                );
                seen.1 += 1;
                let judged = |ev: &SimEvent| matches!(ev, SimEvent::Attendance { who, day: d, .. } if *who == pid && *d == day);
                let came = |ev: &SimEvent| matches!(ev, SimEvent::Arrived { who, at, .. } if *who == ActorId::Person(pid) && *at >= clock.day_start(day));
                assert!(
                    !evs.iter().any(|ev| judged(ev) || came(ev)),
                    "{pid:?}: the shift that began in the skip is not judged"
                );
            } else {
                assert_eq!(
                    stands,
                    Some(home),
                    "seed {seed}, minute {minute}: {pid:?} is at home"
                );
                seen.0 += 1;
            }
        }

        // A soldier and a prisoner are not sent home.
        let two: Vec<PersonId> =
            e.st.residents(site)
                .into_iter()
                .filter(|p| e.st.people.get(*p).is_some_and(|p| p.core.alive))
                .take(2)
                .collect();
        let [soldier, prisoner] = two[..] else {
            continue;
        };
        for pid in [soldier, prisoner] {
            assert!(put(&mut e.st, ActorId::Person(pid), field));
        }
        e.st.people.get_mut(soldier).expect("soldier").ext.squad =
            Some(we_sim::polity::SquadMembership {
                unit: "1:0".into(),
                rank: we_sim::polity::Rank::Private,
                leader: soldier,
                enemy: we_core::id::PolityId(9),
                kit: false,
            });
        e.st.society
            .captives
            .insert(prisoner, we_sim::law::law_custody(prisoner, from));
        e.seat_by_schedule(from);
        for pid in [soldier, prisoner] {
            assert_eq!(
                e.st.whereabouts.bound_for(ActorId::Person(pid)),
                Some(field),
                "{pid:?} stays"
            );
        }
    }
    assert!(seen.0 > 0 && seen.1 > 0, "both cases came up: {seen:?}");
}

/// The rows of a far skip stand in the log in the order of their instants, also those of the missed days that are
/// settled at its end, and the site is told to be Active again only after them.
#[test]
pub(super) fn the_log_after_a_far_skip_is_in_time_order() {
    let mut e = bare(74, 12);
    let home = e.info.home_site;
    e.advance(Span::years(7).expect("7 years")).expect("skip");
    assert_eq!(e.st.sites.get(home).expect("home site").lod, Lod::Active);
    let rows = e
        .god()
        .events(EventSeq(1), EventSeq(u64::MAX))
        .expect("events");
    let world = |ev: &Event| ev.decode::<WorldEvent>().ok().flatten();
    let skip = rows
        .iter()
        .position(|(_, ev)| matches!(world(ev), Some(WorldEvent::LongSkip { far: true, .. })));
    let rows = &rows[skip.expect("a far skip") + 1..];
    for w in rows.windows(2) {
        assert!(
            w[0].1.at <= w[1].1.at,
            "{:?} stands before {:?}",
            w[0],
            w[1]
        );
    }
    let active = rows
        .iter()
        .rposition(|(_, ev)| matches!(world(ev), Some(WorldEvent::SiteLod { site, lod: Lod::Active }) if site == home))
        .expect("the site is in focus again");
    let missed = rows.iter().rposition(|(_, ev)| {
        matches!(
            ev.decode::<SimEvent>(),
            Ok(Some(SimEvent::Background { .. }))
        )
    });
    assert!(
        missed.is_none_or(|m| m < active),
        "a missed day after the return: {missed:?}, {active}"
    );
}

/// Two links whose scene end fails with the same text leave two gaps, each naming its link.
#[test]
pub(super) fn a_link_gap_names_its_link() {
    use we_contracts::keys::SceneKey;
    use we_contracts::scales::{CastTier, SceneKind};
    use we_contracts::scene::{CastRole, SceneLog, SceneSpec};
    struct FailsToEnd(LinkId);
    impl we_links::Link for FailsToEnd {
        fn id(&self) -> LinkId {
            self.0
        }
        fn scene_end(
            &self,
            _s: &mut we_links::Scene,
            _w: &mut we_links::LinkWorld<'_>,
            _l: Option<&SceneLog>,
        ) -> Result<(), String> {
            Err("boom".to_string())
        }
    }
    let links: Vec<Box<dyn we_links::Link>> = vec![
        Box::new(FailsToEnd(LinkId::Body)),
        Box::new(FailsToEnd(LinkId::Fire)),
    ];
    let mut e = bare(61, 4);
    e.set_links(Box::leak(Box::new(
        LinkRegistry::build(links).expect("registry"),
    )));
    let head = ActorId::Person(e.info.head.expect("head"));
    let spec = SceneSpec {
        key: SceneKey::new("t.gaps").expect("key"),
        kind: SceneKind::Daily,
        place: e.st.whereabouts.bound_for(head).expect("placed"),
        start: e.st.now,
        step: Span::seconds(6),
        cast: vec![CastRole {
            actor: head,
            tier: CastTier::Lead,
            side: None,
            group: None,
            at_m: None,
            face_deg: None,
        }],
        ends: Vec::new(),
        max_moments: 5,
        beats: Vec::new(),
    };
    let id = e.open_scene(spec).expect("scene");
    e.close_scene(id, "test", None).expect("close");
    e.commit(false, false).expect("commit");
    // The event log holds a gap as `core.gap`, not as a `SimEvent`.
    let gaps: Vec<String> = e
        .god()
        .events_of::<we_core::event::GapReported>()
        .expect("events")
        .into_iter()
        .filter(|g| g.code == "scene_end")
        .filter_map(|g| g.subject)
        .collect();
    assert_eq!(gaps, ["Body: boom", "Fire: boom"]);
}

/// A world whose snapshot canon refuses (a non-finite number) has no fingerprint and no save
/// point: the snapshot error comes back, never the zero hash (external review B1).
#[test]
pub(super) fn an_unserializable_world_has_no_fingerprint() {
    let mut e = bare(7, 4);
    let good = e.fingerprint().expect("a fresh world serializes");
    assert_ne!(good, Hash128::ZERO);
    let home = e.info.home_site;
    e.st.sites.get_mut(home).expect("home site").lat = f64::NAN;
    let err = e.fingerprint().expect_err("NaN cannot be canonical");
    assert!(
        matches!(&err, EngineError::Snapshot(m) if m.contains("non-finite")),
        "{err:?}"
    );
    let events = e.events;
    assert!(matches!(e.save_point(), Err(EngineError::Snapshot(_))));
    assert_eq!(e.events, events, "no SavePoint event without a fingerprint");
}

/// A closed save whose snapshot carries the format number given and is otherwise this build's.
pub(super) fn save_of_format(format: u32) -> (MemStore, Vec<u8>) {
    let mut e = bare(8, 4);
    e.close().expect("closes");
    let bytes = e.snapshot_bytes().expect("serializes");
    let mut snap: Snapshot = canon::from_json_bytes(&bytes).expect("reads back");
    snap.format = format;
    let bytes = canon::to_canon_bytes(&snap).expect("serializes");
    let mut r = Record::open(e.into_store()).expect("the record opens");
    r.commit(Some(SnapshotWrite {
        bytes: bytes.clone(),
        keep: false,
    }))
    .expect("commits");
    (r.into_store(), bytes)
}

/// A save of format 7 keeps the body state of its fighters in sheet conditions this build no
/// longer reads, and its fights rolled other morale dice (DECISIONS.md 38): it can parse, so
/// only the format number refuses it. The save is intact, so the error is a version mismatch.
#[test]
pub(super) fn a_snapshot_from_before_the_body_state_is_a_version_mismatch() {
    let (store, bytes) = save_of_format(7);
    match Engine::open(store, None) {
        Err(crate::error::LoadError::VersionMismatch { save, engine }) => {
            assert_eq!(save, "snapshot format 7");
            assert_eq!(engine, format!("snapshot format {SNAPSHOT_FORMAT}"));
        }
        other => panic!("expected a version mismatch, got {:?}", other.map(|_| ())),
    }
    assert_eq!(
        Snapshot::decode(&bytes).err(),
        Some(SnapshotError::Format(7))
    );
    // the same save under this build's number opens: the number alone was refused
    let (store, bytes) = save_of_format(SNAPSHOT_FORMAT);
    assert!(Engine::open(store, None).is_ok());
    assert_eq!(Snapshot::decode(&bytes).err(), None);
}
