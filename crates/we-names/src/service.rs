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

/// Language cache key: the id and its split path.
type LangCacheKey = (LanguageId, Vec<SplitNode>);
/// Record cache key: the request and the split paths of its languages.
type RecordCacheKey = (NameRequest, Vec<SplitNode>);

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
        self.generator_facts(&MEANINGS_TSV, crate::GENERATOR_VERSION, RNG_VERSION)
            .try_fingerprint()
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
        let key = (id, tree.path(id)?);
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
        let lang = self.language_in(tree, req.lang)?;
        let contact = match req.contact {
            Some(c) if c.lang != req.lang => Some((self.language_in(tree, c.lang)?, c.permille)),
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

    /// Frozen forms: every case equals the display (used when an inflector's output fails validation).
    fn frozen_forms(&self, d: &NameDraft, kind: NameKind) -> InflectedForms {
        let n = self.inflector.cases().len().max(1);
        InflectedForms {
            sg: vec![d.display.clone(); n],
            pl: kind.has_plural().then(|| vec![d.display.clone(); n]),
            indeclinable: true,
            source: FormSource::Guess,
            parts: d
                .parts
                .iter()
                .map(|p| self.frozen_forms(&p.draft, p.role.kind()))
                .collect(),
        }
    }

    /// Inflect a draft and check the result (s05 2.6 `make.validate`: one form per case, `sg[0]` is the
    /// display, indeclinable means all forms equal; one part form per part, each valid too). Invalid
    /// plugin output is replaced by frozen forms with source Guess. The whole source is the worst of the
    /// whole and its parts (s05 3.7).
    fn checked_forms(
        &self,
        draft: &NameDraft,
        kind: NameKind,
        culture: Option<&CultureCode>,
    ) -> InflectedForms {
        let cases = self.inflector.cases().len();
        let mut forms = self.inflector.inflect(draft, kind, culture, Number::Sg);
        let parts_ok = forms.parts.len() == draft.parts.len()
            && forms
                .parts
                .iter()
                .zip(&draft.parts)
                .all(|(f, p)| f.validate(cases, &p.draft.display));
        let plural_ok = !kind.has_plural() || forms.pl.is_some();
        if !forms.validate(cases, &draft.display) || !parts_ok || !plural_ok {
            forms = self.frozen_forms(draft, kind);
        }
        forms.source = forms
            .parts
            .iter()
            .fold(forms.source, |s, p| s.worst(p.source));
        forms
    }

    /// Build a record from a draft: forms from the inflector (per-part forms from the same pass), part
    /// records keyed `Part(key, i)`.
    pub fn record(
        &self,
        kind: NameKind,
        key: &NameKey,
        lang: Option<LanguageId>,
        draft: NameDraft,
        culture: Option<&CultureCode>,
    ) -> NameRecord {
        let mut forms = self.checked_forms(&draft, kind, culture);
        if !kind.has_plural() {
            forms.pl = None;
        }
        let part_records = draft
            .parts
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let pk = p.role.kind();
                let mut pf = forms.parts.get(i).cloned();
                if let Some(f) = pf.as_mut() {
                    if !pk.has_plural() {
                        f.pl = None;
                    }
                }
                NameRecord {
                    version: RECORD_VERSION,
                    kind: pk,
                    key: key.part(u8::try_from(i).unwrap_or(u8::MAX)),
                    lang,
                    draft: p.draft.clone(),
                    forms: pf,
                    part_records: Vec::new(),
                }
            })
            .collect();
        NameRecord {
            version: RECORD_VERSION,
            kind,
            key: key.clone(),
            lang,
            draft,
            forms: Some(forms),
            part_records,
        }
    }

    /// s05 4 `make` (base languages only).
    pub fn make(&self, req: &NameRequest) -> Result<Arc<NameRecord>, NameError> {
        self.make_in(&EMPTY_TREE, req)
    }

    /// `make` for any language known to `tree`.
    pub fn make_in(
        &self,
        tree: &LanguageTree,
        req: &NameRequest,
    ) -> Result<Arc<NameRecord>, NameError> {
        self.check_enabled()?;
        if req.lineage_surname.is_some() && req.culture.is_none() {
            return Err(NameError::LineageWithoutCulture);
        }
        if req.kind == NameKind::Person && req.sex.is_none() {
            return Err(NameError::SexRequired);
        }
        if !tree.contains(req.lang) {
            return Err(NameError::UnknownLanguage(req.lang.text()));
        }
        if let Some(c) = &req.contact {
            if !tree.contains(c.lang) {
                return Err(NameError::UnknownLanguage(c.lang.text()));
            }
        }
        let mut path = tree.path(req.lang)?;
        if let Some(c) = &req.contact {
            path.extend(tree.path(c.lang)?);
        }
        let ckey = (req.clone(), path);
        if let Some(r) = lock(&self.records).get(&ckey) {
            return Ok(r.clone());
        }
        let culture = req
            .culture
            .as_ref()
            .filter(|_| matches!(req.kind, NameKind::Person | NameKind::Family));
        let draft = match culture {
            Some(c) => {
                let bank = self.bank.as_ref().ok_or(NameError::BankMissing)?;
                let bk = NameService::bank_key(req.lang, &req.key, req.variant);
                if req.kind == NameKind::Person {
                    let sex = req.sex.ok_or(NameError::SexRequired)?;
                    let d = bank.person(req.lang.world, c, &bk, sex, None)?;
                    match &req.lineage_surname {
                        Some(s) => bank.with_lineage(&d, c, sex, s)?,
                        None => d,
                    }
                } else {
                    bank.family(req.lang.world, c, &bk)?
                }
            }
            None => {
                if req.lineage_surname.is_some() {
                    return Err(NameError::LineageWithoutCulture);
                }
                self.word_for(tree, req, &[])?.0
            }
        };
        let rec = Arc::new(self.record(req.kind, &req.key, Some(req.lang), draft, culture));
        lock(&self.records).insert(ckey, rec.clone());
        Ok(rec)
    }

    /// \[NEW\] Names unique within a scope (s05 8.6): requests are resolved in key order; a name whose display
    /// is already taken advances the variant deterministically. Results come back in input order.
    pub fn make_unique(
        &self,
        tree: &LanguageTree,
        reqs: &[NameRequest],
    ) -> Result<Vec<Arc<NameRecord>>, NameError> {
        let mut order: Vec<usize> = (0..reqs.len()).collect();
        order.sort_by(|&a, &b| reqs[a].key.cmp(&reqs[b].key).then(a.cmp(&b)));
        let mut taken: BTreeSet<String> = BTreeSet::new();
        let mut out: Vec<Option<Arc<NameRecord>>> = vec![None; reqs.len()];
        for i in order {
            let mut chosen = None;
            for v in 0..UNIQUE_MAX_VARIANTS {
                let mut r = reqs[i].clone();
                r.variant = r.variant.saturating_add(v);
                let rec = self.make_in(tree, &r)?;
                let k = rec.draft.display.to_lowercase();
                let fresh = !taken.contains(&k);
                chosen = Some(rec);
                if fresh {
                    taken.insert(k);
                    break;
                }
            }
            out[i] = chosen;
        }
        Ok(out.into_iter().flatten().collect())
    }

    /// \[NEW\] Full person names unique within a scope (s05 8.6: no two living siblings share a given name).
    /// Requests are resolved in key order; a request whose given name (the `Given` part, or the whole name
    /// of a single-word name) is taken advances its variant, up to `UNIQUE_MAX_VARIANTS`. Results come back
    /// in input order.
    pub fn person_names_unique(
        &self,
        tree: &LanguageTree,
        reqs: &[PersonNameRequest],
    ) -> Result<Vec<Arc<NameRecord>>, NameError> {
        let mut order: Vec<usize> = (0..reqs.len()).collect();
        order.sort_by(|&a, &b| reqs[a].key.cmp(&reqs[b].key).then(a.cmp(&b)));
        let given_of = |r: &NameRecord| -> String {
            r.draft
                .parts
                .iter()
                .find(|p| p.role == PartRole::Given)
                .map_or(r.draft.display.as_str(), |p| p.draft.display.as_str())
                .to_lowercase()
        };
        let mut taken: BTreeSet<String> = BTreeSet::new();
        let mut out: Vec<Option<Arc<NameRecord>>> = vec![None; reqs.len()];
        for i in order {
            let mut chosen = None;
            for v in 0..UNIQUE_MAX_VARIANTS {
                let mut r = reqs[i].clone();
                r.variant = r.variant.saturating_add(v);
                let rec = self.person_name(tree, &r)?;
                let k = given_of(&rec);
                let fresh = !taken.contains(&k);
                chosen = Some(rec);
                if fresh {
                    taken.insert(k);
                    break;
                }
            }
            out[i] = chosen;
        }
        Ok(out.into_iter().flatten().collect())
    }

    /// \[NEW\] Full person name with kin-aware conventions (s05 8.5). A patronymic or an epithet that the
    /// request calls for but the language cannot compose is an error, never a name without that part.
    pub fn person_name(
        &self,
        tree: &LanguageTree,
        req: &PersonNameRequest,
    ) -> Result<Arc<NameRecord>, NameError> {
        self.check_enabled()?;
        if let Some(c) = &req.culture {
            let bank = self.bank.as_ref().ok_or(NameError::BankMissing)?;
            let bk = NameService::bank_key(req.lang, &req.key, req.variant);
            let father = req.father_given.as_ref().map(|d| d.display.as_str());
            let mut draft = bank.person(req.lang.world, c, &bk, req.sex, father)?;
            // s05 8.5 kin-aware surnames for bank cultures: children take the line's surname (father's line,
            // else the house, else the mother's line), drawn once per line key so siblings share it.
            let line = req
                .father_line
                .as_ref()
                .or(req.house.as_ref())
                .or(req.mother_line.as_ref());
            if let Some(line) = line {
                let base = bank
                    .family(req.lang.world, c, &NameService::bank_key(req.lang, line, 0))?
                    .display;
                draft = bank.with_lineage(&draft, c, req.sex, &base)?;
            }
            // Marriage: a wife takes her husband's surname unless the culture keeps it
            // (`wife_keeps_surname`). [NEW] Husbands keep theirs.
            let keeps = bank.convention(c).is_some_and(|v| v.wife_keeps_surname);
            if let (Some(sp), true, Sex::F, false) =
                (&req.spouse_family, req.married, req.sex, keeps)
            {
                let sp_text = sp
                    .lexeme
                    .as_ref()
                    .map_or(sp.display.as_str(), |l| l.display.as_str());
                if let Some(base) = bank.family_of(sp_text, c) {
                    draft = bank.with_lineage(&draft, c, req.sex, &base)?;
                }
            }
            return Ok(Arc::new(self.record(
                NameKind::Person,
                &req.key,
                Some(req.lang),
                draft,
                Some(c),
            )));
        }
        let lang = self.language_in(tree, req.lang)?;
        let conv = lang.convention.clone();
        // A non-zero variant is a caller resolving a collision (s05 8.6): it always gets a fresh word, so a
        // namesake cannot pin two siblings to the same given name.
        let offered: &[NameDraft] = if req.variant == 0 {
            &req.namesakes
        } else {
            &[]
        };
        let given = match namesake(&lang, &req.key, &conv, offered) {
            Some(d) => d,
            None => {
                let r = NameRequest::person(req.lang, req.key.clone(), req.sex)
                    .with_variant(req.variant);
                self.word_for(tree, &r, &[])?.0
            }
        };
        let parent = match conv.patronymic {
            ParentName::Father => req.father_given.as_ref(),
            ParentName::Mother => req.mother_given.as_ref(),
            ParentName::None => None,
        };
        // Only a parent name without phonemes (a bank or outside name) has no patronymic in this language.
        let patro = match parent {
            Some(p) if p.phonemes.is_some() => Some(
                patronymic(&lang, p, req.sex, &self.filter, self.limits)
                    .ok_or_else(|| part_exhausted(&lang, "patronymic", &req.key))?,
            ),
            _ => None,
        };
        let mut families: Vec<NameDraft> = Vec::new();
        if conv.surname != SurnameRule::None {
            let line = match conv.surname {
                SurnameRule::Patrilineal => req.father_line.clone(),
                SurnameRule::Matrilineal => req.mother_line.clone(),
                SurnameRule::House => req.house.clone(),
                SurnameRule::None => None,
            };
            let line = line.unwrap_or_else(|| match &req.key {
                NameKey::Person(id) => NameKey::Family(*id),
                k => k.part(200),
            });
            // Generated only where the name uses it: a line whose word cannot be composed must not fail the
            // name of a person who took the spouse's.
            let own_req = NameRequest::new(req.lang, NameKind::Family, line);
            let own = || Ok::<_, NameError>(self.word_for(tree, &own_req, &[])?.0);
            match (&req.spouse_family, req.married, conv.marriage) {
                (Some(sp), true, MarriageRule::Take) => families.push(sp.clone()),
                (Some(sp), true, MarriageRule::Double) => {
                    families.push(own()?);
                    if sp.display != families[0].display {
                        families.push(sp.clone());
                    }
                }
                _ => families.push(own()?),
            }
        }
        let epi = match req.renown {
            Some((m, level)) if level >= conv.epithet_permille => Some(
                epithet(&lang, m, req.sex, &self.filter, self.limits)
                    .ok_or_else(|| part_exhausted(&lang, "epithet", &req.key))?,
            ),
            _ => None,
        };
        let mut head = vec![NamePart {
            role: PartRole::Given,
            draft: given.clone(),
        }];
        if let Some(p) = patro {
            head.push(NamePart {
                role: PartRole::Patronymic,
                draft: p,
            });
        }
        let fam_parts: Vec<NamePart> = families
            .into_iter()
            .map(|d| NamePart {
                role: PartRole::Family,
                draft: d,
            })
            .collect();
        let mut parts = match conv.order {
            NameOrder::GivenFamily => {
                let mut v = head;
                v.extend(fam_parts);
                v
            }
            NameOrder::FamilyGiven => {
                let mut v = fam_parts;
                v.extend(head);
                v
            }
        };
        if let Some(e) = epi {
            parts.push(NamePart {
                role: PartRole::Epithet,
                draft: e,
            });
        }
        let draft = if parts.len() == 1 {
            given
        } else {
            let mut d = NameDraft::compound(parts, req.sex.gender(), true, Some(conv.order), " ");
            d.indeclinable = d.parts.iter().all(|p| p.draft.indeclinable);
            d
        };
        Ok(Arc::new(self.record(
            NameKind::Person,
            &req.key,
            Some(req.lang),
            draft,
            None,
        )))
    }

    /// Record for a name from outside the generator (s05 3.8): agent-given or renamed text.
    pub fn guess(
        &self,
        text: &str,
        sex: Option<Sex>,
        kind: NameKind,
        key: Option<NameKey>,
    ) -> Result<NameRecord, NameError> {
        let norm = text.split_whitespace().collect::<Vec<_>>().join(" ");
        if norm.is_empty() {
            return Err(NameError::EmptyText);
        }
        let (gender, alts) = match sex {
            Some(s) => (s.gender(), Vec::new()),
            None => self
                .inflector
                .guess_gender(&norm, kind)
                .unwrap_or_else(|| guess_gender(&norm, kind)),
        };
        let words: Vec<&str> = norm.split(' ').collect();
        let make_draft = |g: Gender| -> NameDraft {
            let mut d = NameDraft::simple(&norm, &norm, g);
            d.animate = kind.is_animate();
            if kind == NameKind::Person && words.len() > 1 {
                let n = words.len();
                let parts = words
                    .iter()
                    .enumerate()
                    .map(|(i, w)| {
                        let mut pd = NameDraft::simple(w, w, g);
                        pd.animate = true;
                        let role = if i + 1 == n {
                            PartRole::Family
                        } else {
                            PartRole::Given
                        };
                        NamePart { role, draft: pd }
                    })
                    .collect();
                d = NameDraft::compound(parts, g, true, Some(NameOrder::GivenFamily), " ");
            }
            d
        };
        let draft = make_draft(gender);
        let key = key.unwrap_or_else(|| NameKey::raw(&norm)).normalized();
        let mut rec = self.record(kind, &key, None, draft, None);
        if let Some(forms) = rec.forms.as_mut() {
            for g in alts.iter().copied().filter(|g| *g != gender) {
                let other = self
                    .inflector
                    .inflect(&make_draft(g), kind, None, Number::Sg);
                if other.sg != forms.sg {
                    forms.source = forms.source.worst(FormSource::Guess);
                }
            }
        }
        Ok(rec)
    }

    /// One form of a record (s05 4 `form`).
    pub fn form(&self, rec: &NameRecord, case: &str, num: Number) -> Result<String, NameError> {
        let idx = self
            .inflector
            .cases()
            .iter()
            .position(|c| *c == case)
            .ok_or_else(|| NameError::UnknownCase(case.to_string()))?;
        let computed;
        let forms = match &rec.forms {
            Some(f) => f,
            None => {
                computed = self.inflector.inflect(&rec.draft, rec.kind, None, num);
                &computed
            }
        };
        let list = match num {
            Number::Sg => &forms.sg,
            Number::Pl => forms.pl.as_ref().ok_or(NameError::NoPlural)?,
        };
        list.get(idx)
            .cloned()
            .ok_or_else(|| NameError::UnknownCase(case.to_string()))
    }

    /// Render a draft in the display orthography (generated parts re-rendered from phonemes; bank and
    /// outside names unchanged).
    pub fn render(&self, d: &NameDraft) -> String {
        if let Some(p) = &d.phonemes {
            return self.display.render(p);
        }
        if d.parts.is_empty() {
            return d.display.clone();
        }
        d.parts
            .iter()
            .map(|p| self.render(&p.draft))
            .collect::<Vec<_>>()
            .join(" ")
    }

    pub fn cultures(&self) -> &[CultureCode] {
        self.bank.as_ref().map(|b| b.cultures()).unwrap_or(&[])
    }
    pub fn culture_for(&self, world: WorldSeed, lang_index: u32) -> Option<CultureCode> {
        self.bank.as_ref()?.culture_for(world, lang_index)
    }
    pub fn culture_of_name(&self, name: &str) -> Option<CultureCode> {
        self.bank.as_ref()?.culture_of_name(name)
    }
    pub fn convention(&self, c: &CultureCode) -> Option<&NamingConvention> {
        self.bank.as_ref()?.convention(c)
    }
    /// Family name (base form) of a lineage key in a bank culture.
    pub fn family_name(
        &self,
        world: WorldSeed,
        c: &CultureCode,
        key: &str,
    ) -> Result<String, NameError> {
        Ok(self
            .bank
            .as_ref()
            .ok_or(NameError::BankMissing)?
            .family(world, c, key)?
            .display)
    }
    pub fn family_of(&self, full: &str, c: &CultureCode) -> Option<String> {
        self.bank.as_ref()?.family_of(full, c)
    }
    /// Whether a wife keeps her surname in a bank culture.
    pub fn wife_keeps(&self, c: &CultureCode) -> bool {
        self.convention(c).is_some_and(|v| v.wife_keeps_surname)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::key::Slot;
    use crate::meaning::meanings;
    use crate::phoneme::{morph, Phoneme};

    fn has_part(r: &NameRecord, role: PartRole) -> bool {
        r.draft.parts.iter().any(|p| p.role == role)
    }

    fn is_exhausted(r: Result<Arc<NameRecord>, NameError>, part: &str) -> bool {
        matches!(r, Err(NameError::Exhausted { kind, .. }) if kind == part)
    }

    /// A father's name and a patronymic morpheme that are clean apart can join into a forbidden text
    /// ("Rebo" + "-a..." holds "eba"). The name must not come back without its patronymic.
    #[test]
    fn a_patronymic_that_cannot_be_composed_is_an_error() {
        use Phoneme::{B, E, O, R, T};
        let s = NameService::default_service();
        let lang = (0..400)
            .map(|k| LanguageId::base(WorldSeed(42), k))
            .find(|id| {
                let l = s.language(*id).unwrap();
                l.convention.patronymic == ParentName::Father
                    && l.morphemes(Slot::Patronymic)[0].first() == Some(&Phoneme::A)
            })
            .expect("a language with a patronymic in a-");
        let child_of = |father: NameDraft| {
            let mut r = PersonNameRequest::new(lang, NameKey::Person(1), Sex::M);
            r.father_given = Some(father);
            s.person_name(&EMPTY_TREE, &r)
        };
        let given = |p: &[Phoneme]| {
            let display = s.filter().orthography().render(p);
            assert!(!s.filter().text_hit(&display), "{display} is itself clean");
            let mut d = NameDraft::simple(&display, &display, Gender::M);
            d.phonemes = Some(morph(p));
            d
        };
        assert!(is_exhausted(child_of(given(&[R, E, B, O])), "patronymic"));
        let named = child_of(given(&[R, E, T, O])).unwrap();
        assert!(has_part(&named, PartRole::Patronymic));
        // A father's name from outside the generator has no phonemes: there is no patronymic to compose.
        let outside = child_of(NameDraft::simple("Rebo", "Rebo", Gender::M)).unwrap();
        assert!(!has_part(&outside, PartRole::Patronymic));
    }

    #[test]
    fn an_epithet_that_cannot_be_composed_is_an_error() {
        let plain = NameService::default_service();
        // A root and an epithet morpheme that join without a linking consonant have one written form.
        let (lang, meaning, text) = (0..40)
            .map(|k| LanguageId::base(WorldSeed(42), k))
            .find_map(|id| {
                let l = plain.language(id).unwrap();
                let m = l.morphemes(Slot::Epithet).first()?;
                let vowel_start = m.first()?.is_vowel();
                meanings().iter().find_map(|x| {
                    let ends_in_consonant = l.root(x.id)?.last()?.is_consonant();
                    if !(vowel_start && ends_in_consonant) {
                        return None;
                    }
                    let d = epithet(&l, x.id, Sex::M, plain.filter(), plain.limits())?;
                    Some((id, x.id, d.display))
                })
            })
            .expect("an epithet without a linking consonant");
        let mut r = PersonNameRequest::new(lang, NameKey::Person(1), Sex::M);
        r.renown = Some((meaning, 1000));
        let named = plain.person_name(&EMPTY_TREE, &r).unwrap();
        assert!(has_part(&named, PartRole::Epithet));

        // The same world with that text reserved.
        let reserved = NameService::new(NamesSettings {
            reserved_substrings: vec![text],
            ..NamesSettings::default()
        })
        .unwrap();
        assert!(is_exhausted(
            reserved.person_name(&EMPTY_TREE, &r),
            "epithet"
        ));
        r.renown = None;
        assert!(reserved.person_name(&EMPTY_TREE, &r).is_ok());
    }

    /// Who took the spouse's surname does not need the word of the own line; who keeps or doubles does.
    #[test]
    fn a_birth_surname_that_cannot_be_composed_fails_only_the_names_that_use_it() {
        let woman = NameKey::Person(1);
        let line = NameKey::Family(2);
        for marriage in [
            MarriageRule::Keep,
            MarriageRule::Take,
            MarriageRule::Double,
        ] {
            // Limits and a language in which her given name and her husband's surname compose and the
            // surname of her own line does not.
            let (s, lang, spouse) = (4..=12u8)
                .find_map(|max_phonemes| {
                    let s = NameService::new(NamesSettings {
                        max_phonemes,
                        attempts: 1,
                        ..NamesSettings::default()
                    })
                    .unwrap();
                    let (lang, spouse) = (0..400).find_map(|k| {
                        let id = LanguageId::base(WorldSeed(42), k);
                        let conv = s.language(id).unwrap().convention.clone();
                        if (conv.surname, conv.marriage) != (SurnameRule::Patrilineal, marriage) {
                            return None;
                        }
                        s.word(id, NameKind::Person, &woman, Some(Sex::F)).ok()?;
                        s.word(id, NameKind::Family, &line, None).err()?;
                        let spouse = (3..20).find_map(|h| {
                            s.word(id, NameKind::Family, &NameKey::Family(h), None).ok()
                        })?;
                        Some((id, spouse))
                    })?;
                    Some((s, lang, spouse))
                })
                .unwrap_or_else(|| panic!("no such limits and language: {marriage:?}"));
            let mut r = PersonNameRequest::new(lang, woman.clone(), Sex::F);
            r.father_line = Some(line.clone());
            // Unmarried, she has the surname of her line whatever the rule.
            assert!(
                is_exhausted(s.person_name(&EMPTY_TREE, &r), "family"),
                "{marriage:?} unmarried"
            );
            r.married = true;
            r.spouse_family = Some(spouse.clone());
            let married = s.person_name(&EMPTY_TREE, &r);
            if marriage == MarriageRule::Take {
                let families: Vec<String> = married
                    .unwrap()
                    .draft
                    .parts
                    .iter()
                    .filter(|p| p.role == PartRole::Family)
                    .map(|p| p.draft.display.clone())
                    .collect();
                assert_eq!(families, vec![spouse.display]);
            } else {
                assert!(is_exhausted(married, "family"), "{marriage:?} married");
            }
        }
    }

    #[test]
    fn facts_without_a_canonical_form_are_an_error_not_a_hash() {
        // The rule `generator_hash` relies on. Both values are refused with the same error text, so a hash
        // of that text (`fingerprint`) would make two different generators compare equal.
        assert_eq!(
            ("a", f64::NAN).try_fingerprint(),
            Err(CanonError::NonFinite)
        );
        assert_eq!(
            ("b", f64::NAN).try_fingerprint(),
            Err(CanonError::NonFinite)
        );
    }

    /// The meaning table with another text under the same name.
    fn table(text: String) -> Embedded {
        Embedded {
            text: Box::leak(text.into_boxed_str()),
            ..MEANINGS_TSV
        }
    }

    /// The hash decides whether a save opens, so the inputs fixed at build time must move it too: a changed
    /// table or version gives other names for the same keys (s05 5: any changed data byte changes it).
    #[test]
    fn generator_hash_tracks_the_meaning_table_and_the_versions() {
        let s = NameService::default_service();
        let hash = |t: &Embedded, generator: u32, rng: u32| {
            s.generator_facts(t, generator, rng)
                .try_fingerprint()
                .unwrap()
        };
        let (generator, rng) = (crate::GENERATOR_VERSION, RNG_VERSION);
        let real = s.generator_hash().unwrap();
        assert_eq!(
            real,
            hash(&MEANINGS_TSV, generator, rng),
            "generator_hash must use the real table and versions"
        );

        let text = MEANINGS_TSV.text;
        for at in [0, text.len() / 2, text.len() - 1] {
            let mut bytes = text.as_bytes().to_vec();
            bytes[at] ^= 1;
            let edited = table(String::from_utf8(bytes).unwrap());
            assert_ne!(real, hash(&edited, generator, rng), "table byte {at}");
        }

        // Row order is part of the RNG contract, so the same rows in another order are another table.
        let mut rows: Vec<&str> = text.lines().collect();
        let last = rows.len() - 1;
        rows.swap(last - 1, last);
        let reordered = table(rows.join("\n") + "\n");
        assert_eq!(reordered.text.len(), text.len());
        assert_ne!(real, hash(&reordered, generator, rng), "table row order");

        assert_ne!(
            real,
            hash(&MEANINGS_TSV, generator + 1, rng),
            "GENERATOR_VERSION"
        );
        assert_ne!(real, hash(&MEANINGS_TSV, generator, rng + 1), "RNG_VERSION");
    }
}
