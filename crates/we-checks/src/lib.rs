//! we-checks: the judge kernel of the world engine (spec p6, all but 3.17 sky light, which is in we-sky).
//!
//! An actor is a body in physical units plus a memory of skills and knowledge. Everything a check needs
//! comes from those two plus circumstances. This crate owns:
//!
//! * keyed dice on the we-core RNG (`dice`): d100, advantage, initiative; no SHA-256 dice, no HMAC seals;
//! * the reference physiological tables by age, anthropometry and cold constants (`body_ref`, `cold`),
//!   which we-body builds on (ARCHITECTURE.md section 12, decision 7);
//! * capacities, conditions, vital status (`actor`);
//! * the skill table and the registry of extra `SkillId`s (`skills`);
//! * d100 targets, degrees, difficulty and environment modifiers, recall, opposed checks, expected
//!   success, assisted checks, extended tasks, practice (`resolve`);
//! * perception and contests (`senses`, `contests`);
//! * the combat kernel: hit location, penetration, tolerances, bleeding, initiative, turns (`combat`);
//! * saves (`saves`) and persuasion (`social`);
//! * the number-free observation filter (`observe`) and typed event payloads (`events`).
//!
//! Layer 1: plain numbers in, plain numbers out; no dependency on we-contracts (ARCHITECTURE.md 4, rule 4).
#![forbid(unsafe_code)]
// `!(x > 0.0)` is used on purpose: it is true for NaN as well.
#![allow(clippy::neg_cmp_op_on_partial_ord)]

pub mod actor;
pub mod body_ref;
pub mod cold;
pub mod combat;
pub mod contests;
pub mod dice;
pub mod error;
pub mod events;
pub mod ids;
pub mod judge;
pub mod observe;
pub mod resolve;
pub mod saves;
pub mod senses;
pub mod skills;
pub mod social;

pub use actor::{Actor, Attr, Capacities, CondState, Condition, DamageKind, Memory, VitalStatus, Wound};
pub use body_ref::{Body, BodyAttr, BodyOverrides};
pub use dice::{DiceScope, DiceSource, RollKey};
pub use error::{CheckError, Res};
pub use ids::{AttackId, DiseaseId, GroundId, TopicId, WoundId, WoundIds};
pub use judge::{Judge, Rules};
pub use resolve::{CheckCtx, CheckPlan, CheckResult, CheckSpec, Env, Footing, Tool, D100};
pub use skills::{SkillDef, SkillKind, SkillRegistry};

pub use we_core::scale::{BodyPart, Degree, Difficulty, SkillId};

/// RNG domains of this crate (ARCHITECTURE.md 5.3). A workspace test in we-world checks uniqueness.
pub const DOMAINS: &[we_core::rng::Domain] = &[
    dice::DICE_DOMAIN,
    dice::KEY_DOMAIN,
    ids::ID_DOMAIN,
];

/// Event kinds of this crate with their audience (we-core 6.2: checked by `event::check_kinds`).
pub const KIND_AUDIENCES: &[(&str, we_core::event::Audience)] = events::KIND_AUDIENCES;
