use super::*;

/// The class table (classes.json).
pub fn class(cls: TCls) -> TClass {
    use OutKind as O;
    use TCls as C;
    use TNeed as N;
    let mut c = tbase(cls);
    let del = |c: &mut TClass,
               verb: &'static str,
               args: &'static [(&'static str, &'static str)],
               w: f64| {
        c.delegate = Some((verb, args));
        c.work_s = w;
        c.check = TalkCheck::Delegate;
        c.needs = &[N::Conscious];
    };
    match cls {
        C::Say => {
            del(&mut c, "say", &[], 5.0);
            c.speech_act = Some(SpeechAct::Statement);
        }
        C::Ask => {
            del(&mut c, "say", &[("mode", "question")], 5.0);
            c.speech_act = Some(SpeechAct::Question);
        }
        C::Answer => {
            del(&mut c, "say", &[("mode", "answer")], 5.0);
            c.speech_act = Some(SpeechAct::Answer);
        }
        C::Whisper => {
            del(&mut c, "say", &[("volume", "whisper")], 6.0);
            c.volume = Some(Volume::Whisper);
            c.speech_act = Some(SpeechAct::Statement);
        }
        C::Shout => {
            del(&mut c, "say", &[("volume", "shout")], 3.0);
            c.volume = Some(Volume::Shout);
            c.beast = Some(Prim::EmitSound);
            c.speech_act = Some(SpeechAct::Call);
        }
        C::Call => {
            del(&mut c, "say", &[("volume", "loud"), ("mode", "call")], 3.0);
            c.volume = Some(Volume::Loud);
            c.beast = Some(Prim::EmitSound);
            c.speech_act = Some(SpeechAct::Call);
        }
        C::Meet => {
            del(&mut c, "acquaint", &[], 30.0);
            c.speech_act = Some(SpeechAct::Greeting);
        }
        C::Lie => {
            del(&mut c, "lie", &[], 8.0);
            c.speech_act = Some(SpeechAct::Statement);
        }
        C::Gesture => {
            del(&mut c, "gesture", &[], 2.0);
            c.sound = None;
            c.sight = true;
            c.plan = &[Prim::Gesture];
        }
        C::Nod | C::Point | C::Sign => {
            del(&mut c, cls.key(), &[], 1.0);
            c.sound = None;
            c.sight = true;
            c.plan = &[Prim::Gesture];
        }
        C::Order => {
            del(&mut c, "order", &[], 4.0);
            c.plan = &[Prim::Command];
            c.speech_act = Some(SpeechAct::Order);
        }
        C::Promise => {
            del(&mut c, "promise", &[], 10.0);
            c.speech_act = Some(SpeechAct::Promise);
        }
        C::Greet | C::Farewell => {
            c.needs = &[N::Conscious, N::Recipient, N::SeesRecipient];
            c.work_s = if cls == C::Greet { 3.0 } else { 4.0 };
            c.ties = if cls == C::Greet {
                &[(O::Ok, &[(CL, 1)]), (O::Snub, &[(RE, -2)])]
            } else {
                &[(O::Ok, &[(CL, 1)])]
            };
            c.beast = Some(Prim::Posture);
            c.offer = TOffer::PersonNear;
            c.sight = true;
            c.speech_act = Some(if cls == C::Greet {
                SpeechAct::Greeting
            } else {
                SpeechAct::Farewell
            });
        }
        C::Thank => {
            c.ties = &[(O::Ok, &[(CL, 2), (TR, 1)])];
            c.speech_act = Some(SpeechAct::Agreement);
        }
        C::Bow => {
            c.needs = &[N::Conscious, N::Move];
            c.ties = &[(O::Ok, &[(RE, 2)])];
            c.beast = Some(Prim::Posture);
            c.offer = TOffer::PersonNear;
            c.sound = None;
            c.sight = true;
            c.plan = &[Prim::Posture, Prim::Express];
        }
        C::Hug | C::Kiss => {
            c.needs = if cls == C::Hug {
                &[N::Conscious, N::Arms, N::Move, N::Recipient, N::Contact]
            } else {
                &[N::Conscious, N::Face, N::Move, N::Recipient, N::Contact]
            };
            c.work_s = if cls == C::Hug { 6.0 } else { 3.0 };
            c.met = Met::Hands;
            c.check = TalkCheck::Contact;
            c.ties = if cls == C::Hug {
                &[
                    (O::Ok, &[(CL, 4), (TR, 1)]),
                    (O::Unwanted, &[(CL, -4), (GR, 4)]),
                ]
            } else {
                &[(O::Ok, &[(CL, 5)]), (O::Unwanted, &[(CL, -6), (GR, 6)])]
            };
            c.trace = Some(("scent_transfer", true));
            c.beast = if cls == C::Hug {
                Some(Prim::Groom)
            } else {
                None
            };
            c.offence_unwanted = if cls == C::Kiss {
                Some(Offence::Insulted)
            } else {
                None
            };
            c.offer = TOffer::KinOrClose;
            c.sound = None;
            c.sight = true;
            c.plan = &[Prim::MoveSelf, Prim::BodyContact, Prim::Release];
        }
        C::Laugh => {
            c.needs = &[N::Conscious, N::Air];
            c.work_s = 4.0;
            c.ties = &[(O::At, &[(GR, 3), (RE, -1)])];
            c.mood = Some(4);
            c.sound = Some("laugh");
            c.plan = &[Prim::EmitSound, Prim::Express];
        }
        C::Cry => {
            c.needs = &[N::Conscious];
            c.work_s = 90.0;
            c.met = Met::Rest;
            c.mood = Some(3);
            c.trace = Some(("tear_marks", false));
            c.offer = TOffer::Grieved;
            c.sound = Some("sob");
            c.plan = &[Prim::Express, Prim::EmitSound];
        }
        C::Silence => {
            c.work_s = 30.0;
            c.ties = &[(O::Ok, &[(CL, -2), (GR, 2)])];
            c.sound = None;
            c.sight = true;
            c.plan = &[Prim::Wait];
        }
        C::Request => {
            c.needs = &[N::Conscious, N::Speech, N::Air, N::Recipient];
            c.work_s = 20.0;
            c.check = TalkCheck::Persuade(30);
            c.ties = &[(O::Ok, &[(CL, 1)])];
            c.record = Some(RecordKind::Request);
            c.offer = TOffer::PersonNear;
            c.speech_act = Some(SpeechAct::Request);
        }
        C::Oath => {
            c.needs = &[N::Conscious, N::Speech, N::Air];
            c.work_s = 20.0;
            c.ties = &[(O::Ok, &[(TR, 4)])];
            c.record = Some(RecordKind::Oath);
            c.plan = &[Prim::Declare, Prim::Bind];
            c.speech_act = Some(SpeechAct::Promise);
        }
        C::Permit | C::Forbid => {
            c.ties = if cls == C::Permit {
                &[(O::Ok, &[(CL, 1)])]
            } else {
                &[(O::Ok, &[(CL, -1)])]
            };
            c.record = Some(if cls == C::Permit {
                RecordKind::Permit
            } else {
                RecordKind::Ban
            });
            c.authority = true;
            c.offer = TOffer::Authority;
            c.plan = &[Prim::Permit];
            c.speech_act = Some(if cls == C::Permit {
                SpeechAct::Agreement
            } else {
                SpeechAct::Refusal
            });
        }
        C::Flatter => {
            c.needs = &[N::Conscious, N::Speech, N::Air, N::Recipient];
            c.work_s = 15.0;
            c.check =
                TalkCheck::Opposed(SkillId::PERSUASION, SkillId::INSIGHT, Difficulty::Average);
            c.ties = &[
                (O::Ok, &[(CL, 3)]),
                (O::Fail, &[(TR, -2)]),
                (O::Fumble, &[(TR, -4), (RE, -3)]),
            ];
            c.speech_act = Some(SpeechAct::Statement);
        }
        C::Comfort => {
            c.work_s = 60.0;
            c.check = TalkCheck::Skill(SkillId::PERSUASION, Difficulty::Easy);
            c.ties = &[(O::Ok, &[(CL, 3), (TR, 1)])];
            c.mood_recipient = Some(5);
            c.plan = &[Prim::Say, Prim::BodyContact];
            c.speech_act = Some(SpeechAct::Statement);
        }
        C::Insult => {
            c.work_s = 4.0;
            c.ties = &[(O::Ok, &[(CL, -6), (GR, 8), (RE, -2)])];
            c.audience = &[(RE, -1)];
            c.offence = Some(Offence::Insulted);
            c.speech_act = Some(SpeechAct::Insult);
        }
        C::Threaten => {
            c.work_s = 5.0;
            c.check =
                TalkCheck::Opposed(SkillId::PERSUASION, SkillId::COMPOSURE, Difficulty::Average);
            c.ties = &[
                (O::Ok, &[(FE, 10), (CL, -4), (GR, 4)]),
                (O::Fail, &[(GR, 4), (RE, -2)]),
            ];
            c.beast = Some(Prim::Posture);
            c.sight = true;
            c.speech_act = Some(SpeechAct::Threat);
        }
        C::Reconcile => {
            c.work_s = 120.0;
            c.check = TalkCheck::Persuade(40);
            c.ties = &[(O::Ok, &[(CL, 4), (GR, -10), (TR, 2)])];
            c.record = Some(RecordKind::Truce);
            c.speech_act = Some(SpeechAct::Plea);
        }
        C::Apologize => {
            c.work_s = 15.0;
            c.check = TalkCheck::Persuade(20);
            c.ties = &[(O::Ok, &[(GR, -6), (CL, 1)]), (O::Fail, &[(RE, -1)])];
            c.speech_act = Some(SpeechAct::Plea);
        }
        C::Testify => {
            c.needs = &[N::Conscious, N::Speech, N::Air];
            c.work_s = 300.0;
            c.check = TalkCheck::Skill(SkillId::PERSUASION, Difficulty::Average);
            c.ties = &[(O::At, &[(GR, 6)])];
            c.record = Some(RecordKind::Testimony);
            c.plan = &[Prim::Declare];
            c.speech_act = Some(SpeechAct::Statement);
        }
        C::Judge => {
            c.needs = &[N::Conscious, N::Speech];
            c.work_s = 1800.0;
            c.met = Met::Sedentary;
            c.check = TalkCheck::Skill(SkillId::INSIGHT, Difficulty::Hard);
            c.ties = &[(O::At, &[(RE, 2)])];
            c.record = Some(RecordKind::Verdict);
            c.authority = true;
            c.offer = TOffer::Authority;
            c.plan = &[Prim::Perceive, Prim::Declare];
            c.speech_act = Some(SpeechAct::Statement);
        }
        C::Marry => {
            c.work_s = 60.0;
            c.check = TalkCheck::Consent;
            c.ties = &[(O::Ok, &[(CL, 10), (TR, 5)]), (O::Fail, &[(CL, -2)])];
            c.record = Some(RecordKind::Marriage);
            c.plan = &[Prim::Say, Prim::Rite, Prim::Bind];
            c.speech_act = Some(SpeechAct::Request);
        }
        C::Hire => {
            c.work_s = 300.0;
            c.check = TalkCheck::Consent;
            c.ties = &[(O::Ok, &[(TR, 2)])];
            c.record = Some(RecordKind::Hire);
            c.plan = &[Prim::Say, Prim::Bind];
            c.speech_act = Some(SpeechAct::Request);
        }
        C::Dismiss => {
            c.work_s = 60.0;
            c.ties = &[(O::Ok, &[(CL, -4), (GR, 6)])];
            c.record = Some(RecordKind::Dismiss);
            c.authority = true;
            c.offer = TOffer::Employs;
            c.plan = &[Prim::Declare];
            c.speech_act = Some(SpeechAct::Order);
        }
        C::Exile => {
            c.work_s = 30.0;
            c.ties = &[(O::Ok, &[(CL, -10), (GR, 15), (FE, 4)])];
            c.record = Some(RecordKind::Exile);
            c.authority = true;
            c.offence_no_authority = Some(Offence::Insulted);
            c.offer = TOffer::Authority;
            c.plan = &[Prim::Declare, Prim::Command];
            c.speech_act = Some(SpeechAct::Order);
        }
        C::Negotiate => {
            c.needs = &[N::Conscious, N::Speech, N::Recipient];
            c.work_s = 600.0;
            c.check = TalkCheck::Consent;
            c.ties = &[(O::Ok, &[(TR, 3)])];
            c.record = Some(RecordKind::Deal);
            // They agree; nothing changes hands yet, so there is no 'exchange' step (s13 7).
            c.plan = &[Prim::Say, Prim::Bind];
            c.speech_act = Some(SpeechAct::Request);
        }
        C::Challenge => {
            c.work_s = 10.0;
            c.check = TalkCheck::Consent;
            c.ties = &[(O::Ok, &[(RE, 2), (GR, 2)])];
            c.record = Some(RecordKind::Duel);
            c.speech_act = Some(SpeechAct::Threat);
        }
        C::Sing => {
            c.needs = &[N::Conscious, N::Voice, N::Air];
            c.work_s = 120.0;
            c.check = TalkCheck::Skill(SkillId::COMPOSURE, Difficulty::Easy);
            c.ties = &[(O::Ok, &[(CL, 1)])];
            c.mood = Some(3);
            c.sound = Some("song");
            c.beast = Some(Prim::EmitSound);
            c.plan = &[Prim::EmitSound, Prim::Express];
        }
        C::Obey | C::Refuse | C::Accept => {
            c.needs = &[N::Conscious];
            c.work_s = if cls == C::Obey { 1.0 } else { 2.0 };
            c.ties = match cls {
                C::Obey => &[(O::Ok, &[(TR, 1)])],
                C::Refuse => &[(O::Ok, &[(CL, -1)])],
                _ => &[(O::Ok, &[(CL, 2), (TR, 1)])],
            };
            c.record = Some(match cls {
                C::Obey => RecordKind::Obey,
                C::Refuse => RecordKind::Refuse,
                _ => RecordKind::Accept,
            });
            c.offence_on_order = if cls == C::Refuse {
                Some(Offence::Disobeyed)
            } else {
                None
            };
            c.offer = TOffer::PendingToMe;
            c.speech_act = Some(match cls {
                C::Refuse => SpeechAct::Refusal,
                _ => SpeechAct::Agreement,
            });
        }
    }
    c
}

