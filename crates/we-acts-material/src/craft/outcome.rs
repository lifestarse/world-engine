use super::*;

impl CraftGrade {
    pub fn of(d: Degree) -> CraftGrade {
        match d.value() {
            v if v >= 2 => CraftGrade::Great,
            1 => CraftGrade::Done,
            -1 | 0 => CraftGrade::Partial,
            -2 => CraftGrade::Spoiled,
            -3 => CraftGrade::Wounded,
            _ => CraftGrade::Impossible,
        }
    }

    pub fn grade(self) -> Grade {
        match self {
            CraftGrade::Great => Grade::Good,
            CraftGrade::Done => Grade::Good,
            CraftGrade::Partial => Grade::Poor,
            CraftGrade::Spoiled => Grade::Spoil,
            CraftGrade::Wounded => Grade::Harm,
            CraftGrade::Impossible => Grade::Impossible,
        }
    }

    pub fn good(self) -> bool {
        matches!(self, CraftGrade::Great | CraftGrade::Done)
    }
}

pub(in super::super) fn small_use(t: &CraftThing, kg_base: f64) -> f64 {
    t.mass_kg.min(0.01_f64.max(0.05 * kg_base))
}

pub(in super::super) fn part_effects(
    e: &mut Vec<MatEffect>,
    p: &CraftThing,
    share: f64,
    quality: &str,
    place: Option<EntityId>,
) {
    let d = data();
    let total: f64 = p.parts.values().sum();
    e.push(MatEffect::Consumed {
        thing: p.id.clone(),
        kg: None,
        count: None,
    });
    if total <= 0.0 {
        return;
    }
    for (mat, kg_part) in &p.parts {
        let Some(word) = d.things.part_word.get(mat) else {
            continue;
        };
        let kg = p.mass_kg * kg_part / total * share;
        if kg >= d.actions.tempo.part_min_kg {
            let mut m = MadeThing::new(word, kg);
            m.tags = vec![format!("mat:{mat}"), format!("quality:{quality}")];
            m.from = vec![p.id.clone()];
            m.at = place.clone();
            e.push(MatEffect::Made(m));
        }
    }
}

