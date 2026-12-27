use super::*;

pub(in super::super) fn errors_in(entries: &[CatalogEntry]) -> Vec<String> {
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
pub(in super::super) fn key_seconds(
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
        "draw_weapon" => return we_body::timing::item_seconds(&format!("draw:{}", slot?), v, p),
        _ => return None,
    };
    Some(we_body::timing::action_seconds(&kind, v, p))
}

/// `key_seconds` for a person of the world as he is at `at`, with the gear he carries. Nobody knows how fast
/// a person without a body is: he takes the time of the reference body.
pub(in super::super) fn person_seconds(
    st: &WorldState,
    or: &WorldOracles,
    pid: PersonId,
    req: &ActionRequest,
    key: &str,
    at: Instant,
) -> Option<f64> {
    let p = &or.body;
    let person = st.people.get(pid);
    let mut view = match person.and_then(|x| x.body.as_ref()) {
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
    };
    // An act that laid him down is not told to the body (`PersonExt.posture`).
    view.mover.lying |= person
        .and_then(|x| x.ext.posture)
        .is_some_and(|to| to.is_lying());
    let slot = thing_of(req)
        .and_then(|i| st.items.get(i))
        .and_then(|it| match &it.at {
            ItemAt::Person { slot, holder } if *holder == ActorId::Person(pid) => Some(*slot),
            _ => None,
        });
    key_seconds(key, slot, &view, p)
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
    // body
    if !f.hands_ok {
        return Err(RefusalCode::BodyNeeds);
    }
    if !f.using_ok {
        return Err(RefusalCode::BodyUsing);
    }
    if f.impossible {
        return Err(RefusalCode::BodyImpossible);
    }
    // place
    if let Some(c) = f.trip {
        return Err(c);
    }
    // custody [NEW]: not a will law, so a forced move does not skip it.
    if f.custody && !entry.restore {
        return Err(RefusalCode::LawCustody);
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
            ..CheckSpec::new(skill)
        }),
        _ => None,
    })
}

impl ActExecutor for NoExecutor {
    fn execute(
        &mut self,
        _st: &mut WorldState,
        _or: &WorldOracles,
        _call: &PortCall<'_>,
    ) -> HookResult {
        HookResult::no_engine()
    }
}

/// Character sheet of a person (w1 3.7.6): age, the 17 skill levels, exhaustion. None for nobody and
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
    let years = p.econ.job.as_ref().and_then(|j| j.years);
    let sheet = we_mind::mind::skills::skill_sheet(
        st.seed,
        pid,
        p.core.occupation.as_deref(),
        years,
        &p.mind.learned,
    )
    .map_err(|e| SimError::Lower(e.to_string()))?;
    let ctx = st.step_ctx(pid, at);
    let lvl = body.exhausted_level(&ctx, &or.body);
    let conds: Vec<(Condition, i32)> = if lvl > 0 {
        vec![(Condition::Exhausted, i32::from(lvl))]
    } else {
        Vec::new()
    };
    we_checks::actor::sheet(
        ActorId::Person(pid),
        p.core.age_years(at).min(120.0),
        &sheet.pairs(),
        &conds,
    )
    .map(Some)
    .map_err(check_failed)
}

/// Sheet of a contest's opponent. A dead person keeps its body (`life::apply_deaths`), and a sheet is
/// made from the age alone, so it would resist like a healthy one: the dead are no opponent.
pub(in super::super) fn opponent_sheet(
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

pub(in super::super) fn arg<'a>(
    req: &'a ActionRequest,
    key: &str,
) -> Option<&'a serde_json::Value> {
    req.args.get().get(key)
}

/// An arg that may be left out: a missing key or null is `Ok(None)`, and only then may the caller use
/// a default. A value `read` does not take, or args that are no object, are refused with `reason`.
pub(in super::super) fn optional_arg<'a, T>(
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

pub(in super::super) fn person_of(a: Option<ActorId>) -> Option<PersonId> {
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
    let Some(id) = st
        .people
        .get(pid)
        .and_then(|p| p.core.species)
        .filter(|id| *id != HUMAN_SPECIES)
    else {
        return Ok(None);
    };
    let Some(model) = or.model.as_ref() else {
        return Ok(None);
    };
    match model.biosphere.as_ref().and_then(|b| b.species(id)) {
        Some(p) => Ok(Some(p)),
        None => Err(Gap::new("world.dispatch.species").about(format!(
            "{id:?}: not in the biosphere, acts with human hands"
        ))),
    }
}

