//! Facts, judgement, check, cost, social labels and result of a trade act, the offer of acts, and table lookups and counts.

use super::*;

/// Conditions in force (s12 3.4.2 shift).
pub fn conditions(c: &TradesClass, facts: &TradesFacts) -> BTreeSet<String> {
    let mut cond = facts.conditions.clone();
    if !c.tool_opt.is_empty()
        && facts
            .have
            .as_ref()
            .is_some_and(|h| !c.tool_opt.iter().any(|t| h.contains(t)))
    {
        cond.insert("no_tool".into());
    }
    if facts
        .domains
        .as_ref()
        .is_some_and(|d| d.contains(&c.domain))
    {
        cond.insert("own_trade".into());
    }
    match facts.authority {
        Some(true) => {
            cond.insert("authority".into());
        }
        Some(false) => {
            cond.insert("no_authority".into());
        }
        None => {}
    }
    if facts.helpers {
        cond.insert("helper".into());
    }
    if facts.flags.get("light") == Some(&true) {
        cond.insert("light_here".into());
    }
    if facts.flags.get("literate") == Some(&true) {
        cond.insert("literate".into());
    }
    cond
}

/// check_spec (own classes with a skill only).
pub fn check_spec(f: &TradesFrame, facts: &TradesFacts) -> Option<CheckSpec> {
    let Target::Own(id) = &f.target else {
        return None;
    };
    let c = data().classes.get(id)?;
    let skill = skill_of(c.skill.as_deref()?)?;
    let s = steps(&c.harder, &c.easier, &conditions(c, facts));
    Some(CheckSpec::new(
        skill,
        shift_difficulty(difficulty_of(&c.diff).unwrap_or(Difficulty::Easy), s),
    ))
}

/// cost: minutes and whether it is a process.
pub fn cost(c: &TradesClass, facts: &TradesFacts) -> (f64, bool) {
    let amount = if c.scale { facts.amount.max(0.0) } else { 1.0 };
    let instr = c.faster.iter().any(|x| x == "instrument")
        && facts
            .have
            .as_ref()
            .is_some_and(|h| c.tool_opt.iter().chain(&c.tool).any(|t| h.contains(t)));
    let helpers = i32::from(facts.helpers) + i32::from(instr);
    let minutes = minutes_of(c.work_min, amount, facts.tempo.max(1e-6), helpers);
    (
        minutes,
        c.process_always || facts.step_min.is_some_and(|s| minutes > s),
    )
}

/// \[NEW\] Kg of the thing the class makes (0 when it makes none).
pub fn made_kg(c: &TradesClass, facts: &TradesFacts) -> f64 {
    c.made.as_ref().map_or(0.0, |m| {
        m.mass_kg * if c.scale { facts.amount.max(1.0) } else { 1.0 }
    })
}

/// \[NEW\] The thing whose mass becomes the product: the filler of 'made.from', else of the first role of 'uses'.
pub fn source_of(f: &TradesFrame, c: &TradesClass) -> Option<EntityId> {
    let m = c.made.as_ref()?;
    f.roles
        .get(m.from.as_ref().or_else(|| c.uses.keys().next())?)
        .cloned()
}

/// grade_of: identical to body care.
pub fn grade_of(c: &TradesClass, degree: Option<Degree>) -> Grade {
    match degree.map(Degree::value) {
        None | Some(3) | Some(2) => Grade::Good,
        Some(1) => Grade::Poor,
        Some(-3) => {
            if c.fx.contains_key("harm") {
                Grade::Harm
            } else if c.fx.contains_key("spoil") {
                Grade::Spoil
            } else {
                Grade::Fail
            }
        }
        Some(_) => Grade::Fail,
    }
}