/// Fade minutes of a talk trace: a scent carried over lasts until washing, the others dry [unverified].
pub(crate) fn trace_fade_min(kind: &str) -> f64 {
    if kind == "scent_transfer" {
        720.0
    } else {
        60.0
    }
}

/// Whether the class is wordy (needs a language).
pub fn wordy(c: &TClass) -> bool {
    c.plan.iter().any(|p| {
        matches!(
            p,
            Prim::Say | Prim::Command | Prim::Declare | Prim::Bind | Prim::Permit
        )
    })
}

pub(in super::super) fn yes() -> bool {
    true
}

impl TActor {
    pub fn person(id: ActorId) -> TActor {
        TActor {
            id,
            conscious: true,
            speech: Some(1.0),
            voice: true,
            air: true,
            hands_free: 2,
            arms: 2,
            mobile: true,
            mouth: true,
            speaks: true,
            held: Vec::new(),
            reach_m: None,
        }
    }
}

pub(in super::super) fn full() -> Understand {
    Understand::Full
}

impl TRecipient {
    pub fn near(id: ActorId) -> TRecipient {
        TRecipient {
            id,
            present: true,
            dist_m: 1.0,
            hears: Some(HearLevel::Words),
            sees: true,
            seen: true,
            understands: Understand::Full,
            agent: false,
            close: 0,
            trust: 0,
            conscious: true,
            alive: true,
            ignores: false,
            kin: false,
            employed: false,
        }
    }
}

