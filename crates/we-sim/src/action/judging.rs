//! Judges a request without changing the world: args, facts, sheets, hands, verdict; also act seconds, catalogue errors and NoExecutor.

use super::*;

pub(super) fn errors_in(entries: &[CatalogEntry]) -> Vec<String> {
    let mut out = Vec::new();
    let params = BodyParams::default();
    let view = TimingView::reference(&params);
    let mut seen = std::collections::BTreeSet::new();
    for c in entries {
        if !seen.insert(c.verb) {
            out.push(format!("duplicate verb {}", c.verb));
        }
        if c.contest.is_some() && (c.skill == SkillSpec::None || c.versus_skill.is_none()) {
            out.push(format!("contest without skill {}", c.verb));
        }
        if c.contest.is_some() != (c.handler == Handler::ContestAfter) {
            out.push(format!("contest and handler disagree {}", c.verb));
        }
        if !VerbKey::is_valid(c.verb) {
            out.push(format!("bad verb key {}", c.verb));
        }
        if c.duration_key
            .is_some_and(|d| key_seconds(d, Some(PersonSlot::Belt), &view, &params).is_none())
        {
            out.push(format!("unknown duration key {}", c.verb));
        }
    }
    out
}

/// Seconds of the short action behind a duration key for the body of `v` (w1 3.7.5
/// `timing.action_seconds(actor, duration_key, item)`, s06 3.23). A draw takes the time of `slot`, the slot the
/// thing is in. None = a key nobody knows, or a draw of a thing in no carry slot; infinite = the body cannot do it.
pub(super) fn key_seconds(
    key: &str,
    slot: Option<PersonSlot>,
    v: &TimingView,
    p: &BodyParams,
) -> Option<f64> {
    let kind = match key {
        "stand" => ActionKind::Rise,
        "strike" => ActionKind::Strike,
        "drag_1m" => ActionKind::Drag1m,
        "dive" => ActionKind::Dive,
        "bandage" => ActionKind::Bandage,
        "tourniquet" => ActionKind::Tourniquet,
        "open_door" => ActionKind::DoorOpen,
        "close_door" => ActionKind::DoorClose,
        "key_in_lock" => ActionKind::KeyInLock,
        "ring_door" => ActionKind::Ring,
        "take" => ActionKind::Take,
        "hand_over" => ActionKind::HandOver,
        "search:place" => return we_body::timing::item_seconds(key, v, p),
        "draw_weapon" => return we_body::timing::item_seconds(&format!("draw:{}", slot?), v, p),
        _ => return None,
    };
    Some(we_body::timing::action_seconds(&kind, v, p))
}

/// `key_seconds` for a person of the world as he is at `at`, with the gear he carries. Nobody knows how fast
/// a person without a body is: he takes the time of the reference body.
pub(super) fn person_seconds(
    st: &WorldState,
    or: &WorldOracles,
    pid: PersonId,
    req: &ActionRequest,
    key: &str,
    at: Instant,
) -> Option<f64> {
    let p = &or.body;
    let person = st.people.get(pid);
    let view = match person.and_then(|x| x.body.as_ref()) {
        Some(b) => {
            let ctx = st.step_ctx(pid, at);
            let reaction_ms = REF_REACTION_MS / b.caps(&ctx, p).reaction.max(0.01);
            // None of these actions is a walk, so the ground under him does not matter.
            b.timing_view(
                crate::gear::gear_kg(st, pid),
                &MoveEnv::default(),
                reaction_ms,
                &ctx,
                p,
            )
        }
        None => TimingView::reference(p),
    }
    .with_g(or.gravity_ms2());
    let slot = thing_of(req)
        .and_then(|i| st.items.get(i))
        .and_then(|it| match &it.at {
            ItemAt::Person { slot, holder } if *holder == ActorId::Person(pid) => Some(*slot),
            // Inside something he carries: out of the bag.
            ItemAt::In { .. } if st.items.holder_of(it.id) == Some(ActorId::Person(pid)) => {
                Some(PersonSlot::Bag)
            }
            _ => None,
        });
    key_seconds(key, slot, &view, p)
}

