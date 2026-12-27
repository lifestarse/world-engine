use super::*;

/// `contest_after` (w1 3.7.4) through the p6 contest rules of we-checks: hide = stealth vs the
/// versus side's attention (detected -> lost, and the actor is not hidden from it any more), lie =
/// deception vs insight with plausibility and evidence (seen through -> lost, and the listener knows
/// it was lied to), wrestle = force vs force (a win holds the other side, a loss is `overpowered`).
/// The verdict's CheckSpec applies to the actor's own check (w1 8.7; fixes w1 7.10), on top of the
/// plausibility or the force shift.
pub(in super::super) fn contest_after(
    st: &WorldState,
    or: &WorldOracles,
    n: u64,
    args: &ContestArgs,
    spec: &CheckSpec,
    req: &ActionRequest,
    j: &Judged,
) -> SimResult<ContestRoll> {
    let Some(mine) = j.sheet.as_ref() else {
        return Ok(ContestRoll::none(Done::fail("actor.sheet")));
    };
    let Some(vs) = person_of(req.versus) else {
        return Ok(ContestRoll::none(Done::fail("versus.none")));
    };
    let Some(theirs) = opponent_sheet(st, or, vs, j.start)? else {
        return Ok(ContestRoll::none(Done::fail("versus.sheet")));
    };
    let dice = DiceSource::new(st.seed, DiceScope::Act);
    let key = act_key(n, Role::Actor).map_err(check_failed)?;
    let own = check_ctx(spec)?;
    let me = req.actor;
    let other = ActorId::Person(vs);
    Ok(match args {
        ContestArgs::Stealth { signal, active } => {
            let r = or
                .judge
                .stealth_vs_attention_with(
                    mine,
                    &theirs,
                    &dice,
                    &key,
                    signal.as_ref(),
                    *active,
                    None,
                    &own,
                )
                .map_err(check_failed)?;
            // Both outcomes set the mark: a detected actor may still be marked from an earlier hide.
            let fx = vec![Effect::Hidden {
                who: me,
                from: Some(other),
                hidden: !r.detected,
            }];
            ContestRoll {
                done: if r.detected {
                    Done::lost("detected", fx)
                } else {
                    Done::ok(fx, Span::ZERO)
                },
                degree: Some(r.hide.degree()),
                versus_degree: r.seek.as_ref().map(|s| s.degree()),
                won: Some(!r.detected),
            }
        }
        ContestArgs::Lie {
            plausibility,
            evidence,
        } => {
            let r = or
                .judge
                .lie_vs_insight_with(mine, &theirs, &dice, &key, *plausibility, *evidence, &own)
                .map_err(check_failed)?;
            if r.barrier.is_some() {
                return Ok(ContestRoll::none(Done::fail("not_understood")));
            }
            let fx = vec![Effect::Lie {
                speaker: me,
                listener: other,
                believed: r.believed,
            }];
            ContestRoll {
                done: if r.believed {
                    Done::ok(fx, Span::ZERO)
                } else {
                    Done::lost("seen_through", fx)
                },
                degree: r.lie.as_ref().map(|l| l.degree()),
                versus_degree: r.probe.as_ref().map(|p| p.degree()),
                won: Some(r.believed),
            }
        }
        // Physics can decide without dice (`auto`): then neither side has a degree.
        ContestArgs::Force => {
            let r = or
                .judge
                .force_vs_force_with(mine, &theirs, &dice, &key, &own)
                .map_err(check_failed)?;
            ContestRoll {
                done: if r.a_wins {
                    Done::ok(
                        vec![Effect::Grab {
                            who: me,
                            target: other,
                            on: true,
                        }],
                        Span::ZERO,
                    )
                } else {
                    Done::lost("overpowered", Vec::new())
                },
                degree: r.a_check.as_ref().map(|c| c.degree()),
                versus_degree: r.b_check.as_ref().map(|c| c.degree()),
                won: Some(r.a_wins),
            }
        }
    })
}

