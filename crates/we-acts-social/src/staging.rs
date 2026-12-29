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
//! The world stages five families (motion, knowledge, things and exchange, talk, play / art / faith);
//! violence goes to the fight scene.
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
use we_core::scale::{Degree, Difficulty, SkillId};

/// Typed facts of one act, for one family.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[allow(clippy::large_enum_variant)] // staged once per act; boxing would only obscure the API
pub enum Staged {
    Violence {
        f: VFrame,
        x: VFacts,
        roll: RollCtx,
    },
    Motion {
        f: MFrame,
        x: MFacts,
        roll: RollCtx,
    },
    /// 'fraction': share of the work done (1.0 = whole act).
    Knowledge {
        f: KFrame,
        x: KFacts,
        roll: RollCtx,
        fraction: f64,
    },
    Things {
        f: XFrame,
        x: XFacts,
        roll: RollCtx,
    },
    Talk {
        f: TFrame,
        x: TFacts,
        roll: RollCtx,
    },
    Paf {
        f: PafFrame,
        x: PafFacts,
        roll: RollCtx,
    },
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
    StagedRefusal {
        coarse: r.reason.coarse(),
        key: r.reason.key().to_string(),
        attempt: r.attempt,
        role: r.role,
    }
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

    /// \[NEW\] The typed engine is the only judge and the only result of the act. So it is of an act that is done in
    /// several ways (a burial in the ground, by fire, by water): the plan of its class knows only the first of them.
    pub fn alone(&self) -> bool {
        match self {
            Staged::Things { .. } | Staged::Knowledge { .. } => true,
            Staged::Paf { f, .. } => {
                crate::paf::class(&f.cls).is_some_and(|c| !c.variants.is_empty())
            }
            _ => false,
        }
    }

    /// \[NEW\] The typed engine makes the outcome. False = it leaves the act to another (`delegate`), and the class table
    /// does it.
    pub fn makes_outcome(&self) -> bool {
        match self {
            Staged::Violence { f, x, .. } => crate::violence::judge(f, x).delegate.is_none(),
            Staged::Motion { f, .. } => crate::motion::class(f.cls).delegate.is_empty(),
            Staged::Knowledge { f, x, .. } => crate::knowledge::judge(f, x).delegate.is_none(),
            Staged::Things { f, x, .. } => crate::things::judge(f, x).delegate.is_none(),
            // The words of a promise are said by the steps of its plan; the deed owed is the family's row.
            Staged::Talk { f, .. } => {
                f.cls == crate::talk::TCls::Promise || crate::talk::class(f.cls).delegate.is_none()
            }
            Staged::Paf { f, .. } => {
                crate::paf::class(&f.cls).is_some_and(|c| c.delegate.is_none())
            }
        }
    }

    /// \[NEW\] The check the typed judge asks for (things: the hand of a thief).
    pub fn check(&self) -> Option<(SkillId, Difficulty)> {
        let Staged::Things { f, x, .. } = self else {
            return None;
        };
        crate::things::judge(f, x)
            .check
            .map(|c| (c.spec.skill, c.spec.difficulty))
    }

    /// The refusal the pipeline applies: None = allowed (or delegated). An act with a hole in its price
    /// ('gap') is refused without an attempt: it takes no time and does nothing.
    pub fn refusal(&self) -> Option<StagedRefusal> {
        let gap = self.gap();
        match self.judged() {
            Some(r) => Some(StagedRefusal {
                attempt: r.attempt && gap.is_none(),
                ..r
            }),
            // The pipeline refuses an actor without a skill sheet with the same reason.
            None => gap.map(|g| StagedRefusal {
                coarse: RefuseReason::BodyDown,
                key: format!("gap.{}", g.what),
                attempt: false,
                role: None,
            }),
        }
    }

