//! The knowledge class table with METs, builders of facts and frames, refusal reasons, mark surfaces and tools, and the judge.

use super::*;

/// The class table.
pub fn class(cls: KCls) -> KClass {
    use KCls as C;
    use KNeed as N;
    let k = |needs: &'static [KNeed],
             check: KCheck,
             work_s: f64,
             unit: KUnit,
             met: KMet,
             offer: KOffer,
             beast: bool| KClass {
        cls,
        delegate: None,
        needs,
        check,
        work_s,
        unit,
        met,
        offer,
        beast,
        smell_ok: false,
        mark: None,
        verbnet: "",
    };
    let d = |verb: &'static str, work_s: f64, unit: KUnit| KClass {
        cls,
        delegate: Some(verb),
        needs: &[],
        check: KCheck::Delegate,
        work_s,
        unit,
        met: KMet::Sit,
        offer: KOffer::Never,
        beast: false,
        smell_ok: false,
        mark: None,
        verbnet: "",
    };
    let mut c = match cls {
        C::Read => d("read", 30.0, KUnit::Text),
        C::Write => d("write", 60.0, KUnit::Fixed),
        C::Teach => k(
            &[N::Awake, N::Speech, N::SkillTopic, N::Pupil],
            KCheck::None,
            600.0,
            KUnit::Session,
            KMet::Stand,
            KOffer::PersonNear,
            false,
        ),
        C::TestSelf => d("check", 30.0, KUnit::Fixed),
        C::CopyText => k(
            &[
                N::Awake,
                N::Sight,
                N::Light,
                N::Hands,
                N::Fine,
                N::Patient,
                N::PatientSeen,
                N::TextPatient,
                N::LiterateWrite,
                N::LangRead,
                N::ToolWriting,
                N::SurfaceWritable,
            ],
            KCheck::Skill(SkillId::CRAFT, Difficulty::Easy),
            600.0,
            KUnit::Text,
            KMet::Sit,
            KOffer::TextNear,
            false,
        ),
        C::ReadAloud => k(
            &[
                N::Awake,
                N::Sight,
                N::Light,
                N::Speech,
                N::Patient,
                N::PatientSeen,
                N::TextPatient,
                N::LiterateRead,
                N::LangRead,
            ],
            KCheck::None,
            90.0,
            KUnit::Text,
            KMet::Stand,
            KOffer::TextNear,
            false,
        ),
        C::DrawSign => k(
            &[N::Awake, N::Hands, N::MarkTool, N::SurfaceMark],
            KCheck::None,
            30.0,
            KUnit::Fixed,
            KMet::Hands,
            KOffer::SurfaceNear,
            false,
        ),
        C::DrawMap => k(
            &[
                N::Awake,
                N::Sight,
                N::Hands,
                N::Fine,
                N::PlacesKnown,
                N::MarkTool,
                N::SurfaceMark,
            ],
            KCheck::Skill(AT, Difficulty::Average),
            900.0,
            KUnit::Fixed,
            KMet::Sit,
            KOffer::SurfaceNear,
            false,
        ),
        C::DrawPicture => k(
            &[
                N::Awake,
                N::Sight,
                N::Hands,
                N::Fine,
                N::MarkTool,
                N::SurfaceMark,
            ],
            KCheck::Skill(SkillId::CRAFT, Difficulty::Average),
            600.0,
            KUnit::Fixed,
            KMet::Sit,
            KOffer::SurfaceNear,
            false,
        ),
        C::Count => k(
            &[N::Awake, N::Patient, N::PatientSeen, N::Group],
            KCheck::Skill(AT, Difficulty::Routine),
            1.5,
            KUnit::Count,
            KMet::Stand,
            KOffer::GroupNear,
            false,
        ),
        C::Reckon => k(
            &[N::Awake],
            KCheck::Skill(AT, Difficulty::Average),
            60.0,
            KUnit::Fixed,
            KMet::Sit,
            KOffer::Never,
            false,
        ),
        C::Measure => k(
            &[
                N::Awake,
                N::Patient,
                N::PatientSeen,
                N::PatientReach,
                N::Measurable,
            ],
            KCheck::Skill(AT, Difficulty::Easy),
            20.0,
            KUnit::Fixed,
            KMet::Stand,
            KOffer::ThingNear,
            false,
        ),
        C::Weigh => k(
            &[
                N::Awake,
                N::Hands,
                N::Patient,
                N::PatientSeen,
                N::PatientReach,
                N::LiftPatient,
            ],
            KCheck::Skill(AT, Difficulty::Average),
            15.0,
            KUnit::Fixed,
            KMet::Hands,
            KOffer::HeldThing,
            false,
        ),
        C::TallyDays => k(
            &[N::Awake],
            KCheck::Skill(AT, Difficulty::Routine),
            20.0,
            KUnit::Fixed,
            KMet::Hands,
            KOffer::Always,
            false,
        ),
        C::Observe => k(
            &[N::Awake],
            KCheck::Skill(AT, Difficulty::Average),
            300.0,
            KUnit::Session,
            KMet::Stand,
            KOffer::Always,
            true,
        ),
        C::Memorize => k(
            &[N::Awake],
            KCheck::Skill(AT, Difficulty::Easy),
            120.0,
            KUnit::Session,
            KMet::Sit,
            KOffer::Always,
            true,
        ),
        C::Recall => k(
            &[N::Awake],
            KCheck::Skill(AT, Difficulty::Easy),
            10.0,
            KUnit::Fixed,
            KMet::Sit,
            KOffer::Never,
            true,
        ),
        C::StudyThing => k(
            &[N::Awake, N::Patient, N::PatientSeen, N::PatientReach],
            KCheck::Skill(AT, Difficulty::Easy),
            60.0,
            KUnit::Fixed,
            KMet::Stand,
            KOffer::ThingNear,
            true,
        ),
        C::StudyTrace => k(
            &[N::Awake, N::TracesHere],
            KCheck::Skill(AT, Difficulty::Hard),
            120.0,
            KUnit::Fixed,
            KMet::Stand,
            KOffer::TraceHere,
            true,
        ),
        C::Learn => k(
            &[N::Awake, N::SkillTopic, N::TeacherOrText],
            KCheck::Topic(Difficulty::Average),
            1800.0,
            KUnit::Session,
            KMet::Stand,
            KOffer::PersonNear,
            false,
        ),
        C::Practice => k(
            &[N::Awake, N::SkillTopic],
            KCheck::Topic(Difficulty::Easy),
            1800.0,
            KUnit::Session,
            KMet::Topic,
            KOffer::SkillKnown,
            true,
        ),
        C::Verify => k(
            &[N::Awake, N::Patient, N::PatientSeen, N::PatientReach],
            KCheck::Skill(AT, Difficulty::Routine),
            30.0,
            KUnit::Fixed,
            KMet::Stand,
            KOffer::ThingNear,
            false,
        ),
        C::Translate => k(
            &[N::Awake, N::SayOrText, N::TwoLangs],
            KCheck::Skill(SkillId::INSIGHT, Difficulty::Average),
            60.0,
            KUnit::Text,
            KMet::Stand,
            KOffer::TextNear,
            false,
        ),
        C::Orient => k(
            &[N::Awake, N::Outdoor],
            KCheck::Skill(AT, Difficulty::Average),
            60.0,
            KUnit::Fixed,
            KMet::Stand,
            KOffer::Outdoor,
            true,
        ),
        C::Forecast => k(
            &[N::Awake, N::Outdoor],
            KCheck::Skill(AT, Difficulty::Hard),
            60.0,
            KUnit::Fixed,
            KMet::Stand,
            KOffer::Outdoor,
            false,
        ),
        C::TimeBySky => k(
            &[N::Awake, N::Sight, N::Outdoor, N::Sky],
            KCheck::Skill(AT, Difficulty::Easy),
            20.0,
            KUnit::Fixed,
            KMet::Stand,
            KOffer::Outdoor,
            false,
        ),
    };
    c.smell_ok = matches!(cls, C::Observe | C::StudyTrace);
    c.mark = match cls {
        C::DrawSign => Some("mark"),
        C::DrawMap => Some("map"),
        C::DrawPicture => Some("picture"),
        C::TallyDays => Some("notch"),
        _ => None,
    };
    c.verbnet = match cls {
        C::Read | C::ReadAloud => "learn-14",
        C::Write | C::CopyText => "scribble-25.2",
        C::DrawSign | C::DrawMap | C::DrawPicture => "create-26.4",
        C::Count | C::Reckon | C::Measure | C::Weigh => "assessment-34.1",
        C::Observe | C::StudyThing | C::StudyTrace | C::Verify => "inspect-35.3",
        C::Memorize | C::Recall => "memorize-14.2",
        C::Learn | C::Practice | C::Teach | C::TestSelf => "learn-14",
        _ => "estimate-34.2",
    };
    c
}