pub(in super::super) fn onef() -> f64 {
    1.0
}

impl TFacts {
    pub fn new(actor: TActor) -> TFacts {
        TFacts {
            actor,
            recipient: None,
            audience: Vec::new(),
            authority: None,
            pending: None,
            rite: false,
            pace: 1.0,
            step_s: 6.0,
            place: None,
            grieved: false,
        }
    }
}

impl TFrame {
    pub fn new(cls: TCls, actor: ActorId, recipient: Option<ActorId>) -> TFrame {
        TFrame {
            cls,
            actor,
            recipient,
            instrument: None,
            topic: None,
            about: None,
            amount: None,
        }
    }
}

pub fn decompose(f: &TFrame, x: &TFacts) -> TPlan {
    let c = class(f.cls);
    if !x.actor.speaks {
        if let Some(b) = c.beast {
            return TPlan::Plan(vec![b]);
        }
    }
    if let Some((verb, args)) = c.delegate {
        let mut d = Delegate::new(
            Subsystem::Speech,
            verb,
            f.recipient.map(Ent::Actor),
            if f.recipient.is_some() {
                TargetKind::Person
            } else {
                TargetKind::None
            },
        );
        for (k, v) in args {
            d = d.arg(k, v);
        }
        if let Some(t) = &f.topic {
            d = d.arg("topic", t);
        }
        if let Some(sa) = c.speech_act {
            d = d.arg("act", sa.key());
        }
        return TPlan::Delegate(d);
    }
    TPlan::Plan(c.plan.to_vec())
}

