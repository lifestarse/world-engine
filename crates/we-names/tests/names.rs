//! Service-level tests: s05 section 6 invariants, determinism, conventions, registry.
#![allow(clippy::unwrap_used)]

use std::collections::BTreeSet;
use std::sync::Arc;

use we_core::canon::{to_canon_string, Fingerprint};
use we_core::event::Scope;
use we_core::id::{ActorId, PersonId, WorldSeed};
use we_core::time::Instant;
use we_names::convention::{Convention, ParentName, SurnameRule};
use we_names::phoneme::vowel_count;
use we_names::word::morpheme_gender;
use we_names::*;

fn svc() -> NameService {
    NameService::default_service()
}

fn languages() -> Vec<LanguageId> {
    let mut v = Vec::new();
    for w in [42u64, 7, 100, 5, 2026] {
        for k in 0..10 {
            v.push(LanguageId::base(WorldSeed(w), k));
        }
    }
    v
}

fn key_for(kind: NameKind, i: u32) -> NameKey {
    match kind {
        NameKind::Person => NameKey::Person(u64::from(i)),
        NameKind::Family => NameKey::Family(u64::from(i)),
        NameKind::Place => match i % 3 {
            0 => NameKey::Settlement(i),
            1 => NameKey::River(i),
            _ => NameKey::Mountain(i),
        },
        NameKind::Province => NameKey::Province(i),
        NameKind::State => NameKey::State(i),
        NameKind::Language => NameKey::LanguageName(i),
        NameKind::Faith => NameKey::Faith(i),
        NameKind::Street => NameKey::Street(u64::from(i)),
        NameKind::Workplace => NameKey::Workplace(u64::from(i)),
        NameKind::Currency => NameKey::Currency(i),
    }
}

#[test]
fn word_invariants_every_kind_and_language() {
    let s = svc();
    let latin = LatinOrthography::default();
    for lang in languages() {
        for kind in NameKind::ALL {
            for i in 0..20 {
                let key = key_for(kind, i);
                let sex = if i % 2 == 0 { Sex::M } else { Sex::F };
                let (d, t) = s.explain(lang, kind, &key, Some(sex)).unwrap();
                let ph = d.phonemes.clone().unwrap();
                let syl = vowel_count(&ph);
                let mut chars = d.display.chars();
                let first = chars.next().unwrap();
                assert!(first.is_uppercase(), "{}", d.display);
                assert!(chars.all(|c| c.is_ascii_lowercase()), "{}", d.display);
                assert!(d.src.bytes().all(|b| b.is_ascii_lowercase()), "{}", d.src);
                assert!((1..=4).contains(&syl), "{}", d.display);
                assert!(ph.len() <= 12);
                let st = d.stress.unwrap();
                assert!(st >= 1 && usize::from(st) <= syl);
                assert_eq!(d.animate, kind.is_animate());
                assert_eq!(usize::from(latin.syllables(&d.display)), syl);
                assert!(!s.filter().text_hit(&d.display), "{}", d.display);
                let msex = if kind == NameKind::Person {
                    Some(sex)
                } else {
                    None
                };
                assert_eq!(
                    d.gender,
                    morpheme_gender(t.slot, &t.morpheme, msex),
                    "{} {kind:?}",
                    d.display
                );
                if kind == NameKind::Person {
                    assert_eq!(d.gender, sex.gender());
                }
                let last = *ph.last().unwrap();
                if last.is_vowel() && last != Phoneme::A {
                    assert!(d.indeclinable);
                } else if last == Phoneme::A {
                    assert!(!d.indeclinable);
                    if kind != NameKind::Person {
                        assert_eq!(d.gender, Gender::F);
                    }
                } else {
                    if kind == NameKind::Person {
                        assert_eq!(d.indeclinable, d.gender == Gender::F);
                    } else {
                        assert_eq!(d.gender, Gender::M);
                        assert!(!d.indeclinable);
                    }
                }
            }
        }
    }
}

