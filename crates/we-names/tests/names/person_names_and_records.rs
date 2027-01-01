//! Tests of bank and person names, uniqueness, record keys and forms, language caches, split presets, province morphemes and links.

use super::*;

#[test]
pub(super) fn caches_follow_the_tree_not_the_id() {
    // Two trees that give the same id different rule sets (only possible by hand-edited data) must
    // never share cached languages or records.
    let mut a = LanguageTree::new();
    let base = LanguageId::base(WorldSeed(7), 9);
    let id = a.split(base, Instant::at_minute(77), 3).unwrap();
    let mut v = serde_json::to_value(&a).unwrap();
    let node = v
        .get_mut("nodes")
        .and_then(|n| n.as_object_mut())
        .and_then(|m| m.values_mut().next())
        .unwrap();
    node.as_object_mut().unwrap().insert(
        "rules".into(),
        serde_json::json!(["C > 0 / V _ #", "s > h / # _ V"]),
    );
    let b: LanguageTree = serde_json::from_value(v).unwrap();
    assert!(b.contains(id));
    let shared = svc();
    let la = shared.language_in(&a, id).unwrap();
    let lb = shared.language_in(&b, id).unwrap();
    assert_eq!(lb.changes.len(), la.changes.len() + 2);
    let fresh = svc();
    assert_eq!(*fresh.language_in(&b, id).unwrap(), *lb);
    for i in 0..30 {
        let req = NameRequest::new(id, NameKind::Place, NameKey::Settlement(i));
        let ra = shared.make_in(&a, &req).unwrap();
        let rb = shared.make_in(&b, &req).unwrap();
        assert_eq!(*rb, *svc().make_in(&b, &req).unwrap());
        assert_eq!(*ra, *svc().make_in(&a, &req).unwrap());
    }
}

#[test]
pub(super) fn a_record_follows_the_tree_of_the_neighbour_too() {
    // The language of the name is the same in both trees, the one it borrows from has other rules.
    let mut a = LanguageTree::new();
    let (base, near) = (
        LanguageId::base(WorldSeed(7), 9),
        LanguageId::base(WorldSeed(7), 14),
    );
    let id = a.split(base, Instant::at_minute(77), 3).unwrap();
    let mut b = a.clone();
    let lender = a.split(near, Instant::at_minute(77), 3).unwrap();
    let mut v = serde_json::to_value(&a).unwrap();
    let node = &mut v["nodes"][lender.text()];
    node["rules"] = serde_json::json!(["C > 0 / V _ #", "s > h / # _ V"]);
    assert!(!b.contains(lender));
    b = serde_json::from_value(v).unwrap();
    assert_eq!(a.path(id).unwrap(), b.path(id).unwrap());
    let shared = svc();
    let mut other = 0;
    for i in 0..60 {
        let req = NameRequest::new(id, NameKind::Place, NameKey::Settlement(i))
            .with_contact(lender, 1000);
        let (ra, rb) = (
            shared.make_in(&a, &req).unwrap(),
            shared.make_in(&b, &req).unwrap(),
        );
        assert_eq!(*ra, *svc().make_in(&a, &req).unwrap());
        assert_eq!(*rb, *svc().make_in(&b, &req).unwrap());
        // The word alone goes by the same languages as the record.
        assert_eq!(ra.draft, shared.word_for(&a, &req, &[]).unwrap().0);
        other += usize::from(ra != rb);
    }
    assert!(other > 0, "the rules of the lender change no name");
}

#[test]
pub(super) fn some_splits_draw_a_rule_preset() {
    let s = svc();
    let mut tree = LanguageTree::new();
    let base = LanguageId::base(WorldSeed(3), 1);
    let mut with_rule = 0;
    for i in 0..60i64 {
        let id = tree.split(base, Instant::at_minute(i * 1000), 1).unwrap();
        let l = s.language_in(&tree, id).unwrap();
        let base_len = s.language(base).unwrap().changes.len();
        let rules: Vec<_> = l.changes[base_len..]
            .iter()
            .filter_map(|c| c.rule)
            .collect();
        assert!(rules.len() <= 1);
        if let Some(r) = rules.first() {
            assert!(RULE_PRESETS.contains(&r.notation().as_str()), "{r}");
            with_rule += 1;
        }
    }
    // SPLIT_RULE_P = 0.3: expect about 18 of 60.
    assert!((5..=35).contains(&with_rule), "{with_rule}");
}