/// outcome(ruling, degree) (s12 3.3.2): the effects of one roll.
pub fn outcome(
    r: &CraftRuling,
    degree: Degree,
    facts: &CraftFacts,
) -> (CraftGrade, Vec<MatEffect>) {
    let d = data();
    let g = CraftGrade::of(degree);
    let me = facts.actor.id;
    let Some(c) = d.actions.classes.get(&r.class) else {
        return (g, Vec::new());
    };
    let mut e: Vec<MatEffect> = Vec::new();
    if matches!(g, CraftGrade::Impossible | CraftGrade::Partial) {
        return (g, e);
    }
    e.push(MatEffect::Time {
        who: me,
        seconds: r.seconds,
    });
    let patient = r.patient.as_ref().and_then(|p| facts.thing(p));
    let recipe = r.recipe.as_ref().and_then(|k| d.recipes.get(k));
    let quality = if g == CraftGrade::Great {
        "fine"
    } else {
        "plain"
    };
    let place = facts.place.id.clone();
    let substance = r.substance.as_ref().and_then(|s| facts.thing(s));
    let thread = r.thread.as_ref().and_then(|s| facts.thing(s));
    let patient_kg = patient.map_or(0.0, |p| p.mass_kg);
    if g.good() {
        match r.effect {
            EffectKind::Make => {
                let mut used = 0.0;
                for (id, kg) in &r.inputs {
                    e.push(MatEffect::Consumed {
                        thing: id.clone(),
                        kg: Some(*kg),
                        count: None,
                    });
                    used += kg;
                }
                if let Some(rc) = recipe {
                    let key = r.recipe.clone().unwrap_or_default();
                    let mass = rc.mass_kg.unwrap_or(0.0);
                    let mut m = MadeThing::new(rc.spec.as_deref().unwrap_or(&key), mass);
                    m.count = r.amount;
                    let mat = if rc.mat_from_input {
                        r.inputs
                            .first()
                            .and_then(|(i, _)| facts.thing(i))
                            .map(|t| t.mat.clone())
                    } else {
                        None
                    };
                    m.tags = vec![
                        format!("kind:{}", rc.kind),
                        format!("size:{}", rc.size),
                        format!("quality:{quality}"),
                    ];
                    if let Some(mat) = mat {
                        m.tags.push(format!("mat:{mat}"));
                    }
                    if d.things
                        .things
                        .get(&key)
                        .is_some_and(|t| t.form == "ware_raw")
                        || key.starts_with("raw_")
                    {
                        m.tags.push("mark:raw".into());
                    }
                    m.at = if rc.at.as_deref() == Some("place") {
                        place.clone()
                    } else {
                        None
                    };
                    m.from = r.inputs.iter().map(|(i, _)| i.clone()).collect();
                    m.owner = Some(me);
                    e.push(MatEffect::Made(m));
                    if let Some(t) = &c.trace {
                        let kg = (used - mass * f64::from(r.amount)).max(0.0);
                        e.push(MatEffect::Trace {
                            place: place.clone(),
                            kind: t.clone(),
                            sense: Sense::Sight,
                            fade_h: TRACE_BASE_H * (1.0 + kg),
                            by: me,
                        });
                    }
                }
                if let Some(s) = substance {
                    e.push(MatEffect::Consumed {
                        thing: s.id.clone(),
                        kg: Some(small_use(s, patient_kg)),
                        count: None,
                    });
                }
            }
            EffectKind::Transform => {
                if let (Some(p), Some(rc)) = (patient, recipe) {
                    e.push(MatEffect::Consumed {
                        thing: p.id.clone(),
                        kg: None,
                        count: None,
                    });
                    let key = r.recipe.clone().unwrap_or_default();
                    let mut m = MadeThing::new(
                        rc.spec.as_deref().unwrap_or(&key),
                        p.mass_kg * rc.yield_.unwrap_or(1.0),
                    );
                    m.tags = vec![format!("kind:{}", rc.kind), format!("quality:{quality}")];
                    m.at = if p.in_hand { None } else { place.clone() };
                    m.from = vec![p.id.clone()];
                    m.owner = p.owner.or(Some(me));
                    e.push(MatEffect::Made(m));
                    if let Some(s) = substance {
                        e.push(MatEffect::Consumed {
                            thing: s.id.clone(),
                            kg: Some(small_use(s, p.mass_kg)),
                            count: None,
                        });
                    }
                }
            }
            EffectKind::Split => {
                if let Some(p) = patient {
                    let lost = p.mass_kg * c.waste.unwrap_or(0.02);
                    let half = (p.mass_kg - lost) / 2.0;
                    e.push(MatEffect::Num {
                        entity: p.id.clone(),
                        key: "mass_kg".into(),
                        value: half,
                    });
                    let mut m = MadeThing::new(&p.word, half);
                    m.tags = std::iter::once(format!("mat:{}", p.mat))
                        .chain(p.marks.iter().map(|k| format!("mark:{k}")))
                        .collect();
                    m.from = vec![p.id.clone()];
                    m.owner = p.owner;
                    e.push(MatEffect::Made(m));
                    if let Some(t) = &c.trace {
                        e.push(MatEffect::Trace {
                            place: place.clone(),
                            kind: t.clone(),
                            sense: Sense::Sight,
                            fade_h: TRACE_BASE_H * (1.0 + lost),
                            by: me,
                        });
                    }
                }
            }
            EffectKind::Mark => {
                if let Some(p) = patient {
                    let mark = c.mark.clone().unwrap_or_else(|| r.class.clone());
                    e.push(MatEffect::State {
                        entity: p.id.clone(),
                        key: format!("mark:{mark}"),
                        value: quality.into(),
                    });
                    if let Some(w) = c.waste {
                        e.push(MatEffect::Num {
                            entity: p.id.clone(),
                            key: "mass_kg".into(),
                            value: p.mass_kg * (1.0 - w),
                        });
                    }
                    if r.class == "dye" {
                        e.push(MatEffect::State {
                            entity: p.id.clone(),
                            key: "state".into(),
                            value: "wet".into(),
                        });
                    }
                    if let Some(s) = substance {
                        e.push(MatEffect::Consumed {
                            thing: s.id.clone(),
                            kg: Some(small_use(s, p.mass_kg)),
                            count: None,
                        });
                    }
                    if let Some(t) = &c.trace {
                        e.push(MatEffect::Trace {
                            place: place.clone(),
                            kind: t.clone(),
                            sense: Sense::Sight,
                            fade_h: TRACE_BASE_H,
                            by: me,
                        });
                    }
                }
            }
            EffectKind::Join => {
                if let Some(p) = patient {
                    let mark = c.mark.clone().unwrap_or_else(|| "sewn".into());
                    let with = r.second.as_ref().map(ent_key).unwrap_or_default();
                    e.push(MatEffect::State {
                        entity: p.id.clone(),
                        key: format!("mark:{mark}"),
                        value: format!("with:{with}"),
                    });
                    if let Some(s) = &r.second {
                        e.push(MatEffect::State {
                            entity: s.clone(),
                            key: format!("mark:{mark}"),
                            value: format!("with:{}", ent_key(&p.id)),
                        });
                    }
                    for t in thread.into_iter().chain(substance) {
                        e.push(MatEffect::Consumed {
                            thing: t.id.clone(),
                            kg: Some(small_use(t, p.mass_kg)),
                            count: None,
                        });
                    }
                }
            }
            EffectKind::Repair => {
                if let Some(p) = patient {
                    e.push(MatEffect::State {
                        entity: p.id.clone(),
                        key: "state".into(),
                        value: "whole".into(),
                    });
                    e.push(MatEffect::State {
                        entity: p.id.clone(),
                        key: "mark:mended".into(),
                        value: quality.into(),
                    });
                    for t in thread.into_iter().chain(substance) {
                        e.push(MatEffect::Consumed {
                            thing: t.id.clone(),
                            kg: Some(small_use(t, p.mass_kg)),
                            count: None,
                        });
                    }
                    if let Some(t) = &c.trace {
                        e.push(MatEffect::Trace {
                            place: place.clone(),
                            kind: t.clone(),
                            sense: Sense::Sight,
                            fade_h: TRACE_BASE_H,
                            by: me,
                        });
                    }
                }
            }
            EffectKind::Dismantle => {
                if let Some(p) = patient {
                    part_effects(&mut e, p, 1.0, quality, place.clone());
                }
            }
        }
    } else {
        match r.effect {
            EffectKind::Make => {
                for (id, kg) in &r.inputs {
                    e.push(MatEffect::Consumed {
                        thing: id.clone(),
                        kg: Some(kg * SPOIL_SHARE),
                        count: None,
                    });
                }
            }
            EffectKind::Dismantle => {
                if let Some(p) = patient {
                    part_effects(&mut e, p, 0.5, "poor", place.clone());
                }
            }
            _ => {
                if let Some(p) = patient {
                    e.push(MatEffect::State {
                        entity: p.id.clone(),
                        key: "state".into(),
                        value: "broken".into(),
                    });
                    e.push(MatEffect::State {
                        entity: p.id.clone(),
                        key: "mark:spoiled".into(),
                        value: String::new(),
                    });
                }
            }
        }
        if g == CraftGrade::Wounded {
            if let Some(inj) = &c.injury {
                e.push(MatEffect::Wound {
                    who: EntityId::Actor(me),
                    kind: inj.clone(),
                    part: "hand".into(),
                    sev: 1,
                    cause: r.class.clone(),
                });
            }
        }
    }
    for q in &r.quals {
        e.push(MatEffect::Qual(q.clone()));
    }
    (g, e)
}