/// qualify(when): emitted law keys.
pub fn qualify(c: &TradesClass, f: &TradesFrame, facts: &TradesFacts) -> Vec<SocialQual> {
    let victim = recipient_of(f, c);
    c.society
        .iter()
        .filter(|s| match s.when.as_str() {
            "not_permitted" => facts.permitted == Some(false),
            "no_authority" => facts.authority == Some(false),
            "no_consent" => facts.consent == Some(false),
            "no_authority_no_consent" => {
                facts.authority == Some(false) && facts.consent == Some(false)
            }
            "no_claim" => facts.claim == Some(false),
            _ => true,
        })
        .map(|s| {
            let mut q = SocialQual::new(
                QualKind::Law,
                s.law.as_deref().unwrap_or(&s.key),
                facts.actor,
            )
            .victim(victim.clone());
            q.offence = offence_of(s.law.as_deref().unwrap_or(&s.key));
            q
        })
        .collect()
}

/// resolve(frame, facts, degree) (s12 3.4.2). Ref and delegate results have done = None.
pub fn resolve(
    f: &TradesFrame,
    facts: &TradesFacts,
    degree: Option<Degree>,
) -> Result<CareResult, String> {
    let rec = record(&f.target);
    let met0 = rec
        .as_ref()
        .map_or_else(|| "stand".to_string(), |c| c.met.clone());
    let empty = |reason: Option<String>, minutes: f64| CareResult {
        done: Some(false),
        grade: None,
        reason,
        plan: Vec::new(),
        minutes,
        met: met0.clone(),
        process: false,
        tail: None,
        effects: Vec::new(),
        signs: Vec::new(),
        quals: Vec::new(),
        uses: BTreeMap::new(),
        made: None,
        reveal: None,
        refs: Vec::new(),
        check: None,
    };
    if let Some(reason) = judge(f, facts) {
        let head = reason.split(':').next().unwrap_or(&reason).to_string();
        let minutes = if NO_ATTEMPT.contains(&head.as_str()) || rec.is_none() {
            0.0
        } else {
            rec.as_ref().map_or(0.0, |c| c.work_min.1)
        };
        let mut r = empty(Some(reason), minutes);
        if minutes > 0.0 {
            r.signs.push((Sense::Sight, f.target.key()));
        }
        return Ok(r);
    }
    let Some(c) = rec else {
        return Err("unknown class".into());
    };
    let steps = plan(&f.target, 0)?;
    if steps.len() == 1 {
        match &steps[0] {
            PlanStep::Delegate => {
                let mut r = empty(None, 0.0);
                r.done = None;
                r.reason = Some("delegate".into());
                return Ok(r);
            }
            PlanStep::Ref { target, .. } => {
                let mut r = empty(None, 0.0);
                r.done = None;
                r.refs = vec![target.key()];
                return Ok(r);
            }
            _ => {}
        }
    }
    if check_spec(f, facts).is_some() && degree.is_none() {
        return Err(format!("{}: a skill class needs a rolled degree", f.key));
    }
    let grade = grade_of(&c, degree);
    let (minutes, process) = cost(&c, facts);
    let rows = match c.fx.get(grade_key(grade)) {
        Some(r) => r.clone(),
        None if grade == Grade::Poor => c.fx.get("full").cloned().unwrap_or_default(),
        None => Vec::new(),
    };
    let mut roles = f.roles.clone();
    if let Some(r) = recipient_of(f, &c) {
        roles.entry("recipient".into()).or_insert(r);
    }
    if let Some(p) = &facts.place_id {
        roles.entry("place".into()).or_insert_with(|| p.clone());
    }
    let mut effects = vec![MatEffect::Time {
        who: facts.actor,
        seconds: minutes * 60.0,
    }];
    // state keys such as "place.face" also substitute their role head.
    let rows: Vec<Vec<String>> = rows
        .into_iter()
        .map(|mut r| {
            if let Some(k) = r.get_mut(2) {
                if let Some((head, rest)) = k.clone().split_once('.') {
                    if let Some(id) = roles.get(head) {
                        *k = format!("{}.{rest}", ent_key(id));
                    }
                }
            }
            r
        })
        .collect();
    effects.extend(crate::body_care::effects_of(&rows, &roles, facts.actor));
    if grade != Grade::Fail {
        for t in &c.traces {
            let d = data()
                .traces
                .get(t)
                .ok_or_else(|| format!("{}: unknown trace {t}", f.key))?;
            effects.push(MatEffect::Trace {
                place: facts.place_id.clone(),
                kind: t.clone(),
                sense: Sense::of(&d.sense)
                    .ok_or_else(|| format!("trace {t}: unknown sense {:?}", d.sense))?,
                fade_h: trace_hours(&d.life),
                by: facts.actor,
            });
        }
    }
    let quals = qualify(&c, f, facts);
    for q in &quals {
        effects.push(MatEffect::Qual(q.clone()));
    }
    let gk = grade_key(grade).to_string();
    let source = source_of(f, &c);
    let made = c.made.as_ref().filter(|m| m.on.contains(&gk));
    if let Some(m) = made {
        let mut t = MadeThing::new(&m.name, made_kg(&c, facts));
        t.tags = vec![format!("kind:{}", m.kind)];
        t.at = facts.place_id.clone();
        t.owner = Some(facts.actor);
        t.from = source.iter().cloned().collect();
        effects.push(MatEffect::Made(t));
    }
    let mut uses = BTreeMap::new();
    if matches!(grade, Grade::Good | Grade::Poor | Grade::Spoil) {
        // The product is what its source lost, also when it is spoiled: a yield of 1:1, for `smelt_ore` too (the true
        // yield of a smelting belongs to the laws of matter).
        if let Some(id) = &source {
            effects.push(MatEffect::Consumed {
                thing: id.clone(),
                kg: Some(made_kg(&c, facts)),
                count: None,
            });
        }
        for (role, n) in &c.uses {
            if let Some(id) = roles.get(role) {
                uses.insert(ent_key(id), *n);
                if source.as_ref() == Some(id) {
                    continue;
                }
                effects.push(MatEffect::Consumed {
                    thing: id.clone(),
                    kg: None,
                    count: Some(*n as i32),
                });
            }
        }
    }
    // The '@' steps of the class's own plan, in order: 'effects' holds the rows of this class's table
    // only, so a chained trades class ('@tr.x') has not taken effect either. The 'refs' column of the
    // class only names related classes and owes nothing.
    let refs: Vec<String> = c
        .plan
        .iter()
        .filter_map(|st| st.first()?.strip_prefix('@'))
        .map(str::to_string)
        .collect();
    let mut signs: Vec<(Sense, String)> = ["see", "hear", "smell"]
        .iter()
        .filter_map(|s| {
            c.sign
                .get(*s)
                .map(|t| (Sense::of(s).unwrap_or(Sense::Sight), t.clone()))
        })
        .collect();
    if signs.is_empty() {
        signs.push((Sense::Sight, f.target.key()));
    }
    Ok(CareResult {
        done: Some(grade.done()),
        grade: Some(grade),
        reason: None,
        plan: steps
            .iter()
            .filter_map(|s| {
                if let PlanStep::Prim { prim, roles, share } = s {
                    Some((prim.clone(), roles.clone(), *share))
                } else {
                    None
                }
            })
            .collect(),
        minutes,
        met: c.met.clone(),
        process,
        tail: None,
        effects,
        signs,
        quals,
        uses,
        made: made.map(|m| m.name.clone()),
        reveal: None,
        refs,
        check: check_spec(f, facts),
    })
}