#[test]
pub(super) fn rough_proto_morpheme_family_still_produces_provinces() {
    // s05 6: a family whose province morpheme is rough (here: made rough by reserving its written form)
    // still names every province; the morpheme is replaced by a clean one.
    let plain = svc();
    let latin = LatinOrthography::default();
    let mut checked = 0;
    for lang in languages() {
        let m0 = plain.language(lang).unwrap().morphemes(Slot::Province)[0].clone();
        let text = latin.render(&m0).to_lowercase();
        if text.chars().count() < 3 {
            continue;
        }
        let s = NameService::new(NamesSettings {
            reserved_substrings: vec![text.clone()],
            ..NamesSettings::default()
        })
        .unwrap();
        let l = s.language(lang).unwrap();
        assert!(s.filter().rough_morpheme(&m0));
        assert_ne!(l.morphemes(Slot::Province)[0], m0);
        for i in 0..200 {
            let d = s
                .word(lang, NameKind::Province, &NameKey::Province(i), None)
                .unwrap();
            assert!(!d.display.to_lowercase().contains(&text), "{}", d.display);
        }
        checked += 1;
        if checked == 5 {
            break;
        }
    }
    assert!(checked >= 3, "{checked}");
}

#[test]
pub(super) fn some_states_use_a_non_default_link() {
    // s05 6 regression (the "-suk" state): when the default link cannot give an acceptable word, a later
    // link is used, and only where a vowel-vowel junction exists (B5).
    let s = svc();
    let latin = LatinOrthography::default();
    let mut other_links = 0;
    let mut total = 0;
    for lang in languages() {
        let l = s.language(lang).unwrap();
        let opts = l.link_options();
        assert_eq!(opts[0], l.proto.link_cons);
        let ban = vec![latin.render(&[l.proto.link_cons]).to_lowercase()];
        for i in 0..50 {
            let Ok((d, t)) =
                s.explain_avoiding(lang, NameKind::State, &NameKey::State(i), None, &ban)
            else {
                continue;
            };
            total += 1;
            assert!(!d.display.to_lowercase().contains(&ban[0]));
            if t.link != opts[0] {
                other_links += 1;
                assert!(opts.contains(&t.link));
                let ph = d.phonemes.clone().unwrap();
                // The link was actually inserted at a V+V junction.
                assert!(ph
                    .windows(3)
                    .any(|w| w[0].is_vowel() && w[1] == t.link && w[2].is_vowel()));
            }
        }
    }
    assert!(total > 0);
    assert!(other_links > 0, "{other_links} of {total}");
}

#[test]
pub(super) fn assign_rekeys_part_records() {
    let s = svc();
    let mut reg = NameRegistry::new();
    let lang = LanguageId::base(WorldSeed(42), 0);
    let rec = s
        .guess(
            "Anna Petrova",
            Some(Sex::F),
            NameKind::Person,
            Some(NameKey::Person(7)),
        )
        .unwrap();
    assert!(rec.keys_consistent());
    let req = NameRequest::person(lang, NameKey::Person(8), Sex::F);
    reg.assign(&s, &req, rec, RenameCause::Founding, Instant::at_minute(10))
        .unwrap();
    let o = reg.override_of(&NameKey::Person(8)).unwrap();
    assert_eq!(o.record.key, NameKey::Person(8));
    let keys: Vec<String> = o
        .record
        .part_records
        .iter()
        .map(|p| p.key.canonical())
        .collect();
    assert_eq!(keys, vec!["person:8#0", "person:8#1"]);
    assert!(o.record.keys_consistent());
}

#[test]
pub(super) fn raw_keys_are_normalised_by_the_registry() {
    let s = svc();
    let lang = LanguageId::base(WorldSeed(42), 0);
    let mut reg = NameRegistry::new();
    let raw = NameRequest::new(lang, NameKind::State, NameKey::Raw("country:1".into()));
    reg.rename(
        &s,
        &raw,
        "Novaria",
        None,
        RenameCause::Conquest,
        Instant::at_minute(5),
    )
    .unwrap();
    assert!(reg.override_of(&NameKey::State(1)).is_some());
    assert!(reg.override_of(&NameKey::Raw("country:1".into())).is_some());
    let structured = NameRequest::new(lang, NameKind::State, NameKey::State(1));
    assert_eq!(reg.display_of(&s, &structured).unwrap(), "Novaria");
    let j = serde_json::to_string(&reg).unwrap();
    let back: NameRegistry = serde_json::from_str(&j).unwrap();
    assert_eq!(back, reg);
    assert_eq!(back.display_of(&s, &raw).unwrap(), "Novaria");
    // guess without a key uses the normal form of the text.
    let g = s.guess("country:2", None, NameKind::State, None).unwrap();
    assert_eq!(g.key, NameKey::State(2));
}

