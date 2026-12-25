//! Family talk and society (s13 7): communication and social acts between agents. Speaking forms are
//! delegated to the speech subsystem; greetings, affection, persuasion, threats, oaths, permissions,
//! judgement, marriage, hiring, exile, negotiation, duels and answers to pending proposals are own
//! classes. Typed speech acts, perception-gated delivery, tie deltas, society records, pending
//! proposals answered by agents, and law events (offences as tags). No text is produced: the topic is
//! an opaque token.

use crate::common::*;
use crate::violence::keyed_enum;
use serde::{Deserialize, Serialize};
use we_acts::Prim;
use we_contracts::scales::{HearLevel, RefuseReason, SpeechAct, TargetKind, Understand, Volume};
use we_core::id::ActorId;
use we_core::scale::{Difficulty, SkillId};

pub const FAMILY: &str = "talk_society";

/// Below this closeness a touch is unwanted.
pub const WELCOME_CLOSE: i32 = 20;
/// Contact reach, m.
pub const REACH_M: f64 = 0.8;
pub const MIN_PACE: f64 = 0.25;
pub const SPEECH_PACE_FLOOR: f64 = 0.25;
/// [NEW] s13 11 bug 9: a whisper carries words only this far, m.
pub const WHISPER_M: f64 = 1.0;
/// [NEW] Ties of a failed act are this share of the class's fail row when it has none of its own.
pub const FAIL_TIES_SHARE: f64 = 0.5;

keyed_enum!(
    /// The 45 classes: 14 delegated to speech, 31 own.
    TCls { Say => "say", Ask => "ask", Answer => "answer", Whisper => "whisper", Shout => "shout", Call => "call", Meet => "meet",
        Lie => "lie", Gesture => "gesture", Nod => "nod", Point => "point", Sign => "sign", Order => "order", Promise => "promise",
        Greet => "greet", Farewell => "farewell", Thank => "thank", Bow => "bow", Hug => "hug", Kiss => "kiss", Laugh => "laugh",
        Cry => "cry", Silence => "silence", Request => "request", Oath => "oath", Permit => "permit", Forbid => "forbid",
        Flatter => "flatter", Comfort => "comfort", Insult => "insult", Threaten => "threaten", Reconcile => "reconcile",
        Apologize => "apologize", Testify => "testify", Judge => "judge", Marry => "marry", Hire => "hire", Dismiss => "dismiss",
        Exile => "exile", Negotiate => "negotiate", Challenge => "challenge", Sing => "sing", Obey => "obey", Refuse => "refuse",
        Accept => "accept" });

keyed_enum!(
    /// Society record kinds.
    RecordKind { Request => "request", Oath => "oath", Permit => "permit", Ban => "ban", Truce => "truce", Testimony => "testimony",
        Verdict => "verdict", Marriage => "marriage", Betrothal => "betrothal", Hire => "hire", Dismiss => "dismiss", Exile => "exile",
        Deal => "deal", Duel => "duel", Obey => "obey", Refuse => "refuse", Accept => "accept", Proposal => "proposal" });

keyed_enum!(
    /// Physical needs.
    TNeed { Conscious => "conscious", Speech => "speech", Voice => "voice", Air => "air", Hands => "hands", Arms => "arms", Face => "face",
        Move => "move", Recipient => "recipient", Near => "near", Contact => "contact", SeesRecipient => "sees_recipient" });

keyed_enum!(
    /// Menu filter.
    TOffer { Never => "never", PersonNear => "person_near", PendingToMe => "pending_to_me", Employs => "employs", Authority => "authority",
        Grieved => "grieved", KinOrClose => "kin_or_close" });

keyed_enum!(
    /// Which tie row applies.
    OutKind { Ok => "ok", Fail => "fail", Fumble => "fumble", Snub => "snub", Unwanted => "unwanted", At => "at" });

/// The check of a class.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum TalkCheck {
    None,
    Skill(SkillId, Difficulty),
    Opposed(SkillId, SkillId, Difficulty),
    Persuade(u8),
    Consent,
    Contact,
    Delegate,
}

type Ties = &'static [(TieAxis, i32)];