/// MET of practising a skill.
pub fn skill_met(s: SkillId) -> Met {
    match s {
        SkillId::MELEE | SkillId::WRESTLING | SkillId::DODGE | SkillId::PARRY => Met::Fight,
        SkillId::STEALTH | SkillId::ATHLETICS => Met::Walk,
        SkillId::CLIMBING => Met::Dig,
        SkillId::LOCKPICKING | SkillId::SURGERY | SkillId::CRAFT => Met::Hands,
        SkillId::INSIGHT | SkillId::COMPOSURE => Met::Sedentary,
        _ => Met::Stand,
    }
}

/// MET of a class (practice: of its skill).
pub fn met_of(c: &KClass, topic: Option<SkillId>) -> Met {
    match c.met {
        KMet::Walk => Met::Walk,
        KMet::Stand => Met::Stand,
        KMet::Hands => Met::Hands,
        KMet::Sit => Met::Sedentary,
        KMet::Topic => topic.map_or(Met::Stand, skill_met),
    }
}

impl KEnt {
    pub fn thing() -> KEnt {
        KEnt {
            kind: KKind::Thing,
            props: BTreeSet::new(),
            seen: true,
            reach: true,
            held: false,
            mass_kg: None,
            size_m: None,
            dist_m: None,
            count: None,
            moving: false,
            state: None,
            spec: None,
            lang: None,
            chars: None,
            owner: None,
            mine: true,
            written: false,
            marks: Vec::new(),
        }
    }