/// [NEW] Phase of a talk primitive: approaching comes before, letting go comes after, the rest is the act.
pub fn phase_of(p: Prim) -> crate::violence::At {
    use crate::violence::At;
    match p {
        Prim::MoveSelf => At::Before,
        Prim::Release => At::After,
        _ => At::During,
    }
}

/// The phased plan of a non-delegated talk act (s13 7.4: hug and kiss run before / during / after, and
/// body_contact binds the recipient as its patient). None for a delegated act. Steps are stably sorted
/// by phase; the beast form is one 'during' step aimed at the recipient.
pub fn phased(f: &TFrame, x: &TFacts) -> Option<Vec<TStep>> {
    use we_contracts::scales::Role;
    let prims = match decompose(f, x) {
        TPlan::Delegate(_) => return None,
        TPlan::Plan(p) => p,
    };
    let rec = f.recipient.map(Ent::Actor);
    let mut steps: Vec<TStep> = prims
        .into_iter()
        .map(|prim| {
            let mut roles = Vec::new();
            if let Some(r) = &rec {
                let role = match prim {
                    Prim::MoveSelf => Some(Role::Destination),
                    Prim::Say => Some(Role::Recipient),
                    Prim::BodyContact
                    | Prim::Release
                    | Prim::Groom
                    | Prim::Posture
                    | Prim::Gesture => Some(Role::Patient),
                    _ => Some(Role::Recipient),
                };
                if let Some(role) = role {
                    roles.push((role, r.clone()));
                }
            }
            TStep {
                prim,
                at: phase_of(prim),
                roles,
            }
        })
        .collect();
    steps.sort_by_key(|s| s.at);
    Some(steps)
}

impl ReasonKey for TReason {
    fn key(&self) -> &'static str {
        TReason::key(*self)
    }
    fn coarse(&self) -> RefuseReason {
        use TReason as R;
        match self {
            R::Unconscious => RefuseReason::BodyDown,
            R::NotForKind => RefuseReason::SpeciesCannot,
            R::NoAir | R::NoWords | R::NoVoice | R::NoFace => RefuseReason::BodyHurt,
            R::NoHands | R::NoArms => RefuseReason::BodyNoHands,
            R::CannotMove => RefuseReason::BodyPosture,
            R::NoSuchThing => RefuseReason::ThingNotHeld,
            R::NoRecipient => RefuseReason::ThingNone,
            R::NotSeen => RefuseReason::ThingNotSeen,
            R::TooFar => RefuseReason::ThingNoReach,
        }
    }
}

impl TVerdict {
    pub fn ok(&self) -> bool {
        self.refusal.is_none()
    }
}
