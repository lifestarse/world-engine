//! [NEW] Typed staging for the 'we_acts::ActFamily' hooks (local workaround for request 2 in
//! requests/we-acts-social.md).
//!
//! The act pipeline hands the family hooks only the generic 'we_acts::Facts'. The world, which builds
//! the typed family facts anyway, stages them on the family adapter before it runs the pipeline:
//! 'SocialFamily::stage(Staged::…)'. The hooks then find the staged frame by (actor, class id) and run
//! the full typed engine: 'judge_extra' applies the typed refusal, 'cost_extra' and 'met_extra' the
//! typed price, and 'outcome_extra' runs the typed outcome with the dice fixed to the degree the
//! pipeline rolled, so the pipeline's roll stays the only roll. The typed 'Outcome' is kept for the
//! world ('SocialFamily::take_outcome') and the parts the act pipeline can express are appended to
//! its effects. Unstaged acts fall back to the class-table adapters.
//!
//! Everything is keyed by BTreeMap; nothing reads time or hashes.

use crate::common::*;
use crate::knowledge::{KFacts, KFrame};
use crate::motion::{MFacts, MFrame};
use crate::paf::{PafFacts, PafFrame};
use crate::talk::{TFacts, TFrame};
use crate::things::{XFacts, XFrame};
use crate::violence::{SimpleBlows, VFacts, VFrame, VKit};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::Mutex;
use we_contracts::keys::ClassId;
use we_contracts::scales::{RefuseReason, Role};
use we_core::id::ActorId;
use we_core::scale::Degree;

/// Typed facts of one act, for one family.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[allow(clippy::large_enum_variant)] // staged once per act; boxing would only obscure the API
pub enum Staged {
    Violence { f: VFrame, x: VFacts, roll: RollCtx },
    Motion { f: MFrame, x: MFacts, roll: RollCtx },
    /// 'fraction': share of the work done (1.0 = whole act).
    Knowledge { f: KFrame, x: KFacts, roll: RollCtx, fraction: f64 },
    Things { f: XFrame, x: XFacts, roll: RollCtx },
    Talk { f: TFrame, x: TFacts, roll: RollCtx },
    Paf { f: PafFrame, x: PafFacts, roll: RollCtx },
}

/// A typed refusal in contract terms.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StagedRefusal {
    pub coarse: RefuseReason,
    /// Family reason key ("too_deep", "no_teacher" ...).
    pub key: String,
    pub attempt: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<Role>,
}

fn refusal<R: ReasonKey>(r: &Refusal<R>) -> StagedRefusal {
    StagedRefusal { coarse: r.reason.coarse(), key: r.reason.key().to_string(), attempt: r.attempt, role: r.role }
}

/// What a staged run produced.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StagedRun {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<Outcome>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refusal: Option<StagedRefusal>,
    /// The act is delegated (verb of the other subsystem); no outcome here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delegate: Option<String>,
}