    #[must_use]
    pub fn prop(mut self, p: KProp) -> KEnt {
        self.props.insert(p);
        self
    }

    pub(super) fn has(&self, p: KProp) -> bool {
        self.props.contains(&p)
    }

    pub(super) fn is_text(&self) -> bool {
        self.has(KProp::Text) || self.chars.is_some()
    }
}

impl KMind {
    pub(super) fn level(&self, lang: &str) -> Option<LangLevel> {
        if lang == self.native {
            return Some(LangLevel::Native);
        }
        self.langs
            .as_ref()
            .and_then(|ls| ls.iter().find(|(l, _)| l == lang).map(|(_, v)| *v))
    }
}

impl KFacts {
    pub fn human(actor: ActorId) -> KFacts {
        KFacts {
            actor,
            species: KSpecies {
                hands: Some(2),
                fine: Some(true),
                speech: Some(true),
                beast: false,
                nose: false,
            },
            body: KBody {
                conscious: true,
                asleep: false,
                free_hands: 2,
                tempo: 1.0,
                cold_hands: false,
                hurt_hands: false,
                lift_kg: Some(40.0),
                vision: Some(1.0),
            },
            entities: BTreeMap::new(),
            place: KPlace {
                id: None,
                surfaces: BTreeSet::new(),
                lux_ok: Some(true),
                indoors: false,
            },
            skills: BTreeMap::new(),
            mind: KMind {
                literacy: Some(Some(3)),
                langs: None,
                native: "l0".into(),
                ..KMind::default()
            },
            sky: Some(KSky {
                sun: true,
                stars: false,
                cloud: 0.0,
            }),
            traces: Vec::new(),
            recipient: None,
            audience: Vec::new(),
            truth: KTruth {
                forecast: Trend::Same,
                day_frac: 0.5,
                dest_dir: None,
                days: 0,
            },
            step_s: 6.0,
        }
    }

    pub fn with(mut self, id: Ent, e: KEnt) -> KFacts {
        self.entities.insert(id, e);
        self
    }

    pub(super) fn literacy(&self) -> Option<Option<u8>> {
        self.mind.literacy
    }
}