/// A talk class.
#[derive(Clone, Debug, PartialEq)]
pub struct TClass {
    pub cls: TCls,
    pub delegate: Option<(&'static str, &'static [(&'static str, &'static str)])>,
    pub needs: &'static [TNeed],
    pub work_s: f64,
    pub met: Met,
    pub check: TalkCheck,
    pub sound: Option<&'static str>,
    pub volume: Option<Volume>,
    pub sight: bool,
    pub ties: &'static [(OutKind, Ties)],
    pub audience: Ties,
    pub mood: Option<i32>,
    pub mood_recipient: Option<i32>,
    pub record: Option<RecordKind>,
    pub authority: bool,
    pub offence: Option<Offence>,
    pub offence_unwanted: Option<Offence>,
    pub offence_no_authority: Option<Offence>,
    pub offence_on_order: Option<Offence>,
    /// Trace kind and whether it lands on both.
    pub trace: Option<(&'static str, bool)>,
    /// Beast form of the act.
    pub beast: Option<Prim>,
    pub offer: TOffer,
    pub plan: &'static [Prim],
    pub speech_act: Option<SpeechAct>,
}

fn tbase(cls: TCls) -> TClass {
    TClass {
        cls,
        delegate: None,
        needs: &[TNeed::Conscious, TNeed::Recipient],
        work_s: 3.0,
        met: Met::Stand,
        check: TalkCheck::None,
        sound: Some("speech"),
        volume: Some(Volume::Normal),
        sight: false,
        ties: &[],
        audience: &[],
        mood: None,
        mood_recipient: None,
        record: None,
        authority: false,
        offence: None,
        offence_unwanted: None,
        offence_no_authority: None,
        offence_on_order: None,
        trace: None,
        beast: None,
        offer: TOffer::Never,
        plan: &[Prim::Say],
        speech_act: None,
    }
}

use TieAxis::{Close as CL, Fear as FE, Grudge as GR, Respect as RE, Trust as TR};

/// The class table (classes.json).
pub fn class(cls: TCls) -> TClass {
    use OutKind as O;
    use TCls as C;
    use TNeed as N;
    let mut c = tbase(cls);
    let del = |c: &mut TClass, verb: &'static str, args: &'static [(&'static str, &'static str)], w: f64| {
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
            c.ties = if cls == C::Greet { &[(O::Ok, &[(CL, 1)]), (O::Snub, &[(RE, -2)])] } else { &[(O::Ok, &[(CL, 1)])] };
            c.beast = Some(Prim::Posture);
            c.offer = TOffer::PersonNear;
            c.sight = true;
            c.speech_act = Some(if cls == C::Greet { SpeechAct::Greeting } else { SpeechAct::Farewell });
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
            c.needs = if cls == C::Hug { &[N::Conscious, N::Arms, N::Move, N::Recipient, N::Contact] } else { &[N::Conscious, N::Face, N::Move, N::Recipient, N::Contact] };
            c.work_s = if cls == C::Hug { 6.0 } else { 3.0 };
            c.met = Met::Hands;
            c.check = TalkCheck::Contact;
            c.ties = if cls == C::Hug { &[(O::Ok, &[(CL, 4), (TR, 1)]), (O::Unwanted, &[(CL, -4), (GR, 4)])] } else { &[(O::Ok, &[(CL, 5)]), (O::Unwanted, &[(CL, -6), (GR, 6)])] };
            c.trace = Some(("scent_transfer", true));
            c.beast = if cls == C::Hug { Some(Prim::Groom) } else { None };
            c.offence_unwanted = if cls == C::Kiss { Some(Offence::Insulted) } else { None };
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
            c.ties = if cls == C::Permit { &[(O::Ok, &[(CL, 1)])] } else { &[(O::Ok, &[(CL, -1)])] };
            c.record = Some(if cls == C::Permit { RecordKind::Permit } else { RecordKind::Ban });
            c.authority = true;
            c.offer = TOffer::Authority;
            c.plan = &[Prim::Permit];
            c.speech_act = Some(if cls == C::Permit { SpeechAct::Agreement } else { SpeechAct::Refusal });
        }
        C::Flatter => {
            c.needs = &[N::Conscious, N::Speech, N::Air, N::Recipient];
            c.work_s = 15.0;
            c.check = TalkCheck::Opposed(SkillId::PERSUASION, SkillId::INSIGHT, Difficulty::Average);
            c.ties = &[(O::Ok, &[(CL, 3)]), (O::Fail, &[(TR, -2)]), (O::Fumble, &[(TR, -4), (RE, -3)])];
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
            c.check = TalkCheck::Opposed(SkillId::PERSUASION, SkillId::COMPOSURE, Difficulty::Average);
            c.ties = &[(O::Ok, &[(FE, 10), (CL, -4), (GR, 4)]), (O::Fail, &[(GR, 4), (RE, -2)])];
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
            c.offence_on_order = if cls == C::Refuse { Some(Offence::Disobeyed) } else { None };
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
    c.plan.iter().any(|p| matches!(p, Prim::Say | Prim::Command | Prim::Declare | Prim::Bind | Prim::Permit))
}

// ---------------------------------------------------------------------------------------------
// Facts and frame
// ---------------------------------------------------------------------------------------------

/// The speaking actor.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TActor {
    pub id: ActorId,
    pub conscious: bool,
    /// Body speech ability 0..1 (None = unknown, full).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speech: Option<f64>,
    #[serde(default = "yes")]
    pub voice: bool,
    #[serde(default = "yes")]
    pub air: bool,
    pub hands_free: u8,
    pub arms: u8,
    #[serde(default = "yes")]
    pub mobile: bool,
    #[serde(default = "yes")]
    pub mouth: bool,
    /// The species has a language.
    #[serde(default = "yes")]
    pub speaks: bool,
    #[serde(default)]
    pub held: Vec<Ent>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reach_m: Option<f64>,
}

fn yes() -> bool {
    true
}

impl TActor {
    pub fn person(id: ActorId) -> TActor {
        TActor { id, conscious: true, speech: Some(1.0), voice: true, air: true, hands_free: 2, arms: 2, mobile: true, mouth: true, speaks: true, held: Vec::new(), reach_m: None }
    }
}

/// The recipient as the actor perceives them.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TRecipient {
    pub id: ActorId,
    pub present: bool,
    pub dist_m: f64,
    /// None = unknown (assumed to reach).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hears: Option<HearLevel>,
    #[serde(default = "yes")]
    pub sees: bool,
    /// The actor sees the recipient.
    #[serde(default = "yes")]
    pub seen: bool,
    #[serde(default = "full")]
    pub understands: Understand,
    /// Has its own will in the scene: answers itself (proposal).
    #[serde(default)]
    pub agent: bool,
    /// Recipient's tie toward the actor.
    #[serde(default)]
    pub close: i32,
    #[serde(default)]
    pub trust: i32,
    #[serde(default = "yes")]
    pub conscious: bool,
    #[serde(default = "yes")]
    pub alive: bool,
    /// [NEW] The recipient ignores a greeting (their utility): snub.
    #[serde(default)]
    pub ignores: bool,
    /// Kin of the actor.
    #[serde(default)]
    pub kin: bool,
    /// Employed by the actor.
    #[serde(default)]
    pub employed: bool,
}

