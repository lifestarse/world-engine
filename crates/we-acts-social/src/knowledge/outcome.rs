//! Effects and traces of a judged knowledge act, gaps for missing values, forecast trends and the full run.

use super::*;

/// Outcome of a judged knowledge act with degree, done fraction and error shift.
pub fn outcome(
    f: &KFrame,
    x: &KFacts,
    v: &KVerdict,
    degree: Option<i8>,
    fraction: f64,
    shift: i32,
) -> Outcome {
    let c = class(f.cls);
    let g = grade(degree, fraction);
    let okish = matches!(g, KGrade::Ok | KGrade::Rough | KGrade::Wrong);
    let me = f.actor;
    let k = cost(f, x);
    let mut eff = vec![SocEffect::Time {
        who: me,
        seconds: r2(k.seconds * fraction.clamp(0.0, 1.0)),
    }];
    let mut traces = Vec::new();
    let pat = f
        .patient
        .as_ref()
        .and_then(|p| x.entities.get(p).map(|e| (p, e)));
    let est = |scale: Scale, value: f64, src: MemorySource| Estimate {
        scale,
        bucket: bucket(scale, value, shift),
        sure: g,
        source: src,
        exact: None,
    };
    let known = |key: String, vs: Vals| SocEffect::Known {
        who: me,
        key,
        vals: vs,
    };
    if x.species.beast {
        eff.push(known(format!("beast.{}", g.key()), Vals::new()));
    }
    let keep = match g {
        KGrade::Ok => 1.0,
        KGrade::Rough => COPY_KEEP_ROUGH,
        KGrade::Wrong => COPY_KEEP_WRONG,
        KGrade::Partial => fraction,
        KGrade::Fumble => 0.0,
    };
    match f.cls {
        KCls::CopyText => {
            let dest = v.bind.get(&Role::Destination).cloned();
            if g == KGrade::Fumble {
                if let Some(d) = dest {
                    eff.push(SocEffect::State {
                        who: d,
                        key: "spoiled".into(),
                        on: true,
                        vals: Vals::new(),
                    });
                }
            } else {
                let mut vs = vals(vec![("keep", Val::Num(keep))]);
                if let Some((id, e)) = pat {
                    vs.insert("from".into(), Val::Ent(id.clone()));
                    if let Some(s) = &e.spec {
                        vs.insert("spec".into(), Val::Text(s.clone()));
                    }
                    if let Some(l) = &e.lang {
                        vs.insert("lang".into(), Val::Text(l.clone()));
                    }
                }
                eff.push(SocEffect::Made {
                    by: me,
                    spec: "text".into(),
                    on: dest.clone(),
                    vals: vs,
                });
                if let Some(d) = dest {
                    eff.push(SocEffect::State {
                        who: d,
                        key: "written".into(),
                        on: true,
                        vals: Vals::new(),
                    });
                }
            }
        }
        KCls::ReadAloud => {
            if g != KGrade::Fumble {
                let key = pat.map_or("text".to_string(), |(id, _)| {
                    format!("text:{}", id.fact_word())
                });
                let sure = vals(vec![(
                    "grade",
                    Val::Text(if g == KGrade::Ok {
                        "ok".into()
                    } else {
                        "rough".into()
                    }),
                )]);
                // The hearers have it from the reader.
                let mut told = sure.clone();
                told.insert(TOLD_BY.into(), Val::Ent(Ent::Actor(me)));
                for h in x.recipient.iter().chain(x.audience.iter()) {
                    if h.hears.is_none_or(|l| l == HearLevel::Words) {
                        eff.push(SocEffect::Known {
                            who: h.id,
                            key: key.clone(),
                            vals: told.clone(),
                        });
                    }
                }
                eff.push(known(key, sure));
            }
        }
        KCls::DrawSign | KCls::DrawMap | KCls::DrawPicture => {
            let surface = v.surface.clone();
            if g == KGrade::Fumble {
                if let Some(MarkSurface::Thing(id, _)) = &surface {
                    eff.push(SocEffect::State {
                        who: id.clone(),
                        key: "spoiled".into(),
                        on: true,
                        vals: Vals::new(),
                    });
                }
            } else if g != KGrade::Partial {
                let mut places: Vec<PlaceId> =
                    x.mind.places.iter().copied().take(MAP_PLACES_MAX).collect();
                let n = places.len();
                let kept = match g {
                    KGrade::Ok => n,
                    KGrade::Rough => (2 * n).div_ceil(3),
                    _ => n.div_ceil(2),
                };
                places.truncate(kept);
                let mut vs = vals(vec![
                    ("quality", Val::Text(g.key().into())),
                    ("kind", Val::Text(c.mark.unwrap_or("mark").into())),
                ]);
                if let Some(t) = &f.topic {
                    vs.insert("meaning".into(), Val::Text(t.clone()));
                }
                if f.cls == KCls::DrawMap {
                    vs.insert(
                        "places".into(),
                        Val::Ents(places.iter().map(|p| Ent::Place(*p)).collect()),
                    );
                    vs.insert("wrong".into(), Val::Bool(g == KGrade::Wrong));
                }
                let on = match &surface {
                    Some(MarkSurface::Thing(id, _)) => Some(id.clone()),
                    _ => None,
                };
                eff.push(SocEffect::Made {
                    by: me,
                    spec: c.mark.unwrap_or("mark").into(),
                    on: on.clone(),
                    vals: vs,
                });
                if let Some(id) = &on {
                    eff.push(SocEffect::State {
                        who: id.clone(),
                        key: "marked".into(),
                        on: true,
                        vals: Vals::new(),
                    });
                }
                let fade = surface
                    .as_ref()
                    .map_or(TRACE_DEFAULT_FADE_MIN, |s| fade_mark_min(s.kind()));
                traces.push(Trace {
                    place: x.place.id,
                    kind: c.mark.unwrap_or("mark").into(),
                    on,
                    by: me,
                    fade_min: fade,
                    strength: 1.0,
                    meaning: f.topic.clone(),
                });
            }
        }
        KCls::Count => {
            if okish {
                if let Some((id, e)) = pat {
                    let n = e.count.unwrap_or(1);
                    let mut es = est(Scale::Count, f64::from(n), MemorySource::Seen);
                    let exact = ((g == KGrade::Ok
                        && degree.is_none_or(|d| d >= 2)
                        && n <= COUNT_EXACT_MAX)
                        || n <= 3)
                        && shift == 0;
                    if exact {
                        es.exact = Some(n);
                    }
                    eff.push(SocEffect::Estimate {
                        who: me,
                        about: format!("count:{}", id.fact_word()),
                        est: es,
                    });
                }
            }
        }
        KCls::Reckon => {
            if okish {
                eff.push(SocEffect::Known {
                    who: me,
                    key: format!("reckon:{}", f.topic.clone().unwrap_or_default()),
                    vals: vals(vec![
                        ("source", Val::Text("inferred".into())),
                        ("grade", Val::Text(g.key().into())),
                        ("shift", Val::Int(i64::from(shift))),
                    ]),
                });
            }
        }
        KCls::Measure => {
            if okish {
                if let Some((id, e)) = pat {
                    let fine = v.bind.contains_key(&Role::Instrument);
                    let m = e.size_m.or(e.dist_m).unwrap_or(0.0);
                    eff.push(SocEffect::Estimate {
                        who: me,
                        about: format!("length:{}", id.fact_word()),
                        est: est(
                            if fine {
                                Scale::LengthFine
                            } else {
                                Scale::Length
                            },
                            m,
                            MemorySource::Seen,
                        ),
                    });
                }
            }
        }
        KCls::Weigh => {
            if okish {
                // Without a mass there is nothing to estimate: `run` answers the gap before the roll.
                if let Some((id, kg)) = pat.and_then(|(id, e)| e.mass_kg.map(|kg| (id, kg))) {
                    let fine = v.bind.contains_key(&Role::Instrument);
                    eff.push(SocEffect::Estimate {
                        who: me,
                        about: format!("mass:{}", id.fact_word()),
                        est: est(
                            if fine { Scale::MassFine } else { Scale::Mass },
                            kg,
                            MemorySource::Seen,
                        ),
                    });
                }
            }
        }
        KCls::TallyDays => {
            let memory = f.manner.as_deref() == Some("memory");
            match &x.mind.tally {
                None => {
                    eff.push(SocEffect::State {
                        who: Ent::Actor(me),
                        key: "tally".into(),
                        on: true,
                        vals: vals(vec![("notches", Val::Int(1))]),
                    });
                }
                Some(_) if g == KGrade::Fumble => eff.push(SocEffect::State {
                    who: Ent::Actor(me),
                    key: "tally".into(),
                    on: false,
                    vals: Vals::new(),
                }),
                Some(t) => {
                    let add = (1 + if g == KGrade::Wrong { shift } else { 0 }).max(0);
                    let notches = t.notches + add as u32;
                    eff.push(SocEffect::State {
                        who: Ent::Actor(me),
                        key: "tally".into(),
                        on: true,
                        vals: vals(vec![("notches", Val::Int(i64::from(notches)))]),
                    });
                    let mut es = est(Scale::Count, f64::from(notches), MemorySource::Seen);
                    es.bucket = bucket(Scale::Count, f64::from(notches), 0);
                    es.exact = Some(notches);
                    eff.push(SocEffect::Estimate {
                        who: me,
                        about: "tally_days".into(),
                        est: es,
                    });
                }
            }
            if !memory && g != KGrade::Fumble {
                let on = v
                    .surface
                    .as_ref()
                    .and_then(|s| {
                        if let MarkSurface::Thing(id, _) = s {
                            Some(id.clone())
                        } else {
                            None
                        }
                    })
                    .or_else(|| x.mind.tally.as_ref().and_then(|t| t.on.clone()));
                traces.push(Trace {
                    place: x.place.id,
                    kind: "notch".into(),
                    on,
                    by: me,
                    fade_min: fade_mark_min(SurfaceKind::Wood),
                    strength: 0.5,
                    meaning: Some("tally".into()),
                });
            }
        }
        KCls::Observe => {
            if g != KGrade::Partial {
                let att = match g {
                    KGrade::Ok => 1.5,
                    KGrade::Rough => 1.0,
                    KGrade::Wrong => 0.6,
                    _ => 0.25,
                };
                eff.push(SocEffect::Perceive {
                    who: me,
                    attention: att,
                });
                if matches!(g, KGrade::Ok | KGrade::Rough) {
                    if let Some((id, e)) = pat {
                        let mut vs = vals(vec![(
                            "props",
                            Val::Text(
                                e.props
                                    .iter()
                                    .map(|p| p.key())
                                    .collect::<Vec<_>>()
                                    .join(","),
                            ),
                        )]);
                        if let Some(s) = &e.state {
                            vs.insert("state".into(), Val::Text(s.clone()));
                        }
                        eff.push(known(format!("props:{}", id.fact_word()), vs));
                    }
                }
            }
        }
        KCls::Memorize => {
            if (x.mind.recent.unwrap_or(0) > 0 || pat.is_some())
                && matches!(g, KGrade::Ok | KGrade::Rough)
            {
                eff.push(SocEffect::Rehearse {
                    who: me,
                    scope: "scene".into(),
                    share: if g == KGrade::Ok { 1.0 } else { 0.5 },
                });
            }
        }
        KCls::Recall => {
            if x.mind.recall_hits.unwrap_or(1) > 0 && matches!(g, KGrade::Ok | KGrade::Rough) {
                eff.push(SocEffect::Rehearse {
                    who: me,
                    scope: format!("topic:{}", f.topic.clone().unwrap_or_default()),
                    share: if g == KGrade::Ok { 1.0 } else { 0.5 },
                });
            }
        }
        KCls::StudyThing | KCls::Verify => {
            if matches!(g, KGrade::Ok | KGrade::Rough) {
                if let Some((id, e)) = pat {
                    let n = if g == KGrade::Ok { 3 } else { 1 };
                    let props: Vec<&str> = e.props.iter().map(|p| p.key()).take(n).collect();
                    let mut vs = vals(vec![("props", Val::Text(props.join(",")))]);
                    if f.cls == KCls::Verify {
                        if let Some(s) = &e.state {
                            vs.insert("state".into(), Val::Text(s.clone()));
                        }
                        if let Some(cn) = e.count {
                            vs.insert("count".into(), Val::Int(i64::from(cn)));
                        }
                    }
                    eff.push(known(format!("props:{}", id.fact_word()), vs));
                    for m in &e.marks {
                        let mut mv = vals(vec![("kind", Val::Text(m.kind.clone()))]);
                        if let Some(me_) = &m.meaning {
                            mv.insert("meaning".into(), Val::Text(me_.clone()));
                        }
                        if !m.places.is_empty() {
                            mv.insert(
                                "places".into(),
                                Val::Ents(m.places.iter().map(|p| Ent::Place(*p)).collect()),
                            );
                        }
                        eff.push(known(format!("mark:{}", id.fact_word()), mv));
                    }
                }
            }
        }
        KCls::StudyTrace => {
            if matches!(g, KGrade::Ok | KGrade::Rough) {
                if let Some(t) = traces_here(f, x).first() {
                    let mut vs = vals(vec![("kind", Val::Text(t.kind.clone()))]);
                    if g == KGrade::Ok {
                        vs.insert(
                            "freshness".into(),
                            Val::Int(i64::from(freshness(t.age_min, t.fade_min))),
                        );
                        vs.insert(
                            "who".into(),
                            Val::Text(
                                match t.by_kind {
                                    ByKind::Person => "person",
                                    ByKind::Beast => "beast",
                                    ByKind::SelfMade => "self",
                                }
                                .into(),
                            ),
                        );
                        vs.insert("by".into(), Val::Ent(Ent::Actor(t.by)));
                        if let Some(m) = &t.meaning {
                            vs.insert("meaning".into(), Val::Text(m.clone()));
                        }
                        if !t.places.is_empty() {
                            vs.insert(
                                "places".into(),
                                Val::Ents(t.places.iter().map(|p| Ent::Place(*p)).collect()),
                            );
                        }
                    }
                    eff.push(known(format!("trace:{}", t.id), vs));
                }
            }
        }
        KCls::Learn => {
            let s = f.topic_skill();
            let mine = s.and_then(|s| x.skills.get(&s).copied()).unwrap_or(0);
            let teacher = x
                .recipient
                .as_ref()
                .filter(|r| r.present)
                .and_then(|r| s.and_then(|s| r.skills.get(&s).copied()));
            let weak = teacher.is_some_and(|t| t <= mine.saturating_add(TEACHER_GAP));
            if g == KGrade::Ok && !weak {
                if let Some(s) = s {
                    eff.push(SocEffect::SkillMark {
                        who: me,
                        skill: s,
                        marks: 1,
                    });
                    eff.push(known(
                        format!("learned:{}", f.topic.clone().unwrap_or_default()),
                        Vals::new(),
                    ));
                }
            } else if weak {
                eff.push(known("learn.nothing".into(), Vals::new()));
            }
        }
        KCls::Practice => {
            if let Some(s) = f.topic_skill() {
                eff.push(SocEffect::SkillUsed { who: me, skill: s });
                if g == KGrade::Ok {
                    eff.push(SocEffect::SkillMark {
                        who: me,
                        skill: s,
                        marks: 1,
                    });
                }
                if g == KGrade::Fumble && matches!(skill_met(s), Met::Fight | Met::Walk | Met::Dig)
                {
                    eff.push(SocEffect::Wound {
                        who: Ent::Actor(me),
                        wound: WoundFx {
                            part: None,
                            kind: we_contracts::scales::WoundKind::Crush,
                            severity: 1,
                            bleed_ml_min: 0.0,
                            cause: "strain".into(),
                        },
                    });
                }
            }
        }
        KCls::Translate => {
            if okish {
                let about = pat.map_or(format!("said:{me}"), |(id, _)| {
                    format!("text:{}", id.fact_word())
                });
                for h in x.recipient.iter().chain(x.audience.iter()) {
                    eff.push(SocEffect::Known {
                        who: h.id,
                        key: about.clone(),
                        vals: vals(vec![
                            ("distorted", Val::Bool(g == KGrade::Wrong)),
                            (TOLD_BY, Val::Ent(Ent::Actor(me))),
                        ]),
                    });
                }
            }
        }
        KCls::Orient => {
            if okish {
                eff.push(known(
                    "orient".into(),
                    vals(vec![("grade", Val::Text(g.key().into()))]),
                ));
                if let Some(to) = &f.destination {
                    if let Some(dd) = x.truth.dest_dir {
                        eff.push(SocEffect::Estimate {
                            who: me,
                            about: format!("dir:{}", to.fact_word()),
                            est: est(Scale::Compass, f64::from(dd), MemorySource::Inferred),
                        });
                    }
                }
            }
        }
        KCls::Forecast => {
            if okish {
                let i = Trend::ALL
                    .iter()
                    .position(|t| *t == x.truth.forecast)
                    .unwrap_or(0);
                eff.push(SocEffect::Estimate {
                    who: me,
                    about: format!("forecast:{FORECAST_H}h"),
                    est: est(Scale::Trend, i as f64, MemorySource::Inferred),
                });
            }
        }
        KCls::TimeBySky => {
            if okish {
                eff.push(SocEffect::Estimate {
                    who: me,
                    about: "time_of_day".into(),
                    est: est(Scale::DayParts, x.truth.day_frac, MemorySource::Seen),
                });
            }
        }
        KCls::Teach => {
            if let (KGrade::Ok, Some(s), Some(r)) = (g, f.topic_skill(), x.recipient.as_ref()) {
                eff.push(SocEffect::SkillMark {
                    who: r.id,
                    skill: s,
                    marks: 1,
                });
                eff.push(SocEffect::Known {
                    who: r.id,
                    key: format!("learned:{}", f.topic.clone().unwrap_or_default()),
                    vals: Vals::new(),
                });
            }
        }
        KCls::Read | KCls::Write | KCls::TestSelf => {}
    }
    if let Some(s) = check_spec(f, x, v).map(|s| s.skill) {
        if f.cls != KCls::Practice {
            eff.push(SocEffect::SkillUsed { who: me, skill: s });
        }
    }
    let process = k.process.then(|| ProcessState {
        cls: format!("{FAMILY}.{}", f.cls.key()),
        actor: me,
        target: f.patient.clone(),
        seconds: k.seconds,
        done_m: 0.0,
        total_m: 0.0,
        finished: fraction >= 1.0,
        passive: false,
    });
    Outcome {
        result: g.key().to_string(),
        effects: eff,
        traces,
        law: Vec::new(),
        signature: Signature {
            sight: Some(SightKind::Figure),
            ..Signature::default()
        },
        process,
        gaps: Vec::new(),
        seconds: k.seconds,
    }
}