/// The degree of a plain check (w1 3.7.1 step 5), keyed by the action number.
pub(in super::super) fn plain_check(
    st: &WorldState,
    or: &WorldOracles,
    n: u64,
    sheet: &Actor,
    spec: &CheckSpec,
) -> SimResult<Degree> {
    let dice = DiceSource::new(st.seed, DiceScope::Act);
    let key = act_key(n, Role::Actor).map_err(check_failed)?;
    or.judge
        .check(sheet, spec.skill, &dice, &key, &check_ctx(spec)?)
        .map(|r| r.degree())
        .map_err(check_failed)
}

/// Runs one action (w1 3.7.1). `at` is the actor-local start minute given by the scheduler; None =
/// `max(now, busy_until)`. Refusals are not logged and consume no number (a refusal because a person's
/// data make no sheet is reported as a gap); a handler failure does consume the number and is logged
/// with `done = false`.
pub fn run(
    st: &mut WorldState,
    or: &WorldOracles,
    exec: &mut dyn ActExecutor,
    req: &ActionRequest,
    at: Option<Instant>,
) -> (Outcome, Vec<SimEvent>) {
    if !req.key.is_empty() {
        if let Some(n) = st.act.keys.get(&req.key) {
            return (
                Outcome::refused(*n, RefusalCode::KeyRepeat.verdict()),
                Vec::new(),
            );
        }
    }
    let entry = entry(req.verb.as_str());
    let j = facts_of(st, or, req, entry, at);
    let verdict = verdict_of(&j, entry);
    let species_gap = j.gap.clone().and_then(|g| st.report_gap(g));
    let (Some(entry), true, Some(pid)) = (entry, verdict.ok, req.actor.person()) else {
        let mut gaps: Vec<SimEvent> = species_gap.into_iter().collect();
        gaps.extend(
            j.sheet_errors
                .iter()
                .filter_map(|(who, e)| sheet_gap(st, *who, e)),
        );
        return (Outcome::refused(0, verdict), gaps);
    };
    carry_out(
        st,
        or,
        exec,
        req,
        Accepted {
            pid,
            entry,
            judged: j,
            verdict,
            species_gap,
        },
    )
}