fn full() -> Understand {
    Understand::Full
}

impl TRecipient {
    pub fn near(id: ActorId) -> TRecipient {
        TRecipient { id, present: true, dist_m: 1.0, hears: Some(HearLevel::Words), sees: true, seen: true, understands: Understand::Full, agent: false, close: 0, trust: 0, conscious: true, alive: true, ignores: false, kin: false, employed: false }
    }
}

/// An audience member.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TWitness {
    pub id: ActorId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hears: Option<HearLevel>,
    #[serde(default)]
    pub sees: bool,
}

/// A pending item addressed to the actor (an order, a proposal).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Pending {
    pub id: u64,
    /// The class that created it (order, marry, hire ...).
    pub cls: TCls,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proposal: Option<RecordKind>,
    pub from: ActorId,
    pub to: ActorId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub topic: Option<String>,
    #[serde(default)]
    pub authority: bool,
}

/// Talk facts.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TFacts {
    pub actor: TActor,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recipient: Option<TRecipient>,
    #[serde(default)]
    pub audience: Vec<TWitness>,
    /// None = unknown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub authority: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending: Option<Pending>,
    /// A custom rite can be performed here.
    #[serde(default)]
    pub rite: bool,
    #[serde(default = "onef")]
    pub pace: f64,
    pub step_s: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<we_core::id::PlaceId>,
    /// The actor grieves (menu).
    #[serde(default)]
    pub grieved: bool,
}