    /// The hole in the price of a body-timed act (s13 3.3.7, 6.3.6; DECISIONS 64): the port gave no
    /// seconds of the actor's body. None = the price is known or not needed (a delegated act, a refusal
    /// without an attempt). The act was refused, so the world reads the gap from the act it takes back
    /// with 'SocialFamily::unstage'.
    pub fn gap(&self) -> Option<Gap> {
        match self {
            Staged::Violence { f, x, .. } => {
                let v = crate::violence::judge(f, x);
                if v.delegate.is_some() || v.refusal.is_some_and(|r| !r.attempt) {
                    return None;
                }
                crate::violence::cost(f, x).err()
            }
            Staged::Things { f, x, .. } => {
                let v = crate::things::judge(f, x);
                if v.delegate.is_some() {
                    return None;
                }
                crate::things::cost(f, x, &v, false).err()
            }
            Staged::Motion { .. }
            | Staged::Knowledge { .. }
            | Staged::Talk { .. }
            | Staged::Paf { .. } => None,
        }
    }

    /// The typed judge alone.
    fn judged(&self) -> Option<StagedRefusal> {
        match self {
            Staged::Violence { f, x, .. } => {
                crate::violence::judge(f, x).refusal.as_ref().map(refusal)
            }
            Staged::Motion { f, x, .. } => crate::motion::judge(f, x).err().as_ref().map(refusal),
            Staged::Knowledge { f, x, .. } => {
                crate::knowledge::judge(f, x).refusal.as_ref().map(refusal)
            }
            Staged::Things { f, x, .. } => crate::things::judge(f, x).refusal.as_ref().map(refusal),
            Staged::Talk { f, x, .. } => crate::talk::judge(f, x).refusal.as_ref().map(refusal),
            Staged::Paf { f, x, .. } => crate::paf::judge(f, x).map(|r| StagedRefusal {
                coarse: r.coarse(),
                key: r.key().to_string(),
                attempt: !r.no_attempt(),
                role: None,
            }),
        }
    }