/// Steps 4-11 of w1 3.7.1 for an accepted request.
pub(in super::super) fn carry_out(
    st: &mut WorldState,
    or: &WorldOracles,
    exec: &mut dyn ActExecutor,
    req: &ActionRequest,
    accepted: Accepted,
) -> (Outcome, Vec<SimEvent>) {
    let Accepted {
        pid,
        entry,
        judged: j,
        verdict,
        species_gap,
    } = accepted;
    st.act.n += 1;
    let n = st.act.n;
    if !req.key.is_empty() {
        st.act.keys.insert(req.key.clone(), n);
        while st.act.keys.len() > KEEP_KEYS {
            let oldest = st
                .act
                .keys
                .iter()
                .min_by_key(|(_, v)| **v)
                .map(|(k, _)| k.clone());
            match oldest {
                Some(k) => st.act.keys.remove(&k),
                None => break,
            };
        }
    }
    let start = j.start;
    // Roll (w1 3.7.1 step 5): for a contest entry the p6 contest is the roll, and its handler only
    // carries out what it decided; any other checked entry makes one plain check. The judge refuses
    // what it knows cannot be rolled (`body.impossible`, `args.value`), so an error here is an engine
    // error: the action is not done, and the text goes to the gap list.
    let contest = match (j.contest.as_ref(), verdict.check.as_ref()) {
        (Some(args), Some(spec)) => Some(
            contest_after(st, or, n, args, spec, req, &j)
                .unwrap_or_else(|e| ContestRoll::none(Done::error("contest.error", &e))),
        ),
        _ => None,
    };
    // Set when a plain check could not be rolled: the handler does not run without its roll.
    let mut unrolled = None;
    let degree = match (&contest, verdict.check.as_ref(), j.sheet.as_ref()) {
        (Some(c), _, _) => c.degree,
        (None, Some(spec), Some(sheet)) => match plain_check(st, or, n, sheet, spec) {
            Ok(d) => Some(d),
            Err(e) => {
                unrolled = Some(Done::error("check.error", &e));
                None
            }
        },
        _ => None,
    };
    let check = verdict.check.as_ref().map(|spec| {
        let mut m = we_contracts::simple::SimpleMap::new();
        m.insert(
            "skill".to_string(),
            SimpleValue::int(i64::from(spec.skill.0)),
        );
        if let Some(d) = degree {
            m.insert("degree".to_string(), SimpleValue::int(i64::from(d.value())));
        }
        if let Some(d) = contest.as_ref().and_then(|c| c.versus_degree) {
            m.insert(
                "versus_degree".to_string(),
                SimpleValue::int(i64::from(d.value())),
            );
        }
        if let Some(won) = contest.as_ref().and_then(|c| c.won) {
            m.insert("won".to_string(), SimpleValue::flag(won));
        }
        m
    });
    // Daily commute (w1 3.14): an NPC walks to its workplace for a shift of work and home for the
    // household verbs done there (`commute_target`). The queue runs the request at `pm + road`
    // (`agents::role_road_minutes`, the agency's `DailyWorld::road_minutes`), so `start` is the
    // arrival. Arriving at the workplace is the attendance record. Whoever cannot walk home does the
    // verb where it stands (`facts_of` already refused a shift it cannot walk to).
    // The gaps of undecided mud or snow on this road are the queue's: it knows the minute he set out.
    let mut road_events = Vec::new();
    if let Some(to) = commute_target(st, pid, req.verb.as_str(), start)
        .filter(|to| entry.verb == verbs::verb::WORK || !cannot_walk(st, or, pid, *to, start))
    {
        let mv = [Effect::Move {
            who: req.actor,
            to: we_contracts::effect::Location {
                place: to,
                pos: None,
            },
        }];
        let unknown = st
            .whereabouts
            .place_of(req.actor)
            .is_some_and(|here| road_unknown(st, or, pid, here, to));
        match apply_effects(st, or, &mv, None, start) {
            Ok(ev) => {
                road_events = ev;
                // An unknown road has no minutes in the queue either, so he set out at `start`.
                if unknown {
                    road_events.extend(st.gap(ROAD_GAP, ROAD_ABOUT));
                }
            }
            Err(e) => road_events.extend(st.gap("sim.action.commute", format!("{pid:?}:{e}"))),
        }
    }
    // Handler.
    let target_person = req
        .target
        .as_ref()
        .and_then(|t| t.actor())
        .and_then(|a| a.person());
    let done = unrolled.unwrap_or_else(|| match entry.handler {
        Handler::None => Done::ok(Vec::new(), Span::ZERO),
        Handler::Wait => match arg(req, "minutes").and_then(|v| v.as_i64()) {
            Some(m) if (0..=i64::from(u32::MAX)).contains(&m) => {
                Done::ok(Vec::new(), Span::minutes(m))
            }
            _ => Done::fail("args.minutes"),
        },
        Handler::Travel => match (
            target_site(req).and_then(|t| {
                site_km(st, or, st.people.get(pid).map(|p| p.core.site)?, t).map(|km| (t, km))
            }),
            level_ms(st, or, pid, start).filter(|ms| *ms > 0.0),
        ) {
            (Some((t, km)), Some(ms)) => {
                let minutes = trip_minutes(km, ms);
                st.whereabouts.depart(ActorId::Person(pid), start);
                if let Some(p) = st.people.get_mut(pid) {
                    p.core.site = t;
                    // The dwelling stays behind, and the record of a lost one with it: both name places
                    // of the old site (`homes::lost_addresses` reads the record at the present site). A
                    // ruin there is kept by the `wide.damage` row of that site.
                    p.ext.address = None;
                    p.ext.home = None;
                    p.ext.displaced = None;
                }
                let lod = st.sites.get(t).map(|s| s.lod);
                if let Some(l) = lod {
                    st.lod.insert(pid, l);
                }
                Done::ok(Vec::new(), Span::minutes(minutes))
            }
            (None, _) => Done::fail("place.unknown"),
            (_, None) => Done::fail("body.impossible"),
        },
        Handler::GoPlace => match &req.target {
            Some(TargetRef::Place(place)) => {
                let here = st.whereabouts.where_is(ActorId::Person(pid));
                if here.is_some_and(|w| w.transit.is_some()) {
                    // The router moves nobody who is on the way (`effects::precheck`).
                    Done::fail("travelling")
                } else if here.is_some_and(|w| w.place == *place) {
                    Done::fail("already_here")
                } else {
                    let from = here.map(|w| w.place);
                    go_there(st, or, pid, req, from, *place, start, &mut road_events)
                }
            }
            _ => Done::fail("no_such_place"),
        },
        Handler::Meet => match target_person {
            Some(t) if st.people.get(t).is_some_and(|p| p.core.alive) => Done::ok(
                vec![
                    Effect::Known { who: pid, whom: t },
                    Effect::Known { who: t, whom: pid },
                ],
                Span::minutes(1),
            ),
            _ => Done::fail("no_such"),
        },
        Handler::Household => household(st, pid, req, &j, degree, target_person, start),
        Handler::ContestAfter => match contest {
            Some(c) => c.done,
            None => Done::fail("contest.none"),
        },
        Handler::Flee => match (
            flee_target(st, or, pid, start),
            st.whereabouts.place_of(ActorId::Person(pid)),
        ) {
            (Some(home), Some(here)) => {
                let (road, told) = walk(st, or, pid, here, home, start);
                road_events.extend(told);
                Done::ok(
                    vec![Effect::Move {
                        who: req.actor,
                        to: we_contracts::effect::Location {
                            place: home,
                            pos: None,
                        },
                    }],
                    road,
                )
            }
            _ => Done::fail("flee.nowhere"),
        },
        Handler::Exchange(deal) => exchange(st, pid, target_person, req, deal),
        Handler::Port(p, fixed) => {
            let r = exec.execute(
                st,
                or,
                &PortCall {
                    req,
                    entry,
                    port: p,
                    fixed,
                    degree,
                    start,
                },
            );
            // The port's own time, else that of his body (w1 3.7.5). What the body cannot do is not done;
            // a port that already refused keeps its reason.
            let time = match (r.time, entry.duration_key) {
                (Some(t), _) => t,
                (None, None) => Span::ZERO,
                (None, Some(key)) => {
                    match person_seconds(st, or, pid, req, key, start).map(Span::from_seconds_f64) {
                        Some(Ok(t)) => t,
                        Some(Err(_)) if r.ok => return Done::fail("body.impossible"),
                        None if r.ok => {
                            road_events.extend(st.gap(
                                "sim.action.no_seconds",
                                format!("{pid:?}:{}", req.verb.as_str()),
                            ));
                            Span::ZERO
                        }
                        Some(Err(_)) | None => Span::ZERO,
                    }
                }
            };
            Done {
                ok: r.ok,
                effects: r.effects,
                time,
                reason: r.reason,
                error: None,
                things: r.things,
                money: r.money,
                keep: false,
                post: Vec::new(),
            }
        }
    });
    let end = start.saturating_add(done.time);
    let mut events: Vec<SimEvent> = species_gap.into_iter().collect();
    events.extend(road_events);
    let mut ok = done.ok;
    let mut reason = done.reason;
    if let (Some(e), Some(code)) = (&done.error, &reason) {
        events.extend(engine_gap(
            st,
            "sim.action.handler",
            &format!("{pid:?}:{}:{}", req.verb.as_str(), code.as_str()),
            e,
        ));
    }
    let mut effects = done.effects;
    let mut posts = done.post;
    // A lost contest is a failed action whose consequences still happen (`Done::lost`).
    if ok || done.keep {
        effects.push(Effect::Time {
            who: req.actor,
            spent: done.time,
        });
        let src = EffectSource {
            verb: req.verb.clone(),
            actor: pid,
            target: target_person,
        };
        match apply_effects(st, or, &effects, Some(&src), end) {
            Ok(ev) => events.extend(ev),
            Err(e) => {
                ok = false;
                let short = shortage_of(&e);
                reason = CodeKey::new(short.map_or("effects.refused", RefusalCode::code)).ok();
                if short.is_none() {
                    events.extend(engine_gap(
                        st,
                        "sim.action.effects",
                        &format!("{pid:?}:{}", req.verb.as_str()),
                        &e.to_string(),
                    ));
                }
                effects.clear();
                posts.clear();
            }
        }
    } else {
        effects.clear();
    }
    // State changes of the handler that are not router effects, made only once the batch applied
    // (integration v2, stubs:S11: a refused batch used to keep the talk's tie shift).
    if ok {
        events.extend(apply_posts(st, or, pid, &posts, end));
    }
    // Effort of the action (integration v2, life:WB-01): the MET minutes it reported, as kcal of
    // the actor's body (we-body `effort_kcal`).
    let met_min: i64 = effects
        .iter()
        .map(|e| match e {
            Effect::Need {
                who,
                need: we_contracts::scales::NeedKey::Fatigue,
                delta,
            } if *who == pid => i64::from((*delta).max(0)),
            _ => 0,
        })
        .sum();
    let kg = st
        .people
        .get(pid)
        .and_then(|p| p.body.as_ref())
        .map(|b| b.needs.reserves.kg)
        .unwrap_or(0.0);
    let effort_kcal =
        we_body::needs::effort_kcal(met_min as f64, kg).clamp(0.0, f64::from(u32::MAX)) as u32;
    // A job without a workplace has no arrival to record: its attendance is not judged
    // (`work::judge_day`, w1 3.25 "unknown"; integration v2, WSPEC-10).
    // Personal clock: an externally driven person is busy until the end (w1 8.1); NPCs are advanced by the scheduler.
    if let Some(p) = st.people.get_mut(pid) {
        if matches!(p.control, ControlKind::External(_)) && ok {
            let old = p.plan.busy_until;
            p.plan.busy_until = old.max(
                start
                    .saturating_add(Span::minutes(done.time.as_minutes_ceil()))
                    .minute()
                    .0,
            );
            st.schedule_wake(pid, Some(old));
        }
    }
    let cost = Cost {
        minutes: done.time.as_minutes_ceil().clamp(0, i64::from(u32::MAX)) as u32,
        effort_kcal,
        things: done.things,
        money: done.money,
        seconds: done.time.as_seconds_f64(),
    };
    let fail_verdict = || Verdict {
        ok: false,
        code: CodeKey::new(format!("handler.{}", req.verb.as_str())).ok(),
        law: None,
        reason: reason.clone().or_else(|| CodeKey::new("failed").ok()),
        cost: None,
        check: None,
    };
    let out_verdict = if ok { verdict } else { fail_verdict() };
    // The action comes first, then what happened on the way and what it did. An event without a time of
    // its own (a gap, a tie) is logged at the instant of the event before it (`daily::advance_timed`), so
    // it gets the time of this action, not of an unrelated earlier event; and an arrival at the end of the
    // action does not come before its start.
    events.insert(
        0,
        SimEvent::Action {
            n,
            actor: req.actor,
            verb: req.verb.clone(),
            target: req.target.clone(),
            versus: entry.contest.and(req.versus),
            key: req.key.clone(),
            done: ok,
            code: out_verdict.code.as_ref().map(|c| c.as_str().to_string()),
            cost: cost.clone(),
            check: check.clone(),
            degree,
            start,
            end,
            forced: req.forced,
        },
    );
    (
        Outcome {
            done: ok,
            n,
            verdict: out_verdict,
            check,
            degree,
            cost,
            effects,
            event: SimpleValue::NULL,
            seq: None,
        },
        events,
    )
}

