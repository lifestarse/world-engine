//! we-names: procedural languages and names (spec s05; ARCHITECTURE.md sections 3, 12, 13, decision 7).
//!
//! Every name is a pure function of `(world seed, language, kind, natural key, sex)`. This crate itself stores
//! nothing in a snapshot except explicit overrides (`NameRegistry`) and history-made language splits
//! (`LanguageTree`). The world state also keeps the display names already given to persons and sites as text, so
//! the snapshot carries `NameService::generator_hash` and a save of another generator is refused (DECISIONS 24,
//! s05 8.10).
//!
//! * `proto` / `language`: proto-languages per family (4 daughters each), daughter drift by regular sound
//!   changes, \[NEW\] history splits, language distance and mutual intelligibility.
//! * `word`: word and name generation for every `NameKind` (persons, families, places, polities, ...).
//! * `convention`: \[NEW\] naming conventions as data (part order, patronymics, surname inheritance, marriage,
//!   namesakes, epithets) and full person names.
//! * `bank`: optional real-name bank loaded from a `DataPack` (no data is shipped; decision 7).
//! * `ortho` / `inflect`: orthography and inflection plugin traits; default Latin, no inflection. The
//!   Russian plugin is not built (decision 7).
//! * `service`: `NameService` (config + immutable caches), `registry`: `NameRegistry` world component with
//!   events. Approximate-quantity bands (s05 3.12) live in `we_checks::approx`, where perception can
//!   reach them (no production caller yet, requests/we-names.md).
//!
//! Layer 1: takes plain numbers and core ids only (no `we-contracts`). All randomness goes through
//! `we_core::rng` streams under the domains listed in `DOMAINS`. No Python bit-parity (decision 3).
#![forbid(unsafe_code)]

pub mod bank;
pub mod change;
pub mod convention;
pub mod error;
pub mod inflect;
pub mod key;
pub mod language;
pub mod meaning;
pub mod ortho;
pub mod phoneme;
pub mod proto;
pub mod record;
pub mod registry;
pub mod rngx;
pub mod rule;
pub mod service;
pub mod word;

pub use bank::{BankIssue, CultureCode, NamingConvention, RealNameBank};
pub use change::{SoundChange, SoundChangeKind};
pub use convention::{Convention, MarriageRule, ParentName, PersonNameRequest, SurnameRule};
pub use error::NameError;
pub use inflect::{Inflector, NullInflector, PluralCategory};
pub use key::{
    FamilyId, FormSource, Gender, LanguageId, NameKey, NameKind, NameOrder, Number, PlaceSub, Sex,
    Slot,
};
pub use language::{intelligibility, Language, LanguageTree, SplitNode};
pub use meaning::{meaning, meaning_by_key, meanings, Meaning, MeaningId, Terrain};
pub use ortho::{Filter, IpaOrthography, LatinOrthography, Orthography};
pub use phoneme::{Morph, Phoneme, StressRule, SyllableTemplate};
pub use proto::ProtoLanguage;
pub use record::{InflectedForms, NameDraft, NamePart, NameRecord, PartRole, RECORD_VERSION};
pub use registry::{
    LanguageSplit, NameAssigned, NameEvent, NameOverride, NameRegistry, NameRenamed, NameReverted,
    RenameCause,
};
pub use rule::{FeatureRule, RuleError, RULE_PRESETS};
pub use service::{Contact, NameRequest, NameService, NamesSettings};
pub use word::WordTrace;

/// Version of the generator algorithms; enters `NameService::generator_hash`. Bump on any change of output.
/// 3: bank feminine surnames also change the native `src` (B2), invalid plugin forms are frozen.
/// 4: a patronymic or an epithet that cannot be composed is an error; the name used to come back without it.
///    A married person who takes the spouse's surname (`MarriageRule::Take`) no longer needs the word of the own
///    line, so a birth surname that cannot be composed no longer makes that name an error.
/// 5: a patronymic whose only direct form is forbidden is joined with the link vowel.
pub const GENERATOR_VERSION: u32 = 5;

