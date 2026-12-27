use super::*;

/// Judge a talk frame.
pub fn judge(f: &TFrame, x: &TFacts) -> TVerdict {
    let c = class(f.cls);
    let a = &x.actor;
    let no = |r: TReason, attempt: bool| TVerdict {
        refusal: Some(Refusal::new(r, attempt)),
        beast: false,
        hollow: false,
        quals: Vec::new(),
    };
    if c.needs.contains(&TNeed::Conscious) && !a.conscious {
        return no(TReason::Unconscious, false);
    }
    let mut beast = false;
    if (wordy(&c) || c.delegate.is_some_and(|(v, _)| v == "say")) && !a.speaks {
        if c.beast.is_some() {
            beast = true;
        } else {
            return no(TReason::NotForKind, false);
        }
    }
    let speech_need =
        c.needs.contains(&TNeed::Speech) || (c.delegate.is_some_and(|(v, _)| v == "say") && !beast);
    if (c.needs.contains(&TNeed::Air) || speech_need) && !a.air {
        return no(TReason::NoAir, true);
    }
    if speech_need && !beast && a.speech.is_some_and(|s| s <= 0.0) {
        return no(TReason::NoWords, true);
    }
    if c.needs.contains(&TNeed::Voice) && !a.voice {
        return no(TReason::NoVoice, true);
    }
    if c.needs.contains(&TNeed::Hands) && a.hands_free < 1 {
        return no(TReason::NoHands, false);
    }
    if c.needs.contains(&TNeed::Arms) && a.arms < 1 {
        return no(TReason::NoArms, false);
    }
    if c.needs.contains(&TNeed::Face) && !a.mouth {
        return no(TReason::NoFace, false);
    }
    if c.needs.contains(&TNeed::Move) && !a.mobile {
        return no(TReason::CannotMove, false);
    }
    if let Some(i) = &f.instrument {
        if !a.held.contains(i) {
            return no(TReason::NoSuchThing, false);
        }
    }
    let rec = x.recipient.as_ref().filter(|r| Some(r.id) == f.recipient);
    if c.needs.contains(&TNeed::Recipient)
        && (f.recipient.is_none() || rec.is_none_or(|r| !r.present))
    {
        return no(TReason::NoRecipient, false);
    }
    if c.needs.contains(&TNeed::SeesRecipient) && rec.is_some_and(|r| !r.seen) {
        return no(TReason::NotSeen, false);
    }
    if c.needs.contains(&TNeed::Contact)
        && rec.is_some_and(|r| r.dist_m > a.reach_m.unwrap_or(REACH_M))
    {
        return no(TReason::TooFar, false);
    }
    let hollow = c.authority && x.authority == Some(false);
    let quals = law_event(f, x, hollow, false).into_iter().collect();
    TVerdict {
        refusal: None,
        beast,
        hollow,
        quals,
    }
}

/// Law event (s13 7.3.2).
pub fn law_event(f: &TFrame, x: &TFacts, hollow: bool, unwanted: bool) -> Option<LawEvent> {
    let c = class(f.cls);
    let mut kind = c.offence;
    if hollow && c.offence_no_authority.is_some() {
        kind = c.offence_no_authority;
    }
    if unwanted && c.offence_unwanted.is_some() {
        kind = c.offence_unwanted;
    }
    if let (Some(o), Some(p)) = (c.offence_on_order, &x.pending) {
        if p.cls == TCls::Order && p.authority {
            kind = Some(o);
        }
    }
    let kind = kind?;
    let victim = f
        .recipient
        .or_else(|| x.pending.as_ref().map(|p| p.from))
        .map(Ent::Actor);
    let mut e = LawEvent::new(kind, f.actor, victim);
    e.order = x.pending.as_ref().is_some_and(|p| p.authority);
    Some(e)
}

// ---------------------------------------------------------------------------------------------
// Check and cost (s13 7.3.3, 7.3.4)
// ---------------------------------------------------------------------------------------------

/// Understanding and speech modifier.
pub fn modifier(x: &TFacts) -> i32 {
    let mut m = 0;
    if let Some(r) = &x.recipient {
        m += match r.understands {
            Understand::Gist => -10,
            Understand::Words | Understand::Foreign => -25,
            _ => 0,
        };
    }
    if let Some(s) = x.actor.speech.filter(|s| *s < 1.0) {
        m -= we_core::math::round_half_even(20.0 * (1.0 - s.max(0.0))) as i32;
    }
    m
}