pub(in super::super) fn household(
    st: &mut WorldState,
    pid: PersonId,
    req: &ActionRequest,
    j: &Judged,
    degree: Option<Degree>,
    target: Option<PersonId>,
    start: Instant,
) -> Done {
    let Some(plan) = j.plan.as_ref() else {
        return Done::fail("args.value");
    };
    let Some(p) = st.people.get(pid) else {
        return Done::fail("no_such");
    };
    if plan.needs_target {
        match target {
            Some(t) if t != pid && st.people.get(t).is_some_and(|x| x.core.alive) => {}
            _ => return Done::fail("no_such"),
        }
    }
    // The household purse (integration v2, life:WB-02): a member uses its own goods and cash first,
    // then the head's.
    let pooled = crate::household::pooled_econ(st, pid).unwrap_or_else(|| p.econ.clone());
    let out = match verbs::finish_verb(plan, degree.map(|d| d.value()), &pooled.stock) {
        Ok(o) => o,
        // Only a degree without a time factor (0) is refused, and no `Degree` has that value.
        Err(e) => return Done::error("handler.error", &e),
    };
    let rent = req.verb.as_str() == verbs::verb::PAY_RENT;
    let payee = if rent {
        p.econ
            .home
            .as_ref()
            .map(|h| h.landlord)
            .unwrap_or(Party::World)
    } else {
        Party::World
    };
    let mut fx = crate::household::pay_from_purse(
        st,
        pid,
        verbs::outcome_effects(pid, plan, &out, Party::World, payee),
    );
    // The pipeline adds one Time effect for every action.
    fx.retain(|e| !matches!(e, Effect::Time { .. }));
    let mut post = Vec::new();
    if req.verb.as_str() == verbs::verb::WASH {
        fx.push(Effect::Need {
            who: pid,
            need: we_contracts::scales::NeedKey::Hygiene,
            delta: 1,
        });
    }
    if req.verb.as_str() == verbs::verb::TALK {
        fx.push(Effect::Need {
            who: pid,
            need: we_contracts::scales::NeedKey::Social,
            delta: 1,
        });
        if let Some(t) = target {
            // Verb rule of ties (w1 3.13): both sides shift, rate-limited per gap; applied and
            // logged after the batch (`Post::Talk`).
            post.push(Post::Talk(t));
        }
    }
    let day = st.clock_of(pid).local(start).day;
    if rent && out.money.0 > 0 {
        post.push(Post::RentPaid(day));
    }
    if req.verb.as_str() == verbs::verb::SLEEP && out.started {
        post.push(Post::Sleep(day));
    }
    let mut d = Done::ok(fx, Span::minutes(i64::from(out.minutes)));
    d.post = post;
    d.things = out.uses.iter().map(|(g, _)| g.clone()).collect();
    d.money = out.money;
    d
}