fn onef() -> f64 {
    1.0
}

impl TFacts {
    pub fn new(actor: TActor) -> TFacts {
        TFacts { actor, recipient: None, audience: Vec::new(), authority: None, pending: None, rite: false, pace: 1.0, step_s: 6.0, place: None, grieved: false }
    }
}

/// A talk frame.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TFrame {
    pub cls: TCls,
    pub actor: ActorId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recipient: Option<ActorId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instrument: Option<Ent>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub topic: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub about: Option<Ent>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub amount: Option<u32>,
}

impl TFrame {
    pub fn new(cls: TCls, actor: ActorId, recipient: Option<ActorId>) -> TFrame {
        TFrame { cls, actor, recipient, instrument: None, topic: None, about: None, amount: None }
    }
}

// ---------------------------------------------------------------------------------------------
// Plan and judge (s13 7.3.1)
// ---------------------------------------------------------------------------------------------

/// Plan of a talk act: a delegate, or primitive steps (beast mode replaces them by one primitive).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TPlan {
    Plan(Vec<Prim>),
    Delegate(Delegate),
}

pub fn decompose(f: &TFrame, x: &TFacts) -> TPlan {
    let c = class(f.cls);
    if !x.actor.speaks {
        if let Some(b) = c.beast {
            return TPlan::Plan(vec![b]);
        }
    }
    if let Some((verb, args)) = c.delegate {
        let mut d = Delegate::new(Subsystem::Speech, verb, f.recipient.map(Ent::Actor), if f.recipient.is_some() { TargetKind::Person } else { TargetKind::None });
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

/// One phased, bound step of a talk plan.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TStep {
    pub prim: Prim,
    pub at: crate::violence::At,
    /// Role bindings of the step (recipient-directed primitives bind the recipient).
    pub roles: Vec<(we_contracts::scales::Role, Ent)>,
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
                    Prim::BodyContact | Prim::Release | Prim::Groom | Prim::Posture | Prim::Gesture => Some(Role::Patient),
                    _ => Some(Role::Recipient),
                };
                if let Some(role) = role {
                    roles.push((role, r.clone()));
                }
            }
            TStep { prim, at: phase_of(prim), roles }
        })
        .collect();
    steps.sort_by_key(|s| s.at);
    Some(steps)
}

keyed_enum!(
    /// Talk refusals.
    TReason { Unconscious => "unconscious", NotForKind => "not_for_kind", NoAir => "no_air", NoWords => "no_words", NoVoice => "no_voice",
        NoHands => "no_hands", NoArms => "no_arms", NoFace => "no_face", CannotMove => "cannot_move", NoSuchThing => "no_such_thing",
        NoRecipient => "no_recipient", NotSeen => "not_seen", TooFar => "too_far" });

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

/// The talk verdict.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TVerdict {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refusal: Option<Refusal<TReason>>,
    /// The act runs in its beast form.
    #[serde(default)]
    pub beast: bool,
    /// Authority class without authority: done, but hollow.
    #[serde(default)]
    pub hollow: bool,
    #[serde(default)]
    pub quals: Vec<LawEvent>,
}

impl TVerdict {
    pub fn ok(&self) -> bool {
        self.refusal.is_none()
    }
}