/// offer_rows(facts, n): own non-delegate classes with cue hits that judge ok, sorted (-hits, id).
pub fn offer_rows(facts: &TradesFacts, n: usize) -> Vec<(String, u32)> {
    let me = EntityId::Actor(facts.actor);
    let first_person = facts.people.as_ref().and_then(|p| {
        let mut v: Vec<&EntityId> = p.iter().filter(|x| **x != me).collect();
        v.sort();
        v.first().map(|x| (*x).clone())
    });
    let mut probe = facts.clone();
    probe.visible = None;
    let mut rows = Vec::new();
    for (id, c) in &data().classes {
        if c.delegates() {
            continue;
        }
        let mut hits = 0u32;
        for q in &c.cues {
            hits += match q.split_once(':') {
                Some(("place", x)) => {
                    u32::from(facts.place.as_ref().is_some_and(|p| p.contains(x)))
                }
                Some(("have", x)) => u32::from(facts.have.as_ref().is_some_and(|h| h.contains(x))),
                Some(("occ", x)) => {
                    2 * u32::from(facts.domains.as_ref().is_some_and(|d| d.contains(x)))
                }
                _ => match q.as_str() {
                    "person_near" => u32::from(first_person.is_some()),
                    "beast_near" => u32::from(facts.beasts.as_ref().is_some_and(|b| !b.is_empty())),
                    "boss_of_near" => 2 * u32::from(!facts.subordinates.is_empty()),
                    "on_shift" => 2 * u32::from(facts.on_shift),
                    "owed_by_near" => 2 * u32::from(!facts.owed_by.is_empty()),
                    "no_job" => u32::from(facts.domains.as_ref().is_some_and(BTreeSet::is_empty)),
                    _ => 0,
                },
            };
        }
        if hits == 0 {
            continue;
        }
        let mut roles = BTreeMap::new();
        if let Some(p) = &first_person {
            if c.people.as_deref() == Some("recipient") || c.patient == "person" {
                roles.insert("recipient".to_string(), p.clone());
                if c.patient == "person" {
                    roles.insert("patient".to_string(), p.clone());
                }
            }
        }
        if c.patient == "place" || c.patient == "thing_or_place" {
            if let Some(p) = &facts.place_id {
                roles.insert("patient".to_string(), p.clone());
            }
        }
        let fr = TradesFrame {
            target: Target::Own(id.clone()),
            key: id.clone(),
            req: Req::default(),
            roles,
            topic: None,
        };
        if judge(&fr, &probe).is_none() {
            rows.push((id.clone(), hits));
        }
    }
    rows.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    rows.truncate(n);
    rows
}