impl Staged {
    /// Family id of the staged act (the adapter's 'FamilyId').
    pub fn family(&self) -> &'static str {
        match self {
            Staged::Violence { .. } => crate::family::VIOLENCE,
            Staged::Motion { .. } => crate::family::MOTION,
            Staged::Knowledge { .. } => crate::family::KNOWLEDGE,
            Staged::Things { .. } => crate::family::THINGS,
            Staged::Talk { .. } => crate::family::TALK,
            Staged::Paf { .. } => crate::family::PAF,
        }
    }

    /// Class key within the family.
    pub fn cls_key(&self) -> String {
        match self {
            Staged::Violence { f, .. } => f.cls.key().to_string(),
            Staged::Motion { f, .. } => f.cls.key().to_string(),
            Staged::Knowledge { f, .. } => f.cls.key().to_string(),
            Staged::Things { f, .. } => f.cls.key().to_string(),
            Staged::Talk { f, .. } => f.cls.key().to_string(),
            Staged::Paf { f, .. } => f.cls.clone(),
        }
    }

    /// The adapter class id ("<family>.<class>").
    pub fn class_id(&self) -> Option<ClassId> {
        ClassId::new(format!("{}.{}", self.family(), self.cls_key())).ok()
    }

    pub fn actor(&self) -> ActorId {
        match self {
            Staged::Violence { f, .. } => f.actor,
            Staged::Motion { f, .. } => f.actor,
            Staged::Knowledge { f, .. } => f.actor,
            Staged::Things { f, .. } => f.actor,
            Staged::Talk { f, .. } => f.actor,
            Staged::Paf { f, .. } => f.actor,
        }
    }

    /// The typed judge: None = allowed (or delegated).
    pub fn refusal(&self) -> Option<StagedRefusal> {
        match self {
            Staged::Violence { f, x, .. } => crate::violence::judge(f, x).refusal.as_ref().map(refusal),
            Staged::Motion { f, x, .. } => crate::motion::judge(f, x).err().as_ref().map(refusal),
            Staged::Knowledge { f, x, .. } => crate::knowledge::judge(f, x).refusal.as_ref().map(refusal),
            Staged::Things { f, x, .. } => crate::things::judge(f, x).refusal.as_ref().map(refusal),
            Staged::Talk { f, x, .. } => crate::talk::judge(f, x).refusal.as_ref().map(refusal),
            Staged::Paf { f, x, .. } => crate::paf::judge(f, x).map(|r| StagedRefusal { coarse: r.coarse(), key: r.key().to_string(), attempt: !r.no_attempt(), role: None }),
        }
    }

    /// Typed price: (seconds, MET). None = the family has no price for these facts (a gap or a
    /// refused act), and the adapter's class-table price stands.
    pub fn price(&self) -> Option<(f64, Met)> {
        let p = match self {
            Staged::Violence { f, x, .. } => crate::violence::cost(f, x).ok().map(|c| (c.seconds, c.met)),
            Staged::Motion { f, x, .. } => {
                let c = crate::motion::cost(f, x);
                c.seconds.map(|s| (s, c.met.unwrap_or(crate::motion::class(f.cls).met)))
            }
            Staged::Knowledge { f, x, .. } => {
                let c = crate::knowledge::cost(f, x);
                Some((c.seconds, c.met))
            }
            Staged::Things { f, x, .. } => {
                let v = crate::things::judge(f, x);
                if v.refusal.is_some() {
                    return None;
                }
                crate::things::cost(f, x, &v, false).ok()
            }
            Staged::Talk { f, x, .. } => {
                let (s, m, _) = crate::talk::cost(f, x);
                Some((s, m))
            }
            Staged::Paf { f, x, .. } => {
                let c = crate::paf::class(&f.cls)?;
                crate::paf::cost(c, f, x, None).map(|p| (p.minutes * 60.0, p.met))
            }
        };
        p.filter(|(s, _)| s.is_finite() && *s >= 0.0)
    }

    /// The MET of the typed price: a body-model MET when the engine computed one (motion drag:
    /// body.carry.drag_plan), else the value of the price's MET key. None = no typed price.
    pub fn met_value(&self) -> Option<f64> {
        let (_, met) = self.price()?;
        if let Staged::Motion { f, x, .. } = self {
            if let Some(v) = crate::motion::cost(f, x).met_value.filter(|v| v.is_finite()) {
                return Some(v);
            }
        }
        Some(met.value())
    }

    fn roll(&self) -> &RollCtx {
        match self {
            Staged::Violence { roll, .. } | Staged::Motion { roll, .. } | Staged::Knowledge { roll, .. } | Staged::Things { roll, .. } | Staged::Talk { roll, .. } | Staged::Paf { roll, .. } => roll,
        }
    }

    /// Run the full typed engine with every skill check fixed to 'degree' (the pipeline's roll);
    /// unfixed dice (blow d6, spreads) come from a stream keyed by the staged roll context.
    pub fn run_at(&self, degree: Degree) -> StagedRun {
        let rc = self.roll();
        let mut phys = FixedPhysics::degree(degree);
        // Versus and force contests follow the pipeline's degree: a success wins, a failure loses.
        let won = degree.value() >= 1;
        phys.versus_won = Some(won);
        phys.force_won = Some(won);
        phys.agreed = Some(won);
        phys.seed = (rc.n.rotate_left(17)) ^ (rc.ms as u64);
        let none = StagedRun { outcome: None, refusal: None, delegate: None };
        match self {
            Staged::Violence { f, x, .. } => {
                let blows = SimpleBlows { dice: Some(&phys) };
                let kit = VKit { phys: &phys, body: &blows, roll: rc.clone() };
                let (v, o) = crate::violence::run(f, x, &kit);
                StagedRun { outcome: o, refusal: v.refusal.as_ref().map(refusal), delegate: v.delegate.map(|d| d.verb.to_string()) }
            }
            Staged::Motion { f, x, .. } => match crate::motion::run(f, x, &phys, rc) {
                Ok(o) if o.result.starts_with("delegate:") => StagedRun { delegate: Some(o.result.trim_start_matches("delegate:").to_string()), ..none },
                Ok(o) => StagedRun { outcome: Some(o), ..none },
                Err(r) => StagedRun { refusal: Some(refusal(&r)), ..none },
            },
            Staged::Knowledge { f, x, fraction, .. } => match crate::knowledge::run(f, x, &phys, rc, *fraction) {
                Ok((v, o)) => StagedRun { delegate: v.delegate.map(|d| d.verb.to_string()), outcome: Some(o), ..none },
                Err(r) => StagedRun { refusal: Some(refusal(&r)), ..none },
            },
            Staged::Things { f, x, .. } => {
                let r = crate::things::run(f, x, &phys, rc);
                if let Some(d) = r.delegate {
                    return StagedRun { delegate: Some(d.verb.to_string()), ..none };
                }
                let refused = crate::things::judge(f, x).refusal.as_ref().map(refusal);
                let result = if r.ok { "ok".to_string() } else { r.reason.clone().unwrap_or_else(|| "fail".into()) };
                StagedRun { outcome: Some(Outcome { result, effects: r.effects, traces: r.traces, law: r.offences, gaps: r.gaps, seconds: r.seconds, ..Outcome::default() }), refusal: refused, delegate: None }
            }
            Staged::Talk { f, x, .. } => match crate::talk::run(f, x, &phys, rc) {
                Ok((_, o)) => StagedRun { outcome: Some(o), ..none },
                Err(r) => StagedRun { refusal: Some(refusal(&r)), ..none },
            },
            Staged::Paf { f, x, .. } => {
                let r = crate::paf::resolve(f, x, &phys, rc);
                if let Some(d) = &r.delegate {
                    return StagedRun { delegate: Some(format!("{}.{}", d.family, d.cls)), ..none };
                }
                let refused = r.reason.map(|p| StagedRefusal { coarse: p.coarse(), key: p.key().to_string(), attempt: !p.no_attempt(), role: None });
                let result = match r.done {
                    Some(true) => "ok".to_string(),
                    _ => r.reason.map_or_else(|| "fail".to_string(), |p| p.key().to_string()),
                };
                let law = r.quals.iter().filter_map(|q| q.event.clone()).collect();
                StagedRun { outcome: Some(Outcome { result, effects: r.effects, traces: r.traces, law, seconds: r.minutes * 60.0, ..Outcome::default() }), refusal: refused, delegate: None }
            }
        }
    }
}