pub(super) fn big_bank(wife_keeps: bool) -> Arc<RealNameBank> {
    let conv = format!(
        r#"{{"cultures": [{{"code": "aa", "order": "given_family", "wife_keeps_surname": {wife_keeps},
        "feminine_surname": [{{"ending": "ov", "replace": "ova"}}]}}]}}"#
    );
    let mut csv =
        String::from("# below-target-kept: test\nkind,sex,src,display,stress,indecl,weight,by\n");
    for i in 0..50 {
        csv.push_str(&format!("given,m,M{i},M{i},,0,{},label\n", 100 - i));
    }
    for i in 0..50 {
        csv.push_str(&format!("given,f,F{i},F{i},,0,{},label\n", 100 - i));
    }
    for i in 0..50 {
        csv.push_str(&format!("family,,S{i}ov,S{i}ov,,0,{},label\n", 100 - i));
    }
    Arc::new(RealNameBank::from_texts(&conv, &[("aa", &csv)]).unwrap())
}

#[test]
pub(super) fn bank_names_are_made_unique_by_variant() {
    let s = svc().with_bank(big_bank(false));
    let aa = CultureCode::new("aa").unwrap();
    let lang = LanguageId::base(WorldSeed(42), 0);
    let base = NameRequest::person(lang, NameKey::Person(1), Sex::M).with_culture(aa.clone());
    let v: BTreeSet<String> = (0..10)
        .map(|v| {
            s.make(&base.clone().with_variant(v))
                .unwrap()
                .draft
                .display
                .clone()
        })
        .collect();
    assert!(v.len() > 5, "{v:?}");
    assert_eq!(
        s.make(&base).unwrap(),
        s.make(&base.clone().with_variant(0)).unwrap()
    );
    let reqs: Vec<NameRequest> = (0..200)
        .map(|i| NameRequest::person(lang, NameKey::Person(i), Sex::M).with_culture(aa.clone()))
        .collect();
    let recs = s.make_unique(&LanguageTree::new(), &reqs).unwrap();
    let set: BTreeSet<String> = recs
        .iter()
        .map(|r| r.draft.display.to_lowercase())
        .collect();
    assert_eq!(set.len(), 200);
}

#[test]
pub(super) fn bank_person_names_follow_the_kin_graph() {
    let tree = LanguageTree::new();
    let aa = CultureCode::new("aa").unwrap();
    let lang = LanguageId::base(WorldSeed(42), 0);
    let fam = |r: &NameRecord| {
        r.draft
            .parts
            .iter()
            .find(|p| p.role == PartRole::Family)
            .unwrap()
            .draft
            .clone()
    };
    let s = svc().with_bank(big_bank(false));
    let kids: Vec<Arc<NameRecord>> = (10..14)
        .map(|i| {
            let sex = if i % 2 == 0 { Sex::M } else { Sex::F };
            let mut r = PersonNameRequest::new(lang, NameKey::Person(i), sex);
            r.culture = Some(aa.clone());
            r.father_line = Some(NameKey::Family(1));
            s.person_name(&tree, &r).unwrap()
        })
        .collect();
    let line = s
        .family_name(WorldSeed(42), &aa, &format!("{}|family:1", lang.text()))
        .unwrap();
    for k in &kids {
        let f = fam(k);
        let base = f
            .lexeme
            .as_ref()
            .map_or(f.display.clone(), |l| l.display.clone());
        assert_eq!(base, line);
        // B2: whole src and display carry the same (gendered) surname.
        assert!(k.draft.src.ends_with(&f.src), "{} / {}", k.draft.src, f.src);
        assert!(k.draft.display.ends_with(&f.display));
        assert_eq!(f.src, f.display);
    }
    assert!(fam(&kids[1]).display.ends_with("ova"));
    assert!(!fam(&kids[0]).display.ends_with("ova"));
    // Marriage: a wife takes the husband's surname (feminine form) unless the culture keeps it.
    let husband = fam(&kids[0]);
    let mut w = PersonNameRequest::new(lang, NameKey::Person(50), Sex::F);
    w.culture = Some(aa.clone());
    w.father_line = Some(NameKey::Family(77));
    let maiden = fam(&s.person_name(&tree, &w).unwrap());
    w.spouse_family = Some(husband.clone());
    w.married = true;
    let wife = fam(&s.person_name(&tree, &w).unwrap());
    assert_eq!(wife.lexeme.as_ref().unwrap().display, husband.display);
    assert_eq!(wife.src, format!("{}a", husband.src));
    let keeps = svc().with_bank(big_bank(true));
    assert_eq!(fam(&keeps.person_name(&tree, &w).unwrap()), maiden);
}

