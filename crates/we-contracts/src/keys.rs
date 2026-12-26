//! Identifiers owned by the contracts layer and validated catalogue keys.
//!
//! Entity ids shared by several subsystems of layers 2..6 are declared here with 'we_core::define_id!'
//! (ARCHITECTURE.md 5.1). Catalogue keys (verbs, moves, act classes, goods, states, facts, materials)
//! are validated strings: they name rows of embedded tables, never entities.

use serde::{Deserialize, Serialize};

pub use we_core::id::{ActorId, CellId, CreatureId, GroupId, ItemId, PersonId, PlaceId, PlanetId, PolityId, ProcessId, ProvinceId, SceneId, SiteId};

we_core::define_id!(
    /// A door, window or gate of a place graph.
    DoorId, "dr");
we_core::define_id!(
    /// A side of a fight or a conflict (a polity, a band, a household defending itself).
    SideId, "sd");
we_core::define_id!(
    /// A language (proto-language or daughter). The names crate keeps its own plain numeric id; adapters
    /// above layer 1 convert.
    LangId, "lg");
we_core::define_id!(
    /// A species of a biosphere (life model).
    SpeciesId, "sp");
/// The template human species. Ids derived for other species never collide with it.
pub const HUMAN_SPECIES: SpeciesId = SpeciesId(1);
/// RNG domain of the fauna species ids (`SpeciesId::of_fauna`).
pub const FAUNA_SPECIES_DOMAIN: we_core::rng::Domain = we_core::rng::Domain("links.fauna.species_id");

impl SpeciesId {
    /// Species id of a fauna species by its ecology-row name in a world (requests we-body 7, we-links 12):
    /// stable for (seed, name). Ids 0 and 1 (none and the human species of we-cosmos) are never given: a
    /// derived id at or below 1 is moved up by 2, as in `we_cosmos::life::species::species_id`.
    pub fn of_fauna(seed: we_core::id::WorldSeed, name: &str) -> SpeciesId {
        let id: SpeciesId = we_core::id::derive_id(we_core::rng::Stream::root(seed).domain(FAUNA_SPECIES_DOMAIN), name);
        if id.0 <= HUMAN_SPECIES.0 {
            SpeciesId(id.0 + 2)
        } else {
            id
        }
    }
}

/// A wound on one body: the workspace-wide id of we-core (one type, requests we-body 6, we-sim 22).
pub use we_core::id::WoundId;
we_core::define_id!(
    /// A zone of an arena (ford, gate, wall...).
    ZoneId, "zn");
we_core::define_id!(
    /// An exit of an arena.
    ExitId, "ex");
we_core::define_id!(
    /// A unit inside a group.
    UnitId, "un");
we_core::define_id!(
    /// An order given by one person.
    OrderId, "od");
we_core::define_id!(
    /// A debt, loan or promise (person economy).
    ObligationId, "ob");
we_core::define_id!(
    /// A trace left at a place (footprint, ash, stain).
    TraceId, "tr");

/// '[a-z][a-z0-9_]*' (material keys: "wood", "wood_oak", "log2").
pub fn is_slug(s: &str) -> bool {
    let b = s.as_bytes();
    !b.is_empty() && b[0].is_ascii_lowercase() && b.iter().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'_')
}

/// '^[a-z0-9_]+(?:[.:-][a-z0-9_]+)*$' (fact keys "home.address", catalogue keys "fight.strike").
pub fn is_dotted(s: &str) -> bool {
    if s.is_empty() {
        return false;
    }
    let mut prev_sep = true;
    for c in s.bytes() {
        let word = c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_';
        let sep = matches!(c, b'.' | b':' | b'-');
        if word {
            prev_sep = false;
        } else if sep {
            if prev_sep {
                return false;
            }
            prev_sep = true;
        } else {
            return false;
        }
    }
    !prev_sep
}

key_type!(
    /// Key of a material: one key = one substance in fire, building, daylight and craft tables.
    MaterialKey, is_slug);
key_type!(
    /// Key of a knowledge fact ("x.y", "home:address", "p-1").
    FactId, is_dotted);
key_type!(
    /// World verb or family verb ("eat", "go", "open_door", "speak").
    VerbKey, is_dotted);
key_type!(
    /// Fight move key ("strike", "retreat", "bandage").
    MoveKey, is_dotted);
