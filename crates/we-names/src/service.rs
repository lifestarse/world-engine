//! `NameService` (s05 4): config, plugins and immutable caches. Every result is a pure function of the
//! inputs; caches never change results (tested with caches cleared).

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex, MutexGuard};

use serde::{Deserialize, Serialize};
use we_core::canon::{CanonError, Fingerprint, Hash128};
use we_core::config::{ConfigError, Validate};
use we_core::data::{data_hash, Embedded};
use we_core::error::InvalidReason;
use we_core::id::WorldSeed;
use we_core::rng::RNG_VERSION;
use we_core::store::Lru;

use crate::bank::{CultureCode, NamingConvention, RealNameBank};
use crate::convention::{
    epithet, namesake, patronymic, MarriageRule, ParentName, PersonNameRequest, SurnameRule,
};
use crate::error::NameError;
use crate::inflect::{guess_gender, Inflector, NullInflector};
use crate::key::{
    FamilyId, FormSource, Gender, LanguageId, NameKey, NameKind, NameOrder, Number, Sex,
};
use crate::language::{distance, intelligibility, Language, LanguageTree, SplitNode, EMPTY_TREE};
use crate::meaning::{Terrain, MEANINGS_TSV};
use crate::ortho::{Filter, LatinOrthography, Orthography};
use crate::proto::ProtoLanguage;
use crate::record::{InflectedForms, NameDraft, NamePart, NameRecord, PartRole, RECORD_VERSION};
use crate::word::{self, Limits, WordSpec, WordTrace, ATTEMPTS, MAX_PHONEMES, MAX_SYLLABLES};

/// s05 3.7: LRU of 65 536 records.
pub const RECORD_CACHE: u32 = 65_536;
/// Languages kept in the cache.
pub const LANGUAGE_CACHE: usize = 1024;
/// \[NEW\] Variants tried by `make_unique` before accepting a duplicate (s05 8.6).
pub const UNIQUE_MAX_VARIANTS: u16 = 64;

/// Settings of a [`NameService`]. The world config has no names section: the engine runs on the defaults
/// ([`NameService::default_service`]). A snapshot does not store the settings either, only
/// [`NameService::generator_hash`], which covers every field except `record_cache` (a cache size never
/// changes a name).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct NamesSettings {
    /// Python names_id "n1" vs None: a world without names.
    pub enabled: bool,
    /// World-reserved substrings no generated name may contain (replaces the book's banned list).
    pub reserved_substrings: Vec<String>,
    /// s05 3.5: 4.
    pub max_syllables: u8,
    /// s05 3.5 MAX_LETTERS 12, counted in phonemes (B6).
    pub max_phonemes: u8,
    /// s05 3.5: 64.
    pub attempts: u16,
    /// Record cache size.
    pub record_cache: u32,
}

impl Default for NamesSettings {
    fn default() -> Self {
        NamesSettings {
            enabled: true,
            reserved_substrings: Vec::new(),
            max_syllables: MAX_SYLLABLES,
            max_phonemes: MAX_PHONEMES,
            attempts: ATTEMPTS,
            record_cache: RECORD_CACHE,
        }
    }
}

impl Validate for NamesSettings {
    fn validate(&self) -> Vec<ConfigError> {
        let mut e = Vec::new();
        if self.max_syllables == 0 {
            e.push(ConfigError::new(
                "names.max_syllables",
                InvalidReason::Other("must be at least 1"),
            ));
        }
        if self.max_phonemes < 2 {
            e.push(ConfigError::new(
                "names.max_phonemes",
                InvalidReason::Other("must be at least 2"),
            ));
        }
        if self.attempts == 0 {
            e.push(ConfigError::new(
                "names.attempts",
                InvalidReason::Other("must be at least 1"),
            ));
        }
        if self.reserved_substrings.iter().any(|s| s.trim().is_empty()) {
            e.push(ConfigError::new(
                "names.reserved_substrings",
                InvalidReason::Empty,
            ));
        }
        e
    }
}

/// \[NEW\] Language contact for loanwords (s05 8.4).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Contact {
    pub lang: LanguageId,
    /// Chance per meaningful root to borrow the neighbour's root, permille.
    pub permille: u16,
}

/// A name request (s05 4).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NameRequest {
    pub lang: LanguageId,
    pub kind: NameKind,
    pub key: NameKey,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sex: Option<Sex>,
    /// Real-name bank culture (persons and families only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub culture: Option<CultureCode>,
    /// Lineage surname (base form) overriding the family part of a bank person name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lineage_surname: Option<String>,
    /// \[NEW\] uniqueness variant.
    #[serde(default)]
    pub variant: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub contact: Option<Contact>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub terrain: Vec<Terrain>,
}