impl KFrame {
    pub fn new(cls: KCls, actor: ActorId) -> KFrame {
        KFrame {
            cls,
            actor,
            patient: None,
            instrument: None,
            destination: None,
            recipient: None,
            topic: None,
            amount_s: None,
            manner: None,
        }
    }

    #[must_use]
    pub fn patient(mut self, e: Ent) -> KFrame {
        self.patient = Some(e);
        self
    }

    #[must_use]
    pub fn topic(mut self, t: &str) -> KFrame {
        self.topic = Some(t.to_string());
        self
    }

    pub(super) fn topic_skill(&self) -> Option<SkillId> {
        self.topic.as_deref().and_then(SkillId::builtin_by_name)
    }
}

impl ReasonKey for KReason {
    fn key(&self) -> &'static str {
        KReason::key(*self)
    }
    fn coarse(&self) -> RefuseReason {
        use KReason as R;
        match self {
            R::BodyDown => RefuseReason::BodyDown,
            R::Blind | R::NotSeen => RefuseReason::ThingNotSeen,
            R::Dark => RefuseReason::PlaceDark,
            R::SpeciesCannot | R::NoWriting => RefuseReason::SpeciesCannot,
            R::NoHands => RefuseReason::BodyNoHands,
            R::Hurt => RefuseReason::BodyHurt,
            R::Weak => RefuseReason::BodyWeak,
            R::ThingNone
            | R::NothingKnown
            | R::NoTraces
            | R::NoTeacher
            | R::NoPupil
            | R::NoWords => RefuseReason::ThingNone,
            R::NoReach => RefuseReason::ThingNoReach,
            R::NoTool => RefuseReason::ThingNoTool,
            R::NoMaterial => RefuseReason::ThingNoMaterial,
            R::Indoors | R::NoSky => RefuseReason::PlaceNoRoom,
            _ => RefuseReason::ThingUnfit,
        }
    }
}

impl MarkSurface {
    pub fn kind(&self) -> SurfaceKind {
        match self {
            MarkSurface::Thing(_, k) | MarkSurface::Place(k) => *k,
        }
    }
}

impl KVerdict {
    pub fn ok(&self) -> bool {
        self.refusal.is_none()
    }

    pub(super) fn no(r: KReason, attempt: bool) -> KVerdict {
        KVerdict {
            refusal: Some(Refusal::new(r, attempt)),
            delegate: None,
            bind: BTreeMap::new(),
            surface: None,
            quals: Vec::new(),
        }
    }
}

pub(super) fn surface_of(e: &KEnt) -> Option<SurfaceKind> {
    if e.has(KProp::Writable) {
        Some(SurfaceKind::Paper)
    } else if e.has(KProp::Notchable) {
        Some(SurfaceKind::Wood)
    } else if e.has(KProp::Hard) {
        Some(SurfaceKind::Stone)
    } else if e.has(KProp::Wall) {
        Some(SurfaceKind::Wall)
    } else {
        None
    }
}

/// Tools fitting a surface; None = a finger will do.
pub(super) fn tool_fits(s: SurfaceKind, t: &KEnt) -> bool {
    match s {
        SurfaceKind::Paper => t.has(KProp::Writing),
        SurfaceKind::Wood | SurfaceKind::Stone => t.has(KProp::Sharp) || t.has(KProp::Writing),
        SurfaceKind::Wall => t.has(KProp::Writing) || t.has(KProp::Sharp),
        SurfaceKind::Ground | SurfaceKind::Sand | SurfaceKind::Snow => true,
    }
}

/// Reachable things sorted: held first, then id order.
pub(super) fn reachable(x: &KFacts) -> Vec<(&Ent, &KEnt)> {
    let mut v: Vec<(&Ent, &KEnt)> = x
        .entities
        .iter()
        .filter(|(_, e)| e.reach || e.held)
        .collect();
    v.sort_by_key(|(_, e)| !e.held);
    v
}

/// \[NEW\] The level of the skill the frame names in a skill sheet; a skill that is not in it is 0.
fn topic_level(f: &KFrame, skills: &BTreeMap<SkillId, u8>) -> u8 {
    f.topic_skill()
        .and_then(|s| skills.get(&s).copied())
        .unwrap_or(0)
}