key_type!(
    /// Act class of the generic act pipeline ("cook", "dig", "carve").
    ClassId, is_dotted);
key_type!(
    /// A good of the economy (catalogue key: "grain", "bread", "knife").
    GoodId, is_dotted);
key_type!(
    /// A state key of an item or place ("lit", "open", "cooked").
    StateKey, is_dotted);
key_type!(
    /// The exact kind of a trace ("lock_scratches", "rope_bits", "pyre_ash", "footprint"): the family key
    /// next to the coarse `effect::TraceKind`, so perception can tell what exactly lies there (s11 2:
    /// `TraceKind::Other(Sym)`; requests/we-acts-material.md 4, we-acts-social.md 1).
    TraceKey, is_dotted);

impl From<crate::effect::TraceKind> for TraceKey {
    /// A core trace: the coarse kind is the exact kind (every TraceKind key is a valid TraceKey,
    /// checked by `trace_key_of_every_kind_is_its_key`).
    fn from(k: crate::effect::TraceKind) -> TraceKey {
        TraceKey(k.key().to_string())
    }
}

key_type!(
    /// A property key of an entity or place ("sharp", "water", "fire").
    PropKey, is_dotted);
key_type!(
    /// A conversation topic.
    TopicKey, is_dotted);
key_type!(
    /// What an order asks ("hold", "attack", "fall_back").
    ActionKey, is_dotted);
key_type!(
    /// A catalogue spec key of an item (gear catalogue, weapons, armour, counted things).
    SpecKey, is_dotted);
key_type!(
    /// A scene key (stable name of a scene inside its site).
    SceneKey, is_dotted);
key_type!(
    /// A tech stage name (society TECHS).
    TechKey, is_dotted);
key_type!(
    /// A biome key of the planet model.
    BiomeKey, is_dotted);
key_type!(
    /// A key of a side task or side sign.
    SignKey, is_dotted);
key_type!(
    /// A condition of a physics check sheet ("prone", "grappled").
    ConditionKey, is_dotted);
key_type!(
    /// A weapon or armour row of the physics tables ("fist", "sword", "gambeson").
    WeaponKey, is_dotted);
key_type!(
    /// Currency code of a polity ("crown").
    CurrencyKey, is_dotted);
key_type!(
    /// Duration key for body timing ("strike", "drag", "syllable").
    DurationKey, is_dotted);
key_type!(
    /// A visible appearance trait key ("hair", "beard", "build").
    TraitKey, is_dotted);

/// Handle of a controller session (ARCHITECTURE.md 9.2). Not an entity id; never derived from one.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Default)]
#[serde(transparent)]
pub struct ControllerId(pub u64);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn material_key_grammar() {
        for good in ["wood", "wood_oak", "log2", "a"] {
            assert!(MaterialKey::new(good).is_ok(), "{good}");
        }
        for bad in ["", "Wood", "дерево", "2wood", "_wood", "wood oak", "wood\n"] {
            assert!(MaterialKey::new(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn fact_key_grammar() {
        for good in ["x.y", "home:address", "a-b.c_1", "x"] {
            assert!(FactId::new(good).is_ok(), "{good}");
        }
        for bad in ["", "Плохо", "x..y", ".x", "x.", "X.y", "x y"] {
            assert!(FactId::new(bad).is_err(), "{bad:?}");
        }
        let f: FactId = serde_json::from_str("\"x.y\"").unwrap();
        assert_eq!(serde_json::to_string(&f).unwrap(), "\"x.y\"");
        assert!(serde_json::from_str::<FactId>("\"X\"").is_err());
    }

    #[test]
    fn ids_text_form() {
        assert_eq!(DoorId(1).to_string(), "dr_0000000000000001");
        assert_eq!("sd_00000000000000ff".parse::<SideId>().unwrap(), SideId(255));
    }

    #[test]
    fn trace_key_of_every_kind_is_its_key() {
        use crate::effect::TraceKind;
        for i in 0.. {
            let Some(k) = TraceKind::from_index(i) else { break };
            let key = TraceKey::from(k);
            assert_eq!(key.as_str(), k.key());
            assert!(TraceKey::is_valid(key.as_str()), "{k:?}");
        }
        assert!(TraceKey::new("lock_scratches").is_ok());
        assert!(TraceKey::new("rope bits").is_err());
    }
}