/// Seconds and MET.
pub fn cost(f: &TFrame, x: &TFacts) -> (f64, Met, bool) {
    let c = class(f.cls);
    let speech = c.needs.contains(&TNeed::Speech) || c.delegate.is_some_and(|(v, _)| v == "say");
    let s = if speech {
        x.actor.speech.unwrap_or(1.0).max(SPEECH_PACE_FLOOR)
    } else {
        1.0
    };
    let pace = (if x.pace.is_finite() { x.pace } else { 1.0 } * s).max(MIN_PACE);
    let secs = r2(c.work_s / pace);
    (secs, c.met, secs > x.step_s)
}

impl SocialRecord {
    pub fn new(kind: RecordKind, by: ActorId, to: Option<ActorId>) -> SocialRecord {
        SocialRecord {
            kind,
            by,
            to,
            topic: None,
            amount: None,
            about: None,
            proposal: None,
            answer_to: None,
            sound: None,
        }
    }
}

/// Roll a judged act through the physics port.
pub fn roll(f: &TFrame, x: &TFacts, phys: &dyn Physics, rc: &RollCtx) -> TRaw {
    let c = class(f.cls);
    let mut r = TRaw::default();
    let rec = x.recipient.as_ref().filter(|r| Some(r.id) == f.recipient);
    let m = modifier(x);
    match c.check {
        TalkCheck::Skill(s, d) => {
            let spec = CheckSpec {
                skill: s,
                difficulty: d,
                modifier: m,
                versus: None,
                opponent: None,
            };
            match phys.check(f.actor, &spec, &rc.key("check")) {
                Some(d) => r.degree = Some(d.value()),
                None => r.gap = Some(Gap::new("sheet", &["skill"])),
            }
        }
        TalkCheck::Opposed(s, vs, d) => {
            let spec = CheckSpec {
                skill: s,
                difficulty: d,
                modifier: m,
                versus: Some(vs),
                opponent: f.recipient,
            };
            // Only an act with nobody to oppose it is a plain check; an opponent who cannot roll is a gap.
            match f.recipient {
                Some(o) => match phys.opposed(f.actor, o, &spec, &rc.key("opp")) {
                    Some((da, _, won)) => {
                        r.degree = Some(da.value());
                        r.versus_won = Some(won);
                    }
                    None => r.gap = Some(Gap::new("sheet", &["skill"])),
                },
                None => match phys.check(f.actor, &spec, &rc.key("check")) {
                    Some(d) => r.degree = Some(d.value()),
                    None => r.gap = Some(Gap::new("sheet", &["skill"])),
                },
            }
        }
        TalkCheck::Persuade(_) | TalkCheck::Consent => {
            if rec.is_some_and(|r| r.agent) {
                r.pending = true;
            } else if let Some(rr) = rec {
                let cost = if let TalkCheck::Persuade(c) = c.check {
                    f64::from(c)
                } else {
                    50.0 + f64::from(cost_of_consent(f.cls))
                };
                let topic = format!("{}:{}", f.cls.key(), f.topic.clone().unwrap_or_default());
                match phys.persuade(
                    f.actor,
                    rr.id,
                    rr.trust.clamp(-100, 100),
                    &topic,
                    cost,
                    &rc.key("persuade"),
                ) {
                    Some(a) => r.agreed = Some(a),
                    None => r.gap = Some(Gap::new("sheet", &["persuasion"])),
                }
            }
        }
        TalkCheck::Contact => {
            // s13 7.3.5: unwanted iff recipient.close < 20.
            // [NEW] kin exception: contact from kin with a non-negative closeness is never unwanted
            // (the offer menu already treats kin as welcome, TOffer::KinOrClose).
            r.unwanted = rec.is_some_and(|r| r.close < WELCOME_CLOSE)
                && !rec.is_some_and(|r| r.kin && r.close >= 0);
        }
        TalkCheck::None | TalkCheck::Delegate => {}
    }
    r
}

/// [NEW] Extra ask cost of consent classes (marriage is a big ask).
pub(in super::super) fn cost_of_consent(c: TCls) -> u8 {
    match c {
        TCls::Marry => 40,
        TCls::Hire => 10,
        TCls::Negotiate => 20,
        TCls::Challenge => 0,
        _ => 0,
    }
}