/// \[NEW\] How long `pid` takes to dress a wound, as he is at `at`. None = his body cannot do it.
pub(crate) fn bandage_time(
    st: &WorldState,
    or: &WorldOracles,
    pid: PersonId,
    at: Instant,
) -> Option<Span> {
    let req = ActionRequest::new(ActorId::Person(pid), verbs::vkey(BANDAGE));
    person_seconds(st, or, pid, &req, "bandage", at)
        .filter(|s| s.is_finite())
        .map(|s| Span::ms((s * 1000.0) as i64))
}

/// The thing an item verb is about: the target, else the arg `item`.
pub(crate) fn thing_of(req: &ActionRequest) -> Option<ItemId> {
    match &req.target {
        Some(TargetRef::Item(i)) => Some(*i),
        _ => arg(req, "item").and_then(|v| serde_json::from_value(v.clone()).ok()),
    }
}

/// The pure judge (w1 3.7.3): laws in fixed order, first refusal wins. Mutates nothing.
pub fn decide(entry: Option<&CatalogEntry>, f: &Facts) -> Result<Option<CheckSpec>, RefusalCode> {
    // integrity
    if !f.actor_known {
        return Err(RefusalCode::ActorUnknown);
    }
    if !f.actor_alive {
        return Err(RefusalCode::ActorDead);
    }
    if f.on_road {
        return Err(RefusalCode::Travelling);
    }
    let Some(entry) = entry else {
        return Err(RefusalCode::VerbUnknown);
    };
    if f.target_known == Some(false) {
        return Err(RefusalCode::TargetUnknown);
    }
    if !f.has_sheet {
        return Err(RefusalCode::ActorSheet);
    }
    if entry.skill == SkillSpec::FromArgs {
        if f.skill.is_none() {
            return Err(RefusalCode::ArgsSkill);
        }
        if f.difficulty.is_none() {
            return Err(RefusalCode::ArgsDifficulty);
        }
    }
    if entry.contest.is_some() {
        if !f.versus_named {
            return Err(RefusalCode::VersusNone);
        }
        if !f.versus_sheet {
            return Err(RefusalCode::VersusSheet);
        }
    }
    // body. Who is unconscious lies there: he can only wait, and a pure check changes nothing.
    let waits = matches!(entry.handler, Handler::None | Handler::Wait);
    if f.senseless && !waits {
        return Err(RefusalCode::BodySenseless);
    }
    if f.asleep && !(waits || entry.asleep) {
        return Err(RefusalCode::BodyAsleep);
    }
    if !f.hands_ok {
        return Err(RefusalCode::BodyNeeds);
    }
    if !f.using_ok {
        return Err(RefusalCode::BodyUsing);
    }
    if f.impossible {
        return Err(RefusalCode::BodyImpossible);
    }
    if f.held {
        return Err(RefusalCode::BodyHeld);
    }
    // place
    if let Some(c) = f.trip {
        return Err(c);
    }
    // custody [NEW]: not a will law, so a forced move does not skip it.
    if f.custody && !entry.restore {
        return Err(RefusalCode::LawCustody);
    }
    if f.service {
        return Err(RefusalCode::LawService);
    }
    // resources (household verbs; for a contest only its args, DECISIONS.md 32)
    if let Some(r) = f.resource {
        return Err(RefusalCode::of(r));
    }
    if f.hidden && !f.forced {
        return Err(RefusalCode::Hidden);
    }
    Ok(match (f.skill, f.difficulty) {
        (Some(skill), Some(difficulty)) => Some(CheckSpec {
            difficulty,
            versus_skill: entry.versus_skill,
            advantage: entry.looks,
            ..CheckSpec::new(skill)
        }),
        _ => None,
    })
}

impl ActExecutor for NoExecutor {
    fn plan(&self, _: &WorldState, _: &WorldOracles, _: &PortCall<'_>) -> Option<HookResult> {
        Some(HookResult::no_engine())
    }
    fn execute(
        &mut self,
        _st: &mut WorldState,
        _or: &WorldOracles,
        _call: &PortCall<'_>,
    ) -> HookResult {
        HookResult::no_engine()
    }
}

