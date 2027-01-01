//! Runs a request: contests and checks, handlers of household verbs and exchange, changes after the effects, and reports of errors.

use super::*;

/// `contest_after` (w1 3.7.4) through the p6 contest rules of we-checks: hide = stealth vs the
/// versus side's attention (detected -> lost, and the actor is not hidden from it any more), lie =
/// deception vs insight with plausibility and evidence (seen through -> lost, and the listener knows
/// it was lied to), wrestle = force vs force (a win holds the other side, a loss is `overpowered`).
/// The verdict's CheckSpec applies to the actor's own check (w1 8.7; fixes w1 7.10), on top of the
/// plausibility or the force shift.
pub(super) fn contest_after(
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
            claim,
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
                claim: claim.clone(),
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
            let mut won = vec![Effect::Grab {
                who: me,
                target: other,
                on: true,
            }];
            // A win over the one who holds him frees him first.
            if st.marks.holding(other).contains(&me) {
                won.insert(
                    0,
                    Effect::Grab {
                        who: other,
                        target: me,
                        on: false,
                    },
                );
            }
            ContestRoll {
                done: if r.a_wins {
                    Done::ok(won, Span::ZERO)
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

/// A plain check (w1 3.7.1 step 5), keyed by the action number.
pub(super) fn plain_check(
    st: &WorldState,
    or: &WorldOracles,
    n: u64,
    sheet: &Actor,
    spec: &CheckSpec,
) -> SimResult<CheckResult> {
    let dice = DiceSource::new(st.seed, DiceScope::Act);
    let key = act_key(n, Role::Actor).map_err(check_failed)?;
    or.judge
        .check(sheet, spec.skill, &dice, &key, &check_ctx(spec)?)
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
    run_after_road(st, or, exec, req, at, 0, false)
}

/// \[NEW\] `run` for somebody who walked `road_min` minutes to where the act is done and arrives at its start:
/// he left where he was at `start - road_min`. Here every act gets its moment (`WorldState::moment`): its own start,
/// wherever the clock of the world stands. `begins`: he goes on living, so what lasts is only begun, and what it gives
/// and costs comes with the time he is at it (`doing`); else the whole act is lived at once.
pub fn run_after_road(
    st: &mut WorldState,
    or: &WorldOracles,
    exec: &mut dyn ActExecutor,
    req: &ActionRequest,
    at: Option<Instant>,
    road_min: u32,
    begins: bool,
) -> (Outcome, Vec<SimEvent>) {
    let start = at.unwrap_or_else(|| start_of(st, req));
    st.at_moment(start, |st| {
        let (out, ev) = run_at(st, or, exec, req, start, road_min, begins);
        // He remembers who could do nothing for him.
        if let (SEEK_CARE, 0, Some(pid), Some(h)) = (
            req.verb.as_str(),
            out.n,
            req.actor.person(),
            person_of(req.target.as_ref().and_then(|t| t.actor())),
        ) {
            use crate::care::NoCare::{NoBandage, NoHealer};
            let said = [&out.verdict.reason, &out.verdict.code];
            let why = [NoBandage.code(), NoHealer.code()].into_iter().find(|c| {
                said.iter()
                    .any(|x| x.as_ref().is_some_and(|x| x.as_str() == *c))
            });
            let why = why.filter(|_| crate::contacts::together(st, pid, h, start));
            if let Some(why) = why {
                crate::known::sent_away(st, pid, h, why, start);
            }
        }
        (out, ev)
    })
}

/// `run_after_road` at its moment.
fn run_at(
    st: &mut WorldState,
    or: &WorldOracles,
    exec: &mut dyn ActExecutor,
    req: &ActionRequest,
    start: Instant,
    road_min: u32,
    begins: bool,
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
    let mut j = facts_of(st, or, req, entry, Some(start));
    let mut verdict = verdict_of(&j, entry);
    // Bodies are stepped once a day: before a roll those of both sides are brought to its minute, and the
    // request is judged again by them (he may have died, fainted or be too drunk by then). A request that is
    // refused at once changes nothing.
    let mut lived = Vec::new();
    if let (true, Some(pid)) = (verdict.ok && verdict.check.is_some(), req.actor.person()) {
        lived = crate::daily::ready_to_act(st, or, pid, start);
        if let Some(v) = person_of(req.versus)
            .filter(|v| *v != pid && st.people.get(*v).is_some_and(|p| p.scene_held.is_none()))
        {
            lived.extend(crate::daily::catch_up_person(st, or, v, start));
        }
        j = facts_of(st, or, req, entry, Some(start));
        verdict = verdict_of(&j, entry);
    }
    let species_gap = j.gap.clone().and_then(|g| st.report_gap(g));
    let (Some(entry), true, Some(pid)) = (entry, verdict.ok, req.actor.person()) else {
        let mut gaps: Vec<SimEvent> = species_gap.into_iter().collect();
        gaps.extend(
            j.sheet_errors
                .iter()
                .filter_map(|(who, e)| sheet_gap(st, *who, e)),
        );
        gaps.extend(lived);
        return (Outcome::refused(0, verdict), gaps);
    };
    // The handler is asked before the act has a number and before he sets out.
    let asked = Asked::of(st, or, pid, req, entry, &j);
    let (to, said) = (asked.to, answer(st, or, exec, &asked, None));
    if let Some(no) = said.refusal(&req.verb) {
        let mut told: Vec<SimEvent> = species_gap.into_iter().collect();
        told.extend(lived);
        return (Outcome::refused(0, no), told);
    }
    // Then his feet: what he could not know stops him on the way or at its end, and the act is not begun.
    let road = Span::minutes(i64::from(road_min));
    let ev = match sets_out(st, or, &asked, road) {
        Ok(ev) => ev,
        Err((no, minutes, ev)) => {
            let mut out = Outcome::refused(0, no);
            out.cost.minutes = minutes;
            return (
                out,
                species_gap.into_iter().chain(lived).chain(ev).collect(),
            );
        }
    };
    if to.is_some() && entry.handler == Handler::SeekCare {
        // He stands before the healer now, and is judged by what both see.
        let (out, mut events) = run_at(st, or, exec, req, start, road_min, begins);
        events.extend(species_gap.into_iter().chain(lived).chain(ev));
        return (out, events);
    }
    let (out, mut events) = carry_out(
        st,
        or,
        exec,
        req,
        Accepted {
            pid,
            entry,
            judged: j,
            verdict,
            road,
            begins,
            to,
            answer: said,
            species_gap,
        },
    );
    // The action stays the first event.
    events.extend(lived);
    (out, events)
}

/// \[NEW\] Why his way came to nothing, the minutes he walked, and what the world writes of it.
type Stopped = (Verdict, u32, Vec<SimEvent>);

/// \[NEW\] What he who may begin learns only by going: a locked door nobody told him of stops him before it, and the healer
/// is not where he looked for him. `road`: he left so much before the start. Of the walks only that to a healer is done
/// here; of the others he has the whole road yet.
fn sets_out(
    st: &mut WorldState,
    or: &WorldOracles,
    a: &Asked<'_>,
    road: Span,
) -> Result<Vec<SimEvent>, Stopped> {
    let (pid, start) = (a.pid, a.judged.start);
    let to = match (a.entry.handler, &a.req.target, a.to) {
        (Handler::GoPlace, Some(TargetRef::Place(to)), _) => Some(*to),
        (Handler::Flee, ..) => flee_target(st, or, pid, start),
        (_, _, to) => to,
    };
    let Some((to, here)) = to.zip(crate::agents::where_at(st, pid, start)) else {
        return Ok(Vec::new());
    };
    if let (Handler::SeekCare, Some(h)) = (a.entry.handler, a.target()) {
        let (walked, ev) = walk_to_healer(st, or, pid, h, to, (road, start));
        if crate::known::comes_for(st, pid, h, to, start) {
            return Ok(ev);
        }
        let no = RefusalCode::Care(crate::care::NoCare::NoHealer).verdict();
        return Err((no, walked, ev));
    }
    let Some(shut) = crate::known::shut_on(st, or, pid, here, to) else {
        return Ok(Vec::new());
    };
    // A walk that is the act itself begins now, one before an act is over by now.
    let (left, minutes) = if a.to.is_some() {
        (start.saturating_add(Span(-road.0)), road.as_minutes_ceil())
    } else {
        let named = road_named(a.req).ok().flatten();
        let whole = || crate::agents::road_between(st, or, pid, here, to, start);
        (start, named.unwrap_or_else(whole).into())
    };
    let (walked, ev) = stops_before(st, or, pid, &shut, left, minutes);
    let why = handler_refusal(&a.req.verb, CodeKey::new("door.locked").ok());
    Err((why, walked, ev))
}

/// \[NEW\] He walks up to the locked door, having left at `left` for a road of `road` minutes, and tries it. Gives the
/// minutes he walked.
fn stops_before(
    st: &mut WorldState,
    or: &WorldOracles,
    pid: PersonId,
    shut: &crate::known::Shut,
    left: Instant,
    road: i64,
) -> (u32, Vec<SimEvent>) {
    let walked = Span::minutes(shut.minutes(road));
    let at = left.saturating_add(walked);
    let goes = crate::agents::where_at(st, pid, left) != Some(shut.before);
    let ev = goes.then(|| walk_to(st, or, pid, shut.before, walked, at));
    crate::known::comes_to(st, pid, shut, at);
    (
        walked.as_minutes_ceil() as u32,
        ev.into_iter().flatten().collect(),
    )
}

/// \[NEW\] `pid` goes to `to`, where he looks for the healer `h`, and is there at `there`, having left `road` before. The healer
/// opens to him; where he is not at home a locked door stays shut. Gives the minutes he walked; whether he finds him says
/// `known::comes_for`.
pub(crate) fn walk_to_healer(
    st: &mut WorldState,
    or: &WorldOracles,
    pid: PersonId,
    h: PersonId,
    to: PlaceId,
    (road, there): (Span, Instant),
) -> (u32, Vec<SimEvent>) {
    let left = there.saturating_add(Span(-road.0));
    let in_ = crate::agents::where_at(st, h, there) == Some(to);
    let here = crate::agents::where_at(st, pid, left).filter(|_| !in_);
    match here.and_then(|here| crate::known::shut_on(st, or, pid, here, to)) {
        Some(shut) => stops_before(st, or, pid, &shut, left, road.as_minutes_ceil()),
        None => (
            road.as_minutes_ceil() as u32,
            walk_to(st, or, pid, to, road, there),
        ),
    }
}

/// \[NEW\] `pid` is at `to` at `there`, having left `road` earlier: the walk before an act. He has walked it, whatever comes
/// of the act.
pub(crate) fn walk_to(
    st: &mut WorldState,
    or: &WorldOracles,
    pid: PersonId,
    to: PlaceId,
    road: Span,
    there: Instant,
) -> Vec<SimEvent> {
    let who = ActorId::Person(pid);
    let mv = [
        Effect::Time { who, spent: road },
        Effect::Move {
            who,
            to: we_contracts::effect::Location {
                place: to,
                pos: None,
            },
        },
    ];
    let unknown = crate::agents::where_at(st, pid, there)
        .is_some_and(|here| road_unknown(st, or, pid, here, to));
    match apply_effects(st, or, &mv, None, there) {
        Ok(mut ev) => {
            // An unknown road has no minutes in the queue either, so he set out at `there`.
            if unknown {
                ev.extend(st.gap(ROAD_GAP, ROAD_ABOUT));
            }
            ev
        }
        Err(e) => {
            let gap = st.gap("sim.action.commute", format!("{pid:?}:{e}"));
            gap.into_iter().collect()
        }
    }
}

/// Steps 4-11 of w1 3.7.1 for an accepted request.
pub(super) fn carry_out(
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
        road,
        begins,
        to,
        answer: said,
        species_gap,
    } = accepted;
    let target_person = person_of(req.target.as_ref().and_then(|t| t.actor()));
    // Who asks a healer driven from outside has only asked him.
    let only_asks = entry.handler == Handler::SeekCare
        && target_person.is_some_and(|h| crate::home_goods::driven(st, h));
    let begins = begins && doing::lasts(entry) && !only_asks;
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
    let mut look = None;
    let degree = match (&contest, verdict.check.as_ref(), j.sheet.as_ref()) {
        (Some(c), _, _) => c.degree,
        (None, Some(spec), Some(sheet)) => match plain_check(st, or, n, sheet, spec) {
            Ok(r) => {
                let degree = r.degree();
                look = Some(r);
                Some(degree)
            }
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
    // Daily commute (w1 3.14): he walks to his workplace for a shift of work, to the shop, to his healer,
    // and home for the household verbs done there (`destination`). The queue runs the request at `pm + road`
    // (`agents::role_road_minutes`, the agency's `DailyWorld::road_minutes`), so `start` is the
    // arrival, and he left where he was `road` earlier. Arriving at the workplace is the attendance record.
    // Whoever cannot walk home or to the shop does the verb where it stands, somebody brings the goods
    // (`facts_of` already refused a shift and a healer it cannot walk to).
    // The gaps of undecided mud or snow on this road are the queue's: it knows the minute he set out.
    let mut road_events = Vec::new();
    if entry.verb == verbs::verb::BUY {
        let known = st
            .people
            .get(pid)
            .filter(|p| may_walk(p))
            .map(|p| p.core.site)
            .filter(|s| or.place_graph(*s).is_some());
        if let (Some(site), Some(here)) = (known, crate::agents::where_at(st, pid, start)) {
            if shop_of(st, or, pid, here).is_none() {
                road_events.extend(st.gap("sim.buy.no_shop", format!("{site:?}")));
            }
        }
    }
    if let Some(to) = to {
        road_events.extend(walk_to(st, or, pid, to, road, start));
    }
    // Handler. What needs no more than it is known already; the rest his feet and hands do now.
    let asked = Asked {
        pid,
        req,
        entry,
        judged: &j,
        to,
        there: to.or_else(|| crate::agents::where_at(st, pid, start)),
    };
    let said = match look.as_ref() {
        Some(_) => answer(st, or, exec, &asked, look.as_ref()),
        None => said,
    };
    let done = unrolled.unwrap_or_else(|| match (said, entry.handler) {
        (Answer::Whole(done), _) => done,
        (Answer::Open, Handler::Travel) => match j.way {
            Some(w) => {
                // The hours up to now are lived at home, in the body too.
                road_events.extend(crate::daily::catch_up_person(st, or, pid, start));
                if st.people.get(pid).is_some_and(|p| p.core.alive) {
                    // Whole minutes: he is asked at the minute he arrives in, never before.
                    let arrive = Instant::at_minute(
                        start
                            .saturating_add(Span::ms(59_999))
                            .minute()
                            .0
                            .saturating_add(w.minutes),
                    );
                    let from = st.people.get(pid).map_or(w.to, |p| p.core.site);
                    road_events.push(SimEvent::JourneyBegan {
                        who: pid,
                        from,
                        to: w.to,
                        depart: start,
                        arrive,
                        km: w.km,
                        mode: w.mode,
                    });
                    if w.walk_ms.is_none() {
                        road_events.extend(
                            st.gap("sim.travel.no_fare", "nobody knows what a ticket costs"),
                        );
                    }
                    road_events.extend(
                        st.gap("sim.road.hazards", "no hazard is known between settlements"),
                    );
                    crate::daily::road::set_out(
                        st,
                        pid,
                        Journey {
                            from,
                            to: w.to,
                            depart: start,
                            arrive,
                            km: w.km,
                            mode: w.mode,
                            walk_ms: w.walk_ms,
                            lived: start,
                        },
                    );
                    Done::ok(Vec::new(), arrive.since(start))
                } else {
                    Done::fail("body.impossible")
                }
            }
            None => Done::fail("place.unknown"),
        },
        (Answer::Open, Handler::GoPlace) => match &req.target {
            Some(TargetRef::Place(place)) => {
                go_there(st, or, pid, req, *place, start, &mut road_events)
            }
            _ => Done::fail("no_such_place"),
        },
        (Answer::Open, Handler::ContestAfter) => match contest {
            Some(c) => c.done,
            None => Done::fail("contest.none"),
        },
        (Answer::Open, Handler::Flee) => match (
            flee_target(st, or, pid, start),
            crate::agents::where_at(st, pid, start),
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
        // The healer does what he does for anybody whose wound he dresses: his hand, his cloth, his time.
        (Answer::Open, Handler::SeekCare) => {
            let h = target_person.ok_or(crate::care::NoCare::NoHealer.code());
            let asked = h.and_then(|h| {
                crate::care::seek(st, or, pid, h, start, begins, &mut road_events)
                    .map(|time| (h, time))
            });
            match asked {
                Ok((h, time)) => Done {
                    post: begins.then_some(Post::Dress(h)).into_iter().collect(),
                    ..Done::ok(Vec::new(), time)
                },
                Err(code) => Done::fail(code),
            }
        }
        (Answer::Open, Handler::Port(..)) if entry.verb == PRESS => {
            let on = target_person.unwrap_or(pid);
            let time = Span::minutes(i64::from(or.mind.agency.press_minutes));
            let s = time.as_seconds_f64();
            match crate::care::press(st, or, pid, on, None, start, s, &mut road_events) {
                Ok(_) => Done::ok(Vec::new(), time),
                Err(code) => Done::fail(code),
            }
        }
        (Answer::Open, Handler::Port(p, fixed)) => {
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
        // What these do is wholly in their answer.
        (
            Answer::Open,
            Handler::None
            | Handler::Wait
            | Handler::Meet
            | Handler::Household
            | Handler::Exchange(_),
        ) => Done::error("handler.error", &"no answer"),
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
        // A journey is lived day by day (`daily::road`); its end is not an act on screen.
        if entry.handler != Handler::Travel {
            effects.push(Effect::Time {
                who: req.actor,
                spent: done.time,
            });
        }
        let src = EffectSource {
            verb: req.verb.clone(),
            actor: pid,
            target: target_person,
        };
        let did = if begins {
            let posts = std::mem::take(&mut posts);
            doing::begin(st, or, &src, &effects, posts, (start, end))
        } else {
            apply_effects(st, or, &effects, Some(&src), end)
        };
        match did {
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
        events.extend(apply_posts(st, or, pid, &posts, end, Lived::WHOLE));
        // What he does shows who hid, and lets go whom he held. The hand that winds a cloth lies on the wound.
        let dresses = begins && entry.verb == BANDAGE;
        let seconds = if dresses {
            0.0
        } else {
            done.time.as_seconds_f64()
        };
        st.acted(req.actor, req.verb.as_str(), start, seconds);
        if let (true, Some(on)) = (dresses, target_person.filter(|p| *p != pid)) {
            crate::care::hand_on(st, or, pid, on, start, done.time, &mut events);
        }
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
    let out_verdict = if ok {
        verdict
    } else {
        handler_refusal(&req.verb, reason)
    };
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

/// What a household verb gives and takes. `look`: its roll.
pub(super) fn household(
    st: &WorldState,
    or: &WorldOracles,
    a: &Asked<'_>,
    look: Option<&CheckResult>,
) -> Done {
    let (pid, req, target, start) = (a.pid, a.req, a.target(), a.judged.start);
    let degree = look.map(CheckResult::degree);
    let Some(plan) = a.judged.plan.as_ref() else {
        return Done::fail("args.value");
    };
    let Some(p) = st.people.get(pid) else {
        return Done::fail("no_such");
    };
    if plan.needs_target {
        match target {
            Some(t) if t != pid && st.people.get(t).is_some_and(|x| x.core.alive) => {
                if !same_town(st, pid, t) {
                    return Done::fail("not_here");
                }
                // Who bears him a grudge or fears him does not talk to him.
                if req.verb.as_str() == verbs::verb::TALK
                    && crate::contacts::turns_away(st, or, t, pid, start.minute().0)
                {
                    return Done::fail("talk.refused");
                }
            }
            _ => return Done::fail("no_such"),
        }
    }
    // A meal is what he has room for. The rest stays in the larder; when he eats out it stays with the seller.
    let mut plan = plan.clone();
    let kcal = plan.needs.iter().find_map(|n| match n {
        verbs::NeedGain::Kcal(k) => Some(*k),
        _ => None,
    });
    if let (true, Some(k), Some(room)) = (
        req.verb.as_str() == verbs::verb::EAT,
        kcal,
        crate::effects::meal_room_kcal(st, or, pid, start),
    ) {
        let eaten = k.min(room.floor() as i32);
        if eaten <= 0 {
            return Done::fail("sated");
        }
        for n in &mut plan.needs {
            if let verbs::NeedGain::Kcal(x) = n {
                *x = eaten;
            }
        }
        if let Some(food) = &mut plan.food {
            let share = (f64::from(eaten) / food.kcal).clamp(0.0, 1.0);
            food.grams = ((f64::from(food.grams) * share).round() as u32).max(1);
            food.kcal *= share;
        }
    }
    // Cooking: the way that gets it hot through here, and how long he leaves it there. A quick hand shortens the
    // handwork, not the fire.
    let mut fire = None;
    if let Some(food) = plan
        .food
        .as_ref()
        .filter(|_| req.verb.as_str() == verbs::verb::COOK)
    {
        let Some((way, s)) = crate::larder::cook_time(st, or, pid, &food.spec, a.there, start)
        else {
            return Done::fail("cook.no_heat");
        };
        let left = (s * look.map_or(1.0, crate::cook::over_the_fire)).ceil();
        fire = Some((way, left as u32));
        plan.minutes = verbs::COOK_MIN;
    }
    // The household purse (integration v2, life:WB-02): a member uses its own goods and cash first,
    // then the head's.
    let pooled = crate::household::pooled_econ(st, pid).unwrap_or_else(|| p.econ.clone());
    let mut out = match verbs::finish_verb(&plan, degree.map(|d| d.value()), &pooled.stock) {
        Ok(o) => o,
        // Only a degree without a time factor (0) is refused, and no `Degree` has that value.
        Err(e) => return Done::error("handler.error", &e),
    };
    if let Some((_, s)) = &fire {
        out.minutes = out.minutes.saturating_add(s.div_ceil(60));
    }
    let rent = req.verb.as_str() == verbs::verb::PAY_RENT;
    let lease = p.econ.home.as_ref().filter(|_| rent);
    let payee = lease.map_or_else(|| crate::prices::till(st, p.core.site), |h| h.landlord);
    let mut fx = crate::household::pay_from_purse(
        st,
        pid,
        verbs::outcome_effects(pid, &plan, &out, Party::World, payee),
    );
    // The pipeline adds one Time effect for every action.
    fx.retain(|e| !matches!(e, Effect::Time { .. }));
    // What somebody else took since the judge looked is not there.
    if crate::larder::check_food(st, &fx).is_err() {
        return Done::fail(RefusalCode::CostThings.code());
    }
    let mut post = Vec::new();
    if req.verb.as_str() == verbs::verb::BUY {
        let with_him = VerbArgs::from_simple(&req.args).is_ok_and(|a| a.with_him);
        bought(&mut fx, &mut post, pid, with_him);
    }
    for e in &mut fx {
        if let (Effect::Cook { way, seconds, .. }, Some((best, s))) = (e, &fire) {
            way.clone_from(best);
            *seconds = *s;
        }
    }
    if let Some(food) = out
        .food
        .as_ref()
        .filter(|f| f.to == FoodAt::Out(we_contracts::lump::Sink::Eaten))
    {
        post.extend(
            crate::larder::ill_of(st, or, pid, food.from, &food.spec, food.grams, start)
                .map(Post::Ill),
        );
    }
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
            // The other has talked too: his need and his mood, by the same numbers.
            fx.push(Effect::Need {
                who: t,
                need: we_contracts::scales::NeedKey::Social,
                delta: 1,
            });
            let moods: Vec<Effect> = fx
                .iter()
                .filter_map(|e| match e {
                    Effect::Mood { who, axis, delta } if *who == pid => Some(Effect::Mood {
                        who: t,
                        axis: *axis,
                        delta: *delta,
                    }),
                    _ => None,
                })
                .collect();
            fx.extend(moods);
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
        post.push(Post::Sleep {
            start_min: start.minute().0,
            minutes: out.minutes,
        });
    }
    if req.verb.as_str() == verbs::verb::WORK && out.started {
        post.push(Post::Worked(f64::from(out.minutes) * 60.0));
    }
    let mut d = Done::ok(fx, Span::minutes(i64::from(out.minutes)));
    d.post = post;
    d.things = out.uses.iter().map(|(g, _)| g.clone()).collect();
    d.money = out.money;
    d
}

/// \[NEW\] What a purchase is besides its money: a ware leaves the store of the settlement; what is of the home is laid
/// there. `with_him`: the buyer has it with him, so food goes from the stall into his hand and never lies in a larder.
fn bought(fx: &mut Vec<Effect>, post: &mut Vec<Post>, pid: PersonId, with_him: bool) {
    fx.retain(|e| match e {
        Effect::Food {
            from: from @ FoodAt::Market(_),
            spec,
            grams,
            ..
        } if with_him => {
            post.push(Post::InHand(*from, spec.clone(), *grams));
            false
        }
        Effect::Thing {
            from: Party::World,
            to: Party::Person(p),
            good,
            count,
        } if *p == pid => match trades::ware(good.as_str()) {
            Some(row) => {
                let n = u32::try_from(*count).unwrap_or(0);
                post.push(Post::Bought(good.clone(), n, with_him));
                !row.at_home
            }
            None => true,
        },
        _ => true,
    });
}

/// Applies the post-batch state changes of an action at `at` and reports them.
pub(super) fn apply_posts(
    st: &mut WorldState,
    or: &WorldOracles,
    pid: PersonId,
    posts: &[Post],
    at: Instant,
    lived: Lived,
) -> Vec<SimEvent> {
    use we_mind::events::{MindEvent, SkillGained};
    let mut out = Vec::new();
    for p in posts {
        match p {
            Post::Talk(t) => {
                let now = at.minute().0;
                out.extend(crate::contacts::talked(st, or, (pid, *t), now, lived));
            }
            Post::Dress(by) => {
                // Refused: the wound wants none any more, or the cloth is gone.
                let _ = crate::care::dress(st, or, *by, pid, at, &mut out);
            }
            Post::RentPaid(day) => {
                if let Some(h) = st.people.get_mut(pid).and_then(|p| p.econ.home.as_mut()) {
                    h.paid_to = we_core::time::LocalDay(
                        h.paid_to.0.max(day.0 - we_mind::person::money::MONTH_DAYS)
                            + we_mind::person::money::MONTH_DAYS,
                    );
                }
            }
            Post::InHand(from, spec, grams) => {
                let kg = f64::from(*grams) / 1000.0;
                if crate::larder::in_hand(st, or, pid, *from, spec, kg, false, at).is_err() {
                    // Who has no hand for it has it brought home.
                    let home = Effect::Food {
                        from: *from,
                        to: FoodAt::Of(Party::Person(pid)),
                        spec: spec.clone(),
                        grams: *grams,
                    };
                    if let Err(e) = crate::larder::move_food(st, or, &home, at) {
                        out.extend(st.gap("sim.action.bought", format!("{pid:?}:{e:?}")));
                    }
                }
            }
            Post::Bought(good, n, with_him) => {
                let site = st.people.get(pid).map(|p| p.core.site);
                let made = site.map_or_else(Vec::new, |s| {
                    crate::wares::take_made(st, s, good.as_str(), *n)
                });
                if trades::ware(good.as_str()).is_some_and(|w| w.at_home) {
                    let bought = (*n, made);
                    crate::home_goods::bring_home(st, pid, good.as_str(), bought, *with_him, at);
                } else {
                    crate::gear::sign(st, pid, good.as_str(), made);
                }
            }
            Post::Worked(seconds) => {
                out.extend(crate::wares::shift_done(st, or, pid, *seconds, at));
                let Some(person) = st.people.get_mut(pid) else {
                    continue;
                };
                let Some(occupation) = person.econ.job.as_ref().map(|j| j.occupation.clone())
                else {
                    continue;
                };
                if let Err(e) = person.mind.practise(
                    we_mind::mind::occupations::OccupationTable::builtin(),
                    &occupation,
                    *seconds / 3600.0,
                ) {
                    out.extend(st.gap("sim.action.work_skill", format!("{pid:?}:{e}")));
                }
            }
            Post::Ill(course) => crate::larder::fall_ill(st, pid, course.clone()),
            Post::Sleep { start_min, minutes } => {
                let day_min = st.clock_of(pid).day_minutes();
                let Some(person) = st.people.get_mut(pid) else {
                    continue;
                };
                let began = Instant::at_minute(*start_min);
                let age = crate::life::human_age(or, &person.core, began);
                let night = we_mind::agency::schedule::sleep_len(day_min, age).max(1);
                let share = f64::from(*minutes) / f64::from(night);
                for (skill, gain) in person.mind.sleep_part(*start_min, share) {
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

/// \[NEW\] Are both in the same settlement, neither of them under way between two?
pub(super) fn same_town(st: &WorldState, a: PersonId, b: PersonId) -> bool {
    match (st.people.get(a), st.people.get(b)) {
        (Some(a), Some(b)) => !a.on_road() && b.is_at(a.core.site),
        _ => false,
    }
}

/// A trade as it is asked for: who sells what for how much.
struct Trade<'a> {
    seller: PersonId,
    good: &'a str,
    count: i64,
    price: Money,
}

pub(super) fn exchange(
    st: &WorldState,
    or: &WorldOracles,
    me: PersonId,
    other: Option<PersonId>,
    req: &ActionRequest,
    deal: &str,
    start: Instant,
) -> Done {
    let Some(other) = other.filter(|o| *o != me && st.people.get(*o).is_some_and(|p| p.core.alive))
    else {
        return Done::fail("no_such");
    };
    if !same_town(st, me, other) {
        return Done::fail("not_here");
    }
    // Both must stand in the same place when places are known (w1 3.29).
    let (pa, pb) = (
        crate::agents::where_at(st, me, start),
        crate::agents::where_at(st, other, start),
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
    let fx = match deal {
        "gift" => goods(st, or, me, other, what, qty, false, start),
        "sell" | "buy" => match arg(req, "price").and_then(|v| v.as_i64()) {
            Some(price) if price > 0 && what != "money" => {
                let (seller, buyer) = if deal == "sell" {
                    (me, other)
                } else {
                    (other, me)
                };
                let trade = Trade {
                    seller,
                    good: what,
                    count: qty,
                    price: Money(price),
                };
                if let Err(no) = agrees(st, or, me, other, &trade, start) {
                    return no;
                }
                // One batch: a shortage on either side refuses all of it.
                goods(st, or, seller, buyer, what, qty, true, start).map(|things| {
                    let mut fx = vec![Effect::Money {
                        from: Party::Person(buyer),
                        to: Party::Person(seller),
                        amount: Money(price),
                    }];
                    fx.extend(things);
                    fx
                })
            }
            _ => return Done::fail("price_not_named"),
        },
        _ => Err("args.what"),
    };
    match fx {
        Ok(fx) => Done::ok(fx, Span::minutes(1)),
        Err(reason) => Done::fail(reason),
    }
}

/// \[NEW\] What passes from `from` to `to`: money, food by weight, the very items of a good of the gear catalogue (the
/// oldest wear and all, into the slot they are carried in), else a count of the good. The receiver has to be able to
/// carry the items. A sold thing becomes the buyer's; a gift does when it was the giver's.
#[allow(clippy::too_many_arguments)]
fn goods(
    st: &WorldState,
    or: &WorldOracles,
    from: PersonId,
    to: PersonId,
    what: &str,
    qty: i64,
    sale: bool,
    at: Instant,
) -> Result<Vec<Effect>, &'static str> {
    let (a, b) = (Party::Person(from), Party::Person(to));
    if what == "money" {
        return Ok(vec![Effect::Money {
            from: a,
            to: b,
            amount: Money(qty),
        }]);
    }
    let good = GoodId::new(what).map_err(|_| "args.what")?;
    let count = i32::try_from(qty).map_err(|_| "args.amount")?;
    // Food goes by weight, so many pieces as it is sold in.
    if let Some((spec, one)) = crate::larder::food_piece(what) {
        let grams = u32::try_from(qty)
            .ok()
            .and_then(|n| n.checked_mul(one))
            .ok_or("args.amount")?;
        let moved = vec![Effect::Food {
            from: FoodAt::Of(a),
            to: FoodAt::Of(b),
            spec,
            grams,
        }];
        return match crate::larder::check_food(st, &moved) {
            Ok(()) => Ok(moved),
            Err(_) => Err(RefusalCode::CostThings.code()),
        };
    }
    if crate::gear::spec(what).is_none() {
        return Ok(vec![Effect::Thing {
            from: a,
            to: b,
            good,
            count,
        }]);
    }
    let things = crate::gear::pick(
        st,
        from,
        what,
        usize::try_from(count).map_err(|_| "args.amount")?,
    )
    .ok_or(RefusalCode::CostThings.code())?;
    let body = st
        .people
        .get(to)
        .and_then(|p| p.body.as_ref())
        .ok_or(RefusalCode::BodyImpossible.code())?;
    let more: f64 = things
        .iter()
        .filter_map(|i| st.items.get(*i))
        .map(|it| we_space::items::load_kg(it) + st.items.contents_kg(it.id))
        .sum();
    if !body
        .hold_limits(or.gravity_ms2(), &st.step_ctx(to, at), &or.body)
        .load_ok(crate::gear::gear_kg(st, to) + more)
    {
        return Err("item.too_heavy");
    }
    let (giver, holder) = (ActorId::Person(from), ActorId::Person(to));
    let mut fx = Vec::new();
    for it in things.iter().filter_map(|i| st.items.get(*i)) {
        fx.push(Effect::ItemMoved {
            item: it.id,
            to: ItemAt::Person {
                slot: crate::gear::carry_slot(it),
                holder,
            },
        });
        if sale || it.owner == Some(giver) {
            fx.push(Effect::ItemOwner {
                item: it.id,
                to: Some(holder),
            });
        }
    }
    Ok(fx)
}

/// \[NEW\] Does `other` agree to the trade `me` asks for? Err = he does not, as the action then fails. Whom a
/// controller drives nobody binds by this verb: he is asked by the free acts of exchange, whose offer he is shown and
/// answers himself. An NPC knows the price of the day: he takes a fair one, refuses a bad one and may be talked round in
/// between. The dice are keyed by the offer and the day, so asking again gets the same answer.
fn agrees(
    st: &WorldState,
    or: &WorldOracles,
    me: PersonId,
    other: PersonId,
    trade: &Trade<'_>,
    start: Instant,
) -> Result<(), Done> {
    use we_checks::dice::RollKey;
    use we_checks::ids::{GroundId, TopicId};
    use we_checks::social::{Ask, Attitude, Ground, GroundKind, PersuadeOutcome};
    use we_mind::person::exchange::{market_dice, price_at};
    use we_mind::person::ties::TieAxis;
    let no = |reason: &'static str| Err(Done::fail(reason));
    let Some((control, site)) = st.people.get(other).map(|p| (p.control, p.core.site)) else {
        return no("no_such");
    };
    if matches!(control, ControlKind::External(_)) {
        return no("trade.refused");
    }
    let Ok(good) = GoodId::new(trade.good) else {
        return no("args.what");
    };
    let Some(unit) =
        crate::prices::site_prices(st, or, site, start).and_then(
            |p| match crate::larder::food_piece(trade.good) {
                Some((spec, one)) => we_mind::person::money::food_price(&spec, one, p).ok(),
                None => we_mind::person::money::unit_price(&good, p).ok(),
            },
        )
    else {
        return no("trade.no_price");
    };
    let sheet = |who: PersonId| match opponent_sheet(st, or, who, start) {
        Ok(Some(s)) => Ok(s),
        Ok(None) => Err(Done::fail("trade.refused")),
        Err(e) => Err(Done::error("trade.refused", &e)),
    };
    let (mine, his) = (sheet(me)?, sheet(other)?);
    let i_sell = trade.seller == me;
    let (seller, buyer) = if i_sell { (&mine, &his) } else { (&his, &mine) };
    let day = st.clock_of(other).local(start).day;
    // The price of the day is that of the place they trade at; people who stand nowhere trade at the market.
    let place = crate::agents::where_at(st, other, start)
        .unwrap_or_else(|| crate::hazards::place_id(st.seed, site, "market"));
    let prices = std::collections::BTreeMap::from([(good.clone(), unit.0 as f64)]);
    let dice = market_dice(st.seed, place, &good, day.0);
    let quote = match price_at(
        &prices,
        &good,
        seller.skill(SkillId::PERSUASION),
        buyer.skill(SkillId::PERSUASION),
        dice,
        trade.count as f64,
    ) {
        Ok(q) => q,
        Err(e) => return Err(Done::error("trade.no_price", &e)),
    };
    let (price, fair, ask, floor) = (trade.price.0, quote.fair.0, quote.ask.0, quote.floor.0);
    let cost = if i_sell {
        // He buys.
        if price <= fair {
            return Ok(());
        }
        if price > ask {
            return no("trade.too_high");
        }
        100.0 * (price - fair) as f64 / (ask - fair) as f64
    } else {
        // He sells.
        if price >= ask {
            return Ok(());
        }
        if price < floor {
            return no("trade.too_low");
        }
        100.0 * (ask - price) as f64 / (ask - floor) as f64
    };
    let bases = crate::kin::pair_bases(st, other, me);
    let day_min = st.clock_of(other).day_minutes();
    let trust = st.ties.value(
        other,
        me,
        TieAxis::Trust,
        start.minute().0,
        &bases,
        day_min,
        &or.mind.ties,
    );
    let ground = Ground {
        kind: GroundKind::Benefit,
        id: GroundId::named("haggle.benefit.0"),
        weight: 0.3,
    };
    let asked = Ask {
        topic: TopicId::named(&format!("price.{}", trade.good)),
        cost,
    };
    let key = RollKey::new(("trade", other, me, day)).sub((trade.good, trade.count, trade.price.0));
    match or.judge.persuade(
        &mine,
        &his,
        &Attitude::new(i32::from(trust)),
        &asked,
        &[ground],
        &DiceSource::new(st.seed, DiceScope::Social),
        &key,
    ) {
        Ok((r, _))
            if matches!(
                r.outcome,
                PersuadeOutcome::Agreed | PersuadeOutcome::AlreadyAgreed
            ) =>
        {
            Ok(())
        }
        Ok(_) => no("trade.refused"),
        Err(e) => Err(Done::error("trade.refused", &e)),
    }
}

impl Done {
    pub(super) fn fail(reason: &'static str) -> Done {
        Done {
            ok: false,
            effects: Vec::new(),
            time: Span::ZERO,
            reason: CodeKey::new(reason).ok(),
            error: None,
            things: Vec::new(),
            money: Money::ZERO,
            keep: false,
            post: Vec::new(),
        }
    }

    /// A failure caused by an engine error: a stable code for the verdict, the text for the gap list.
    pub(super) fn error(reason: &'static str, e: &impl core::fmt::Display) -> Done {
        Done {
            error: Some(e.to_string()),
            ..Done::fail(reason)
        }
    }

    pub(super) fn ok(effects: Vec<Effect>, time: Span) -> Done {
        Done {
            ok: true,
            effects,
            time,
            reason: None,
            error: None,
            things: Vec::new(),
            money: Money::ZERO,
            keep: false,
            post: Vec::new(),
        }
    }

    /// A lost contest: `done = false` with `reason`, and its effects still happen.
    pub(super) fn lost(reason: &'static str, effects: Vec<Effect>) -> Done {
        Done {
            ok: false,
            effects,
            time: Span::ZERO,
            reason: CodeKey::new(reason).ok(),
            error: None,
            things: Vec::new(),
            money: Money::ZERO,
            keep: true,
            post: Vec::new(),
        }
    }
}

impl ContestRoll {
    /// No contest took place: the action fails as `done` says and there is nothing to record.
    pub(super) fn none(done: Done) -> ContestRoll {
        ContestRoll {
            done,
            degree: None,
            versus_degree: None,
            won: None,
        }
    }
}

/// The p6 check context of a verdict's CheckSpec, through the bridge type of we-checks (p6 2.8). The
/// contracts record carries the tool as simple data: a value that is no `Tool` is an error.
pub(super) fn check_ctx(spec: &CheckSpec) -> SimResult<CheckCtx> {
    let mut tool = if spec.tool.is_null() {
        None
    } else {
        Some(
            serde_json::from_value::<Tool>(spec.tool.get().clone())
                .map_err(|e| bad("check.tool", e.to_string()))?,
        )
    };
    if tool.is_none() && spec.skill == SkillId::SURGERY {
        tool = Some(Tool::new(
            we_checks::resolve::IMPROVISED_QUALITY,
            &[SkillId::SURGERY],
        ));
    }
    let bridge = we_checks::CheckSpec {
        skill: spec.skill,
        difficulty: spec.difficulty,
        modifier: spec.modifier,
        advantage: spec.advantage,
        disadvantage: spec.disadvantage,
        tool,
        versus_skill: spec.versus_skill,
    };
    Ok(bridge.ctx(None))
}

/// The ordinary refusal behind a refused batch: a side of its transfers has too little money or too few
/// things. None = the batch was refused for another reason, which is an engine error.
pub(super) fn shortage_of(e: &SimError) -> Option<RefusalCode> {
    match e {
        SimError::Mind(MindError::Overdraft { .. }) => Some(RefusalCode::CostMoney),
        SimError::Mind(MindError::StockNegative { .. }) => Some(RefusalCode::CostThings),
        _ => None,
    }
}

/// Reports an engine error of an action once per `about` (person, verb, reason). The error text goes
/// to the event only: in the saved key every different amount or id would be a new gap.
pub(super) fn engine_gap(
    st: &mut WorldState,
    code: &'static str,
    about: &str,
    text: &str,
) -> Option<SimEvent> {
    st.gaps
        .report(Gap::new(code).about(about))
        .then(|| SimEvent::Gap {
            code: format!("{code}:{about}:{text}"),
        })
}

/// Reports a person whose stored data make no character sheet (an error of `sheet_of`), once per
/// person whoever asked for the sheet.
pub fn sheet_gap(st: &mut WorldState, pid: PersonId, e: &SimError) -> Option<SimEvent> {
    engine_gap(st, "sim.action.sheet", &format!("{pid:?}"), &e.to_string())
}