#[test]
fn variety() {
    let s = svc();
    let mut city_meaning = false;
    for lang in languages() {
        let fem: BTreeSet<String> = (0..40)
            .map(|i| {
                s.word(lang, NameKind::Person, &NameKey::Person(i), Some(Sex::F))
                    .unwrap()
                    .display
            })
            .collect();
        assert!(fem.len() > 25, "{lang}: {}", fem.len());
        let mut cities = BTreeSet::new();
        for i in 0..40 {
            let d = s
                .word(lang, NameKind::Place, &NameKey::Settlement(i), None)
                .unwrap();
            city_meaning |= !d.meanings.is_empty();
            cities.insert(d.display);
        }
        assert!(cities.len() > 25, "{lang}: {}", cities.len());
    }
    assert!(city_meaning);
}

#[test]
fn forbidden_substring_forces_regeneration() {
    let s = svc();
    let lang = LanguageId::base(WorldSeed(42), 3);
    for i in 0..30 {
        let key = NameKey::Settlement(i);
        let (d, t) = s.explain(lang, NameKind::Place, &key, None).unwrap();
        let sub: String = d.display.to_lowercase().chars().take(3).collect();
        let (d2, t2) = s
            .explain_avoiding(
                lang,
                NameKind::Place,
                &key,
                None,
                std::slice::from_ref(&sub),
            )
            .unwrap();
        assert!(!d2.display.to_lowercase().contains(&sub));
        assert!(t2.attempt > t.attempt || t2.link != t.link);
        assert_eq!(
            s.explain_avoiding(lang, NameKind::Place, &key, None, &[sub])
                .unwrap()
                .0,
            d2
        );
    }
}

#[test]
fn errors_and_sex_handling() {
    let s = svc();
    let lang = LanguageId::base(WorldSeed(42), 0);
    assert_eq!(
        s.word(lang, NameKind::Person, &NameKey::Person(1), None),
        Err(NameError::SexRequired)
    );
    let a = s
        .word(lang, NameKind::Place, &NameKey::Settlement(1), Some(Sex::F))
        .unwrap();
    let b = s
        .word(lang, NameKind::Place, &NameKey::Settlement(1), None)
        .unwrap();
    assert_eq!(a, b);
    assert!(matches!(
        s.make(&NameRequest::new(
            lang,
            NameKind::Person,
            NameKey::Person(1)
        )),
        Err(NameError::SexRequired)
    ));
    let mut r = NameRequest::person(lang, NameKey::Person(1), Sex::M);
    r.lineage_surname = Some("X".into());
    assert_eq!(s.make(&r).err(), Some(NameError::LineageWithoutCulture));
    let split = LanguageId {
        world: WorldSeed(42),
        index: 0,
        split: 5,
    };
    assert!(matches!(
        s.language(split),
        Err(NameError::UnknownLanguage(_))
    ));
    let off = NameService::new(NamesSettings {
        enabled: false,
        ..NamesSettings::default()
    })
    .unwrap();
    assert_eq!(
        off.word(lang, NameKind::Place, &NameKey::Settlement(1), None),
        Err(NameError::Disabled)
    );
    assert!(NameService::new(NamesSettings {
        attempts: 0,
        ..NamesSettings::default()
    })
    .is_err());
}

#[test]
fn every_language_yields_every_kind_for_200_keys() {
    let s = svc();
    // s05 6: all 50 world languages, every kind, 200 keys each.
    for lang in languages() {
        for kind in NameKind::ALL {
            for i in 0..200 {
                let sex = if i % 2 == 0 { Sex::F } else { Sex::M };
                s.word(lang, kind, &key_for(kind, i), Some(sex)).unwrap();
            }
        }
    }
}