/// Character sheet of a person (w1 3.7.6): the body as it stands (`Body::actor_sheet`: wounds, blood, cold, drink,
/// exhaustion) with the 17 skill levels. The caller brings the body to `at`; `run` does. None for nobody and
/// without a body; an error = the stored data of the person make no sheet (report it: `sheet_gap`).
pub fn sheet_of(
    st: &WorldState,
    or: &WorldOracles,
    pid: PersonId,
    at: Instant,
) -> SimResult<Option<Actor>> {
    let Some(p) = st.people.get(pid) else {
        return Ok(None);
    };
    let Some(body) = p.body.as_ref() else {
        return Ok(None);
    };
    let sheet = (p.mind.sheet(at.minute().0)).map_err(|e| SimError::Lower(e.to_string()))?;
    let ctx = st.step_ctx(pid, at);
    let mut a = body.actor_sheet(&ctx, &or.body);
    for (skill, level) in sheet.pairs() {
        a = a.with_skill(skill, level).map_err(check_failed)?;
    }
    Ok(Some(a))
}

/// Sheet of a contest's opponent. A dead person keeps its body (`life::apply_deaths`): the dead are no opponent.
pub(super) fn opponent_sheet(
    st: &WorldState,
    or: &WorldOracles,
    pid: PersonId,
    at: Instant,
) -> SimResult<Option<Actor>> {
    if !st.people.get(pid).is_some_and(|p| p.core.alive) {
        return Ok(None);
    }
    sheet_of(st, or, pid, at)
}

pub(super) fn arg<'a>(req: &'a ActionRequest, key: &str) -> Option<&'a serde_json::Value> {
    req.args.get().get(key)
}

/// An arg that may be left out: a missing key or null is `Ok(None)`, and only then may the caller use
/// a default. A value `read` does not take, or args that are no object, are refused with `reason`.
pub(super) fn optional_arg<'a, T>(
    req: &'a ActionRequest,
    key: &str,
    reason: &'static str,
    read: impl FnOnce(&'a serde_json::Value) -> Option<T>,
) -> Result<Option<T>, &'static str> {
    use serde_json::Value;
    match req.args.get() {
        Value::Null => Ok(None),
        Value::Object(m) => match m.get(key) {
            None | Some(Value::Null) => Ok(None),
            Some(v) => read(v).map(Some).ok_or(reason),
        },
        _ => Err(reason),
    }
}

pub(super) fn person_of(a: Option<ActorId>) -> Option<PersonId> {
    a.and_then(|x| x.person())
}

/// Hands of a species \[NEW\]. The profile has no hand count (requests/we-links.md item 8): a body
/// that grips (`GRIP_MIN`) has two like the human, one that does not has none, as the only such body
/// plan of s03 3.30 (Cetacean: grip 0.12, 0 hands). The one rule for the world verbs, the free acts
/// and the scenes.
pub fn hands_of(p: &SpeciesProfile) -> u8 {
    if p.manipulator >= we_contracts::acts::SpeciesCaps::GRIP_MIN {
        we_acts::human_caps().hands
    } else {
        0
    }
}

/// The profile of a person's native species, from the biosphere of the world's planet. Ok(None) =
/// the human card applies: the template human, a person without a species, an unknown person or a
/// bare world (no planet model). Err = the biosphere does not list the species: the caller
/// reports the gap and the person has human hands.
pub fn native_profile<'a>(
    st: &WorldState,
    or: &'a WorldOracles,
    pid: PersonId,
) -> Result<Option<&'a SpeciesProfile>, Gap> {
    crate::life::species_profile(or, st.people.get(pid).and_then(|p| p.core.species))
}

/// \[NEW\] Whether the kind of a person eats its food as it grows: without hands nobody ever put a pot on a fire.
pub fn never_cooked(st: &WorldState, or: &WorldOracles, pid: PersonId) -> bool {
    matches!(native_profile(st, or, pid), Ok(Some(p)) if hands_of(p) == 0)
}