/// Applies the post-batch state changes of an action at `at` and reports them.
pub(in super::super) fn apply_posts(
    st: &mut WorldState,
    or: &WorldOracles,
    pid: PersonId,
    posts: &[Post],
    at: Instant,
) -> Vec<SimEvent> {
    use we_mind::events::{MindEvent, SkillGained};
    let mut out = Vec::new();
    for p in posts {
        match p {
            Post::Talk(t) => out.extend(crate::contacts::talk(st, or, pid, *t, at.minute().0)),
            Post::RentPaid(day) => {
                if let Some(h) = st.people.get_mut(pid).and_then(|p| p.econ.home.as_mut()) {
                    h.paid_to = we_core::time::LocalDay(
                        h.paid_to.0.max(day.0 - we_mind::person::money::MONTH_DAYS)
                            + we_mind::person::money::MONTH_DAYS,
                    );
                }
            }
            Post::Sleep(day) => {
                let seed = st.seed;
                let Some(person) = st.people.get_mut(pid) else {
                    continue;
                };
                let years = person.econ.job.as_ref().and_then(|j| j.years);
                let sheet = match we_mind::mind::skills::skill_sheet(
                    seed,
                    pid,
                    person.core.occupation.as_deref(),
                    years,
                    &person.mind.learned,
                ) {
                    Ok(s) => s,
                    Err(e) => {
                        out.extend(st.gap("sim.action.sleep_growth", format!("{pid:?}:{e}")));
                        continue;
                    }
                };
                let dice = DiceSource::new(seed, DiceScope::Daily);
                let m = &mut person.mind;
                for (skill, gain) in we_mind::mind::skills::grow_on_sleep_keyed(
                    &mut m.marks,
                    &mut m.learned,
                    &sheet,
                    &dice,
                    pid,
                    *day,
                ) {
                    out.push(SimEvent::Mind(MindEvent::SkillGained(SkillGained {
                        pid,
                        skill,
                        gain,
                    })));
                }
            }
        }
    }
    out
}

