//! Opponent, check, cost, grade and law qualifications of an act, its full resolution, and the menu rows.

use super::*;

pub fn topic_skill(topic: &str) -> Option<SkillId> {
    let t = topic.to_lowercase();
    TOPIC_SKILL.iter().filter(|(s, _)| t.contains(s)).max_by_key(|(s, _)| (s.len(), std::cmp::Reverse(*s))).map(|(_, k)| *k)
}

/// Whom the act is done with or against: first of partners, recipient, patient (kind other) other than the
/// actor.
pub(super) fn partner_of(c: &PafClass, f: &PafFrame, x: &PafFacts) -> Option<ActorId> {
    let mut cand: Vec<ActorId> = x.partners.clone().unwrap_or_default();
    cand.extend(f.recipient);
    if c.patient == PatientKind::Other {
        if let Some(Ent::Actor(a)) = &f.patient {
            cand.push(*a);
        }
    }
    cand.into_iter().find(|a| *a != f.actor)
}

/// Opponent: the first partner ('partner_of'). An act shown to an audience (tricks) that has none is up
/// against the first who watches it; he only watches, so he stays in the audience.
pub fn opponent(c: &PafClass, f: &PafFrame, x: &PafFacts) -> Option<ActorId> {
    partner_of(c, f, x).or_else(|| {
        let shown = c.needs.iter().any(|n| n == "audience");
        x.audience.iter().filter(|_| shown).flatten().copied().find(|a| *a != f.actor)
    })
}

pub fn check_of(c: &PafClass, f: &PafFrame, x: &PafFacts, conds: &BTreeSet<String>) -> PCheck {
    let skill = if c.topic_skill { f.topic.as_deref().and_then(topic_skill).or(c.skill) } else { c.skill };
    let Some(skill) = skill else { return PCheck::None };
    let harder = c.harder.iter().filter(|h| conds.contains(*h)).count() as i32;
    let easier = c.easier.iter().filter(|h| conds.contains(*h)).count() as i32;
    let mut spec = CheckSpec::plain(skill, c.diff.harder(harder - easier));
    if c.versus.is_some() || c.topic_skill {
        if let Some(o) = opponent(c, f, x) {
            spec.versus = Some(if c.topic_skill { skill } else { c.versus.unwrap_or(skill) });
            spec.opponent = Some(o);
            return PCheck::Opposed(spec);
        }
    }
    PCheck::Skill(spec)
}

/// Cost (tempo > 0 required).
pub fn cost(c: &PafClass, f: &PafFrame, x: &PafFacts, variant: Option<&str>) -> Option<PCost> {
    if !(x.tempo > 0.0) || !x.tempo.is_finite() {
        return None;
    }
    let v = variant.and_then(|n| c.variants.get(n));
    let (typ, lo, hi) = v.and_then(|v| v.work_min).unwrap_or(c.work_min);
    let met = v.and_then(|v| v.met).unwrap_or(c.met);
    let fixed = match c.duration {
        Some(DurationKey::FastDays) => x.customs.as_ref().map(|cu| f64::from(cu.fast_days) * x.day_min),
        Some(DurationKey::MourningDays) => x.customs.as_ref().map(|cu| f64::from(cu.mourning_days) * x.day_min),
        Some(DurationKey::WalkDestination) => x.dest_km.map(|km| km / (WALK_KMH * WALK_H_PER_DAY) * x.day_min),
        None => None,
    };
    let minutes = match (x.work_min.filter(|m| m.is_finite() && *m > 0.0), fixed) {
        // What the matter asks of the hands that are here: they and their tools are in it already.
        (Some(m), _) => m,
        (None, Some(m)) => m.clamp(lo, hi),
        (None, None) => {
            let inst_opt = v.map(|v| &v.instrument_opt).filter(|o| !o.is_empty()).unwrap_or(&c.instrument_opt);
            let mut helpers = 0;
            if !inst_opt.is_empty() && (f.instrument.is_some() || x.has_any(inst_opt) == Some(true)) {
                helpers += 1;
            }
            let partner = f.recipient.is_some() || x.partners.as_ref().is_some_and(|p| p.iter().any(|a| *a != f.actor));
            if partner && c.easier.iter().any(|e| e == "partner") {
                helpers += 1;
            }
            let mut m = typ / x.tempo;
            for _ in 0..helpers {
                m /= FASTER;
            }
            m.clamp(lo, hi)
        }
    };
    let minutes = r2(minutes);
    Some(PCost { minutes, met, process: c.process_always || minutes > x.step_min, passive: c.passive })
}