/// Judge a talk frame.
pub fn judge(f: &TFrame, x: &TFacts) -> TVerdict {
    let c = class(f.cls);
    let a = &x.actor;
    let no = |r: TReason, attempt: bool| TVerdict { refusal: Some(Refusal::new(r, attempt)), beast: false, hollow: false, quals: Vec::new() };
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
    let speech_need = c.needs.contains(&TNeed::Speech) || (c.delegate.is_some_and(|(v, _)| v == "say") && !beast);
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
    if c.needs.contains(&TNeed::Recipient) && (f.recipient.is_none() || rec.is_none_or(|r| !r.present)) {
        return no(TReason::NoRecipient, false);
    }
    if c.needs.contains(&TNeed::SeesRecipient) && rec.is_some_and(|r| !r.seen) {
        return no(TReason::NotSeen, false);
    }
    if c.needs.contains(&TNeed::Contact) && rec.is_some_and(|r| r.dist_m > a.reach_m.unwrap_or(REACH_M)) {
        return no(TReason::TooFar, false);
    }
    let hollow = c.authority && x.authority == Some(false);
    let quals = law_event(f, x, hollow, false).into_iter().collect();
    TVerdict { refusal: None, beast, hollow, quals }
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
    let victim = f.recipient.or_else(|| x.pending.as_ref().map(|p| p.from)).map(Ent::Actor);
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
    let s = if speech { x.actor.speech.unwrap_or(1.0).max(SPEECH_PACE_FLOOR) } else { 1.0 };
    let pace = (if x.pace.is_finite() { x.pace } else { 1.0 } * s).max(MIN_PACE);
    let secs = r2(c.work_s / pace);
    (secs, c.met, secs > x.step_s)
}

// ---------------------------------------------------------------------------------------------
// Records and outcome (s13 7.3.5)
// ---------------------------------------------------------------------------------------------

/// A society record.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SocialRecord {
    pub kind: RecordKind,
    pub by: ActorId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<ActorId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub topic: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub amount: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub about: Option<Ent>,
    /// For a proposal: what is proposed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proposal: Option<RecordKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer_to: Option<u64>,
    /// Verdict sound / testimony credible.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sound: Option<bool>,
}

impl SocialRecord {
    pub fn new(kind: RecordKind, by: ActorId, to: Option<ActorId>) -> SocialRecord {
        SocialRecord { kind, by, to, topic: None, amount: None, about: None, proposal: None, answer_to: None, sound: None }
    }
}

keyed_enum!(
    /// Result of a talk act.
    TResult { Ok => "ok", Fail => "fail", Fumble => "fumble", Pending => "pending", Agreed => "agreed", Refused => "refused",
        Unwanted => "unwanted", Hollow => "hollow", Unheard => "unheard", Snub => "snub" });

/// Raw roll results of a talk act.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct TRaw {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub degree: Option<i8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub versus_won: Option<bool>,
    /// Persuade / consent answer (None = pending with an agent, or a gap).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agreed: Option<bool>,
    #[serde(default)]
    pub pending: bool,
    #[serde(default)]
    pub unwanted: bool,
    /// s13 invariant 7: a needed skill sheet was missing; the act does nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gap: Option<Gap>,
}

/// Roll a judged act through the physics port.
pub fn roll(f: &TFrame, x: &TFacts, phys: &dyn Physics, rc: &RollCtx) -> TRaw {
    let c = class(f.cls);
    let mut r = TRaw::default();
    let rec = x.recipient.as_ref().filter(|r| Some(r.id) == f.recipient);
    let m = modifier(x);
    match c.check {
        TalkCheck::Skill(s, d) => {
            let spec = CheckSpec { skill: s, difficulty: d, modifier: m, versus: None, opponent: None };
            match phys.check(f.actor, &spec, &rc.key("check")) {
                Some(d) => r.degree = Some(d.value()),
                None => r.gap = Some(Gap::new("sheet", &["skill"])),
            }
        }
        TalkCheck::Opposed(s, vs, d) => {
            let spec = CheckSpec { skill: s, difficulty: d, modifier: m, versus: Some(vs), opponent: f.recipient };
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
                let cost = if let TalkCheck::Persuade(c) = c.check { f64::from(c) } else { 50.0 + f64::from(cost_of_consent(f.cls)) };
                let topic = format!("{}:{}", f.cls.key(), f.topic.clone().unwrap_or_default());
                match phys.persuade(f.actor, rr.id, rr.trust.clamp(-100, 100), &topic, cost, &rc.key("persuade")) {
                    Some(a) => r.agreed = Some(a),
                    None => r.gap = Some(Gap::new("sheet", &["persuasion"])),
                }
            }
        }
        TalkCheck::Contact => {
            // s13 7.3.5: unwanted iff recipient.close < 20.
            // [NEW] kin exception: contact from kin with a non-negative closeness is never unwanted
            // (the offer menu already treats kin as welcome, TOffer::KinOrClose).
            r.unwanted = rec.is_some_and(|r| r.close < WELCOME_CLOSE) && !rec.is_some_and(|r| r.kin && r.close >= 0);
        }
        TalkCheck::None | TalkCheck::Delegate => {}
    }
    r
}