/// \[NEW\] Whether a person eats his food as it is: his kind never cooked, or there is nothing to cook with. The table of a
/// household does the same (`larder::serve`): nobody starves beside a full larder for want of a fire.
pub fn eats_raw(st: &WorldState, or: &WorldOracles, pid: PersonId) -> bool {
    never_cooked(st, or, pid) || !crate::larder::can_cook(st, or, pid)
}

/// Request args as a record: null = nothing named; None = not an object, an unknown key or a value
/// of the wrong kind.
pub(super) fn named_args<T: Default + serde::de::DeserializeOwned>(
    args: &SimpleValue,
) -> Option<T> {
    match args.get() {
        serde_json::Value::Null => Some(T::default()),
        v @ serde_json::Value::Object(_) => serde_json::from_value(v.clone()).ok(),
        _ => None,
    }
}

/// Reads the args of a contest; a null field counts as not named, None = the args are malformed or
/// name something the contest does not have. The judge refuses those with `args.value` instead of
/// rolling with a default in their place (DECISIONS.md 32). `forced` is no contest arg: a forced
/// request says so in `ActionRequest::forced`. A lie without a `claim` says nothing: malformed too.
pub(super) fn contest_args(req: &ActionRequest, c: Contest) -> Option<ContestArgs> {
    match c {
        Contest::StealthVsAttention => {
            let a: StealthArgs = named_args(&req.args)?;
            if a.signal.as_ref().is_some_and(|s| s.validate().is_err()) {
                return None;
            }
            Some(ContestArgs::Stealth {
                signal: a.signal,
                active: a.active.unwrap_or(false),
            })
        }
        Contest::LieVsInsight => {
            let a: LieArgs = named_args(&req.args)?;
            Some(ContestArgs::Lie {
                plausibility: a.plausibility.unwrap_or(0.0),
                evidence: a.evidence.unwrap_or(0.0),
                claim: a.claim?,
            })
        }
        // A force contest has no args.
        Contest::ForceVsForce => {
            let a: serde_json::Map<String, serde_json::Value> = named_args(&req.args)?;
            a.is_empty().then_some(ContestArgs::Force)
        }
    }
}

pub(super) fn open_ctx(st: &WorldState, or: &WorldOracles, pid: PersonId, at: Instant) -> OpenCtx {
    let lt = st.clock_of(pid).local(at);
    let prices = st
        .people
        .get(pid)
        .and_then(|p| crate::prices::site_prices(st, or, p.core.site, at))
        .unwrap_or(SitePrices::normal(Money::ZERO));
    OpenCtx {
        who: pid,
        site: st
            .people
            .get(pid)
            .filter(|p| !p.on_road())
            .map(|p| p.core.site),
        minute: lt.minute,
        day_minutes: lt.day_minutes,
        day: lt.day,
        light: crate::lacks::light_at(st, pid),
        raw: eats_raw(st, or, pid),
        prices,
        meal_kcal: (st.people.get(pid))
            .map_or_else(we_body::needs::plate_kcal, crate::larder::meal_of),
    }
}

pub(super) fn target_site(req: &ActionRequest) -> Option<SiteId> {
    let cell = arg(req, "cell")?.as_u64()?;
    let nth = arg(req, "nth")?.as_u64()?;
    // An id out of range names no site: wrapped, it would name another one.
    Some(SiteId {
        cell: we_core::id::CellId(u32::try_from(cell).ok()?),
        nth: u16::try_from(nth).ok()?,
    })
}

/// The instant a request begins at when its caller names none: when its actor is free, not before the moment.
pub(super) fn start_of(st: &WorldState, req: &ActionRequest) -> Instant {
    let person = req.actor.person().and_then(|p| st.people.get(p));
    let free = person.map(|p| Instant::at_minute(p.plan.busy_until));
    free.map_or(st.moment(), |t| t.max(st.moment()))
}