/// \[NEW\] Whether a teacher is not enough above a pupil to teach him the skill of the frame.
fn teacher_weak(
    f: &KFrame,
    teacher: &BTreeMap<SkillId, u8>,
    pupil: &BTreeMap<SkillId, u8>,
) -> bool {
    topic_level(f, teacher) <= topic_level(f, pupil).saturating_add(TEACHER_GAP)
}

/// Judge a frame (needs in data order; first failure wins; binds found roles).
pub fn judge(f: &KFrame, x: &KFacts) -> KVerdict {
    let c = class(f.cls);
    if let Some(verb) = c.delegate {
        let mut d = Delegate::new(
            Subsystem::World,
            verb,
            f.patient.clone(),
            we_contracts::scales::TargetKind::Item,
        );
        if let Some(t) = &f.topic {
            d = d.arg("topic", t);
        }
        return KVerdict {
            refusal: None,
            delegate: Some(d),
            bind: BTreeMap::new(),
            surface: None,
            quals: Vec::new(),
        };
    }
    if x.species.beast && !c.beast {
        return KVerdict::no(KReason::SpeciesCannot, false);
    }
    let mut v = KVerdict {
        refusal: None,
        delegate: None,
        bind: BTreeMap::new(),
        surface: None,
        quals: Vec::new(),
    };
    let pat = f
        .patient
        .as_ref()
        .and_then(|p| x.entities.get(p).map(|e| (p, e)));
    for need in c.needs {
        use KNeed as N;
        let r: Option<(KReason, bool)> = match need {
            N::Awake => (!x.body.conscious || x.body.asleep).then_some((KReason::BodyDown, false)),
            N::Sight => {
                let blind = x.body.vision.is_some_and(|s| s <= 0.0);
                (blind && !(x.species.beast && x.species.nose && c.smell_ok))
                    .then_some((KReason::Blind, false))
            }
            N::Light => (x.place.lux_ok == Some(false)).then_some((KReason::Dark, false)),
            N::Hands => {
                if x.species.hands.is_some_and(|h| h < 1) {
                    Some((KReason::SpeciesCannot, false))
                } else if x.body.free_hands < 1 {
                    Some((KReason::NoHands, false))
                } else {
                    None
                }
            }
            N::Fine => {
                if x.species.fine == Some(false) {
                    Some((KReason::SpeciesCannot, false))
                } else if x.body.hurt_hands {
                    Some((KReason::Hurt, true))
                } else {
                    None
                }
            }
            N::Speech => {
                (x.species.speech == Some(false)).then_some((KReason::SpeciesCannot, false))
            }
            N::LiterateRead => {
                let need = if pat.is_some_and(|(_, e)| e.spec.as_deref() == Some("signboard")) {
                    1
                } else {
                    2
                };
                match x.literacy() {
                    Some(None) => Some((KReason::NoWriting, false)),
                    Some(Some(l)) if l < need => Some((KReason::Illiterate, true)),
                    _ => None,
                }
            }
            N::LiterateWrite => match x.literacy() {
                Some(None) => Some((KReason::NoWriting, false)),
                Some(Some(l)) if l < 3 => Some((KReason::CannotWrite, true)),
                _ => None,
            },
            N::Patient => f.patient.is_none().then_some((KReason::ThingNone, false)),
            N::PatientSeen => pat
                .is_none_or(|(_, e)| !e.seen)
                .then_some((KReason::NotSeen, false)),
            N::PatientReach => pat
                .is_some_and(|(_, e)| {
                    !e.reach && !e.held && !(f.cls == KCls::Measure && e.dist_m.is_some())
                })
                .then_some((KReason::NoReach, false)),
            N::TextPatient => pat
                .is_some_and(|(_, e)| !e.is_text())
                .then_some((KReason::Unfit, false)),
            N::LangRead => {
                let lang = pat.and_then(|(_, e)| e.lang.clone());
                match lang {
                    Some(l) => (!matches!(
                        x.mind.level(&l),
                        Some(LangLevel::Native | LangLevel::Fluent | LangLevel::Daily)
                    ))
                    .then_some((KReason::Foreign, true)),
                    None => None,
                }
            }
            N::ToolWriting => {
                let given = f
                    .instrument
                    .as_ref()
                    .and_then(|i| x.entities.get(i).map(|e| (i, e)))
                    .filter(|(_, e)| e.has(KProp::Writing));
                match given.or_else(|| {
                    reachable(x)
                        .into_iter()
                        .find(|(id, e)| e.has(KProp::Writing) && Some(*id) != f.patient.as_ref())
                }) {
                    Some((id, _)) => {
                        v.bind.insert(Role::Instrument, id.clone());
                        None
                    }
                    None => Some((KReason::NoTool, false)),
                }
            }
            N::SurfaceWritable => {
                let given = f
                    .destination
                    .as_ref()
                    .and_then(|d| x.entities.get(d).map(|e| (d, e)))
                    .filter(|(_, e)| e.has(KProp::Writable) && !e.written);
                let found = given.or_else(|| {
                    reachable(x).into_iter().find(|(id, e)| {
                        e.has(KProp::Writable)
                            && !e.written
                            && !e.is_text()
                            && Some(*id) != f.patient.as_ref()
                            && v.bind.get(&Role::Instrument) != Some(*id)
                    })
                });
                match found {
                    Some((id, _)) => {
                        v.bind.insert(Role::Destination, id.clone());
                        None
                    }
                    None => Some((KReason::NoMaterial, false)),
                }
            }
            N::MarkTool => None, // judged together with SurfaceMark (mark_pair)
            N::SurfaceMark => mark_pair(f, x, &mut v),
            N::Group => pat
                .is_some_and(|(_, e)| e.count.unwrap_or(1) < 1)
                .then_some((KReason::NotGroup, false)),
            N::LiftPatient => {
                if let Some((id, _)) = reachable(x).into_iter().find(|(_, e)| e.has(KProp::Scales))
                {
                    v.bind.insert(Role::Instrument, id.clone());
                    None
                } else {
                    // An unknown mass says nothing about the strength needed: it is the gap of `data_gap`.
                    pat.and_then(|(_, e)| e.mass_kg)
                        .is_some_and(|kg| kg > x.body.lift_kg.unwrap_or(f64::INFINITY))
                        .then_some((KReason::Weak, true))
                }
            }
            N::Measurable => {
                if pat.is_some_and(|(_, e)| e.size_m.is_none() && e.dist_m.is_none()) {
                    Some((KReason::CannotMeasure, true))
                } else {
                    if let Some((id, _)) =
                        reachable(x).into_iter().find(|(_, e)| e.has(KProp::Ruler))
                    {
                        v.bind.insert(Role::Instrument, id.clone());
                    }
                    None
                }
            }
            N::PlacesKnown => x
                .mind
                .places
                .is_empty()
                .then_some((KReason::NothingKnown, true)),
            N::TracesHere => traces_here(f, x)
                .is_empty()
                .then_some((KReason::NoTraces, true)),
            N::Outdoor => x.place.indoors.then_some((KReason::Indoors, false)),
            N::Sky => x
                .sky
                .as_ref()
                .is_some_and(|s| !s.sun && !s.stars)
                .then_some((KReason::NoSky, true)),
            N::TeacherOrText => {
                let teacher = x.recipient.as_ref().filter(|r| r.present && r.seen);
                let text = pat.is_some_and(|(_, e)| e.is_text())
                    && x.literacy().flatten().unwrap_or(0) >= 2;
                match teacher {
                    Some(r) => teacher_weak(f, &r.skills, &x.skills)
                        .then_some((KReason::TeacherWeak, true)),
                    None => (!text).then_some((KReason::NoTeacher, false)),
                }
            }
            N::Pupil => match x
                .recipient
                .as_ref()
                .filter(|r| r.present && r.hears >= Some(HearLevel::Words) && r.id != x.actor)
            {
                None => Some((KReason::NoPupil, false)),
                Some(r) => {
                    teacher_weak(f, &x.skills, &r.skills).then_some((KReason::TeacherWeak, true))
                }
            },
            N::SkillTopic => match f.topic_skill() {
                None => Some((KReason::WhatSkill, false)),
                Some(s) if x.species.beast && !BEAST_SKILLS.contains(&s) => {
                    Some((KReason::SpeciesCannot, false))
                }
                _ => None,
            },
            N::TwoLangs => {
                let (src, dst) = langs_of(f, x);
                let mine = |l: &str| x.mind.level(l).is_some();
                let theirs = |l: &str| {
                    x.recipient
                        .as_ref()
                        .is_none_or(|r| r.native == l || r.langs.iter().any(|(k, _)| k == l))
                };
                (!(mine(&src) && mine(&dst) && theirs(&dst))).then_some((KReason::Foreign, true))
            }
            N::SayOrText => (x.recipient.is_none()
                && f.topic.is_none()
                && !pat.is_some_and(|(_, e)| e.is_text()))
            .then_some((KReason::NoWords, false)),
        };
        if let Some((reason, attempt)) = r {
            return KVerdict::no(reason, attempt);
        }
    }
    // Custom qualifications (not law).
    if let Some((id, e)) = pat {
        if let Some(o) = e.owner.filter(|o| *o != f.actor && !e.mine) {
            if matches!(f.cls, KCls::ReadAloud | KCls::CopyText | KCls::Translate) {
                v.quals.push(CustomQual::PrivateText {
                    owner: o,
                    item: id.clone(),
                });
            }
        }
    }
    if let Some(MarkSurface::Thing(id, _)) = &v.surface {
        if let Some(e) = x.entities.get(id) {
            if let Some(o) = e.owner.filter(|o| *o != f.actor && !e.mine) {
                v.quals.push(CustomQual::MarkOnOther {
                    owner: o,
                    item: id.clone(),
                });
            }
        }
    }
    v
}