impl NameRequest {
    pub fn new(lang: LanguageId, kind: NameKind, key: NameKey) -> NameRequest {
        NameRequest {
            lang,
            kind,
            key,
            sex: None,
            culture: None,
            lineage_surname: None,
            variant: 0,
            contact: None,
            terrain: Vec::new(),
        }
    }
    pub fn person(lang: LanguageId, key: NameKey, sex: Sex) -> NameRequest {
        NameRequest {
            sex: Some(sex),
            ..NameRequest::new(lang, NameKind::Person, key)
        }
    }
    pub fn with_sex(mut self, sex: Sex) -> Self {
        self.sex = Some(sex);
        self
    }
    pub fn with_culture(mut self, c: CultureCode) -> Self {
        self.culture = Some(c);
        self
    }
    pub fn with_terrain(mut self, t: &[Terrain]) -> Self {
        let mut v = t.to_vec();
        v.sort();
        v.dedup();
        self.terrain = v;
        self
    }
    pub fn with_contact(mut self, lang: LanguageId, permille: u16) -> Self {
        self.contact = Some(Contact {
            lang,
            permille: permille.min(1000),
        });
        self
    }
    pub fn with_variant(mut self, v: u16) -> Self {
        self.variant = v;
        self
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// The error for a part of a person name that no linking consonant makes acceptable. Its stem and morpheme
/// are fixed, so there is one attempt.
fn part_exhausted(lang: &Language, part: &str, key: &NameKey) -> NameError {
    NameError::Exhausted {
        lang: lang.id.text(),
        kind: part.to_string(),
        key: key.canonical(),
        attempts: 1,
        links: lang.link_options().len(),
    }
}

/// The split path of a language (`LanguageTree::path`), shared by the keys of one request.
type SplitPath = Arc<[SplitNode]>;
/// Language cache key: the id and its split path.
type LangCacheKey = (LanguageId, SplitPath);
/// Record cache key: the request and the split paths of its language and of the one it borrows from.
type RecordCacheKey = (NameRequest, SplitPath, Option<SplitPath>);

/// The names oracle.
pub struct NameService {
    settings: NamesSettings,
    limits: Limits,
    filter: Filter,
    display: Arc<dyn Orthography>,
    inflector: Arc<dyn Inflector>,
    bank: Option<Arc<RealNameBank>>,
    protos: Mutex<Lru<FamilyId, Arc<ProtoLanguage>>>,
    /// Keyed by the id and its split path, so a cached language never depends on which tree built it.
    langs: Mutex<Lru<LangCacheKey, Arc<Language>>>,
    /// Keyed by the request and the split paths of its languages (same reason).
    records: Mutex<Lru<RecordCacheKey, Arc<NameRecord>>>,
}

impl core::fmt::Debug for NameService {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("NameService")
            .field("settings", &self.settings)
            .field("canonical", &self.filter.orthography().id())
            .field("display", &self.display.id())
            .field("inflector", &self.inflector.id())
            .field("bank", &self.bank.as_ref().map(|b| b.hash()))
            .finish()
    }
}

#[derive(Serialize)]
struct GeneratorFacts<'a> {
    generator: u32,
    rng: u32,
    meanings: Hash128,
    enabled: bool,
    canonical: &'a str,
    forbidden: &'a [String],
    max_syllables: u8,
    max_phonemes: u8,
    attempts: u16,
    bank: Option<Hash128>,
}

/// The hash of generator facts, or why they have none. Not `fingerprint`: that hashes the error text of a
/// value without a canonical form, so two different generators would compare equal.
fn facts_hash<T: Serialize>(facts: &T) -> Result<Hash128, CanonError> {
    facts.try_fingerprint()
}

impl NameService {
    /// A service with the default plugins (Latin orthography, no inflection, no bank).
    pub fn new(settings: NamesSettings) -> Result<NameService, NameError> {
        settings.check().map_err(|errs| {
            NameError::Config(errs.iter().map(|e| e.key).collect::<Vec<_>>().join(","))
        })?;
        Ok(NameService::build(settings))
    }

