//! Notice (s11 3.12): which observers notice an act, through their existing perception of the actor.

use crate::catalog::ActsCatalog;
use crate::plan::{Plan, Step};
use crate::prim::{SightSig, SmellSig, SoundSig};
use serde::{Deserialize, Serialize};
use we_contracts::keys::{ActorId, ClassId};
use we_contracts::scales::{BearingKey, Channel, HearLevel, Manner, PerceptFlag, PerceptLevel, SightLevel, SmellLevel};

/// Sensory signature of an act: per channel the strongest signature over its steps.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActSignature {
    pub sight: SightSig,
    pub sound: SoundSig,
    pub smell: SmellSig,
}

fn shift_sound(s: SoundSig, by: i32) -> SoundSig {
    // A silent act stays silent; a manner cannot make sound out of nothing.
    if s == SoundSig::None {
        return s;
    }
    let i = (s.index() as i32 + by).clamp(1, 3) as usize;
    SoundSig::ALL[i]
}

/// Signature of one step. \[NEW\] the manner shifts the sound: quiet or covert one step down, loud one up.
pub fn step_signature(cat: &ActsCatalog, step: &Step) -> ActSignature {
    let d = cat.prim(step.prim);
    let by = match step.manner() {
        Some(Manner::Quiet | Manner::Covert) => -1,
        Some(Manner::Loud) => 1,
        _ => 0,
    };
    ActSignature { sight: d.sight, sound: shift_sound(d.sound, by), smell: d.smell }
}

/// Signature of a plan.
pub fn signature(cat: &ActsCatalog, plan: &Plan) -> ActSignature {
    let mut sig = ActSignature { sight: SightSig::None, sound: SoundSig::None, smell: SmellSig::None };
    for s in &plan.steps {
        let x = step_signature(cat, s);
        sig.sight = sig.sight.max(x.sight);
        sig.sound = sig.sound.max(x.sound);
        sig.smell = sig.smell.max(x.smell);
    }
    sig
}

/// Sight level needed to notice a sight signature.
pub fn sight_needed(s: SightSig) -> Option<SightLevel> {
    match s {
        SightSig::None => None,
        SightSig::Motion => Some(SightLevel::Motion),
        SightSig::Figure => Some(SightLevel::Figure),
        SightSig::Detail => Some(SightLevel::Detail),
    }
}

/// Hearing level needed to notice a sound signature: a quiet act needs "voice", noise and loud need "noise".
pub fn hearing_needed(s: SoundSig) -> Option<HearLevel> {
    match s {
        SoundSig::None => None,
        SoundSig::Quiet => Some(HearLevel::Voice),
        SoundSig::Noise | SoundSig::Loud => Some(HearLevel::Noise),
    }
}

/// Smell level needed. \[NEW\] (PY-BUG-13: the smell signature was computed but never used.)
pub fn smell_needed(s: SmellSig) -> Option<SmellLevel> {
    match s {
        SmellSig::None => None,
        SmellSig::Faint => Some(SmellLevel::Faint),
        SmellSig::Clear => Some(SmellLevel::Clear),
    }
}

/// The channel through which an observer notices the act, given how well it already perceives the
/// actor: sight first, then hearing, then smell.
pub fn noticed(sig: &ActSignature, seen: SightLevel, heard: HearLevel, smelt: SmellLevel) -> Option<Channel> {
    if let Some(need) = sight_needed(sig.sight) {
        if seen != SightLevel::None && seen >= need {
            return Some(Channel::Sight);
        }
    }
    if let Some(need) = hearing_needed(sig.sound) {
        if heard != HearLevel::None && heard >= need {
            return Some(Channel::Hearing);
        }
    }
    if let Some(need) = smell_needed(sig.smell) {
        if smelt != SmellLevel::None && smelt >= need {
            return Some(Channel::Smell);
        }
    }
    None
}

/// How one observer currently perceives the actor (built by the perception layer).
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ObserverView {
    pub observer: ActorId,
    pub seen: SightLevel,
    pub heard: HearLevel,
    pub smelt: SmellLevel,
    pub bearing: BearingKey,
}

/// An observer noticed an act: channel, level and bearing are those of its existing percept of the actor.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct NoticeRec {
    pub observer: ActorId,
    pub actor: ActorId,
    pub channel: Channel,
    pub level: PerceptLevel,
    pub bearing: BearingKey,
    pub flags: Vec<PerceptFlag>,
    pub class: ClassId,
    /// Label of the patient, when it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub patient: Option<String>,
}

/// Notices of an act for a list of observers (sorted by observer; the actor never notices itself here).
pub fn notices(sig: &ActSignature, actor: ActorId, class: &ClassId, patient: Option<&str>, observers: &[ObserverView]) -> Vec<NoticeRec> {
    let mut out: Vec<NoticeRec> = observers
        .iter()
        .filter(|o| o.observer != actor)
        .filter_map(|o| {
            let channel = noticed(sig, o.seen, o.heard, o.smelt)?;
            let level = match channel {
                Channel::Sight => PerceptLevel::Sight(o.seen),
                Channel::Hearing => PerceptLevel::Hearing(o.heard),
                _ => PerceptLevel::Smell(o.smelt),
            };
            Some(NoticeRec { observer: o.observer, actor, channel, level, bearing: o.bearing, flags: vec![PerceptFlag::Moving], class: class.clone(), patient: patient.map(str::to_string) })
        })
        .collect();
    out.sort_by_key(|n| n.observer);
    out.dedup_by_key(|n| n.observer);
    out
}
