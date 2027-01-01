//! Builds name records from requests, drafts or outside text, keeps a batch unique, and gives case forms and display text.

use super::*;

impl NameService {
    /// Frozen forms: every case equals the display (used when an inflector's output fails validation).
    pub(super) fn frozen_forms(&self, d: &NameDraft, kind: NameKind) -> InflectedForms {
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
    pub(super) fn checked_forms(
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
        let path = tree.path(req.lang)?;
        let lent = req.contact.map(|c| tree.path(c.lang)).transpose()?;
        let ckey = (req.clone(), path, lent);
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
                let (_, path, lent) = &ckey;
                self.word_with(req, &[], |id| {
                    let own = lent.as_ref().filter(|_| id != req.lang).unwrap_or(path);
                    self.language_on(tree, id, own.clone())
                })?
                .0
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
}