    fn build(settings: NamesSettings) -> NameService {
        let canonical: Arc<dyn Orthography> = Arc::new(LatinOrthography::default());
        let filter = Filter::new(canonical.clone(), &settings.reserved_substrings);
        let limits = Limits {
            max_syllables: settings.max_syllables,
            max_phonemes: settings.max_phonemes,
            attempts: settings.attempts,
        };
        let records = Lru::new(settings.record_cache as usize);
        NameService {
            settings,
            limits,
            filter,
            display: canonical,
            inflector: Arc::new(NullInflector),
            bank: None,
            protos: Mutex::new(Lru::new(256)),
            langs: Mutex::new(Lru::new(LANGUAGE_CACHE)),
            records: Mutex::new(records),
        }
    }

    /// Default settings and plugins.
    pub fn default_service() -> NameService {
        NameService::build(NamesSettings::default())
    }

    /// Replace the canonical orthography (its filters take part in generation; fix at world creation).
    pub fn with_canonical_orthography(mut self, o: Arc<dyn Orthography>) -> NameService {
        self.filter = Filter::new(o.clone(), &self.settings.reserved_substrings);
        self.display = o;
        self.clear_caches();
        self
    }
    /// Orthography used by `render` only.
    pub fn with_display_orthography(mut self, o: Arc<dyn Orthography>) -> NameService {
        self.display = o;
        self
    }
    pub fn with_inflector(mut self, i: Arc<dyn Inflector>) -> NameService {
        self.inflector = i;
        self.clear_caches();
        self
    }
    pub fn with_bank(mut self, b: Arc<RealNameBank>) -> NameService {
        self.bank = Some(b);
        self.clear_caches();
        self
    }

    pub fn settings(&self) -> &NamesSettings {
        &self.settings
    }
    pub fn limits(&self) -> Limits {
        self.limits
    }
    pub fn filter(&self) -> &Filter {
        &self.filter
    }
    pub fn inflector(&self) -> &Arc<dyn Inflector> {
        &self.inflector
    }
    pub fn bank(&self) -> Option<&Arc<RealNameBank>> {
        self.bank.as_ref()
    }

    /// Drop every cache (results are unchanged).
    pub fn clear_caches(&self) {
        lock(&self.protos).clear();
        lock(&self.langs).clear();
        lock(&self.records).clear();
    }

    /// \[NEW\] Hash of everything that decides which names exist (s05 5, 8.10): generator and RNG versions,
    /// the meaning table, the canonical orthography and its filters, limits and the bank data. Store it in
    /// the snapshot; a mismatch on load means names would differ. Fails if the facts have no canonical form,
    /// so a hash that is returned always identifies the generator.
    pub fn generator_hash(&self) -> Result<Hash128, CanonError> {
        facts_hash(&self.generator_facts(&MEANINGS_TSV, crate::GENERATOR_VERSION, RNG_VERSION))
    }