/// Request args as a record: null = nothing named; None = not an object, an unknown key or a value
/// of the wrong kind.
pub(in super::super) fn named_args<T: Default + serde::de::DeserializeOwned>(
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
/// request says so in `ActionRequest::forced`.
pub(in super::super) fn contest_args(req: &ActionRequest, c: Contest) -> Option<ContestArgs> {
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
            })
        }
        // A force contest has no args.
        Contest::ForceVsForce => {
            let a: serde_json::Map<String, serde_json::Value> = named_args(&req.args)?;
            a.is_empty().then_some(ContestArgs::Force)
        }
    }
}

pub(in super::super) fn open_ctx<'a>(
    st: &WorldState,
    pid: PersonId,
    at: Instant,
    cal: &'a we_mind::person::work::WeekCalendar,
) -> OpenCtx<'a> {
    let lt = st.clock_of(pid).local(at);
    let ref_income = st
        .people
        .get(pid)
        .and_then(|p| st.sites.get(p.core.site))
        .map(|s| s.ref_income)
        .unwrap_or(Money::ZERO);
    OpenCtx {
        minute: lt.minute,
        day_minutes: lt.day_minutes,
        day: lt.day,
        cal,
        ref_income,
    }
}

/// Distance between two sites in km on the planet (Earth radius only when no model is attached).
pub(in super::super) fn site_km(
    st: &WorldState,
    or: &WorldOracles,
    a: SiteId,
    b: SiteId,
) -> Option<f64> {
    let (x, y) = (st.sites.get(a)?, st.sites.get(b)?);
    let r = or
        .model
        .as_ref()
        .map(|m| m.planet.card().body.radius_km * 1000.0)
        .unwrap_or(we_core::units::R_EARTH_M);
    let (p, q) = (
        we_core::geo::GeoPoint::new(x.lat, x.lon).ok()?,
        we_core::geo::GeoPoint::new(y.lat, y.lon).ok()?,
    );
    Some(p.distance_m(q, r) / 1000.0)
}

pub(in super::super) fn target_site(req: &ActionRequest) -> Option<SiteId> {
    let cell = arg(req, "cell")?.as_u64()?;
    let nth = arg(req, "nth")?.as_u64()?;
    // An id out of range names no site: wrapped, it would name another one.
    Some(SiteId {
        cell: we_core::id::CellId(u32::try_from(cell).ok()?),
        nth: u16::try_from(nth).ok()?,
    })
}