/// Did a hearer perceive the act?
pub(in super::super) fn perceived(
    c: &TClass,
    hears: Option<HearLevel>,
    sees: bool,
    dist: f64,
) -> bool {
    if c.plan.contains(&Prim::BodyContact) {
        return true;
    }
    if c.sight && sees {
        return true;
    }
    match c.sound {
        Some(snd) => {
            let need = if snd == "speech" {
                HearLevel::Words
            } else {
                HearLevel::Voice
            };
            if c.volume == Some(Volume::Whisper) && dist > WHISPER_M {
                return false;
            }
            hears.is_none_or(|h| h >= need)
        }
        None => true,
    }
}

/// Outcome of a judged and rolled act.
pub fn outcome(f: &TFrame, x: &TFacts, v: &TVerdict, raw: &TRaw) -> Outcome {
    let c = class(f.cls);
    let me = f.actor;
    let rec = x.recipient.as_ref().filter(|r| Some(r.id) == f.recipient);
    let (secs, _, proc_) = cost(f, x);
    let mut res = match raw.degree {
        None => TResult::Ok,
        Some(d) if d >= 1 => TResult::Ok,
        Some(d) if d <= -3 => TResult::Fumble,
        Some(_) => TResult::Fail,
    };
    if raw.versus_won == Some(false) {
        res = TResult::Fail;
    }
    if matches!(c.check, TalkCheck::Persuade(_) | TalkCheck::Consent) {
        res = if raw.pending {
            TResult::Pending
        } else if raw.agreed == Some(true) {
            TResult::Agreed
        } else if rec.is_some() {
            TResult::Refused
        } else {
            TResult::Ok
        };
    }
    if c.check == TalkCheck::Contact {
        res = if raw.unwanted {
            TResult::Unwanted
        } else {
            TResult::Ok
        };
    }
    if f.cls == TCls::Greet && rec.is_some_and(|r| r.ignores) {
        res = TResult::Snub;
    }
    if v.hollow {
        res = TResult::Hollow;
    }
    let reached = match rec {
        None => true,
        Some(r) => perceived(&c, r.hears, r.sees, r.dist_m),
    };
    if !reached && c.sound.is_some() {
        res = TResult::Unheard;
    }
    let mut eff = vec![SocEffect::Time {
        who: me,
        seconds: secs,
    }];
    // Ties.
    if reached && res != TResult::Pending {
        let pick = match res {
            TResult::Ok | TResult::Agreed => Some(OutKind::Ok),
            TResult::Fail | TResult::Refused | TResult::Hollow => Some(OutKind::Fail),
            TResult::Fumble => Some(if c.ties.iter().any(|(k, _)| *k == OutKind::Fumble) {
                OutKind::Fumble
            } else {
                OutKind::Fail
            }),
            TResult::Unwanted => Some(OutKind::Unwanted),
            TResult::Snub => Some(OutKind::Snub),
            _ => None,
        };
        if let Some(r) = rec {
            let mut rows: Vec<(TieAxis, i32)> = Vec::new();
            if let Some(p) = pick {
                if let Some((_, t)) = c.ties.iter().find(|(k, _)| *k == p) {
                    rows.extend_from_slice(t);
                } else if p == OutKind::Fail && res != TResult::Hollow {
                    // [NEW] FAIL_TIES_SHARE: a failure without its own row moves half of the ok row.
                    if let Some((_, t)) = c.ties.iter().find(|(k, _)| *k == OutKind::Ok) {
                        rows.extend(
                            t.iter().filter(|(_, d)| *d < 0).map(|(a, d)| {
                                (*a, (f64::from(*d) * FAIL_TIES_SHARE).round() as i32)
                            }),
                        );
                    }
                }
            }
            if let Some((_, t)) = c.ties.iter().find(|(k, _)| *k == OutKind::At) {
                rows.extend_from_slice(t);
            }
            for (axis, d) in rows {
                if d == 0 {
                    continue;
                }
                // Snub: the actor's own respect toward the one who ignored them drops.
                if res == TResult::Snub {
                    eff.push(SocEffect::Tie {
                        who: Ent::Actor(me),
                        toward: r.id,
                        axis,
                        delta: d,
                    });
                } else {
                    eff.push(SocEffect::Tie {
                        who: Ent::Actor(r.id),
                        toward: me,
                        axis,
                        delta: d,
                    });
                }
            }
        }
        if !c.audience.is_empty() && matches!(res, TResult::Ok) {
            let mut aud: Vec<&TWitness> = x
                .audience
                .iter()
                .filter(|w| Some(w.id) != f.recipient && w.id != me)
                .collect();
            aud.sort_by_key(|w| w.id);
            for w in aud {
                if perceived(&c, w.hears, w.sees, 3.0) {
                    for (axis, d) in c.audience {
                        eff.push(SocEffect::Tie {
                            who: Ent::Actor(w.id),
                            toward: me,
                            axis: *axis,
                            delta: *d,
                        });
                    }
                }
            }
        }
    }
    // Mood.
    if let Some(m) = c.mood {
        if matches!(
            res,
            TResult::Ok | TResult::Fail | TResult::Fumble | TResult::Agreed | TResult::Refused
        ) {
            eff.push(SocEffect::Mood {
                who: Ent::Actor(me),
                axis: MoodAxis::Pleasure,
                delta: m,
            });
        }
    }
    if let (Some(m), Some(r)) = (c.mood_recipient, rec) {
        if res == TResult::Ok && reached {
            eff.push(SocEffect::Mood {
                who: Ent::Actor(r.id),
                axis: MoodAxis::Pleasure,
                delta: m,
            });
        }
    }
    // Records.
    if let Some(kind) = c.record {
        if res != TResult::Hollow
            && res != TResult::Unheard
            && !matches!(res, TResult::Refused)
            && !(matches!(c.check, TalkCheck::Persuade(_) | TalkCheck::Consent)
                && res == TResult::Fail)
        {
            let mut rec_out: Option<SocialRecord> = None;
            match f.cls {
                TCls::Accept | TCls::Refuse | TCls::Obey => {
                    if let Some(p) = &x.pending {
                        if f.cls == TCls::Accept {
                            let mut k = p.proposal.unwrap_or(RecordKind::Accept);
                            if k == RecordKind::Marriage && !x.rite {
                                k = RecordKind::Betrothal;
                            }
                            let mut r = SocialRecord::new(k, p.from, Some(me));
                            r.topic = p.topic.clone();
                            r.answer_to = Some(p.id);
                            rec_out = Some(r);
                        } else {
                            let mut r = SocialRecord::new(kind, me, Some(p.from));
                            r.answer_to = Some(p.id);
                            rec_out = Some(r);
                        }
                    }
                }
                _ => {
                    let mut r = SocialRecord::new(kind, me, f.recipient);
                    r.topic = f.topic.clone();
                    r.amount = f.amount;
                    r.about = f.about.clone();
                    if res == TResult::Pending {
                        r.proposal = Some(kind);
                        r.kind = RecordKind::Proposal;
                    } else {
                        if r.kind == RecordKind::Marriage && !x.rite {
                            r.kind = RecordKind::Betrothal;
                        }
                        if matches!(r.kind, RecordKind::Verdict | RecordKind::Testimony) {
                            r.sound = Some(res == TResult::Ok);
                        }
                    }
                    rec_out = Some(r);
                }
            }
            if let Some(r) = rec_out {
                let creditor = r.to.map_or(Ent::Actor(me), Ent::Actor);
                match r.kind {
                    RecordKind::Oath
                    | RecordKind::Deal
                    | RecordKind::Truce
                    | RecordKind::Hire
                    | RecordKind::Marriage => {
                        eff.push(SocEffect::Obligation {
                            kind: format!("society.{}", r.kind.key()),
                            debtor: Ent::Actor(r.by),
                            creditor,
                            good: r.topic.clone(),
                            amount: r.amount.unwrap_or(0),
                            due_min: None,
                        });
                    }
                    _ => eff.push(SocEffect::State {
                        who: Ent::Actor(r.by),
                        key: format!("society.{}", r.kind.key()),
                        on: true,
                        vals: Vals::new(),
                    }),
                }
                if matches!(
                    r.kind,
                    RecordKind::Testimony
                        | RecordKind::Verdict
                        | RecordKind::Oath
                        | RecordKind::Exile
                ) {
                    let mut who: Vec<ActorId> = x
                        .audience
                        .iter()
                        .filter(|w| perceived(&c, w.hears, w.sees, 3.0))
                        .map(|w| w.id)
                        .collect();
                    if let Some(rr) = rec {
                        who.push(rr.id);
                    }
                    who.sort();
                    who.dedup();
                    for w in who {
                        let mut vs = Vals::new();
                        if let Some(t) = &r.topic {
                            vs.insert("topic".into(), Val::Text(t.clone()));
                        }
                        if let Some(a) = &r.about {
                            vs.insert("about".into(), Val::Ent(a.clone()));
                        }
                        eff.push(SocEffect::Known {
                            who: w,
                            key: format!("said.{me}.{}", r.kind.key()),
                            vals: vs,
                        });
                    }
                }
                eff.push(SocEffect::Record(r));
            }
        }
    }
    // Traces.
    let mut traces = Vec::new();
    if let Some((kind, both)) = c.trace {
        if matches!(
            res,
            TResult::Ok | TResult::Unwanted | TResult::Fail | TResult::Fumble
        ) {
            let fade = trace_fade_min(kind);
            traces.push(Trace {
                place: x.place,
                kind: kind.into(),
                on: Some(Ent::Actor(me)),
                by: me,
                fade_min: fade,
                strength: 0.5,
                meaning: None,
            });
            if both {
                if let Some(r) = f.recipient {
                    traces.push(Trace {
                        place: x.place,
                        kind: kind.into(),
                        on: Some(Ent::Actor(r)),
                        by: me,
                        fade_min: fade,
                        strength: 0.5,
                        meaning: None,
                    });
                }
            }
        }
    }
    // Law.
    let mut law = Vec::new();
    if reached || f.recipient.is_none() {
        if let Some(e) = law_event(f, x, v.hollow, res == TResult::Unwanted) {
            law.push(e);
        }
    }
    let mut sig = Signature {
        sight: if c.sight {
            Some(SightKind::Figure)
        } else {
            None
        },
        sound: c.sound.map(str::to_string),
        volume: c.volume,
        ..Signature::default()
    };
    if v.beast {
        sig.sound = Some("animal_voice".into());
        sig.sight = Some(SightKind::Figure);
    }
    sig.threat = matches!(f.cls, TCls::Threaten | TCls::Challenge);
    let process = proc_.then(|| ProcessState {
        cls: format!("{FAMILY}.{}", f.cls.key()),
        actor: me,
        target: f.recipient.map(Ent::Actor),
        seconds: secs,
        done_m: 0.0,
        total_m: 0.0,
        finished: false,
        passive: false,
    });
    Outcome {
        result: res.key().to_string(),
        effects: eff,
        traces,
        law,
        signature: sig,
        process,
        gaps: Vec::new(),
        seconds: secs,
    }
}