/// props_of_item(name, spec, kind) = items[name] U items[spec] U kinds[kind].
pub fn props_of_item(name: &str, spec: Option<&str>, kind: Option<&str>) -> BTreeSet<String> {
    let w = &data().world;
    w.items
        .get(name)
        .into_iter()
        .chain(spec.and_then(|s| w.items.get(s)))
        .chain(kind.and_then(|k| w.kinds.get(k)))
        .flatten()
        .cloned()
        .collect()
}

/// place_caps(kind, workplace) = places[kind] U workplaces[workplace].
pub fn place_caps(kind: &str, workplace: Option<&str>) -> BTreeSet<String> {
    let w = &data().world;
    w.places
        .get(kind)
        .into_iter()
        .chain(workplace.and_then(|x| w.workplaces.get(x)))
        .flatten()
        .cloned()
        .collect()
}

/// domains_of(occupation).
pub fn domains_of(occupation: &str) -> BTreeSet<String> {
    data()
        .world
        .occupations
        .get(occupation)
        .into_iter()
        .flatten()
        .cloned()
        .collect()
}

/// coverage(): DWA counts by target family plus table sizes (diagnostic).
pub fn coverage(pack: Option<&TradesPack>) -> BTreeMap<String, usize> {
    let d = data();
    let mut m = BTreeMap::new();
    if let Some(p) = pack {
        for r in p.dwa.values() {
            let fam = match &r.target {
                Target::Own(_) => "tr".to_string(),
                Target::Ref { family, .. } => family.clone(),
            };
            *m.entry(format!("dwa:{fam}")).or_insert(0) += 1;
        }
        m.insert("iwa".into(), p.iwa.len());
    }
    m.insert("atus".into(), d.atus.len());
    m.insert("gwa".into(), d.gwa.len());
    m.insert("classes".into(), d.classes.len());
    m
}

impl TradesFacts {
    pub fn new(actor: ActorId) -> TradesFacts {
        TradesFacts {
            actor,
            caps: None,
            flags: BTreeMap::new(),
            hands_free: None,
            visible: None,
            have: None,
            place: None,
            place_id: None,
            people: None,
            beasts: None,
            domains: None,
            on_shift: false,
            subordinates: Vec::new(),
            owed_by: Vec::new(),
            authority: None,
            permitted: None,
            consent: None,
            claim: None,
            helpers: false,
            conditions: BTreeSet::new(),
            tempo: 1.0,
            amount: 1.0,
            step_min: None,
            mass_kg: None,
        }
    }