/// [NEW] Extra ask cost of consent classes (marriage is a big ask).
fn cost_of_consent(c: TCls) -> u8 {
    match c {
        TCls::Marry => 40,
        TCls::Hire => 10,
        TCls::Negotiate => 20,
        TCls::Challenge => 0,
        _ => 0,
    }
}

/// Did a hearer perceive the act?
fn perceived(c: &TClass, hears: Option<HearLevel>, sees: bool, dist: f64) -> bool {
    if c.plan.contains(&Prim::BodyContact) {
        return true;
    }
    if c.sight && sees {
        return true;
    }
    match c.sound {
        Some(snd) => {
            let need = if snd == "speech" { HearLevel::Words } else { HearLevel::Voice };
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
        res = if raw.unwanted { TResult::Unwanted } else { TResult::Ok };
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
    let mut eff = vec![SocEffect::Time { who: me, seconds: secs }];
    // Ties.
    if reached && res != TResult::Pending {
        let pick = match res {
            TResult::Ok | TResult::Agreed => Some(OutKind::Ok),
            TResult::Fail | TResult::Refused | TResult::Hollow => Some(OutKind::Fail),
            TResult::Fumble => Some(if c.ties.iter().any(|(k, _)| *k == OutKind::Fumble) { OutKind::Fumble } else { OutKind::Fail }),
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
                        rows.extend(t.iter().filter(|(_, d)| *d < 0).map(|(a, d)| (*a, (f64::from(*d) * FAIL_TIES_SHARE).round() as i32)));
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
                    eff.push(SocEffect::Tie { who: Ent::Actor(me), toward: r.id, axis, delta: d });
                } else {
                    eff.push(SocEffect::Tie { who: Ent::Actor(r.id), toward: me, axis, delta: d });
                }
            }
        }
        if !c.audience.is_empty() && matches!(res, TResult::Ok) {
            let mut aud: Vec<&TWitness> = x.audience.iter().filter(|w| Some(w.id) != f.recipient && w.id != me).collect();
            aud.sort_by_key(|w| w.id);
            for w in aud {
                if perceived(&c, w.hears, w.sees, 3.0) {
                    for (axis, d) in c.audience {
                        eff.push(SocEffect::Tie { who: Ent::Actor(w.id), toward: me, axis: *axis, delta: *d });
                    }
                }
            }
        }
    }
    // Mood.
    if let Some(m) = c.mood {
        if matches!(res, TResult::Ok | TResult::Fail | TResult::Fumble | TResult::Agreed | TResult::Refused) {
            eff.push(SocEffect::Mood { who: Ent::Actor(me), axis: MoodAxis::Pleasure, delta: m });
        }
    }
    if let (Some(m), Some(r)) = (c.mood_recipient, rec) {
        if res == TResult::Ok && reached {
            eff.push(SocEffect::Mood { who: Ent::Actor(r.id), axis: MoodAxis::Pleasure, delta: m });
        }
    }
    // Records.
    if let Some(kind) = c.record {
        if res != TResult::Hollow && res != TResult::Unheard && !matches!(res, TResult::Refused) && !(matches!(c.check, TalkCheck::Persuade(_) | TalkCheck::Consent) && res == TResult::Fail) {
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
                    RecordKind::Oath | RecordKind::Deal | RecordKind::Truce | RecordKind::Hire | RecordKind::Marriage => {
                        eff.push(SocEffect::Obligation { kind: format!("society.{}", r.kind.key()), debtor: Ent::Actor(r.by), creditor, good: r.topic.clone(), amount: r.amount.unwrap_or(0), due_min: None });
                    }
                    _ => eff.push(SocEffect::State { who: Ent::Actor(r.by), key: format!("society.{}", r.kind.key()), on: true, vals: Vals::new() }),
                }
                if matches!(r.kind, RecordKind::Testimony | RecordKind::Verdict | RecordKind::Oath | RecordKind::Exile) {
                    let mut who: Vec<ActorId> = x.audience.iter().filter(|w| perceived(&c, w.hears, w.sees, 3.0)).map(|w| w.id).collect();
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
                        eff.push(SocEffect::Known { who: w, key: format!("said.{me}.{}", r.kind.key()), vals: vs });
                    }
                }
                eff.push(SocEffect::Record(r));
            }
        }
    }
    // Traces.
    let mut traces = Vec::new();
    if let Some((kind, both)) = c.trace {
        if matches!(res, TResult::Ok | TResult::Unwanted | TResult::Fail | TResult::Fumble) {
            let fade = trace_fade_min(kind);
            traces.push(Trace { place: x.place, kind: kind.into(), on: Some(Ent::Actor(me)), by: me, fade_min: fade, strength: 0.5, meaning: None });
            if both {
                if let Some(r) = f.recipient {
                    traces.push(Trace { place: x.place, kind: kind.into(), on: Some(Ent::Actor(r)), by: me, fade_min: fade, strength: 0.5, meaning: None });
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
    let mut sig = Signature { sight: if c.sight { Some(SightKind::Figure) } else { None }, sound: c.sound.map(str::to_string), volume: c.volume, ..Signature::default() };
    if v.beast {
        sig.sound = Some("animal_voice".into());
        sig.sight = Some(SightKind::Figure);
    }
    sig.threat = matches!(f.cls, TCls::Threaten | TCls::Challenge);
    let process = proc_.then(|| ProcessState { cls: format!("{FAMILY}.{}", f.cls.key()), actor: me, target: f.recipient.map(Ent::Actor), seconds: secs, done_m: 0.0, total_m: 0.0, finished: false, passive: false });
    Outcome { result: res.key().to_string(), effects: eff, traces, law, signature: sig, process, gaps: Vec::new(), seconds: secs }
}

/// The full pipeline.
pub fn run(f: &TFrame, x: &TFacts, phys: &dyn Physics, rc: &RollCtx) -> Result<(TPlan, Outcome), Refusal<TReason>> {
    let v = judge(f, x);
    if let Some(r) = v.refusal {
        return Err(r);
    }
    let plan = decompose(f, x);
    if matches!(plan, TPlan::Delegate(_)) && !v.beast {
        return Ok((plan, Outcome { result: "delegate".into(), seconds: cost(f, x).0, ..Outcome::default() }));
    }
    let raw = roll(f, x, phys, rc);
    if let Some(g) = raw.gap.clone() {
        return Ok((plan, Outcome { result: "gap".into(), gaps: vec![g], ..Outcome::default() }));
    }
    let o = outcome(f, x, &v, &raw);
    Ok((plan, o))
}

/// Society consequences of law events: the qualification chain (law spec), as typed tags.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Qualified {
    pub event: LawEvent,
    /// Severity step: "misdemeanour", "offence", "crime", "grave".
    pub step: String,
    /// Witnesses who can testify.
    pub witnesses: Vec<ActorId>,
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
                Offence::Wounded | Offence::Confined | Offence::Abducted | Offence::Robbed | Offence::Tortured => 3,
                Offence::Killed => 4,
            };
            if e.self_defence || e.order {
                s -= 1;
            }
            let mut w = witnesses.to_vec();
            w.sort();
            w.dedup();
            Qualified { event: e.clone(), step: steps[s.clamp(0, 4) as usize].to_string(), witnesses: w }
        })
        .collect()
}

