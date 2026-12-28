//! we-acts: the universal action pipeline of the world engine (spec s11).
//!
//! An intent arrives as a frame (class plus role bindings) and goes through
//!
//! ~~~text
//! frame -> plan      decompose over the closed set of 65 primitives        (plan, catalog, prim)
//!       -> ruling    physics, body and perception may refuse;
//!                    society only qualifies (offences)                     (judge)
//!       -> cost      seconds from base times and tempo, time-weighted MET  (cost)
//!       -> roll      skill check through the 'SkillPort' (we-checks)       (system)
//!       -> outcome   degree -> typed effects and a feeling                 (outcome)
//!       -> process   long acts advance, finish or are interrupted          (process, system)
//!       -> traces    footprints, ash, stains with lifetimes                (trace)
//!       -> notice    which observers notice, by their existing percepts    (notice)
//!       -> offer     ranked menu of feasible (class, target) pairs         (offer)
//! ~~~
//!
//! The core is pure: upper layers build a 'Facts' snapshot per actor, the pipeline returns rulings,
//! effects and events, and the world applies them. The only state is 'ActsStore' (traces, processes,
//! log, made things, energy records, roll counter), mutated only by this crate (ARCHITECTURE.md 8.3).
//! Action families implement 'ActFamily' in their own crates and are registered by the world.
//!
//! Randomness: none of its own. The roll goes through we-checks dice keyed by
//! ("acts", family, actor, skill, n) with n the store's roll counter.
#![forbid(unsafe_code)]
// '!(x > 0.0)' is used on purpose: it is true for NaN as well.
#![allow(clippy::neg_cmp_op_on_partial_ord)]

pub mod catalog;
pub mod cost;
pub mod coverage;
pub mod error;
pub mod events;
pub mod judge;
pub mod notice;
pub mod offer;
pub mod outcome;
pub mod plan;
pub mod prim;
pub mod process;
pub mod system;
pub mod timeuse;
pub mod trace;

#[cfg(test)]
mod tests;

pub use catalog::{
    beast_caps, human_caps, ActsCatalog, ClassDef, CoreData, FamilyData, FamilyId, PropRow,
    RuleRow, StepBind, StepTemplate, Transform,
};
pub use cost::{duration_class, plan_met, plan_seconds, step_seconds};
pub use cost::{walk_met, WALK_MET};
pub use coverage::{
    text_verbs, verb_coverage, verb_lemma, LexiconReach, Reach, VerbCoverage, VerbReach, VnIndex,
    VnStatus,
};
pub use error::CatalogError;
pub use events::ActEvent;
pub use judge::{
    judge, judge_family_plan, judge_step, judge_with, quals, ActRuling, JudgeRules, Offence,
};
pub use notice::{noticed, notices, signature, ActSignature, NoticeRec, ObserverView};
pub use offer::{offer, offer_default, OfferRow, OfferUtility, PlainUtility};
pub use outcome::{
    body_wound, lower, outcome, ActEffect, ActResult, ActWound, MadeKey, OutcomeCtx, Severity,
    WoundSite,
};
pub use plan::{decompose, entity, frame_faults, human_facts, Facts, FrameFault, Plan, Step};
pub use prim::{
    BodyNeed, EffectSpec, MetKey, Need, Prim, PrimDef, PrimGroup, Risk, SightSig, SignalKind,
    SmellSig, SoundSig,
};
pub use process::{ProcState, Process};
pub use system::{
    ActFamily, ActLogEntry, ActObservation, ActsStore, AttemptCtx, AttemptReport, DailyCtx,
    DailyWorld, DayActs, DayWeatherView, Families, FixedRoller, MadeRec, MetRec, ProcessReport,
    ProcessWorld, RollSpec, Rolled, SheetRoller, SkillPort, SnowPack,
};
pub use timeuse::{
    compare_bls, time_use, BlsComparison, BlsDelta, BlsGroup, TimeUse, ATUS_MAJORS, BLS_2023,
};
pub use trace::{TraceEnv, TraceRec, TraceStore};
pub use we_contracts::acts::{GraspSlot, SlotKind, SlotUse, Unbound};

/// RNG domains owned by this crate: none (rolls use the we-checks dice domains).
pub const DOMAINS: &[we_core::rng::Domain] = &[];
/// Event kinds of this crate with their audience.
pub const KIND_AUDIENCES: &[(&str, we_core::event::Audience)] = events::KIND_AUDIENCES;