    /// Typed price: (seconds, MET). None = the family has no price for these facts, and the adapter's
    /// class-table price stands. A body-timed act nobody timed never gets there: 'refusal' stops it.
    pub fn price(&self) -> Option<(f64, Met)> {
        let p = match self {
            Staged::Violence { f, x, .. } => {
                crate::violence::cost(f, x).ok().map(|c| (c.seconds, c.met))
            }
            Staged::Motion { f, x, .. } => {
                let c = crate::motion::cost(f, x);
                c.seconds
                    .map(|s| (s, c.met.unwrap_or(crate::motion::class(f.cls).met)))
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
            if let Some(v) = crate::motion::cost(f, x)
                .met_value
                .filter(|v| v.is_finite())
            {
                return Some(v);
            }
        }
        Some(met.value())
    }

    fn roll(&self) -> &RollCtx {
        match self {
            Staged::Violence { roll, .. }
            | Staged::Motion { roll, .. }
            | Staged::Knowledge { roll, .. }
            | Staged::Things { roll, .. }
            | Staged::Talk { roll, .. }
            | Staged::Paf { roll, .. } => roll,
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
        let none = StagedRun {
            outcome: None,
            refusal: None,
            delegate: None,
        };
        match self {
            Staged::Violence { f, x, .. } => {
                let blows = SimpleBlows { dice: Some(&phys) };
                let kit = VKit {
                    phys: &phys,
                    body: &blows,
                    roll: rc.clone(),
                };
                let (v, o) = crate::violence::run(f, x, &kit);
                StagedRun {
                    outcome: o,
                    refusal: v.refusal.as_ref().map(refusal),
                    delegate: v.delegate.map(|d| d.verb.to_string()),
                }
            }
            Staged::Motion { f, x, .. } => match crate::motion::run(f, x, &phys, rc) {
                Ok(o) if o.result.starts_with("delegate:") => StagedRun {
                    delegate: Some(o.result.trim_start_matches("delegate:").to_string()),
                    ..none
                },
                Ok(o) => StagedRun {
                    outcome: Some(o),
                    ..none
                },
                Err(r) => StagedRun {
                    refusal: Some(refusal(&r)),
                    ..none
                },
            },
            Staged::Knowledge { f, x, fraction, .. } => {
                match crate::knowledge::run(f, x, &phys, rc, *fraction) {
                    Ok((v, o)) => StagedRun {
                        delegate: v.delegate.map(|d| d.verb.to_string()),
                        outcome: Some(o),
                        ..none
                    },
                    Err(r) => StagedRun {
                        refusal: Some(refusal(&r)),
                        ..none
                    },
                }
            }
            Staged::Things { f, x, .. } => {
                let r = crate::things::run(f, x, &phys, rc);
                if let Some(d) = r.delegate {
                    return StagedRun {
                        delegate: Some(d.verb.to_string()),
                        ..none
                    };
                }
                let refused = crate::things::judge(f, x).refusal.as_ref().map(refusal);
                let result = if r.ok {
                    "ok".to_string()
                } else {
                    r.reason.clone().unwrap_or_else(|| "fail".into())
                };
                StagedRun {
                    outcome: Some(Outcome {
                        result,
                        effects: r.effects,
                        traces: r.traces,
                        law: r.offences,
                        gaps: r.gaps,
                        seconds: r.seconds,
                        ..Outcome::default()
                    }),
                    refusal: refused,
                    delegate: None,
                }
            }
            Staged::Talk { f, x, .. } => match crate::talk::run(f, x, &phys, rc) {
                Ok((_, o)) => StagedRun {
                    outcome: Some(o),
                    ..none
                },
                Err(r) => StagedRun {
                    refusal: Some(refusal(&r)),
                    ..none
                },
            },
            Staged::Paf { f, x, .. } => {
                let r = crate::paf::resolve(f, x, &phys, rc);
                if let Some(d) = &r.delegate {
                    return StagedRun {
                        delegate: Some(format!("{}.{}", d.family, d.cls)),
                        ..none
                    };
                }
                let refused = r.reason.map(|p| StagedRefusal {
                    coarse: p.coarse(),
                    key: p.key().to_string(),
                    attempt: !p.no_attempt(),
                    role: None,
                });
                let result = match r.done {
                    Some(true) => "ok".to_string(),
                    _ => r
                        .reason
                        .map_or_else(|| "fail".to_string(), |p| p.key().to_string()),
                };
                let law = r.quals.iter().filter_map(|q| q.event.clone()).collect();
                StagedRun {
                    outcome: Some(Outcome {
                        result,
                        effects: r.effects,
                        traces: r.traces,
                        law,
                        seconds: r.minutes * 60.0,
                        ..Outcome::default()
                    }),
                    refusal: refused,
                    delegate: None,
                }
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
        let c = s
            .class_id()
            .ok_or_else(|| format!("bad class id {}.{}", s.family(), s.cls_key()))?;
        let mut g = self
            .staged
            .lock()
            .map_err(|_| "stage poisoned".to_string())?;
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
        self.done
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .len()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::float_cmp)]
mod tests {
    use super::*;
    use crate::family::SocialFamily;
    use crate::tests::Hands;
    use we_acts::{
        entity, ActEffect, ActsStore, AttemptCtx, AttemptReport, Families, FixedRoller, Rolled,
    };
    use we_contracts::acts::{ActFrame, RoleFill};
    use we_contracts::keys::DoorId;
    use we_contracts::scales::{DoorState, EntityKind, FrameSource};
    use we_core::id::{IdAlloc, PersonId};
    use we_core::time::Instant;

    const ME: ActorId = ActorId::Person(PersonId(1));
    const OTHER: ActorId = ActorId::Person(PersonId(2));

    /// Opening a door, with the seconds the port has for the body of `timed` (it knows `ME` only).
    fn open_door(state: DoorState, timed: ActorId) -> Staged {
        let mut x = XFacts::new(ME);
        x.timing = crate::things::timing(&Hands(1.0), timed);
        x.doors.insert(
            DoorId(1),
            crate::things::XDoor {
                state,
                inside: false,
                lockable: true,
                owner: None,
            },
        );
        let f = XFrame::new(crate::things::XCls::Open, ME).p(crate::things::XEnt::Door(DoorId(1)));
        Staged::Things {
            f,
            x,
            roll: RollCtx::new(crate::family::THINGS, "open", ME, None, 1000, 7),
        }
    }

    /// Beating a person in reach, with the seconds the port has for the body of `timed`.
    fn beat(timed: ActorId) -> Staged {
        let mut x = VFacts::new(crate::violence::VActor::person(ME));
        x.timing = crate::violence::Timing::of(&Hands(1.0), timed);
        x.patient = Some(crate::violence::VPatient::person(OTHER, 0.5));
        let f = VFrame::new(crate::violence::VCls::Beat, ME, Some(Ent::Actor(OTHER)));
        Staged::Violence {
            f,
            x,
            roll: RollCtx::new(crate::family::VIOLENCE, "beat", ME, None, 1000, 7),
        }
    }

    /// The staged act through the whole act pipeline; the act left on the stage, if the pipeline refused it, and what
    /// the typed engine ran.
    fn attempt(
        fam: &SocialFamily,
        s: Staged,
        patient: Ent,
    ) -> (AttemptReport, Option<Staged>, Option<StagedRun>) {
        let cls = fam.stage(s).unwrap();
        let mut families = Families::new();
        families.register(fam).unwrap();
        let cat = families.catalog().unwrap();
        let kind = if matches!(patient, Ent::Actor(_)) {
            EntityKind::Person
        } else {
            EntityKind::Thing
        };
        let facts = we_acts::human_facts()
            .with_entity(Ent::Actor(ME), entity(EntityKind::Myself, &[]))
            .with_entity(patient.clone(), entity(kind, &["openable"]));
        let frame = ActFrame {
            cls: cls.clone(),
            lemma: None,
            roles: BTreeMap::from([(Role::Patient, RoleFill::Entity(patient))]),
            unbound: Vec::new(),
            source: FrameSource::Menu,
        };
        let roller = FixedRoller(Rolled::Degree(Degree::Great));
        let ctx = AttemptCtx {
            cat: &cat,
            families: &families,
            now: Instant::at_minute(100),
            step_s: None,
            roller: &roller,
            observers: &[],
        };
        let rep = ActsStore::new().attempt(&ctx, &mut IdAlloc::default(), ME, &facts, &frame);
        (rep, fam.unstage(ME, &cls), fam.take_outcome(ME, &cls))
    }

    /// REQ-SOC-6 (DECISIONS 64): the pipeline does not open the door at the seconds of the class table
    /// when nobody timed the body; the act does nothing, takes no time and leaves its gap to the world.
    #[test]
    fn the_pipeline_opens_no_door_for_an_untimed_body() {
        let fam = SocialFamily::things().unwrap();
        let door = Ent::Door(DoorId(1));
        // The typed engine alone tells what became of the door; the steps of the class add nothing to it.
        let opened = |r: &Option<StagedRun>| {
            r.iter().filter_map(|r| r.outcome.as_ref()).any(|o| {
                o.effects.iter().any(|e| {
                    matches!(
                        e,
                        crate::common::SocEffect::Door {
                            to: DoorState::Open,
                            ..
                        }
                    )
                })
            })
        };
        let (rep, left, run) = attempt(&fam, open_door(DoorState::Closed, ME), door.clone());
        assert!(rep.ledger.ok && opened(&run) && left.is_none(), "{rep:?}");
        assert!(!rep
            .effects
            .iter()
            .any(|e| matches!(e, ActEffect::StateChange { .. })));
        assert_eq!(rep.ledger.seconds, 2.0);

        let (rep, left, run) = attempt(&fam, open_door(DoorState::Closed, OTHER), door);
        assert!(
            !rep.ledger.ok && !rep.observation.done && !opened(&run),
            "{rep:?}"
        );
        assert_eq!(
            (rep.ledger.seconds, rep.effects.len(), rep.contract.len()),
            (0.0, 0, 0)
        );
        assert_eq!(
            left.and_then(|s| s.gap()),
            Some(Gap::new("timing", &["open door"]))
        );
    }

    /// The same for violence, whose `Timing` is empty until the port fills it.
    #[test]
    fn the_pipeline_strikes_no_blow_for_an_untimed_body() {
        let fam = SocialFamily::violence().unwrap();
        let (rep, left, _) = attempt(&fam, beat(ME), Ent::Actor(OTHER));
        assert!(rep.ledger.ok && left.is_none(), "{rep:?}");
        assert_eq!(rep.ledger.seconds, we_contracts::fight::ROUND_S);

        let (rep, left, _) = attempt(&fam, beat(OTHER), Ent::Actor(OTHER));
        assert!(!rep.ledger.ok && !rep.observation.done, "{rep:?}");
        assert_eq!(
            (rep.ledger.seconds, rep.effects.len(), rep.contract.len()),
            (0.0, 0, 0)
        );
        assert_eq!(
            left.and_then(|s| s.gap()),
            Some(Gap::new("timing", &["round_s"]))
        );
    }

    /// Buying the knife of the other person for 'amount' coins, at a known price of a knife, with 10 coins in hand.
    fn buy_knife(amount: u32, known: Option<u32>, agreed: bool) -> Staged {
        use crate::things::{Party, Slot, XCls, XEnt, XItem};
        use we_contracts::scales::ItemKind;
        use we_core::id::{ItemId, PlaceId};
        let knife = ItemId(5);
        let mut x = XFacts::new(ME).with(
            knife,
            XItem::new("knife", ItemKind::Tool, Slot::Hand, Ent::Actor(OTHER), 0.2).owned(OTHER),
        );
        x.place = Some(PlaceId(5));
        x.present = vec![ME, OTHER];
        x.cash.insert(ME, 10);
        x.prices.extend(known.map(|k| ("knife".to_string(), k)));
        x.parties.insert(
            OTHER,
            Party {
                agreed,
                ..Party::default()
            },
        );
        let f = XFrame::new(XCls::Buy, ME)
            .p(XEnt::Item(knife))
            .src(XEnt::Person(OTHER))
            .amount(amount);
        Staged::Things {
            f,
            x,
            roll: RollCtx::new(crate::family::THINGS, "buy", ME, None, 1000, 7),
        }
    }

    /// A named price is held against a known one, never against itself; who has accepted this very offer is not
    /// asked again; and every refusal of a trade tells what stood in the way.
    #[test]
    fn a_purchase_needs_a_known_price_or_a_yes() {
        let coarse = |s: &Staged| s.refusal().map(|r| r.coarse);
        assert_eq!(coarse(&buy_knife(4, Some(4), false)), None);
        // One coin for a knife that costs four.
        assert_eq!(
            coarse(&buy_knife(1, Some(4), false)),
            Some(RefuseReason::OtherRefused)
        );
        assert_eq!(coarse(&buy_knife(1, Some(4), true)), None);
        // Nobody knows what a knife costs: the offer is not its own fair price.
        assert_eq!(
            coarse(&buy_knife(1, None, false)),
            Some(RefuseReason::PriceUnknown)
        );
        assert_eq!(coarse(&buy_knife(1, None, true)), None);
        assert_eq!(
            coarse(&buy_knife(11, Some(11), true)),
            Some(RefuseReason::CostMoney)
        );
    }

    /// A price times an amount past the range of the counter is a price he cannot pay, not a crash or a bargain.
    #[test]
    fn a_huge_bill_is_too_much_money() {
        use crate::things::{XCls, XEnt};
        let mut x = XFacts::new(ME);
        x.present = vec![ME, OTHER];
        x.cash.insert(ME, 10);
        x.prices.insert("soap".into(), u32::MAX / 2 + 1);
        x.things
            .insert(OTHER, BTreeMap::from([("soap".to_string(), 2)]));
        let soap = we_contracts::keys::GoodId::new("soap").unwrap();
        let f = XFrame::new(XCls::Buy, ME)
            .p(XEnt::Counted(soap))
            .src(XEnt::Person(OTHER))
            .amount(2);
        let s = Staged::Things {
            f,
            x,
            roll: RollCtx::new(crate::family::THINGS, "buy", ME, None, 1000, 7),
        };
        assert_eq!(s.refusal().map(|r| r.coarse), Some(RefuseReason::CostMoney));
    }

    /// Teaching or learning 'topic' with the skills in melee of the actor and of the other person.
    fn lesson(
        cls: crate::knowledge::KCls,
        topic: Option<&str>,
        mine: u8,
        theirs: Option<u8>,
    ) -> Staged {
        use we_contracts::scales::HearLevel;
        let mut x = KFacts::human(ME);
        x.skills.insert(SkillId::MELEE, mine);
        x.recipient = theirs.map(|t| crate::knowledge::KHearer {
            id: OTHER,
            present: true,
            seen: true,
            hears: Some(HearLevel::Words),
            native: "l0".into(),
            langs: Vec::new(),
            skills: BTreeMap::from([(SkillId::MELEE, t)]),
        });
        let mut f = KFrame::new(cls, ME);
        f.topic = topic.map(str::to_string);
        f.recipient = theirs.map(|_| OTHER);
        Staged::Knowledge {
            f,
            x,
            roll: RollCtx::new(crate::family::KNOWLEDGE, cls.key(), ME, None, 1000, 7),
            fraction: 1.0,
        }
    }

    /// The pupil, and not the teacher, gets the mark of a lesson; a teacher must be clearly above him.
    #[test]
    fn a_lesson_marks_the_pupil() {
        use crate::knowledge::KCls;
        let s = lesson(KCls::Teach, Some("melee"), 60, Some(20));
        assert_eq!(s.refusal(), None);
        let run = s.run_at(Degree::Success);
        assert_eq!(run.delegate, None);
        let o = run.outcome.unwrap();
        let marks: Vec<_> = o
            .effects
            .iter()
            .filter_map(|e| {
                if let SocEffect::SkillMark { who, skill, marks } = e {
                    Some((*who, *skill, *marks))
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(marks, vec![(OTHER, SkillId::MELEE, 1)]);
        assert!(
            o.effects.contains(&SocEffect::Known {
                who: OTHER,
                key: "learned:melee".into(),
                vals: Vals::new()
            }),
            "{o:?}"
        );

        let key = |s: Staged| s.refusal().map(|r| r.key);
        assert_eq!(
            key(lesson(KCls::Teach, Some("melee"), 30, Some(20))).as_deref(),
            Some("teacher_weak")
        );
        assert_eq!(
            key(lesson(KCls::Teach, Some("melee"), 60, None)).as_deref(),
            Some("no_pupil")
        );
        assert_eq!(
            key(lesson(KCls::Teach, None, 60, Some(20))).as_deref(),
            Some("what_skill")
        );
        // Learning asks the same of the teacher.
        assert_eq!(key(lesson(KCls::Learn, Some("melee"), 20, Some(60))), None);
        assert_eq!(
            key(lesson(KCls::Learn, Some("melee"), 20, Some(30))).as_deref(),
            Some("teacher_weak")
        );
    }

    /// A refusal keeps its own reason; without the seconds of the body its attempt takes no time.
    #[test]
    fn an_untimed_refusal_keeps_its_reason_and_takes_no_time() {
        let timed = open_door(DoorState::Locked, ME).refusal().unwrap();
        let untimed = open_door(DoorState::Locked, OTHER).refusal().unwrap();
        assert!(timed.attempt);
        assert_eq!(
            untimed,
            StagedRefusal {
                attempt: false,
                ..timed
            }
        );
    }
}