pub(super) fn facts_of(
    st: &WorldState,
    or: &WorldOracles,
    req: &ActionRequest,
    entry: Option<&CatalogEntry>,
    at: Option<Instant>,
) -> Judged {
    let mut f = Facts {
        hands_ok: true,
        using_ok: true,
        forced: req.forced,
        ..Facts::default()
    };
    let pid = req.actor.person();
    let person = pid.and_then(|p| st.people.get(p));
    f.actor_known = person.is_some();
    f.actor_alive = person.is_some_and(|p| p.core.alive);
    let start = at.unwrap_or_else(|| start_of(st, req));
    let (Some(pid), Some(person), Some(entry)) = (pid, person, entry) else {
        return Judged {
            facts: f,
            plan: None,
            sheet: None,
            contest: None,
            sheet_errors: Vec::new(),
            start,
            gap: None,
            way: None,
        };
    };
    if !f.actor_alive {
        return Judged {
            facts: f,
            plan: None,
            sheet: None,
            contest: None,
            sheet_errors: Vec::new(),
            start,
            gap: None,
            way: None,
        };
    }
    let mut sheet_errors = Vec::new();
    let mut readable = |who: PersonId, sheet: SimResult<Option<Actor>>| {
        sheet.unwrap_or_else(|e| {
            sheet_errors.push((who, e));
            None
        })
    };
    let own = sheet_of(st, or, pid, start).and_then(|s| match s {
        Some(s) if entry.verb == verbs::verb::COOK => {
            crate::cook::at_the_fire(st, pid, s, start).map(Some)
        }
        s => Ok(s),
    });
    let sheet = readable(pid, own);
    f.has_sheet = sheet.is_some();
    f.custody = crate::law::in_custody(st, pid);
    f.senseless = person.body.as_ref().is_some_and(|b| !b.vit.conscious());
    f.asleep = crate::daily::sleeps_on(person, start);
    f.on_road = person.on_road();
    f.target_known = entry.target_kind.map(|k| match (&req.target, k) {
        (Some(TargetRef::Actor(ActorId::Person(t))), ActTargetKind::Person) => {
            *t != pid && st.people.contains(*t)
        }
        (Some(TargetRef::Actor(ActorId::Creature(c))), ActTargetKind::Person) => {
            st.creatures.get(*c).is_some_and(|c| c.alive)
        }
        (Some(TargetRef::Place(_)), ActTargetKind::Place)
        | (Some(TargetRef::Door(_)), ActTargetKind::Door) => true,
        (_, ActTargetKind::Item) => thing_of(req).is_some_and(|i| st.items.get(i).is_some()),
        _ => false,
    });
    match entry.skill {
        SkillSpec::None => {}
        SkillSpec::Fixed(s) => {
            f.skill = Some(s);
            f.difficulty = Some(entry.difficulty);
        }
        SkillSpec::FromArgs => {
            f.skill = arg(req, "skill")
                .and_then(|v| v.as_str())
                .and_then(SkillId::builtin_by_name);
            f.difficulty = match arg(req, "difficulty") {
                None => Some(entry.difficulty),
                Some(v) => serde_json::from_value::<Difficulty>(v.clone()).ok(),
            };
        }
    }
    let mut contest = None;
    if let Some(c) = entry.contest {
        f.versus_named = req.versus.is_some() && req.versus != Some(req.actor);
        f.versus_sheet = person_of(req.versus)
            .is_some_and(|v| readable(v, opponent_sheet(st, or, v, start)).is_some());
        contest = contest_args(req, c);
        let mut no_lie = false;
        if let (
            Some(ContestArgs::Lie {
                evidence, claim, ..
            }),
            Some(to),
        ) = (contest.as_mut(), req.versus)
        {
            // Who caught him lying before looks closer: the penalty of a repeated plea, per caught lie.
            *evidence +=
                we_checks::social::REPEAT_PENALTY * st.marks.caught_lies(req.actor, to) as f64;
            // Only what contradicts his own memory is a lie.
            no_lie =
                !we_perception::knowledge::Value::from_json(claim.value.get()).is_ok_and(|v| {
                    v.validate().is_ok()
                        && we_perception::knowledge::telling::contradiction(
                            &st.knowledge,
                            req.actor,
                            &claim.fact,
                            &v,
                            start,
                        )
                });
        }
        if no_lie {
            contest = None;
        }
        if contest.is_none() {
            f.resource = Some(ResourceLaw::ArgsValue);
        }
    }
    if let (Some(skill), Some(difficulty), Some(sh)) = (f.skill, f.difficulty, sheet.as_ref()) {
        let tool = if skill == SkillId::SURGERY {
            Some(we_checks::Tool::new(
                we_checks::resolve::IMPROVISED_QUALITY,
                &[SkillId::SURGERY],
            ))
        } else {
            None
        };
        let ctx = CheckCtx {
            difficulty,
            tool,
            ..CheckCtx::default()
        };
        f.impossible = or
            .judge
            .compute_target(sh, skill, &ctx)
            .map(|p| !p.possible)
            .unwrap_or(true);
    }
    // `needs_ok` (w1 3.7.2): the hands of the species that work, less those the gear keeps busy, and its grip.
    let mut gap = None;
    let mut way = None;
    if entry.hands > 0 || entry.fine {
        // No grip = the template human, who has the fine one.
        let (hands, grip) = match native_profile(st, or, pid) {
            Ok(Some(p)) => (hands_of(p), Some(p.manipulator)),
            Ok(None) => (we_acts::human_caps().hands, None),
            Err(g) => {
                gap = Some(g);
                (we_acts::human_caps().hands, None)
            }
        };
        let arms = person.body.as_ref().map_or([true; 2], |b| b.hands_work());
        let works = [arms[0] && hands >= 1, arms[1] && hands >= 2];
        // The thing the verb is about keeps no hand from it: he hands over or puts on what he holds.
        let without = thing_of(req).filter(|i| {
            st.items
                .get(*i)
                .is_some_and(|it| it.at.in_hand_of(req.actor))
        });
        f.hands_ok = crate::gear::hands_free(st, pid, works, without) >= entry.hands
            && (!entry.fine || grip.is_none_or(|g| g >= we_contracts::world::FINE_GRIP));
    }
    if entry.handler == Handler::Travel {
        f.service = person.ext.squad.is_some() || st.society.drafted.contains_key(&pid);
        // A small child does not set out for another settlement by himself.
        let kind = crate::life::kind_or_human(or, person.core.species);
        f.impossible |= person.core.age_years(start) < kind.years(crate::agents::HELP_AGE_Y);
        match target_site(req)
            .ok_or((RefusalCode::PlaceUnknown, None))
            .and_then(|to| way_to(st, or, pid, to, start))
        {
            Ok(w) => way = Some(w),
            Err((RefusalCode::BodyImpossible, _)) => f.impossible = true,
            Err((code, g)) => {
                f.trip = Some(code);
                gap = gap.or(g);
            }
        }
    }
    if entry.handler == Handler::Flee {
        match flee_target(st, or, pid, start) {
            None => f.trip = Some(RefusalCode::PlaceUnknown),
            Some(home) => f.impossible |= cannot_walk(st, or, pid, home, start),
        }
    }
    if let (Handler::GoPlace, Some(TargetRef::Place(place))) = (entry.handler, &req.target) {
        f.impossible |= cannot_walk(st, or, pid, *place, start);
    }
    // Whom one talks to is there and awake when the talk begins, not only when it was chosen.
    if entry.verb == verbs::verb::TALK {
        if let Some(t) =
            person_of(req.target.as_ref().and_then(|t| t.actor())).filter(|t| *t != pid)
        {
            f.trip = crate::contacts::can_talk(st, or, pid, t, start).err();
        }
    }
    // A shift is worked at the workplace: whoever cannot walk there does not work, nor does he whose body is
    // not fit for it, and nobody works in a ruin, also who stands in it already.
    if entry.verb == verbs::verb::WORK {
        f.impossible |= commute_target(st, pid, entry.verb, start)
            .is_some_and(|to| cannot_walk(st, or, pid, to, start));
        f.impossible |= person
            .econ
            .job
            .as_ref()
            .and_then(|j| j.place)
            .is_some_and(|w| crate::hazards::place_ruined(st, person.core.site, w));
        f.impossible |= crate::work::unfit(st, or, pid);
    }
    // Who cannot walk to his healer dresses the wound himself (the next step of the same turn). A healer without cloth,
    // or none at all, is no reason to set out.
    if entry.handler == Handler::SeekCare {
        let h = person_of(req.target.as_ref().and_then(|t| t.actor()));
        f.trip = h
            .ok_or(crate::care::NoCare::NoHealer)
            .and_then(|h| crate::care::healer_in_mind(st, or, pid, h, pid, start))
            .err()
            .map(RefusalCode::Care);
        f.impossible |= destination(st, or, pid, req, start)
            .is_some_and(|to| cannot_walk(st, or, pid, to, start));
    }
    let leads_away = match entry.handler {
        Handler::GoPlace => {
            !matches!(&req.target, Some(TargetRef::Place(p)) if crate::agents::where_at(st, pid, start) == Some(*p))
        }
        Handler::Travel | Handler::Flee => true,
        Handler::SeekCare => destination(st, or, pid, req, start).is_some(),
        _ => {
            entry.verb == verbs::verb::WORK && commute_target(st, pid, entry.verb, start).is_some()
        }
    };
    f.held = leads_away && crate::marks::held_fast(st, pid, start).is_some();
    let mut plan = None;
    if entry.handler == Handler::Household {
        let ctx = open_ctx(st, or, pid, start);
        let exhausted = person
            .body
            .as_ref()
            .map(|b| b.exhausted_level(&st.step_ctx(pid, start), &or.body))
            .unwrap_or(0);
        match VerbArgs::from_simple(&req.args) {
            Err(_) => f.resource = Some(ResourceLaw::ArgsValue),
            // The household purse: a member plans with its own cash and goods plus the head's.
            Ok(args) => match verbs::precheck(
                &verbs::vkey(entry.verb),
                &args,
                crate::household::pooled_econ(st, pid).as_ref(),
                exhausted,
                &ctx,
            ) {
                Ok(p) => match food_there(st, or, pid, req, p, start) {
                    Some(p) => plan = Some(p),
                    None => f.resource = Some(ResourceLaw::CostThings),
                },
                Err(law) => f.resource = Some(law),
            },
        }
    }
    Judged {
        facts: f,
        plan,
        sheet,
        contest,
        sheet_errors,
        start,
        gap,
        way,
    }
}

