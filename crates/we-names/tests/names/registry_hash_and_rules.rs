//! Tests of registry renames, guessed and bank names, display spelling, the generator hash, golden names and split rules.

use super::*;

#[test]
pub(super) fn registry_overrides_history_and_events() {
    let s = svc();
    let mut reg = NameRegistry::new();
    let lang = LanguageId::base(WorldSeed(7), 1);
    let req = NameRequest::new(lang, NameKind::Place, NameKey::Settlement(9));
    let derived = reg.name_of(&s, &req).unwrap().draft.display.clone();
    let fp0 = reg.fingerprint();
    for _ in 0..5 {
        reg.name_of(&s, &req).unwrap();
    }
    assert_eq!(reg.fingerprint(), fp0, "reading must not mutate");
    let by = ActorId::Person(PersonId(3));
    let at = Instant::at_minute(100);
    let ev = reg
        .rename(
            &s,
            &req,
            "  New   Haven ",
            None,
            RenameCause::AgentGiven { by },
            at,
        )
        .unwrap();
    match &ev {
        NameEvent::Renamed(e) => {
            assert_eq!(e.old, derived);
            assert_eq!(e.new, "New Haven");
        }
        other => panic!("{other:?}"),
    }
    let rec = reg.name_of(&s, &req).unwrap();
    assert_eq!(rec.draft.display, "New Haven");
    assert_eq!(rec.lang, None);
    assert_eq!(reg.history(&req.key).len(), 1);
    let e = ev.to_event(Scope::World).unwrap();
    assert_eq!(e.kind, "names.renamed");
    // Assign a generated word from another language (conquest), then revert.
    let other = s
        .make(&NameRequest::new(
            LanguageId::base(WorldSeed(7), 8),
            NameKind::Place,
            NameKey::Settlement(9),
        ))
        .unwrap();
    let ev2 = reg
        .assign(
            &s,
            &req,
            (*other).clone(),
            RenameCause::Conquest,
            Instant::at_minute(200),
        )
        .unwrap();
    assert!(matches!(ev2, NameEvent::Assigned(_)));
    assert_eq!(reg.history(&req.key).len(), 2);
    assert_eq!(reg.name_of(&s, &req).unwrap().lang, other.lang);
    let canon = to_canon_string(&reg).unwrap();
    let back: NameRegistry = serde_json::from_str(&canon).unwrap();
    assert_eq!(back, reg);
    let ev3 = reg.revert(&s, &req, Instant::at_minute(300)).unwrap();
    match ev3 {
        NameEvent::Reverted(r) => assert_eq!(r.new, derived),
        other => panic!("{other:?}"),
    }
    assert!(reg.is_empty());
    assert!(matches!(
        reg.revert(&s, &req, Instant::at_minute(301)),
        Err(NameError::NoOverride(_))
    ));
}

#[test]
pub(super) fn guesses() {
    let s = svc();
    let r = s
        .guess("Zhenya Schulz", None, NameKind::Person, None)
        .unwrap();
    assert_eq!(r.draft.parts.len(), 2);
    assert_eq!(r.part_records[1].kind, NameKind::Family);
    assert_eq!(r.lang, None);
    let g = s
        .guess(
            "Anna",
            Some(Sex::F),
            NameKind::Person,
            Some(NameKey::Person(1)),
        )
        .unwrap();
    assert_eq!(g.draft.gender, Gender::F);
    assert_eq!(g.forms.unwrap().source, FormSource::Data);
    assert_eq!(
        s.guess("   ", None, NameKind::Place, None),
        Err(NameError::EmptyText)
    );
}