pub(in super::super) fn exchange(
    st: &WorldState,
    me: PersonId,
    other: Option<PersonId>,
    req: &ActionRequest,
    deal: &str,
) -> Done {
    let Some(other) = other.filter(|o| *o != me && st.people.get(*o).is_some_and(|p| p.core.alive))
    else {
        return Done::fail("no_such");
    };
    // Both must stand in the same place when places are known (w1 3.29).
    let (pa, pb) = (
        st.whereabouts.place_of(ActorId::Person(me)),
        st.whereabouts.place_of(ActorId::Person(other)),
    );
    if pa.is_some() && pb.is_some() && pa != pb {
        return Done::fail("not_here");
    }
    // Only an amount or a thing that is not named has a default (w1 3.29).
    let qty = match optional_arg(req, "amount", "args.amount", serde_json::Value::as_i64) {
        Ok(n) => n.unwrap_or(1),
        Err(reason) => return Done::fail(reason),
    };
    if qty <= 0 || qty > i64::from(i32::MAX) {
        return Done::fail("args.amount");
    }
    let what = match optional_arg(req, "what", "args.what", serde_json::Value::as_str) {
        Ok(w) => w.unwrap_or("money"),
        Err(reason) => return Done::fail(reason),
    };
    let (a, b) = (Party::Person(me), Party::Person(other));
    let thing = |from: Party, to: Party| -> Option<Effect> {
        if what == "money" {
            Some(Effect::Money {
                from,
                to,
                amount: Money(qty),
            })
        } else {
            GoodId::new(what).ok().map(|good| Effect::Thing {
                from,
                to,
                good,
                count: qty as i32,
            })
        }
    };
    let fx = match deal {
        "gift" => thing(a, b).map(|e| vec![e]),
        "sell" | "buy" => match arg(req, "price").and_then(|v| v.as_i64()) {
            Some(price) if price > 0 && what != "money" => {
                let (seller, buyer) = if deal == "sell" { (a, b) } else { (b, a) };
                thing(seller, buyer).map(|t| {
                    vec![
                        Effect::Money {
                            from: buyer,
                            to: seller,
                            amount: Money(price),
                        },
                        t,
                    ]
                })
            }
            _ => return Done::fail("price_not_named"),
        },
        _ => None,
    };
    match fx {
        Some(fx) => Done::ok(fx, Span::minutes(1)),
        None => Done::fail("args.what"),
    }
}