/// \[NEW\] The plan of a verb that moves goods, when they are there: a ware in the shop, food on the stall, on that of the
/// cookshop or in the larder, and wood to cook with. Cooking takes as long as the fire needs to get it hot through.
fn food_there(
    st: &WorldState,
    or: &WorldOracles,
    pid: PersonId,
    req: &ActionRequest,
    mut plan: VerbPlan,
    at: Instant,
) -> Option<VerbPlan> {
    // A ware the shop has not, nobody buys.
    let site = st.people.get(pid)?.core.site;
    let lacks = |(good, n): &(GoodId, u32)| {
        trades::ware(good.as_str()).is_some() && crate::wares::on_sale(st, site, good.as_str()) < *n
    };
    if plan.verb.as_str() == verbs::verb::BUY && plan.gives.iter().any(lacks) {
        return None;
    }
    let Some(food) = &plan.food else {
        return Some(plan);
    };
    if food.from == food.to {
        if !crate::larder::has_fuel(st, food.from, food.kcal) {
            return None;
        }
        // Where nobody knows how it cooks here the act itself says so.
        let to = walks_to(st, or, pid, req, at);
        let there = to.or_else(|| crate::agents::where_at(st, pid, at));
        if let Some((_, s)) = crate::larder::cook_time(st, or, pid, &food.spec, there, at) {
            plan.minutes = plan.minutes.saturating_add((s / 60.0).ceil() as u32);
        }
        return Some(plan);
    }
    let moved = Effect::Food {
        from: food.from,
        to: food.to,
        spec: food.spec.clone(),
        grams: food.grams,
    };
    crate::larder::check_food(st, &[moved])
        .is_ok()
        .then_some(plan)
}

