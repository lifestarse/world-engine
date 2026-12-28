//! Full person names that follow kinship and marriage conventions, singly or unique within a group.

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

    /// \[NEW\] The first variant of the request whose given name nobody in `taken` (lower case) has, and that
    /// variant. When all `UNIQUE_MAX_VARIANTS` are taken: the last one, as `person_names_unique` does.
    pub fn person_name_apart(
        &self,
        tree: &LanguageTree,
        req: &PersonNameRequest,
        taken: &BTreeSet<String>,
    ) -> Result<(u16, Arc<NameRecord>), NameError> {
        let mut r = req.clone();
        let mut v = 0u16;
        loop {
            r.variant = req.variant.saturating_add(v);
            let rec = self.person_name(tree, &r)?;
            v += 1;
            if v >= UNIQUE_MAX_VARIANTS || !taken.contains(&rec.given().to_lowercase()) {
                return Ok((r.variant, rec));
            }
        }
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
        let mut taken: BTreeSet<String> = BTreeSet::new();
        let mut out: Vec<Option<Arc<NameRecord>>> = vec![None; reqs.len()];
        for i in order {
            let mut chosen = None;
            for v in 0..UNIQUE_MAX_VARIANTS {
                let mut r = reqs[i].clone();
                r.variant = r.variant.saturating_add(v);
                let rec = self.person_name(tree, &r)?;
                let k = rec.given().to_lowercase();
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
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_apart_steps_over_the_taken_ones_and_says_which_variant_it_is() {
        let s = NameService::default_service();
        let req = PersonNameRequest::new(
            LanguageId::base(WorldSeed(42), 1),
            NameKey::Person(7),
            Sex::F,
        );
        let mut taken = BTreeSet::new();
        let (v, first) = s.person_name_apart(&EMPTY_TREE, &req, &taken).unwrap();
        assert_eq!((v, &first), (0, &s.person_name(&EMPTY_TREE, &req).unwrap()));
        taken.insert(first.given().to_lowercase());
        let (v, second) = s.person_name_apart(&EMPTY_TREE, &req, &taken).unwrap();
        assert!(v > 0 && !taken.contains(&second.given().to_lowercase()));
        // The stored variant gives the stored name again.
        let again = PersonNameRequest {
            variant: v,
            ..req.clone()
        };
        assert_eq!(s.person_name(&EMPTY_TREE, &again).unwrap(), second);
    }
}