#[test]
pub(super) fn generator_hash_tracks_inputs() {
    let a = svc();
    let b = svc();
    assert_eq!(a.generator_hash().unwrap(), b.generator_hash().unwrap());
    let c = NameService::new(NamesSettings {
        reserved_substrings: vec!["zor".into()],
        ..NamesSettings::default()
    })
    .unwrap();
    assert_ne!(a.generator_hash().unwrap(), c.generator_hash().unwrap());
    let d = svc().with_canonical_orthography(Arc::new(LatinOrthography::with_forbidden(vec![])));
    assert_ne!(a.generator_hash().unwrap(), d.generator_hash().unwrap());
    let e = svc().with_display_orthography(Arc::new(IpaOrthography));
    assert_eq!(a.generator_hash().unwrap(), e.generator_hash().unwrap());
    // `d` and `f` both have an empty forbidden list, so only the orthography id tells them apart. A
    // common-word list reaches the hash through this id alone (s05 section 5, Snapshot).
    let f = svc().with_canonical_orthography(Arc::new(IpaOrthography));
    assert_ne!(d.generator_hash().unwrap(), f.generator_hash().unwrap());
    // The inflector only adds case forms to a name already made, so it must not refuse a save.
    let g = svc().with_inflector(Arc::new(TestInflector { broken: false }));
    assert_eq!(a.generator_hash().unwrap(), g.generator_hash().unwrap());
}

/// The hash decides whether a save opens, so every setting that decides names must move it.
#[test]
pub(super) fn generator_hash_tracks_every_setting_that_decides_names() {
    let hash = |s: NamesSettings| NameService::new(s).unwrap().generator_hash().unwrap();
    // No `..`: a new setting does not compile here until it is sorted into one of the two groups.
    let NamesSettings {
        enabled,
        reserved_substrings,
        max_syllables,
        max_phonemes,
        attempts,
        record_cache,
    } = NamesSettings::default();
    assert!(reserved_substrings.is_empty());

    let deciding = [
        ("default", NamesSettings::default()),
        (
            "enabled",
            NamesSettings {
                enabled: !enabled,
                ..NamesSettings::default()
            },
        ),
        (
            "reserved_substrings",
            NamesSettings {
                reserved_substrings: vec!["zor".into()],
                ..NamesSettings::default()
            },
        ),
        (
            "max_syllables",
            NamesSettings {
                max_syllables: max_syllables + 1,
                ..NamesSettings::default()
            },
        ),
        (
            "max_phonemes",
            NamesSettings {
                max_phonemes: max_phonemes + 1,
                ..NamesSettings::default()
            },
        ),
        (
            "attempts",
            NamesSettings {
                attempts: attempts + 1,
                ..NamesSettings::default()
            },
        ),
    ]
    .map(|(field, s)| (field, hash(s)));
    for (i, (field, h)) in deciding.iter().enumerate() {
        for (other, o) in &deciding[..i] {
            assert_ne!(h, o, "{field} and {other} give the same generator hash");
        }
    }

    // The record cache only saves work: a save must still open when its size changes.
    let resized = NamesSettings {
        record_cache: record_cache / 2,
        ..NamesSettings::default()
    };
    assert_eq!(hash(resized), hash(NamesSettings::default()));
}

#[test]
pub(super) fn display_orthography_only_renders() {
    let latin = svc();
    let ipa = svc().with_display_orthography(Arc::new(IpaOrthography));
    let lang = LanguageId::base(WorldSeed(100), 4);
    for i in 0..20 {
        let k = NameKey::Person(i);
        let a = latin
            .word(lang, NameKind::Person, &k, Some(Sex::M))
            .unwrap();
        let b = ipa.word(lang, NameKind::Person, &k, Some(Sex::M)).unwrap();
        assert_eq!(a, b);
        let r = ipa.render(&b);
        assert!(!r.chars().next().unwrap().is_uppercase());
    }
}