pub(in super::super) fn facts_of(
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
    let start = match (at, person) {
        (Some(t), _) => t,
        (None, Some(p)) => st.now.max(Instant::at_minute(p.plan.busy_until)),
        (None, None) => st.now,
    };
    let (Some(pid), Some(person), Some(entry)) = (pid, person, entry) else {
        return Judged {
            facts: f,
            plan: None,
            sheet: None,
            contest: None,
            sheet_errors: Vec::new(),
            start,
            gap: None,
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
        };
    }
    let mut sheet_errors = Vec::new();
    let mut readable = |who: PersonId, sheet: SimResult<Option<Actor>>| {
        sheet.unwrap_or_else(|e| {
            sheet_errors.push((who, e));
            None
        })
    };
    let sheet = readable(pid, sheet_of(st, or, pid, start));
    f.has_sheet = sheet.is_some();
    f.custody = crate::law::in_custody(st, pid);
    f.target_known = entry.target_kind.map(|k| match (&req.target, k) {
        (Some(TargetRef::Actor(ActorId::Person(t))), ActTargetKind::Person) => {
            *t != pid && st.people.contains(*t)
        }
        (Some(TargetRef::Actor(ActorId::Creature(c))), ActTargetKind::Person) => {
            st.creatures.get(*c).is_some_and(|c| c.alive)
        }
        (Some(TargetRef::Place(_)), ActTargetKind::Place)
        | (Some(TargetRef::Door(_)), ActTargetKind::Door)
        | (Some(TargetRef::Item(_)), ActTargetKind::Item) => true,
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
        if contest.is_none() {
            f.resource = Some(ResourceLaw::ArgsValue);
        }
    }
    if let (Some(skill), Some(difficulty), Some(sh)) = (f.skill, f.difficulty, sheet.as_ref()) {
        let ctx = CheckCtx {
            difficulty,
            ..CheckCtx::default()
        };
        f.impossible = or
            .judge
            .compute_target(sh, skill, &ctx)
            .map(|p| !p.possible)
            .unwrap_or(true);
    }
    // `needs_ok` (w1 3.7.2): the hands of the species, less those the gear keeps busy.
    let mut gap = None;
    if entry.hands > 0 {
        let hands = match native_profile(st, or, pid) {
            Ok(Some(p)) => hands_of(p),
            Ok(None) => we_acts::human_caps().hands,
            Err(g) => {
                gap = Some(g);
                we_acts::human_caps().hands
            }
        };
        f.hands_ok = crate::gear::hands_free(st, pid, hands) >= entry.hands;
    }
    if entry.handler == Handler::Travel {
        f.trip = match target_site(req) {
            Some(t) if st.sites.contains(t) => match site_km(st, or, person.core.site, t) {
                Some(km) if km.is_finite() => None,
                _ => Some(RefusalCode::PlaceNoRoad),
            },
            _ => Some(RefusalCode::PlaceUnknown),
        };
        f.impossible |= level_ms(st, or, pid, start).is_some_and(|ms| ms <= 0.0);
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
    // A shift is worked at the workplace: whoever cannot walk there does not work.
    if entry.verb == verbs::verb::WORK {
        f.impossible |= commute_target(st, pid, entry.verb, start)
            .is_some_and(|to| cannot_walk(st, or, pid, to, start));
    }
    let mut plan = None;
    if entry.handler == Handler::Household {
        let cal = crate::time::week_calendar(st.seed);
        let ctx = open_ctx(st, pid, start, &cal);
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
                Ok(p) => plan = Some(p),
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
    }
}

pub(in super::super) fn verdict_of(j: &Judged, entry: Option<&CatalogEntry>) -> Verdict {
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

impl Done {
    pub(in super::super) fn fail(reason: &'static str) -> Done {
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
    pub(in super::super) fn error(reason: &'static str, e: &impl core::fmt::Display) -> Done {
        Done {
            error: Some(e.to_string()),
            ..Done::fail(reason)
        }
    }

    pub(in super::super) fn ok(effects: Vec<Effect>, time: Span) -> Done {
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
    pub(in super::super) fn lost(reason: &'static str, effects: Vec<Effect>) -> Done {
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
    pub(in super::super) fn none(done: Done) -> ContestRoll {
        ContestRoll {
            done,
            degree: None,
            versus_degree: None,
            won: None,
        }
    }
}

pub(in super::super) fn check_failed(e: CheckError) -> SimError {
    SimError::Lower(e.to_string())
}

/// The p6 check context of a verdict's CheckSpec, through the bridge type of we-checks (p6 2.8). The
/// contracts record carries the tool as simple data: a value that is no `Tool` is an error.
pub(in super::super) fn check_ctx(spec: &CheckSpec) -> SimResult<CheckCtx> {
    let tool = if spec.tool.is_null() {
        None
    } else {
        Some(
            serde_json::from_value::<Tool>(spec.tool.get().clone())
                .map_err(|e| bad("check.tool", e.to_string()))?,
        )
    };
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
pub(in super::super) fn shortage_of(e: &SimError) -> Option<RefusalCode> {
    match e {
        SimError::Mind(MindError::Overdraft { .. }) => Some(RefusalCode::CostMoney),
        SimError::Mind(MindError::StockNegative { .. }) => Some(RefusalCode::CostThings),
        _ => None,
    }
}

/// Reports an engine error of an action once per `about` (person, verb, reason). The error text goes
/// to the event only: in the saved key every different amount or id would be a new gap.
pub(in super::super) fn engine_gap(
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

/// The road of "go to place" (w1 3.21.5) from `from` to `place` when the person sets out at `at`: the
/// `road_min` the request names, else the road the world knows at his own pace (`walk`). A road known to
/// lead nowhere (infinite, `RoadOracle::road_minutes`) is a failure; an unknown one takes no time and is
/// the gap `ROAD_GAP`. Whoever stands nowhere yet (`from` None) is placed: no road leads from there.
pub(in super::super) fn go_there(
    st: &mut WorldState,
    or: &WorldOracles,
    pid: PersonId,
    req: &ActionRequest,
    from: Option<PlaceId>,
    place: PlaceId,
    at: Instant,
    events: &mut Vec<SimEvent>,
) -> Done {
    let named = match optional_arg(req, "road_min", "args.road_min", |v| {
        v.as_u64().and_then(|m| u32::try_from(m).ok())
    }) {
        Ok(m) => m,
        Err(reason) => return Done::fail(reason),
    };
    let time = match (named, from) {
        (Some(m), _) => Span::minutes(i64::from(m)),
        (None, None) => Span::ZERO,
        (None, Some(from)) if sound_minutes(st, or, pid, from, place) == Some(f64::INFINITY) => {
            return Done::fail("place.no_road")
        }
        (None, Some(from)) => {
            let (road, told) = walk(st, or, pid, from, place, at);
            events.extend(told);
            road
        }
    };
    Done::ok(
        vec![Effect::Move {
            who: req.actor,
            to: we_contracts::effect::Location { place, pos: None },
        }],
        time,
    )
}