/// The staging area of one adapter: staged facts and finished typed outcomes, by (actor, class).
#[derive(Debug, Default)]
pub struct Stage {
    staged: Mutex<BTreeMap<(ActorId, ClassId), Staged>>,
    done: Mutex<BTreeMap<(ActorId, ClassId), StagedRun>>,
}

impl Stage {
    pub fn put(&self, s: Staged) -> Result<ClassId, String> {
        let c = s.class_id().ok_or_else(|| format!("bad class id {}.{}", s.family(), s.cls_key()))?;
        let mut g = self.staged.lock().map_err(|_| "stage poisoned".to_string())?;
        g.insert((s.actor(), c.clone()), s);
        Ok(c)
    }
    pub fn get(&self, actor: ActorId, c: &ClassId) -> Option<Staged> {
        self.staged.lock().ok()?.get(&(actor, c.clone())).cloned()
    }
    pub fn remove(&self, actor: ActorId, c: &ClassId) -> Option<Staged> {
        self.staged.lock().ok()?.remove(&(actor, c.clone()))
    }
    pub fn finish(&self, actor: ActorId, c: &ClassId, r: StagedRun) {
        if let Ok(mut g) = self.done.lock() {
            g.insert((actor, c.clone()), r);
        }
    }
    pub fn take(&self, actor: ActorId, c: &ClassId) -> Option<StagedRun> {
        self.done.lock().ok()?.remove(&(actor, c.clone()))
    }
    pub fn staged_len(&self) -> usize {
        self.staged.lock().map(|g| g.len()).unwrap_or(0)
    }
    /// Finished typed outcomes not yet taken.
    pub fn done_len(&self) -> usize {
        self.done.lock().unwrap_or_else(std::sync::PoisonError::into_inner).len()
    }
}