#[test]
pub(super) fn real_name_bank_through_the_service() {
    let conv = r#"{"cultures": [{"code": "aa", "order": "given_family",
        "feminine_surname": [{"ending": "ov", "replace": "ova"}],
        "patronymic": {"male": [{"ending": "", "replace": "ovich"}], "female": [{"ending": "", "replace": "ovna"}]}}]}"#;
    let csv = "# below-target-kept: test\nkind,sex,src,display,stress,indecl,weight,by\n\
               given,m,Ivan,Ivan,,0,5,label\ngiven,f,Anna,Anna,,0,5,label\nfamily,,Petrov,Petrov,,0,5,label\nfamily,,Popov,Popov,,0,4,label\n";
    let bank = Arc::new(RealNameBank::from_texts(conv, &[("aa", csv)]).unwrap());
    let s = svc().with_bank(bank.clone());
    assert_ne!(s.generator_hash().unwrap(), svc().generator_hash().unwrap());
    let aa = CultureCode::new("aa").unwrap();
    let lang = LanguageId::base(WorldSeed(42), 0);
    let p = s
        .make(&NameRequest::person(lang, NameKey::Person(5), Sex::F).with_culture(aa.clone()))
        .unwrap();
    assert_eq!(p.draft.parts.len(), 3);
    assert!(p.draft.display.starts_with("Anna Ivanovna "));
    assert_eq!(p.part_records[2].kind, NameKind::Family);
    // Culture applies only to persons and families.
    let place = s
        .make(
            &NameRequest::new(lang, NameKind::Place, NameKey::Settlement(1))
                .with_culture(aa.clone()),
        )
        .unwrap();
    assert!(place.draft.phonemes.is_some());
    let mut l = NameRequest::person(lang, NameKey::Person(5), Sex::F).with_culture(aa.clone());
    l.lineage_surname = Some("Popov".into());
    assert!(s.make(&l).unwrap().draft.display.ends_with("Popova"));
    assert_eq!(s.cultures().len(), 1);
    assert_eq!(s.culture_for(WorldSeed(42), 3), Some(aa.clone()));
    assert!(s.family_name(WorldSeed(42), &aa, "k").is_ok());
    assert!(matches!(
        svc().make(&NameRequest::person(lang, NameKey::Person(5), Sex::F).with_culture(aa)),
        Err(NameError::BankMissing)
    ));
}

#[test]
pub(super) fn golden_sample_is_stable() {
    // Engine golden (regenerated in Rust, decision 3): the same seed always gives these names.
    let s = svc();
    let lang = LanguageId::base(WorldSeed(42), 3);
    let names: Vec<String> = vec![
        s.word(lang, NameKind::Person, &NameKey::Person(1), Some(Sex::M))
            .unwrap()
            .display,
        s.word(lang, NameKind::Person, &NameKey::Person(2), Some(Sex::F))
            .unwrap()
            .display,
        s.word(lang, NameKind::Place, &NameKey::Settlement(17), None)
            .unwrap()
            .display,
        s.word(lang, NameKind::Place, &NameKey::River(3), None)
            .unwrap()
            .display,
        s.word(lang, NameKind::State, &NameKey::State(1), None)
            .unwrap()
            .display,
        s.word(lang, NameKind::Currency, &NameKey::Currency(1), None)
            .unwrap()
            .display,
    ];
    let fresh = svc();
    let again: Vec<String> = vec![
        fresh
            .word(lang, NameKind::Person, &NameKey::Person(1), Some(Sex::M))
            .unwrap()
            .display,
        fresh
            .word(lang, NameKind::Person, &NameKey::Person(2), Some(Sex::F))
            .unwrap()
            .display,
        fresh
            .word(lang, NameKind::Place, &NameKey::Settlement(17), None)
            .unwrap()
            .display,
        fresh
            .word(lang, NameKind::Place, &NameKey::River(3), None)
            .unwrap()
            .display,
        fresh
            .word(lang, NameKind::State, &NameKey::State(1), None)
            .unwrap()
            .display,
        fresh
            .word(lang, NameKind::Currency, &NameKey::Currency(1), None)
            .unwrap()
            .display,
    ];
    assert_eq!(names, again);
    // Frozen vector: a change here is a save-format change (bump GENERATOR_VERSION).
    assert_eq!(
        names,
        [
            "Krokonuko",
            "Shirashota",
            "Treshretrumosh",
            "Hushmoshora",
            "Omorukash",
            "Rumash"
        ]
    );
}