/// The talk menu.
pub fn offer(x: &TFacts) -> Vec<OfferRow> {
    let me = x.actor.id;
    let mut rows = Vec::new();
    for cls in TCls::ALL {
        let c = class(*cls);
        let target = x.recipient.as_ref().filter(|r| r.present).map(|r| r.id);
        let ok = match c.offer {
            TOffer::Never => false,
            TOffer::PersonNear => target.is_some(),
            TOffer::PendingToMe => x.pending.as_ref().is_some_and(|p| p.to == me),
            TOffer::Employs => x.recipient.as_ref().is_some_and(|r| r.employed),
            TOffer::Authority => x.authority == Some(true) && target.is_some(),
            TOffer::Grieved => x.grieved,
            TOffer::KinOrClose => x.recipient.as_ref().is_some_and(|r| r.kin || r.close >= WELCOME_CLOSE),
        };
        if !ok {
            continue;
        }
        let f = TFrame::new(*cls, me, if c.needs.contains(&TNeed::Recipient) || c.offer != TOffer::PendingToMe { target } else { None });
        if judge(&f, x).ok() {
            let score = match c.offer {
                TOffer::PendingToMe => 5,
                TOffer::Grieved => 3,
                TOffer::KinOrClose => 2,
                _ => 1,
            };
            rows.push(OfferRow { cls: format!("{FAMILY}.{}", cls.key()), target: f.recipient.map(Ent::Actor), score });
        }
    }
    sort_offers(&mut rows);
    rows
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use we_core::id::{PersonId, WorldSeed};

    fn p(n: u64) -> ActorId {
        ActorId::Person(PersonId(n))
    }

    fn facts() -> TFacts {
        let mut x = TFacts::new(TActor::person(p(1)));
        x.recipient = Some(TRecipient::near(p(2)));
        x
    }

    fn rc(cls: TCls) -> RollCtx {
        RollCtx::new(FAMILY, cls.key(), p(1), None, 1000, 7)
    }

    /// Only the actor has a sheet.
    fn actor_only() -> JudgePhysics {
        JudgePhysics::new(WorldSeed(11)).with_sheet(p(1), 30.0, &[(SkillId::PERSUASION, 60)])
    }

    /// The act does nothing and reports exactly this gap.
    fn assert_gap(cls: TCls, missing: &str) {
        let (_, o) = run(&TFrame::new(cls, p(1), Some(p(2))), &facts(), &actor_only(), &rc(cls)).unwrap();
        assert_eq!(o.result, "gap", "{cls:?}");
        assert_eq!(o.gaps, vec![Gap::new("sheet", &[missing])], "{cls:?}");
        assert!(o.effects.is_empty() && o.law.is_empty() && o.traces.is_empty(), "{cls:?}: {o:?}");
    }

    #[test]
    fn persuasion_without_the_recipients_sheet_is_a_gap_not_a_refusal() {
        // Request and Reconcile persuade, Marry and Hire ask for consent.
        for cls in [TCls::Request, TCls::Reconcile, TCls::Marry, TCls::Hire] {
            assert_gap(cls, "persuasion");
            // With both sheets the recipient answers.
            let raw = roll(&TFrame::new(cls, p(1), Some(p(2))), &facts(), &actor_only().with_sheet(p(2), 30.0, &[]), &rc(cls));
            assert!(raw.agreed.is_some() && raw.gap.is_none(), "{cls:?}: {raw:?}");
        }
    }

    /// The hearer of an oath knows who swore it by the id text, which an observation turns into a handle.
    #[test]
    fn an_oath_is_known_to_its_hearer_by_the_id_text_of_the_swearer() {
        let (_, o) = run(&TFrame::new(TCls::Oath, p(1), Some(p(2))), &facts(), &actor_only(), &rc(TCls::Oath)).unwrap();
        let known: Vec<_> = o.effects.iter().filter_map(|e| if let SocEffect::Known { who, key, .. } = e { Some((*who, key.clone())) } else { None }).collect();
        assert_eq!(known, vec![(p(2), format!("said.{}.oath", p(1)))], "{o:?}");
        assert!(we_contracts::control::has_id_text(&known[0].1));
    }

    #[test]
    fn opposed_act_without_the_opponents_sheet_is_a_gap_not_a_plain_check() {
        for cls in [TCls::Flatter, TCls::Threaten] {
            assert_gap(cls, "skill");
            // With both sheets the contest is rolled.
            let raw = roll(&TFrame::new(cls, p(1), Some(p(2))), &facts(), &actor_only().with_sheet(p(2), 30.0, &[]), &rc(cls));
            assert!(raw.degree.is_some() && raw.versus_won.is_some() && raw.gap.is_none(), "{cls:?}: {raw:?}");
            // With nobody to oppose it the actor's own check stands.
            let raw = roll(&TFrame::new(cls, p(1), None), &TFacts::new(TActor::person(p(1))), &actor_only(), &rc(cls));
            assert!(raw.degree.is_some() && raw.versus_won.is_none() && raw.gap.is_none(), "{cls:?}: {raw:?}");
        }
    }
}