// ---------------------------------------------------------------------------------------------
// Grade and resolve (s13 8.3.7, 8.3.8)
// ---------------------------------------------------------------------------------------------

/// Grade of an act.
pub fn grade_of(c: &PafClass, degree: Option<i8>, won: Option<bool>, custom_hit: bool) -> Grade {
    if let Some(d) = degree {
        if d == -3 {
            if c.fx.contains_key(&Grade::Harm) {
                return Grade::Harm;
            }
            if c.fx.contains_key(&Grade::Spoil) {
                return Grade::Spoil;
            }
        }
    }
    if let Some(w) = won {
        return if w { Grade::Win } else { Grade::Lose };
    }
    match degree {
        None => full(c, custom_hit),
        Some(d) if d >= 2 => full(c, custom_hit),
        Some(1) => Grade::Part,
        Some(-2) if c.fx.contains_key(&Grade::Spoil) => Grade::Spoil,
        _ => Grade::Fail,
    }
}

pub(super) fn full(c: &PafClass, custom_hit: bool) -> Grade {
    if custom_hit && c.fx.contains_key(&Grade::FullCustom) {
        Grade::FullCustom
    } else {
        Grade::Full
    }
}

/// fx rows of a grade with fallbacks (part/win/full+custom -> full; lose -> fail).
pub fn fx_rows(c: &PafClass, g: Grade) -> &[FxRow] {
    if let Some(r) = c.fx.get(&g) {
        return r;
    }
    let fb = match g {
        Grade::Part | Grade::Win | Grade::FullCustom => Some(Grade::Full),
        Grade::Lose => Some(Grade::Fail),
        _ => None,
    };
    fb.and_then(|g| c.fx.get(&g)).map_or(&[], Vec::as_slice)
}

pub(super) fn offence_of(s: &str) -> Option<Offence> {
    Some(match s {
        "struck" => Offence::Struck,
        "stole" => Offence::Stole,
        "insulted" => Offence::Insulted,
        "wounded" => Offence::Wounded,
        "trespass" => Offence::Trespass,
        _ => return None,
    })
}

/// Qualifications of an act per the society table.
pub fn society_of(c: &PafClass, f: &PafFrame, x: &PafFacts, state: Option<CustomState>) -> Vec<PQual> {
    let me = f.actor;
    let owned_other = |e: &Option<Ent>| e.as_ref().and_then(|e| x.owners.get(e)).is_some_and(|o| *o != me);
    let public = x.audience.as_ref().is_some_and(|a| a.iter().any(|w| *w != me));
    let hears = x.flags.get("hears").copied().unwrap_or(true);
    let mut out = Vec::new();
    for key in &c.society {
        let Some(row) = society_table().get(key) else { continue };
        let (hit, victim): (bool, Option<Ent>) = match row.when.as_str() {
            w if w.starts_with("law_bans:") => (x.bans.contains(&w["law_bans:".len()..]), None),
            "patient_no_consent" => (x.flag_false("patient_consent") && f.patient.is_some() && !f.patient_is_self(), f.patient.clone()),
            "patient_owned_other" => (owned_other(&f.patient), f.patient.as_ref().and_then(|p| x.owners.get(p)).map(|o| Ent::Actor(*o))),
            "material_owned_other" => (owned_other(&f.material), f.material.as_ref().and_then(|p| x.owners.get(p)).map(|o| Ent::Actor(*o))),
            "patient_hears" => (f.patient.is_some() && hears, f.patient.clone()),
            "recipient_hears" => (f.recipient.is_some() && hears, f.recipient.map(Ent::Actor)),
            "custom_strange_public" => (state == Some(CustomState::Strange) && public, None),
            "officiant_missing_public" => (x.flag_false("officiant") && public, None),
            "place_owned_other" => {
                let pl = x.place_id.map(Ent::Place);
                (owned_other(&pl), pl.as_ref().and_then(|p| x.owners.get(p)).map(|o| Ent::Actor(*o)))
            }
            "destination_closed" => (x.flag_true("destination_closed"), f.destination.clone()),
            _ => (false, None),
        };
        if hit {
            let event = row.offence.as_deref().and_then(offence_of).map(|o| LawEvent::new(o, me, victim));
            out.push(PQual { key: key.clone(), event });
        }
    }
    out
}