#[test]
fn determinism_and_cache_independence() {
    let a = svc();
    let b = svc();
    let lang = LanguageId::base(WorldSeed(2026), 6);
    let keys: Vec<NameKey> = (0..30).map(NameKey::Province).collect();
    let fwd: Vec<_> = keys
        .iter()
        .map(|k| a.word(lang, NameKind::Province, k, None).unwrap())
        .collect();
    let rev: Vec<_> = keys
        .iter()
        .rev()
        .map(|k| b.word(lang, NameKind::Province, k, None).unwrap())
        .collect();
    let rev: Vec<_> = rev.into_iter().rev().collect();
    assert_eq!(fwd, rev);
    a.clear_caches();
    let again: Vec<_> = keys
        .iter()
        .map(|k| a.word(lang, NameKind::Province, k, None).unwrap())
        .collect();
    assert_eq!(fwd, again);
    let req = NameRequest::new(lang, NameKind::State, NameKey::State(1));
    let r1 = a.make(&req).unwrap();
    let mut copy = (*r1).clone();
    copy.draft.display = "Changed".into();
    assert_eq!(a.make(&req).unwrap().draft.display, r1.draft.display);
    // Different worlds / families differ.
    let other = LanguageId::base(WorldSeed(2027), 6);
    let differ = keys
        .iter()
        .filter(|k| {
            a.word(other, NameKind::Province, k, None).unwrap()
                != a.word(lang, NameKind::Province, k, None).unwrap()
        })
        .count();
    assert!(differ > 20);
}

#[test]
fn records_plurals_and_serialization() {
    let s = svc();
    let lang = LanguageId::base(WorldSeed(42), 1);
    let cur = s
        .make(&NameRequest::new(
            lang,
            NameKind::Currency,
            NameKey::Currency(1),
        ))
        .unwrap();
    let forms = cur.forms.clone().unwrap();
    assert!(forms.pl.is_some());
    assert!(forms.validate(1, &cur.draft.display));
    assert_eq!(s.form(&cur, "nom", Number::Pl).unwrap(), cur.draft.display);
    let city = s
        .make(&NameRequest::new(
            lang,
            NameKind::Place,
            NameKey::Settlement(17),
        ))
        .unwrap();
    assert!(city.forms.as_ref().unwrap().pl.is_none());
    assert_eq!(s.form(&city, "nom", Number::Pl), Err(NameError::NoPlural));
    assert_eq!(
        s.form(&city, "gen", Number::Sg),
        Err(NameError::UnknownCase("gen".into()))
    );
    let json = serde_json::to_string(&*city).unwrap();
    let back: NameRecord = serde_json::from_str(&json).unwrap();
    assert_eq!(back, *city);
    assert!(to_canon_string(&*city).is_ok());
    assert_eq!(city.version, RECORD_VERSION);
}

fn find_lang(pred: impl Fn(&Convention) -> bool) -> LanguageId {
    let s = svc();
    (0..200)
        .map(|k| LanguageId::base(WorldSeed(42), k))
        .find(|l| pred(&s.language(*l).unwrap().convention))
        .unwrap()
}