impl CraftProcess {
    pub fn start(r: CraftRuling) -> CraftProcess {
        CraftProcess {
            need_s: r.seconds,
            passive_s: r.passive_s,
            ruling: r,
            done_s: 0.0,
            waited_s: 0.0,
            phase: ProcPhase::Active,
            rolls: 0,
        }
    }

    /// work(dt): returns the seconds spent.
    pub fn work(&mut self, dt: f64) -> f64 {
        if self.phase == ProcPhase::Paused {
            self.phase = ProcPhase::Active;
        }
        if self.phase != ProcPhase::Active {
            return 0.0;
        }
        let spent = dt.max(0.0).min(self.need_s - self.done_s);
        self.done_s += spent;
        if self.done_s >= self.need_s {
            self.phase = ProcPhase::Roll;
        }
        spent
    }

    pub fn pause(&mut self) {
        if self.phase == ProcPhase::Active {
            self.phase = ProcPhase::Paused;
        }
    }

    /// finish(outcome): good with passive -> Waiting, else Done; partial -> extend.
    pub fn finish(&mut self, g: CraftGrade) {
        if g == CraftGrade::Partial {
            self.extend();
            return;
        }
        self.phase = if g.good() && self.passive_s > 0.0 {
            ProcPhase::Waiting
        } else {
            ProcPhase::Done
        };
        self.rolls += 1;
    }