/// The full pipeline.
pub fn run(
    f: &TFrame,
    x: &TFacts,
    phys: &dyn Physics,
    rc: &RollCtx,
) -> Result<(TPlan, Outcome), Refusal<TReason>> {
    let v = judge(f, x);
    if let Some(r) = v.refusal {
        return Err(r);
    }
    let plan = decompose(f, x);
    if matches!(plan, TPlan::Delegate(_)) && !v.beast {
        return Ok((
            plan,
            Outcome {
                result: "delegate".into(),
                seconds: cost(f, x).0,
                ..Outcome::default()
            },
        ));
    }
    let raw = roll(f, x, phys, rc);
    if let Some(g) = raw.gap.clone() {
        return Ok((
            plan,
            Outcome {
                result: "gap".into(),
                gaps: vec![g],
                ..Outcome::default()
            },
        ));
    }
    let o = outcome(f, x, &v, &raw);
    Ok((plan, o))
}

/// [NEW] Qualify law events: insult/disobedience are misdemeanours, striking/theft/trespass offences,
/// wounding/confinement/abduction/robbery/torture crimes, killing grave; self-defence and lawful order
/// lower one step; acts of war against the enemy are not qualified.
pub fn qualify_all(events: &[LawEvent], witnesses: &[ActorId]) -> Vec<Qualified> {
    let steps = ["none", "misdemeanour", "offence", "crime", "grave"];
    events
        .iter()
        .filter(|e| !e.at_war)
        .map(|e| {
            let mut s: i32 = match e.kind {
                Offence::Insulted | Offence::Disobeyed => 1,
                Offence::Struck | Offence::Stole | Offence::Trespass | Offence::Damaged => 2,
                Offence::Wounded
                | Offence::Confined
                | Offence::Abducted
                | Offence::Robbed
                | Offence::Tortured => 3,
                Offence::Killed => 4,
            };
            if e.self_defence || e.order {
                s -= 1;
            }
            let mut w = witnesses.to_vec();
            w.sort();
            w.dedup();
            Qualified {
                event: e.clone(),
                step: steps[s.clamp(0, 4) as usize].to_string(),
                witnesses: w,
            }
        })
        .collect()
}
