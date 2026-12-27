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

/// One phased, bound step of a talk plan.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TStep {
    pub prim: Prim,
    pub at: crate::violence::At,
    /// Role bindings of the step (recipient-directed primitives bind the recipient).
    pub roles: Vec<(we_contracts::scales::Role, Ent)>,
}

keyed_enum!(
    /// Talk refusals.
    TReason { Unconscious => "unconscious", NotForKind => "not_for_kind", NoAir => "no_air", NoWords => "no_words", NoVoice => "no_voice",
        NoHands => "no_hands", NoArms => "no_arms", NoFace => "no_face", CannotMove => "cannot_move", NoSuchThing => "no_such_thing",
        NoRecipient => "no_recipient", NotSeen => "not_seen", TooFar => "too_far" });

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

/// Society consequences of law events: the qualification chain (law spec), as typed tags.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Qualified {
    pub event: LawEvent,
    /// Severity step: "misdemeanour", "offence", "crime", "grave".
    pub step: String,
    /// Witnesses who can testify.
    pub witnesses: Vec<ActorId>,
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests;

mod class;
pub use class::*;

mod outcome;
pub use outcome::*;

mod offer;
pub use offer::*;