// ---- [NEW] feature rules in history splits (s05 8.2) ----

pub(super) fn rule(t: &str) -> FeatureRule {
    FeatureRule::parse(t).unwrap()
}

#[test]
pub(super) fn data_rules_in_splits() {
    let s = svc();
    let mut reg = NameRegistry::new();
    let base = LanguageId::base(WorldSeed(42), 5);
    let at = Instant::at_minute(9_000_000);
    let rules = vec![
        rule("C > 0 / V _ #"),
        rule("V > harmony(back,round) !final"),
    ];
    let (child, ev) = reg.split_language_with(base, at, 2, rules.clone()).unwrap();
    let NameEvent::LanguageSplit(e) = &ev else {
        panic!("{ev:?}")
    };
    assert_eq!(e.rules, rules);
    // Same parameters without rules give a different id.
    let (plain, _) = reg.split_language(base, at, 2).unwrap();
    assert_ne!(plain, child);
    let tree = reg.languages();
    let l = s.language_in(tree, child).unwrap();
    let tail: Vec<_> = l
        .changes
        .iter()
        .rev()
        .take(2)
        .rev()
        .map(|c| c.rule)
        .collect();
    assert_eq!(tail, vec![Some(rules[0]), Some(rules[1])]);
    // Final-consonant loss: no root of the daughter ends in a consonant after a vowel.
    for r in &l.roots {
        let n = r.len();
        assert!(
            !(n >= 2 && r[n - 1].is_consonant() && r[n - 2].is_vowel()),
            "{r:?}"
        );
    }
    // The daughter still names everything.
    for kind in NameKind::ALL {
        for i in 0..40 {
            let req = NameRequest::new(child, kind, key_for(kind, i)).with_sex(if i % 2 == 0 {
                Sex::F
            } else {
                Sex::M
            });
            s.make_in(tree, &req).unwrap();
        }
    }
    // Round trip: the rules travel as notation.
    let json = serde_json::to_string(&reg).unwrap();
    assert!(json.contains("C > 0 / V _ #"), "{json}");
    let back: NameRegistry = serde_json::from_str(&json).unwrap();
    assert_eq!(back, reg);
    let e_json = serde_json::to_string(&ev).unwrap();
    assert_eq!(serde_json::from_str::<NameEvent>(&e_json).unwrap(), ev);
    ev.to_event(Scope::World).unwrap();
}

#[test]
pub(super) fn bad_rules_are_refused() {
    let mut reg = NameRegistry::new();
    let base = LanguageId::base(WorldSeed(42), 5);
    let at = Instant::at_minute(1);
    // A struct-built rule whose target matches nothing.
    let bad = FeatureRule::new(
        we_names::rule::FeatureMatch {
            class: Some(we_names::rule::Class::Vowel),
            place: Some(we_names::phoneme::Place::Velar),
            ..Default::default()
        },
        we_names::rule::Effect::Delete,
    );
    assert!(matches!(
        reg.split_language_with(base, at, 1, vec![bad]),
        Err(NameError::BadRule(_))
    ));
    assert!(reg
        .split_language_with(base, at, 1, vec![rule("a > o"); 9])
        .is_err());
    assert!(reg.languages().is_empty());
    // A tree whose JSON carries an invalid rule does not load.
    let mut ok = NameRegistry::new();
    ok.split_language_with(base, at, 1, vec![rule("a > o")])
        .unwrap();
    let json = serde_json::to_string(&ok)
        .unwrap()
        .replace("a > o", "a > q");
    assert!(serde_json::from_str::<NameRegistry>(&json).is_err());
}