    /// The facts behind [`NameService::generator_hash`]. The build-time inputs are parameters, so a test can
    /// show that each of them moves the hash.
    fn generator_facts(&self, meanings: &Embedded, generator: u32, rng: u32) -> GeneratorFacts<'_> {
        GeneratorFacts {
            generator,
            rng,
            meanings: data_hash(&[meanings]),
            enabled: self.settings.enabled,
            canonical: self.filter.orthography().id(),
            forbidden: self.filter.substrings(),
            max_syllables: self.limits.max_syllables,
            max_phonemes: self.limits.max_phonemes,
            attempts: self.limits.attempts,
            bank: self.bank.as_ref().map(|b| b.hash()),
        }
    }

    /// Proto-language of a family.
    pub fn proto(&self, fam: FamilyId) -> Arc<ProtoLanguage> {
        if let Some(p) = lock(&self.protos).get(&fam) {
            return p.clone();
        }
        let p = Arc::new(ProtoLanguage::generate(fam));
        lock(&self.protos).insert(fam, p.clone());
        p
    }

    /// A base language.
    pub fn language(&self, id: LanguageId) -> Result<Arc<Language>, NameError> {
        self.language_in(&EMPTY_TREE, id)
    }

    /// A base language or a split daughter known to `tree`.
    pub fn language_in(
        &self,
        tree: &LanguageTree,
        id: LanguageId,
    ) -> Result<Arc<Language>, NameError> {
        // Checked before the cache, so a result never depends on what was cached.
        if !tree.contains(id) {
            return Err(NameError::UnknownLanguage(id.text()));
        }
        self.language_on(tree, id, tree.path(id)?)
    }

    /// `language_in` of an id known to `tree`, whose split path is at hand.
    fn language_on(
        &self,
        tree: &LanguageTree,
        id: LanguageId,
        path: SplitPath,
    ) -> Result<Arc<Language>, NameError> {
        let key = (id, path);
        if let Some(l) = lock(&self.langs).get(&key) {
            return Ok(l.clone());
        }
        let lang = if id.is_base() {
            Language::generate(id, self.proto(id.family()), &self.filter)?
        } else {
            let node = tree
                .node(id)
                .cloned()
                .ok_or_else(|| NameError::UnknownLanguage(id.text()))?;
            let parent = self.language_in(tree, node.parent)?;
            Language::split_from(&parent, id, &node, &self.filter)?
        };
        let lang = Arc::new(lang);
        lock(&self.langs).insert(key, lang.clone());
        Ok(lang)
    }

    /// \[NEW\] Language distance (s05 8.3).
    pub fn distance(
        &self,
        tree: &LanguageTree,
        a: LanguageId,
        b: LanguageId,
    ) -> Result<u32, NameError> {
        let la = self.language_in(tree, a)?;
        let lb = self.language_in(tree, b)?;
        Ok(distance(&la, &lb, tree))
    }

    /// \[NEW\] Mutual intelligibility in permille.
    pub fn intelligibility(
        &self,
        tree: &LanguageTree,
        a: LanguageId,
        b: LanguageId,
    ) -> Result<u16, NameError> {
        Ok(intelligibility(self.distance(tree, a, b)?))
    }

    fn check_enabled(&self) -> Result<(), NameError> {
        if self.settings.enabled {
            Ok(())
        } else {
            Err(NameError::Disabled)
        }
    }

    /// Generate the word for a request (procedural path), with its trace.
    pub fn word_for(
        &self,
        tree: &LanguageTree,
        req: &NameRequest,
        extra_forbidden: &[String],
    ) -> Result<(NameDraft, WordTrace), NameError> {
        self.check_enabled()?;
        self.word_with(req, extra_forbidden, |id| self.language_in(tree, id))
    }

    /// The word for a request in the languages that `language` gives.
    fn word_with(
        &self,
        req: &NameRequest,
        extra_forbidden: &[String],
        language: impl Fn(LanguageId) -> Result<Arc<Language>, NameError>,
    ) -> Result<(NameDraft, WordTrace), NameError> {
        let lang = language(req.lang)?;
        let contact = match req.contact {
            Some(c) if c.lang != req.lang => Some((language(c.lang)?, c.permille)),
            _ => None,
        };
        let spec = WordSpec {
            lang: &lang,
            kind: req.kind,
            key: &req.key,
            sex: req.sex,
            variant: req.variant,
            contact: contact.as_ref().map(|(l, p)| (l.as_ref(), *p)),
            terrain: &req.terrain,
        };
        word::generate(&spec, self.limits, &self.filter, extra_forbidden)
    }

    /// s05 4 `word`.
    pub fn word(
        &self,
        lang: LanguageId,
        kind: NameKind,
        key: &NameKey,
        sex: Option<Sex>,
    ) -> Result<NameDraft, NameError> {
        Ok(self.explain(lang, kind, key, sex)?.0)
    }

    /// s05 4 `explain`.
    pub fn explain(
        &self,
        lang: LanguageId,
        kind: NameKind,
        key: &NameKey,
        sex: Option<Sex>,
    ) -> Result<(NameDraft, WordTrace), NameError> {
        self.explain_avoiding(lang, kind, key, sex, &[])
    }

    /// `explain` with extra forbidden substrings for this call (Python `explain(stop=...)`).
    pub fn explain_avoiding(
        &self,
        lang: LanguageId,
        kind: NameKind,
        key: &NameKey,
        sex: Option<Sex>,
        extra: &[String],
    ) -> Result<(NameDraft, WordTrace), NameError> {
        let mut req = NameRequest::new(lang, kind, key.clone());
        req.sex = sex;
        self.word_for(&EMPTY_TREE, &req, extra)
    }

    /// Bank draw key `<lang>|<key>`; a non-zero uniqueness variant (s05 8.6) is appended as `|v<n>` so
    /// `make_unique` can move a bank name too (variant 0 keeps the plain key).
    fn bank_key(lang: LanguageId, key: &NameKey, variant: u16) -> String {
        if variant == 0 {
            format!("{}|{}", lang.text(), key.canonical())
        } else {
            format!("{}|{}|v{}", lang.text(), key.canonical(), variant)
        }
    }
}

#[cfg(test)]
mod tests;

mod name_records;

mod person_name;

mod bank_lookup;
