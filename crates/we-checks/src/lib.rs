//! we-checks: the judge kernel of the world engine (spec p6, all but 3.17 sky light, which is in we-sky;
//! and the approximate quantities of spec s05 3.12, the rest of which is in we-names).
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
//! * the number-free observation filter (`observe`) and typed event payloads (`events`);
//! * approximate quantities for a glance estimate (`approx`, s05 3.12), kept here so that we-perception
//!   (layer 2) can reach them. No engine code calls them yet: the glance estimate itself (s05 8.12) is
//!   OPEN in requests/we-names.md.
//!
//! Layer 1: plain numbers in, plain numbers out; no dependency on we-contracts (ARCHITECTURE.md 4, rule 4).
#![forbid(unsafe_code)]
// `!(x > 0.0)` is used on purpose: it is true for NaN as well.
#![allow(clippy::neg_cmp_op_on_partial_ord)]

pub mod actor;
pub mod approx;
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

pub use actor::{Actor, Attr, Capacities, CondState, Condition, DamageKind, Memory, VitalStatus, Wound, WoundCare};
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

/// \[NEW\] `RawId::TAG`s of the ids this crate declares with `define_id!` (requests/we-checks.md 1), for a
/// workspace uniqueness test next to the `DOMAINS` one. `WoundId` is we-core's and is not listed here.
/// (Not `ID_TAGS`: `we_contracts::control::ID_TAGS` is a different list, the text-form tags of leak guards.)
pub const RAW_ID_TAGS: &[&str] = &[
    <ids::TopicId as we_core::id::RawId>::TAG,
    <ids::GroundId as we_core::id::RawId>::TAG,
    <ids::DiseaseId as we_core::id::RawId>::TAG,
    <ids::AttackId as we_core::id::RawId>::TAG,
];

/// \[NEW\] Key tags this crate takes in the `we_core::rng::tag::USER..` range (requests/we-checks.md 2), as
/// (offset from `tag::USER`, the `KeyPart` type, the encoding that follows the tag). These parts are put into
/// keys under we-checks streams (`DICE_DOMAIN`, `KEY_DOMAIN`, `ID_DOMAIN`); the overlaps with other crates'
/// USER tags are listed in requests/we-checks.md 2. The encodings are pinned by `tag_tests`.
pub const USER_KEY_TAGS: &[(u8, &str, &str)] = &[
    (dice::TAG_SCOPE - we_core::rng::tag::USER, "DiceScope", "uint(scope code), uint(custom n or 0)"),
    (dice::TAG_ROLL_KEY - we_core::rng::tag::USER, "RollKey", "raw 16 bytes of the key"),
    (saves::TAG_SAVE_KIND - we_core::rng::tag::USER, "SaveKind", "uint(variant index)"),
];

/// Event kinds of this crate with their audience (we-core 6.2: checked by `event::check_kinds`).
pub const KIND_AUDIENCES: &[(&str, we_core::event::Audience)] = events::KIND_AUDIENCES;

#[cfg(test)]
mod tag_tests {
    use super::*;

    #[test]
    fn raw_id_tags_are_unique_and_match_the_ids() {
        let mut t = RAW_ID_TAGS.to_vec();
        t.sort_unstable();
        t.dedup();
        assert_eq!(t.len(), RAW_ID_TAGS.len(), "duplicate id tag in {RAW_ID_TAGS:?}");
        assert_eq!(RAW_ID_TAGS, &["tp", "gr", "dz", "at"]);
        assert!(!RAW_ID_TAGS.contains(&<WoundId as we_core::id::RawId>::TAG), "WoundId belongs to we-core");
        assert!(TopicId::named("x").to_string().starts_with("tp_"));
    }

    #[test]
    fn user_key_tags_are_unique() {
        let mut t: Vec<u8> = USER_KEY_TAGS.iter().map(|&(o, _, _)| o).collect();
        t.sort_unstable();
        t.dedup();
        assert_eq!(t.len(), USER_KEY_TAGS.len());
        let names: Vec<(u8, &str)> = USER_KEY_TAGS.iter().map(|&(o, n, _)| (o, n)).collect();
        assert_eq!(names, [(0, "DiceScope"), (1, "RollKey"), (2, "SaveKind")]);
    }

    /// The table's encodings are the real ones: hashing the part equals hashing the documented bytes.
    #[test]
    fn user_key_tag_encodings_match_the_table() {
        use we_core::rng::{tag, Key128, KeyHasher, KeyPart};
        let parent = Key128 { k0: 7, k1: 11 };
        let of = |p: &dyn Fn(&mut KeyHasher)| {
            let mut h = KeyHasher::new(parent);
            p(&mut h);
            h.finish()
        };
        let scope = DiceScope::Custom(5);
        assert_eq!(of(&|h| scope.absorb(h)), of(&|h| { h.tag(tag::USER); h.uint(9); h.uint(5); }));
        let rk = RollKey::new(("x", 1u64));
        assert_eq!(of(&|h| rk.absorb(h)), of(&|h| { h.tag(tag::USER + 1); h.raw(&rk.raw().to_bytes()); }));
        let sk = saves::SaveKind::Fear;
        assert_eq!(of(&|h| sk.absorb(h)), of(&|h| { h.tag(tag::USER + 2); h.uint(sk as u64); }));
    }
}