#[test]
pub(super) fn namesakes_yield_to_variants_and_siblings_are_unique() {
    let s = svc();
    let tree = LanguageTree::new();
    let ns = find_lang(|c| c.namesake_permille > 150);
    let grandpa = s
        .word(ns, NameKind::Person, &NameKey::Person(999), Some(Sex::M))
        .unwrap();
    let given = |r: &NameRecord| {
        r.draft
            .parts
            .iter()
            .find(|p| p.role == PartRole::Given)
            .map_or(r.draft.display.clone(), |p| p.draft.display.clone())
    };
    let mk = |i: u64, v: u16| {
        let mut r = PersonNameRequest::new(ns, NameKey::Person(1000 + i), Sex::M);
        r.namesakes = vec![grandpa.clone()];
        r.variant = v;
        r
    };
    let fired: Vec<u64> = (0..200)
        .filter(|i| given(&s.person_name(&tree, &mk(*i, 0)).unwrap()) == grandpa.display)
        .collect();
    assert!(fired.len() >= 2, "{}", fired.len());
    for i in &fired {
        assert_ne!(
            given(&s.person_name(&tree, &mk(*i, 1)).unwrap()),
            grandpa.display
        );
    }
    let sibs: Vec<PersonNameRequest> = fired.iter().map(|i| mk(*i, 0)).collect();
    let mut taken: BTreeSet<String> = BTreeSet::new();
    let mut recs = Vec::new();
    for q in &sibs {
        let (_, r) = s.person_name_apart(&tree, q, &taken).unwrap();
        assert_eq!(r, s.person_name_apart(&tree, q, &taken).unwrap().1);
        assert!(taken.insert(given(&r).to_lowercase()));
        recs.push(r);
    }
    assert!(recs.iter().any(|r| given(r) == grandpa.display));
    for (r, q) in recs.iter().zip(&sibs) {
        assert_eq!(r.key, q.key);
    }
}

impl Inflector for TestInflector {
    fn id(&self) -> &'static str {
        "test"
    }
    fn cases(&self) -> &'static [&'static str] {
        &["nom", "gen"]
    }
    fn inflect(
        &self,
        d: &NameDraft,
        _kind: NameKind,
        _c: Option<&CultureCode>,
        _n: Number,
    ) -> InflectedForms {
        let one = |d: &NameDraft, src| InflectedForms {
            sg: if self.broken {
                vec!["wrong".into()]
            } else {
                vec![d.display.clone(), format!("{}s", d.display)]
            },
            pl: None,
            indeclinable: false,
            source: src,
            parts: Vec::new(),
        };
        let mut f = one(d, FormSource::Rule);
        f.parts = d
            .parts
            .iter()
            .map(|p| one(&p.draft, FormSource::Guess))
            .collect();
        f
    }
    fn plural_category(&self, _n: u64) -> PluralCategory {
        PluralCategory::Other
    }
}

#[test]
pub(super) fn record_forms_are_validated_and_take_the_worst_part_source() {
    let good = svc().with_inflector(Arc::new(TestInflector { broken: false }));
    let r = good
        .guess(
            "Anna Petrova",
            Some(Sex::F),
            NameKind::Person,
            Some(NameKey::Person(1)),
        )
        .unwrap();
    let f = r.forms.as_ref().unwrap();
    assert!(f.validate(2, &r.draft.display));
    // Parts are Guess, so the whole is Guess (s05 3.7), though the plugin said Rule.
    assert_eq!(f.source, FormSource::Guess);
    assert_eq!(good.form(&r, "gen", Number::Sg).unwrap(), "Anna Petrovas");
    let single = good
        .make(&NameRequest::new(
            LanguageId::base(WorldSeed(42), 0),
            NameKind::State,
            NameKey::State(1),
        ))
        .unwrap();
    assert_eq!(single.forms.as_ref().unwrap().source, FormSource::Rule);
    let bad = svc().with_inflector(Arc::new(TestInflector { broken: true }));
    let r = bad
        .guess(
            "Anna Petrova",
            Some(Sex::F),
            NameKind::Person,
            Some(NameKey::Person(1)),
        )
        .unwrap();
    let f = r.forms.as_ref().unwrap();
    assert!(f.validate(2, &r.draft.display));
    assert!(f.indeclinable);
    assert_eq!(f.source, FormSource::Guess);
    assert_eq!(bad.form(&r, "gen", Number::Sg).unwrap(), "Anna Petrova");
    for (p, part) in r.part_records.iter().zip(&r.draft.parts) {
        assert!(p.forms.as_ref().unwrap().validate(2, &part.draft.display));
    }
}