pub(super) fn verdict_of(j: &Judged, entry: Option<&CatalogEntry>) -> Verdict {
    match decide(entry, &j.facts) {
        Err(code) => code.verdict(),
        Ok(check) => {
            let cost = j.plan.as_ref().map(|p| Cost {
                minutes: p.minutes,
                money: p.money,
                things: p.uses.iter().map(|(g, _)| g.clone()).collect(),
                ..Cost::default()
            });
            Verdict::accept(cost, check)
        }
    }
}

/// Pure probe (w1 3.7): never changes the world.
pub fn judge(st: &WorldState, or: &WorldOracles, req: &ActionRequest) -> Verdict {
    if !req.key.is_empty() && st.act.keys.contains_key(&req.key) {
        return RefusalCode::KeyRepeat.verdict();
    }
    let entry = entry(req.verb.as_str());
    verdict_of(&facts_of(st, or, req, entry, None), entry)
}

/// \[NEW\] What is left of the verdict of `judge` once the handler of the verb is asked too (`answer`), without a roll and
/// without doing it: what is still accepted is not refused when it is done in the same instant. That somebody else would
/// say no nobody is told before he asks.
pub fn with_port(
    st: &WorldState,
    or: &WorldOracles,
    req: &ActionRequest,
    verdict: Verdict,
) -> Verdict {
    let Some(entry) = entry(req.verb.as_str()).filter(|_| verdict.ok) else {
        return verdict;
    };
    let j = facts_of(st, or, req, Some(entry), None);
    hand_refuses(st, or, &crate::ports::LocalExecutor, req, entry, &j).unwrap_or(verdict)
}

