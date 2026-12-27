use super::*;

impl NameService {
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
}
