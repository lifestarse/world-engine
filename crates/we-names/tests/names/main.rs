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

/// A plugin inflector with two cases that can misbehave.
struct TestInflector {
    broken: bool,
}

mod registry_overrides_history_and_events;
use registry_overrides_history_and_events::*;

mod bank_person_names_follow_the_kin_graph;
use bank_person_names_follow_the_kin_graph::*;