/// \[NEW\] Whether who sets out for `req` at `at` could do it as the world stands then: the judge and the hand.
pub(crate) fn may_begin(
    st: &WorldState,
    or: &WorldOracles,
    exec: &dyn ActExecutor,
    req: &ActionRequest,
    at: Instant,
) -> Verdict {
    let row = entry(req.verb.as_str());
    let j = facts_of(st, or, req, row, Some(at));
    let verdict = verdict_of(&j, row);
    row.filter(|_| verdict.ok)
        .and_then(|row| hand_refuses(st, or, exec, req, row, &j))
        .unwrap_or(verdict)
}

/// The refusal of the hand of who the judge lets do it.
fn hand_refuses(
    st: &WorldState,
    or: &WorldOracles,
    exec: &dyn ActExecutor,
    req: &ActionRequest,
    entry: &'static CatalogEntry,
    j: &Judged,
) -> Option<Verdict> {
    let asked = Asked::of(st, or, req.actor.person()?, req, entry, j);
    answer(st, or, exec, &asked, None).refusal(&req.verb)
}

/// The verdict of a verb its handler could not do.
pub(super) fn handler_refusal(verb: &VerbKey, reason: Option<CodeKey>) -> Verdict {
    Verdict {
        ok: false,
        code: CodeKey::new(format!("handler.{}", verb.as_str())).ok(),
        law: None,
        reason: reason.or_else(|| CodeKey::new("failed").ok()),
        cost: None,
        check: None,
    }
}

/// The judged catalogue for one actor (w1 4.1 `menu`): every verb with its verdict.
pub fn menu(st: &WorldState, or: &WorldOracles, actor: PersonId) -> Vec<(&'static str, Verdict)> {
    CATALOG
        .iter()
        .filter_map(|c| {
            VerbKey::new(c.verb).ok().map(|v| {
                (
                    c.verb,
                    judge(st, or, &ActionRequest::new(ActorId::Person(actor), v)),
                )
            })
        })
        .collect()
}

pub(super) fn check_failed(e: CheckError) -> SimError {
    SimError::Lower(e.to_string())
}