impl PResult {
    pub(super) fn refused(r: PReason, minutes: f64) -> PResult {
        PResult { done: Some(false), reason: Some(r), delegate: None, grade: None, variant: None, custom: None, minutes, process: false, passive: false, met: None, degree: None, won: None, omen: None, plan: Vec::new(), conditions: BTreeSet::new(), effects: Vec::new(), traces: Vec::new(), quals: Vec::new(), gaps: Vec::new() }
    }

    pub(super) fn gap(g: Gap) -> PResult {
        let mut r = PResult::refused(PReason::Unknown, 0.0);
        r.reason = None;
        r.gaps = vec![g];
        r
    }
}

/// What a step of the plan does with a thing or with the body of who does it: a thing laid down where the act names, put on or
/// carried off, the posture the act is done in. A body brought to its rest is the rite's.
fn step_row(step: &PStep, f: &PafFrame, x: &PafFacts) -> Option<SocEffect> {
    let role = |i: usize| step.roles.get(i).and_then(|r| f.role(*r, x));
    let thing = || role(0).filter(|e| matches!(e, Ent::Item(_)));
    let me = Ent::Actor(f.actor);
    let put = |item: Ent, to: Ent, slot: Option<&str>| SocEffect::Item { item, from: None, to, slot: slot.map(Into::into) };
    match step.prim {
        Prim::Place | Prim::Throw => {
            let to = role(1).filter(|e| matches!(e, Ent::Item(_) | Ent::Place(_)))?;
            Some(put(thing()?, to, None))
        }
        Prim::Wear => Some(put(thing()?, me, Some("worn"))),
        Prim::Carry if step.roles.len() == 1 => Some(put(thing()?, me, Some("hand"))),
        Prim::Posture => Some(SocEffect::Posture { who: f.actor, to: we_contracts::scales::Posture::from_key(f.manner.as_deref()?)? }),
        _ => None,
    }
}

/// \[A\] What a rite against custom costs with each who sees it.
const STRANGE: [(TieAxis, i32); 2] = [(TieAxis::Respect, -3), (TieAxis::Grudge, 4)];

/// Whether the people there still have a way of their own to do such a rite.
fn has_custom(key: CustomKey, cu: &Customs) -> bool {
    match key {
        CustomKey::Prayer => !cu.prayer.posture.is_empty(),
        CustomKey::Offering => !cu.offering.manner.is_empty(),
        CustomKey::Burial => !cu.burial.is_empty(),
        _ => false,
    }
}