/// The forecast trend of an estimate bucket.
pub fn trend_of(b: u8) -> Trend {
    Trend::ALL[usize::from(b) % Trend::ALL.len()]
}

/// The physical value a judged frame needs and its facts do not carry (s13 1 invariant 7). Measure has
/// a refusal of its own (`KNeed::Measurable`).
pub(super) fn data_gap(f: &KFrame, x: &KFacts) -> Option<Gap> {
    let e = f.patient.as_ref().and_then(|p| x.entities.get(p))?;
    (f.cls == KCls::Weigh && e.mass_kg.is_none()).then(|| Gap::new("mass", &["mass_kg"]))
}

/// The act did nothing, because a value is missing.
pub(super) fn gapped(g: Gap) -> Outcome {
    Outcome {
        result: "gap".into(),
        gaps: vec![g],
        ..Outcome::default()
    }
}

/// Full pipeline: judge, roll through physics, outcome.
pub fn run(
    f: &KFrame,
    x: &KFacts,
    phys: &dyn Physics,
    roll: &RollCtx,
    fraction: f64,
) -> Result<(KVerdict, Outcome), Refusal<KReason>> {
    let v = judge(f, x);
    if let Some(r) = &v.refusal {
        return Err(r.clone());
    }
    if v.delegate.is_some() {
        return Ok((
            v,
            Outcome {
                result: "delegate".into(),
                ..Outcome::default()
            },
        ));
    }
    if let Some(g) = data_gap(f, x) {
        return Ok((v, gapped(g)));
    }
    let degree = match check_spec(f, x, &v) {
        None => None,
        // s13 invariant 7: a missing skill sheet is a Gap, never a guessed roll.
        Some(s) => match phys.check(f.actor, &s, &roll.key("check")) {
            Some(d) => Some(d.value()),
            None => return Ok((v, gapped(Gap::new("sheet", &["skill"])))),
        },
    };
    let shift = shift_of(grade(degree, fraction), phys, roll);
    let o = outcome(f, x, &v, degree, fraction, shift);
    Ok((v, o))
}