/// \[NEW\] Walking speed, m/s, that his own body (age, wounds, effort, carried gear) gives `pid` at `at` on
/// level open ground, nothing outside read. He sets out on his feet, also when he lies now. 0 = his legs
/// carry him nowhere; None = no such person, or one without a body.
pub(in super::super) fn level_ms(
    st: &WorldState,
    or: &WorldOracles,
    pid: PersonId,
    at: Instant,
) -> Option<f64> {
    let body = st.people.get(pid)?.body.as_ref()?;
    let mover = MoverView {
        lying: false,
        ..body.mover_view(
            crate::gear::gear_kg(st, pid),
            &st.step_ctx(pid, at),
            &or.body,
        )
    };
    Some(speed_ms(&mover, Gait::Walk, &MoveEnv::default(), &or.body))
}

/// Minutes of a journey of `km` on foot at `ms` > 0 (w1 3.5.5: the walker's own speed and the share of the
/// day he walks). The slopes and the weather of a way of many days are not known, so they do not count.
pub(in super::super) fn trip_minutes(km: f64, ms: f64) -> i64 {
    (km * 1000.0 / (ms * 60.0 * TRAVEL_DAY_SHARE))
        .ceil()
        .min(9.0e15) as i64
}

/// \[NEW\] What the roads of the person's site say of the way between two places for a sound walker (1 m/s
/// everywhere): None = no roads known or no route. Nothing outside is read.
pub(in super::super) fn sound_minutes(
    st: &WorldState,
    or: &WorldOracles,
    pid: PersonId,
    from: PlaceId,
    to: PlaceId,
) -> Option<f64> {
    or.roads.as_ref()?.road_minutes(
        st.people.get(pid)?.core.site,
        from,
        to,
        &WalkPace {
            outdoors_ms: 1.0,
            indoors_ms: 1.0,
        },
    )
}

/// \[NEW\] Does nobody know the road between two different places of the person's site: no roads known, or no
/// route for a sound walker either?
pub(in super::super) fn road_unknown(
    st: &WorldState,
    or: &WorldOracles,
    pid: PersonId,
    from: PlaceId,
    to: PlaceId,
) -> bool {
    from != to && !sound_minutes(st, or, pid, from, to).is_some_and(f64::is_finite)
}

