//! Ids owned by this crate (ARCHITECTURE.md 5.1: subsystem ids are declared where they are owned).

use we_core::id::derive_id;
use we_core::rng::{Domain, Key128, KeyPart, Stream};
use we_core::scale::SkillId;

we_core::define_id!(
    /// A knowledge topic in an actor's memory (p6 2.3). Distinct from `SkillId` (fixes p6 7.15).
    TopicId, "tp");
we_core::define_id!(
    /// One argument, benefit or threat put on the table in a persuasion (p6 2.7).
    GroundId, "gr");
we_core::define_id!(
    /// A disease an actor's body may be immune to (p6 2.2).
    DiseaseId, "dz");
/// A wound: the workspace-wide id of we-core. Derived from the attack that made it, so applying
/// it twice is a no-op (p6 3.14); the derivations are the [`WoundIds`] trait.
pub use we_core::id::WoundId;
we_core::define_id!(
    /// One resolved attack (replaces the Python seal as the identity of an exchange, p6 8.1).
    AttackId, "at");

/// Domain of ids derived from names and exchanges in this crate.
pub const ID_DOMAIN: Domain = Domain("checks.id");

fn id_stream() -> Stream {
    Stream::from_key(Key128 { k0: 0, k1: 0 }).domain(ID_DOMAIN)
}

impl TopicId {
    /// Topic id of a free-form name (content tables name topics; the id is a pure function of the name).
    pub fn named(name: &str) -> TopicId {
        derive_id(id_stream(), ("topic", name))
    }
    /// The topic that stands for a skill: `knows` of this topic also counts the skill level
    /// (the explicit skill -> topic mapping of p6 7.15).
    pub fn of_skill(skill: SkillId) -> TopicId {
        derive_id(id_stream(), ("skill_topic", skill))
    }
}

impl GroundId {
    pub fn named(name: &str) -> GroundId {
        derive_id(id_stream(), ("ground", name))
    }
}

impl DiseaseId {
    pub fn named(name: &str) -> DiseaseId {
        derive_id(id_stream(), ("disease", name))
    }
}

impl AttackId {
    pub(crate) fn derive(part: impl KeyPart) -> AttackId {
        derive_id(id_stream(), ("attack", part))
    }
}

/// Derivations of wound ids (the id type itself is `we_core::id::WoundId`, shared with
/// we-contracts). Bring the trait into scope to write `WoundId::of_attack(..)`.
pub trait WoundIds: Sized {
    /// The wound of the defender made by an attack.
    fn of_attack(attack: AttackId) -> Self;
    /// The striker's own hand wound of an attack (bare fist on rigid armour).
    fn striker_of_attack(attack: AttackId) -> Self;
    /// \[NEW\] A wound from a non-combat source (falls, burns, hazards) keyed by its natural key.
    fn derived(part: impl KeyPart) -> Self;
}

impl WoundIds for WoundId {
    fn of_attack(attack: AttackId) -> WoundId {
        derive_id(id_stream(), ("wound", attack, 0u8))
    }
    fn striker_of_attack(attack: AttackId) -> WoundId {
        derive_id(id_stream(), ("wound", attack, 1u8))
    }
    fn derived(part: impl KeyPart) -> WoundId {
        derive_id(id_stream(), ("wound_other", part))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use we_core::id::RawId;

    #[test]
    fn ids_are_stable_and_distinct() {
        assert_eq!(TopicId::named("anatomy"), TopicId::named("anatomy"));
        assert_ne!(TopicId::named("anatomy"), TopicId::named("botany"));
        assert_ne!(TopicId::of_skill(SkillId::MELEE), TopicId::named("melee"));
        let a = AttackId::derive(7u64);
        assert_ne!(WoundId::of_attack(a), WoundId::striker_of_attack(a));
        assert!(WoundId::of_attack(a).is_derived());
        assert!(TopicId::named("x").to_string().starts_with("tp_"));
    }
}