pub(super) fn mark_pair(f: &KFrame, x: &KFacts, v: &mut KVerdict) -> Option<(KReason, bool)> {
    // Surface: the given patient (reachable or a wall), else a found writable/notchable thing, else the place.
    let given = f
        .patient
        .as_ref()
        .and_then(|p| x.entities.get(p).map(|e| (p, e)))
        .filter(|(_, e)| (e.reach || e.held || e.has(KProp::Wall)) && surface_of(e).is_some());
    let surface = match given {
        Some((id, e)) => surface_of(e).map(|k| MarkSurface::Thing(id.clone(), k)),
        None => reachable(x)
            .into_iter()
            .find(|(_, e)| e.has(KProp::Writable) || e.has(KProp::Notchable))
            .and_then(|(id, e)| surface_of(e).map(|k| MarkSurface::Thing(id.clone(), k)))
            .or_else(|| {
                [
                    SurfaceKind::Ground,
                    SurfaceKind::Sand,
                    SurfaceKind::Snow,
                    SurfaceKind::Wall,
                ]
                .into_iter()
                .find(|s| x.place.surfaces.contains(s))
                .map(MarkSurface::Place)
            }),
    };
    let Some(surface) = surface else {
        return Some((KReason::NoMaterial, false));
    };
    let k = surface.kind();
    let finger = matches!(
        k,
        SurfaceKind::Ground | SurfaceKind::Sand | SurfaceKind::Snow
    );
    let surf_id = match &surface {
        MarkSurface::Thing(id, _) => Some(id.clone()),
        MarkSurface::Place(_) => None,
    };
    let tool = f
        .instrument
        .as_ref()
        .and_then(|i| x.entities.get(i).map(|e| (i, e)))
        .filter(|(_, e)| tool_fits(k, e) && (e.has(KProp::Writing) || e.has(KProp::Sharp)))
        .or_else(|| {
            reachable(x).into_iter().find(|(id, e)| {
                Some(*id) != surf_id.as_ref()
                    && (e.has(KProp::Writing) || e.has(KProp::Sharp))
                    && tool_fits(k, e)
            })
        });
    match tool {
        Some((id, _)) => {
            v.bind.insert(Role::Instrument, id.clone());
        }
        None if finger => {}
        None => return Some((KReason::NoTool, false)),
    }
    if let Some(id) = &surf_id {
        v.bind.insert(Role::Destination, id.clone());
    }
    v.surface = Some(surface);
    None
}