/// \[NEW\] Is it the body that keeps `pid` from walking to `to` when he sets out at `at` (a leg that
/// carries nothing: speed 0, s09 3.5 "cannot walk")? An unknown road is no obstacle (0 minutes, w1 3.14),
/// except to a body that walks nowhere, neither outside nor on a floor. False when he is there already
/// and when his place or his speed is unknown.
pub(in super::super) fn cannot_walk(
    st: &WorldState,
    or: &WorldOracles,
    pid: PersonId,
    to: we_core::id::PlaceId,
    at: Instant,
) -> bool {
    let Some(here) = st.whereabouts.place_of(ActorId::Person(pid)) else {
        return false;
    };
    // Whose legs carry him on level ground gets on in any weather and on any terrain (they only slow him),
    // so neither the weather nor the slope is read for him. Only a configured walking speed of 0 on ice
    // stops a sound walker: then the road decides.
    if level_ms(st, or, pid, at).is_none_or(|ms| ms > 0.0 && or.body.cfg.ice_speed.walk > 0.0) {
        return false;
    }
    match or.road_time(st, pid, here, to, at) {
        RoadTime::Minutes(_) => false,
        RoadTime::CannotWalk => true,
        RoadTime::Unknown => WalkPace::of(st, or, pid, at)
            .is_some_and(|p| p.outdoors_ms <= 0.0 && p.indoors_ms <= 0.0),
    }
}

/// \[NEW\] The road of a verb that is itself a walk (`flee`, "go to place"): its time at the person's own
/// pace when he sets out at `at`, and the gaps of its open ground (`oracles::road_gaps`), in one reading
/// of the outside. An unknown road takes 0 minutes and is the gap `ROAD_GAP`; `facts_of` refused whoever
/// cannot walk it.
pub(in super::super) fn walk(
    st: &mut WorldState,
    or: &WorldOracles,
    pid: PersonId,
    from: we_core::id::PlaceId,
    to: we_core::id::PlaceId,
    at: Instant,
) -> (Span, Vec<SimEvent>) {
    let (road, ground) = crate::agents::road_and_ground(st, or, pid, from, to, at);
    let gaps = if road == 0 && road_unknown(st, or, pid, from, to) {
        vec![(ROAD_GAP, ROAD_ABOUT)]
    } else if road > 0 && crate::agents::road_outside(st, or, pid, from, to) {
        crate::oracles::road_gaps(ground.as_ref())
    } else {
        Vec::new()
    };
    let told = gaps
        .into_iter()
        .filter_map(|(code, about)| st.gap(code, about))
        .collect();
    (Span::minutes(i64::from(road)), told)
}

/// Whether the daily round may move a person: an NPC no scene and no squad holds.
pub(in super::super) fn goes_about(p: &crate::state::Person) -> bool {
    p.control == ControlKind::Npc && p.scene_held.is_none() && p.ext.squad.is_none()
}

/// Where an NPC's daily verb takes it when it starts at `at` (w1 3.14 commute): its workplace for
/// `work` when it is elsewhere; home (`way_home`) for the other household verbs but drink and talk,
/// and from the workplace for any verb but those, `flee` and "go to place", which walk their own
/// road from where the person stands. None = it stays where it is (or it is
/// not an NPC, has no such place, or is not placed: travellers are not moved).
pub fn commute_target(st: &WorldState, pid: PersonId, verb: &str, at: Instant) -> Option<PlaceId> {
    use we_mind::person::verbs::verb;
    let p = st.people.get(pid).filter(|p| goes_about(p))?;
    let here = st.whereabouts.place_of(ActorId::Person(pid))?;
    let work = p.econ.job.as_ref().and_then(|j| j.place);
    if verb == verb::WORK {
        return work.filter(|w| *w != here);
    }
    if verb == verb::DRINK || verb == verb::TALK || verb == FLEE || verb == GO_TO_PLACE {
        return None;
    }
    if work != Some(here) && entry(verb).is_none_or(|e| e.handler != Handler::Household) {
        return None;
    }
    way_home(st, pid, at)
}