/// RNG domains of this crate (ARCHITECTURE.md 5.3).
pub mod domains {
    use we_core::rng::Domain;
    /// Proto-language inventory and templates (s05 3.1 "names-proto").
    pub const PROTO: Domain = Domain("names.proto");
    /// Proto root of a meaning ("names-root").
    pub const ROOT: Domain = Domain("names.root");
    /// Root length ("names-rlen").
    pub const RLEN: Domain = Domain("names.rlen");
    /// Proto-morpheme fill ("names-morph").
    pub const MORPH: Domain = Domain("names.morph");
    /// Proto-morpheme shape ("names-shape").
    pub const SHAPE: Domain = Domain("names.shape");
    /// Daughter language ("names-lang").
    pub const LANG: Domain = Domain("names.lang");
    /// Word attempt ("names-word").
    pub const WORD: Domain = Domain("names.word");
    /// \[NEW\] Changes added by a history split.
    pub const SPLIT: Domain = Domain("names.split");
    /// \[NEW\] Id of a split daughter.
    pub const SPLIT_ID: Domain = Domain("names.split_id");
    /// \[NEW\] Naming convention of a procedural language.
    pub const CONVENTION: Domain = Domain("names.convention");
    /// \[NEW\] Person-name assembly choices (namesakes, epithet morpheme).
    pub const PERSON: Domain = Domain("names.person");
    /// Real-name bank picks ("earth" unit draws).
    pub const BANK: Domain = Domain("names.bank");
    /// Culture of a language ("earth-culture").
    pub const CULTURE: Domain = Domain("names.culture");
}

/// Every RNG domain of this crate (checked for global uniqueness in we-world).
pub const DOMAINS: &[we_core::rng::Domain] = &[
    domains::PROTO,
    domains::ROOT,
    domains::RLEN,
    domains::MORPH,
    domains::SHAPE,
    domains::LANG,
    domains::WORD,
    domains::SPLIT,
    domains::SPLIT_ID,
    domains::CONVENTION,
    domains::PERSON,
    domains::BANK,
    domains::CULTURE,
];

/// Event kinds of this crate with their audiences.
pub const KIND_AUDIENCES: &[(&str, we_core::event::Audience)] = &[
    (
        <NameAssigned as we_core::event::EventPayload>::KIND,
        <NameAssigned as we_core::event::EventPayload>::AUDIENCE,
    ),
    (
        <NameRenamed as we_core::event::EventPayload>::KIND,
        <NameRenamed as we_core::event::EventPayload>::AUDIENCE,
    ),
    (
        <NameReverted as we_core::event::EventPayload>::KIND,
        <NameReverted as we_core::event::EventPayload>::AUDIENCE,
    ),
    (
        <LanguageSplit as we_core::event::EventPayload>::KIND,
        <LanguageSplit as we_core::event::EventPayload>::AUDIENCE,
    ),
];

/// Key-encoding tags of this crate's `KeyPart` types (`rng::tag::USER` range).
pub(crate) mod keytag {
    use we_core::rng::tag::USER;
    pub const PHONEME: u8 = USER;
    pub const LANGUAGE: u8 = USER + 1;
    pub const FAMILY: u8 = USER + 2;
    pub const KIND: u8 = USER + 3;
    pub const SEX: u8 = USER + 4;
    pub const NAME_KEY: u8 = USER + 5;
    pub const SLOT: u8 = USER + 6;
    pub const MEANING: u8 = USER + 7;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn domains_unique_and_prefixed() {
        assert!(we_core::rng::assert_unique_domains(&[DOMAINS, we_core::DOMAINS]).is_ok());
        assert!(DOMAINS.iter().all(|d| d.0.starts_with("names.")));
        assert!(
            we_core::event::check_kinds(&[KIND_AUDIENCES, we_core::event::KIND_AUDIENCES]).is_ok()
        );
    }
}