#[test]
fn person_names_follow_conventions() {
    let s = svc();
    let tree = LanguageTree::new();
    // Patrilineal surnames: siblings share the father's line.
    let lang =
        find_lang(|c| c.surname == SurnameRule::Patrilineal && c.patronymic == ParentName::Father);
    let father = s
        .word(lang, NameKind::Person, &NameKey::Person(1), Some(Sex::M))
        .unwrap();
    let mk = |id: u64, sex| {
        let mut r = PersonNameRequest::new(lang, NameKey::Person(id), sex);
        r.father_line = Some(NameKey::Family(1));
        r.father_given = Some(father.clone());
        s.person_name(&tree, &r).unwrap()
    };
    let a = mk(10, Sex::M);
    let b = mk(11, Sex::F);
    let fam = |r: &NameRecord| {
        r.draft
            .parts
            .iter()
            .find(|p| p.role == PartRole::Family)
            .map(|p| p.draft.display.clone())
    };
    assert!(fam(&a).is_some());
    assert_eq!(fam(&a), fam(&b));
    assert_eq!(a.part_records.len(), a.draft.parts.len());
    assert_eq!(a.part_records[0].key, NameKey::Person(10).part(0));
    for (pr, p) in a.part_records.iter().zip(&a.draft.parts) {
        assert_eq!(pr.kind, p.role.kind());
    }
    let has_patro = |r: &NameRecord| r.draft.parts.iter().any(|p| p.role == PartRole::Patronymic);
    assert!(has_patro(&a) && has_patro(&b));
    assert_eq!(a, mk(10, Sex::M));
    // No surnames at all.
    let none = find_lang(|c| c.surname == SurnameRule::None && c.patronymic == ParentName::None);
    let r = s
        .person_name(
            &tree,
            &PersonNameRequest::new(none, NameKey::Person(3), Sex::F),
        )
        .unwrap();
    assert!(r.draft.parts.is_empty());
    // Epithet earned by renown.
    let mut e = PersonNameRequest::new(lang, NameKey::Person(12), Sex::M);
    e.renown = Some((meaning_by_key("brave").unwrap().id, 1000));
    let er = s.person_name(&tree, &e).unwrap();
    assert!(er.draft.parts.iter().any(|p| p.role == PartRole::Epithet));
    // Namesakes are reused at the convention's rate.
    let ns = find_lang(|c| c.namesake_permille > 150);
    let grandpa = s
        .word(ns, NameKind::Person, &NameKey::Person(999), Some(Sex::M))
        .unwrap();
    let reused = (0..200)
        .filter(|i| {
            let mut r = PersonNameRequest::new(ns, NameKey::Person(1000 + i), Sex::M);
            r.namesakes = vec![grandpa.clone()];
            let rec = s.person_name(&tree, &r).unwrap();
            let given = rec
                .draft
                .parts
                .first()
                .map(|p| &p.draft)
                .unwrap_or(&rec.draft);
            given.display == grandpa.display
                || rec
                    .draft
                    .parts
                    .iter()
                    .any(|p| p.draft.display == grandpa.display)
        })
        .count();
    assert!(reused > 10 && reused < 150, "{reused}");
}

#[test]
fn unique_names_within_scope() {
    let s = svc();
    let lang = LanguageId::base(WorldSeed(5), 2);
    let reqs: Vec<NameRequest> = (0..120)
        .map(|i| NameRequest::new(lang, NameKind::Place, NameKey::Settlement(i)))
        .collect();
    let recs = s.make_unique(&LanguageTree::new(), &reqs).unwrap();
    assert_eq!(recs.len(), 120);
    let set: BTreeSet<String> = recs
        .iter()
        .map(|r| r.draft.display.to_lowercase())
        .collect();
    assert_eq!(set.len(), 120);
    for (r, q) in recs.iter().zip(&reqs) {
        assert_eq!(r.key, q.key);
    }
    let again = s.make_unique(&LanguageTree::new(), &reqs).unwrap();
    assert_eq!(recs, again);
}

#[test]
fn contact_and_terrain() {
    let s = svc();
    let a = LanguageId::base(WorldSeed(42), 0);
    let b = LanguageId::base(WorldSeed(42), 9);
    let mut loans = 0;
    for i in 0..60 {
        let r = NameRequest::new(a, NameKind::Place, NameKey::Settlement(i)).with_contact(b, 1000);
        let (_, t) = s.word_for(&LanguageTree::new(), &r, &[]).unwrap();
        loans += t.loans.len();
    }
    assert!(loans > 20, "{loans}");
    let coast = |terrain: &[Terrain]| {
        (0..200)
            .filter(|i| {
                let r = NameRequest::new(a, NameKind::Place, NameKey::Settlement(*i))
                    .with_terrain(terrain);
                let (d, _) = s.word_for(&LanguageTree::new(), &r, &[]).unwrap();
                d.meanings
                    .iter()
                    .any(|m| meaning(*m).is_some_and(|x| x.terrain.contains(&Terrain::Coast)))
            })
            .count()
    };
    assert!(coast(&[Terrain::Coast]) > coast(&[]) + 10);
}