    pub(super) fn flag(&self, k: &str) -> Option<bool> {
        match (k, self.hands_free) {
            ("hands1", Some(h)) => Some(h >= 1),
            ("hands2", Some(h)) => Some(h >= 2),
            _ => self.flags.get(k).copied(),
        }
    }
}

/// judge(frame, facts) -> refusal reason (s12 3.4.2).
pub fn judge(f: &TradesFrame, facts: &TradesFacts) -> Option<String> {
    let Some(c) = record(&f.target) else {
        return Some("unknown".into());
    };
    if let Some(caps) = &facts.caps {
        if c.species != "any" && !caps.contains(&c.species) {
            return Some("species".into());
        }
    }
    if facts.flag("alive") == Some(false) {
        return Some("alive".into());
    }
    for k in BODY {
        let needed = c.needs.iter().any(|n| n == k)
            || ((*k == "awake" || *k == "conscious") && matches!(f.target, Target::Own(_)));
        if needed && facts.flag(k) == Some(false) {
            return Some((*k).into());
        }
    }
    let me = EntityId::Actor(facts.actor);
    let patient = f.roles.get("patient");
    let recipient_sem = c.people.as_deref() == Some("recipient");
    if ["thing", "person", "beast"].contains(&c.patient.as_str())
        && patient.is_none()
        && !recipient_sem
    {
        return Some("no_patient".into());
    }
    if let (Some(p), Some(vis)) = (patient, &facts.visible) {
        if *p != me && !vis.contains(p) {
            return Some("patient_unseen".into());
        }
    }
    if recipient_sem {
        let rid = recipient_of(f, &c);
        match rid {
            None => {
                if facts
                    .people
                    .as_ref()
                    .is_some_and(|p| p.iter().all(|x| *x == me))
                {
                    return Some("no_recipient".into());
                }
            }
            Some(r) => {
                if facts.visible.as_ref().is_some_and(|v| !v.contains(&r)) {
                    return Some("recipient_unseen".into());
                }
            }
        }
    }
    let any_missing = |want: &[String], have: Option<&BTreeSet<String>>| {
        have.is_some_and(|h| !want.is_empty() && !want.iter().any(|w| h.contains(w)))
    };
    let first_missing = |want: &[String], have: Option<&BTreeSet<String>>| {
        have.and_then(|h| want.iter().find(|w| !h.contains(*w)).cloned())
    };
    if any_missing(&c.tool, facts.have.as_ref()) {
        return Some(format!("no_tool:{}", c.tool[0]));
    }
    if let Some(p) = first_missing(&f.req.tool, facts.have.as_ref()) {
        return Some(format!("no_tool:{p}"));
    }
    if any_missing(&c.material, facts.have.as_ref()) {
        return Some(format!("no_material:{}", c.material[0]));
    }
    if let Some(p) = first_missing(&f.req.material, facts.have.as_ref()) {
        return Some(format!("no_material:{p}"));
    }
    // Nothing is made out of nothing: a named thing in reach gives the mass.
    if let (Some(_), Some(list)) = (&c.made, &facts.mass_kg) {
        let need = made_kg(&c, facts);
        if !source_of(f, &c)
            .is_some_and(|id| list.iter().any(|(x, kg)| *x == id && *kg + 1e-9 >= need))
        {
            return Some("no_material:source".into());
        }
    }
    if any_missing(&c.place, facts.place.as_ref()) {
        return Some(format!("no_place:{}", c.place[0]));
    }
    if let Some(p) = first_missing(&f.req.place, facts.place.as_ref()) {
        return Some(format!("no_place:{p}"));
    }
    if c.needs.iter().any(|n| n == "draft_beast")
        && facts
            .have
            .as_ref()
            .is_some_and(|h| !h.contains("draft_beast"))
        && facts.flag("draft_beast") != Some(true)
    {
        return Some("draft_beast".into());
    }
    for k in MIND {
        if c.needs.iter().any(|n| n == k) && facts.flag(k) == Some(false) {
            return Some((*k).into());
        }
    }
    None
}