    /// extend() (partial success): need_s *= 1.25, back to Active.
    pub fn extend(&mut self) {
        self.need_s *= PARTIAL_EXTRA;
        self.phase = ProcPhase::Active;
        self.rolls += 1;
    }

    pub fn wait(&mut self, dt: f64) {
        if self.phase != ProcPhase::Waiting {
            return;
        }
        self.waited_s = self.passive_s.min(self.waited_s + dt.max(0.0));
        if self.waited_s >= self.passive_s {
            self.phase = ProcPhase::Done;
        }
    }

    pub fn left_s(&self) -> f64 {
        match self.phase {
            ProcPhase::Active | ProcPhase::Paused => self.need_s - self.done_s,
            _ => self.passive_s - self.waited_s,
        }
    }
}

/// offer (s12 3.3.2): processes 0, repairs 1, recipes 2, marks of held things 3; dedupe; take n.
pub fn offer(facts: &CraftFacts, procs: &[CraftProcess], n: usize) -> Vec<CraftOption> {
    let mut out: Vec<CraftOption> = Vec::new();
    let push = |rank: u8, f: CraftFrame, out: &mut Vec<CraftOption>| {
        if !out.iter().any(|o| o.frame == f) {
            out.push(CraftOption { rank, frame: f });
        }
    };
    for p in procs
        .iter()
        .filter(|p| matches!(p.phase, ProcPhase::Active | ProcPhase::Paused))
    {
        let mut f = CraftFrame::class(&p.ruling.class);
        f.product = p.ruling.recipe.clone();
        f.patient = p.ruling.patient.clone();
        push(0, f, &mut out);
    }
    // Every broken thing within reach (s12 3.3.2: repairs of held things; all things in the facts are
    // within the actor's reach, in_hand only marks the hand they occupy).
    for t in facts.ordered().into_iter().filter(|t| t.broken) {
        let f = CraftFrame::class("repair").on(t.id.clone());
        if judge(&f, facts).is_ok() {
            push(1, f, &mut out);
        }
    }
    for k in data().recipes.keys() {
        let f = CraftFrame::make(k);
        if judge(&f, facts).is_ok() {
            push(2, f, &mut out);
        }
    }
    for t in facts.ordered().into_iter().filter(|t| t.in_hand) {
        for cls in ["sharpen", "plane", "dye", "polish", "knot", "dismantle"] {
            let f = CraftFrame::class(cls).on(t.id.clone());
            if judge(&f, facts).is_ok() {
                push(3, f, &mut out);
            }
        }
    }
    out.sort_by_key(|o| o.rank);
    out.truncate(n);
    out
}