#[test]
fn split_languages_and_distance() {
    let s = svc();
    let mut reg = NameRegistry::new();
    let base = LanguageId::base(WorldSeed(42), 2);
    let (child, ev) = reg
        .split_language(base, Instant::at_minute(5_000_000), 4)
        .unwrap();
    assert!(matches!(ev, NameEvent::LanguageSplit(_)));
    assert_eq!(child.family(), base.family());
    let tree = reg.languages();
    let d = s.distance(tree, base, child).unwrap();
    assert!(d >= 5, "{d}");
    let sib = s
        .distance(tree, base, LanguageId::base(WorldSeed(42), 3))
        .unwrap();
    let far = s
        .distance(tree, base, LanguageId::base(WorldSeed(42), 30))
        .unwrap();
    assert!(far > 2 && sib >= 2);
    assert!(
        s.intelligibility(tree, base, child).unwrap()
            > s.intelligibility(tree, base, LanguageId::base(WorldSeed(42), 30))
                .unwrap()
    );
    // Names in the daughter are related: same meanings drawn, evolved roots.
    let req = NameRequest::new(child, NameKind::Place, NameKey::Settlement(4));
    let r = reg.name_of(&s, &req).unwrap();
    assert_eq!(r.lang, Some(child));
    assert!(s.make(&req).is_err()); // a split language needs the tree
    let json = serde_json::to_string(&reg).unwrap();
    let back: NameRegistry = serde_json::from_str(&json).unwrap();
    assert_eq!(back, reg);
    assert_eq!(back.name_of(&s, &req).unwrap(), r);
}

#[test]
fn registry_overrides_history_and_events() {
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
fn guesses() {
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
fn generator_hash_tracks_inputs() {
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
fn generator_hash_tracks_every_setting_that_decides_names() {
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
fn display_orthography_only_renders() {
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
fn real_name_bank_through_the_service() {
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
fn golden_sample_is_stable() {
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

fn rule(t: &str) -> FeatureRule {
    FeatureRule::parse(t).unwrap()
}

#[test]
fn data_rules_in_splits() {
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
fn bad_rules_are_refused() {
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

#[test]
fn caches_follow_the_tree_not_the_id() {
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
fn some_splits_draw_a_rule_preset() {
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
fn rough_proto_morpheme_family_still_produces_provinces() {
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
fn some_states_use_a_non_default_link() {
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
fn assign_rekeys_part_records() {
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
fn raw_keys_are_normalised_by_the_registry() {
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

fn big_bank(wife_keeps: bool) -> Arc<RealNameBank> {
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
fn bank_names_are_made_unique_by_variant() {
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
fn bank_person_names_follow_the_kin_graph() {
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
fn namesakes_yield_to_variants_and_siblings_are_unique() {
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
    let recs = s.person_names_unique(&tree, &sibs).unwrap();
    let set: BTreeSet<String> = recs.iter().map(|r| given(r).to_lowercase()).collect();
    assert_eq!(set.len(), sibs.len());
    assert!(recs.iter().any(|r| given(r) == grandpa.display));
    for (r, q) in recs.iter().zip(&sibs) {
        assert_eq!(r.key, q.key);
    }
    assert_eq!(recs, s.person_names_unique(&tree, &sibs).unwrap());
}

/// A plugin inflector with two cases that can misbehave.
struct TestInflector {
    broken: bool,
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
        kind: NameKind,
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
        let _ = kind;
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
fn record_forms_are_validated_and_take_the_worst_part_source() {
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