/// Resolve an act: judge, roll through the physics port, graded fx.
pub fn resolve(f: &PafFrame, x: &PafFacts, phys: &dyn Physics, rc: &RollCtx) -> PResult {
    let Some(c) = class(&f.cls) else { return PResult::refused(PReason::Unknown, 0.0) };
    if let Some(r) = judge(f, x) {
        let m = if r.no_attempt() { 0.0 } else { c.work_min.1 };
        let mut out = PResult::refused(r, m);
        out.effects.push(SocEffect::Time { who: f.actor, seconds: m * 60.0 });
        return out;
    }
    if let Some(d) = &c.delegate {
        let mut out = PResult::refused(PReason::Unknown, 0.0);
        out.done = None;
        out.reason = None;
        out.delegate = Some(d.clone());
        return out;
    }
    // Whether today is a festival is not known without the year of the planet, and no year is guessed.
    if x.year_missing(c) {
        return PResult::gap(Gap::new("planet", &["year_days"]));
    }
    let variant = variant_of(c, f, x);
    let state = state_of(c, f, x, variant.as_deref());
    let conds = conditions(c, f, x, state);
    let Some(pc) = cost(c, f, x, variant.as_deref()) else { return PResult::refused(PReason::Tempo, 0.0) };
    let check = check_of(c, f, x, &conds);
    let opp = opponent(c, f, x);
    // s13 invariant 7: a missing skill sheet is a Gap, never a guessed roll.
    let plain = |s: &CheckSpec| phys.check(f.actor, s, &rc.key("check")).map(Degree::value);
    let (degree, won) = match &check {
        PCheck::None => (None, None),
        PCheck::Skill(s) => match plain(s) {
            Some(d) => (Some(d), None),
            None => return PResult::gap(Gap::new("sheet", &["skill"])),
        },
        PCheck::Opposed(s) => match s.opponent {
            // An opponent without a sheet is the same gap: never a contest won against nobody.
            Some(o) => match phys.opposed(f.actor, o, s, &rc.key("opposed")) {
                Some((d, _, w)) => (Some(d.value()), Some(w)),
                None => return PResult::gap(Gap::new("sheet", &["skill"])),
            },
            None => match plain(s) {
                Some(d) => (Some(d), None),
                None => return PResult::gap(Gap::new("sheet", &["skill"])),
            },
        },
    };
    // Contest classes with fx win/lose grade by the contest; others ignore 'won'.
    let has_wl = c.fx.contains_key(&Grade::Win) || c.fx.contains_key(&Grade::Lose);
    let grade = grade_of(c, degree, won.filter(|_| has_wl), state == Some(CustomState::Known));
    let me = Ent::Actor(f.actor);
    let mut partners: Vec<ActorId> = x.partners.clone().unwrap_or_default();
    partners.extend(f.recipient);
    partners.extend(partner_of(c, f, x));
    partners.retain(|a| *a != f.actor);
    partners.sort();
    partners.dedup();
    let audience: Vec<ActorId> = {
        let mut a: Vec<ActorId> = x.audience.clone().unwrap_or_default().into_iter().filter(|w| *w != f.actor && !partners.contains(w)).collect();
        a.sort();
        a.dedup();
        a
    };
    let omen = if c.custom == Some(CustomKey::Divination) {
        let h = x.omen.unwrap_or_else(|| u64::from(phys.die(&rc.key("omen"), 1_000_000)));
        Some(omen_of(h, degree.unwrap_or(2)).to_string())
    } else {
        None
    };
    let winner = match won {
        Some(true) => Some(me.clone()),
        Some(false) => opp.map(Ent::Actor),
        None => None,
    };
    let role_ent = |r: PRole| f.role(r, x);
    let mut eff = vec![SocEffect::Time { who: f.actor, seconds: pc.minutes * 60.0 }];
    for row in fx_rows(c, grade) {
        let whos: Vec<Ent> = match row.who {
            FxWho::Actor => vec![me.clone()],
            FxWho::Partners => partners.iter().map(|a| Ent::Actor(*a)).collect(),
            FxWho::Audience => audience.iter().map(|a| Ent::Actor(*a)).collect(),
            FxWho::Patient => role_ent(PRole::Patient).into_iter().collect(),
            FxWho::Instrument => role_ent(PRole::Instrument).into_iter().collect(),
            FxWho::Material => role_ent(PRole::Material).into_iter().collect(),
            FxWho::Source => role_ent(PRole::Source).into_iter().collect(),
            FxWho::Destination => role_ent(PRole::Destination).into_iter().collect(),
            FxWho::Recipient => role_ent(PRole::Recipient).into_iter().collect(),
            FxWho::Place => role_ent(PRole::Place).into_iter().collect(),
        };
        let delta = match row.delta.as_str() {
            "mode" => variant.clone().unwrap_or_default(),
            "omen" => omen.clone().unwrap_or_else(|| "unclear".into()),
            "topic" => f.topic.clone().unwrap_or_default(),
            "winner" => winner.as_ref().map(ent_key).unwrap_or_default(),
            d => match PRole::from_key(d) {
                Some(r) if r != PRole::Actor => role_ent(r).map_or_else(|| d.to_string(), |e| ent_key(&e)),
                _ => d.to_string(),
            },
        };
        for w in whos {
            if row.what == FxWhat::Owner {
                // The stake goes into the winner's hand. It becomes his only when it was a contestant's (the
                // actor's or any partner's) or nobody's to lose: a third person's thing changes hands but
                // keeps its owner (DECISIONS.md 27).
                let Some(Ent::Actor(a)) = &winner else { continue };
                eff.push(SocEffect::Item { item: w.clone(), from: None, to: Ent::Actor(*a), slot: Some("hand".into()) });
                if x.owners.get(&w).is_none_or(|o| *o == f.actor || partners.contains(o)) {
                    eff.push(SocEffect::Owner { item: w, to: Some(*a) });
                }
                continue;
            }
            eff.push(SocEffect::Fx { who: w, what: row.what.key().to_string(), key: row.key.clone(), delta: delta.clone() });
        }
    }
    // Who does a rite otherwise than those around him hold it has to be done is held to account by them.
    let breaks = |cu: &Customs| cu.binding && c.custom.is_some_and(|k| has_custom(k, cu));
    if state == Some(CustomState::Strange) && x.customs.as_ref().is_some_and(breaks) {
        for a in &audience {
            for (axis, delta) in STRANGE {
                eff.push(SocEffect::Tie { who: Ent::Actor(*a), toward: f.actor, axis, delta });
            }
        }
    }
    let done = !matches!(grade, Grade::Fail | Grade::Lose);
    if done {
        eff.extend(plan_of(c, f, x).iter().filter_map(|step| step_row(step, f, x)));
    }
    // Uses consumed when done or spoilt.
    if done || grade == Grade::Spoil {
        for (role, n) in &c.uses {
            if let Some(e) = role_ent(*role) {
                eff.push(SocEffect::Fx { who: e, what: "used".into(), key: role.key().into(), delta: n.to_string() });
            }
        }
    }
    if let Some(m) = &c.made {
        if matches!(grade, Grade::Full | Grade::FullCustom | Grade::Part) {
            eff.push(SocEffect::Made { by: f.actor, spec: m.clone(), on: None, vals: vals(vec![("grade", Val::Text(grade.key().into()))]) });
        }
    }
    if let Some(s) = c.skill {
        eff.push(SocEffect::SkillUsed { who: f.actor, skill: s });
    }
    let mut traces = Vec::new();
    if grade != Grade::Fail {
        let tlist = variant.as_ref().and_then(|n| c.variants.get(n)).and_then(|v| v.traces.clone()).unwrap_or_else(|| c.traces.clone());
        for t in tlist {
            // s13 invariant 7: a trace the table does not know is a Gap, never a guessed life.
            let Ok(fade_min) = trace_life_min(&t) else { return PResult::gap(Gap::new("trace_table", &[t.as_str()])) };
            traces.push(Trace { place: x.place_id, kind: t, on: None, by: f.actor, fade_min, strength: 0.5, meaning: None });
        }
    }
    let mut quals = society_of(c, f, x, state);
    // What he used up or took away of another's is a theft, whatever the class is called. A stake that is won, or goes back to
    // him it was taken from, is none.
    for e in eff.iter().filter(|_| grade != Grade::Win) {
        let (thing, to) = match e {
            SocEffect::Fx { who, what, .. } if what == "used" => (who, None),
            SocEffect::Item { item, to, .. } => (item, Some(to)),
            _ => continue,
        };
        let Some(owner) = x.owners.get(thing).filter(|o| **o != f.actor) else { continue };
        let victim = Some(Ent::Actor(*owner));
        let told = |q: &PQual| q.event.as_ref().is_some_and(|l| l.kind == Offence::Stole && l.victim == victim);
        if to != victim.as_ref() && !quals.iter().any(told) {
            quals.push(PQual { key: "foreign_thing".into(), event: Some(LawEvent::new(Offence::Stole, f.actor, victim)) });
        }
    }
    PResult {
        done: Some(done),
        reason: None,
        delegate: None,
        grade: Some(grade),
        variant,
        custom: state,
        minutes: pc.minutes,
        process: pc.process,
        passive: pc.passive,
        met: Some(pc.met),
        degree,
        won,
        omen,
        plan: plan_of(c, f, x),
        conditions: conds,
        effects: eff,
        traces,
        quals,
        gaps: Vec::new(),
    }
}

/// Menu rows: own classes with at least one matching cue and the species able, ranked by hits then id.
pub fn offer_rows(cues: &BTreeSet<String>, x: &PafFacts) -> Vec<OfferRow> {
    let mut rows: Vec<OfferRow> = catalogue()
        .iter()
        .filter(|c| c.delegate.is_none() && caps_ok(c, x))
        .filter_map(|c| {
            let hits = c.cues.iter().filter(|q| cues.contains(*q)).count() as i32;
            (hits > 0).then(|| OfferRow { cls: c.id(), target: None, score: hits })
        })
        .collect();
    sort_offers(&mut rows);
    rows
}