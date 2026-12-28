//! Tests that name parts that cannot be composed give errors, and that the generator hash follows its built-in inputs.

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
    let child_in = |s: &NameService, father: NameDraft| {
        let mut r = PersonNameRequest::new(lang, NameKey::Person(1), Sex::M);
        r.father_given = Some(father);
        s.person_name(&EMPTY_TREE, &r)
    };
    let child_of = |father: NameDraft| child_in(&s, father);
    let given = |p: &[Phoneme]| {
        let display = s.filter().orthography().render(p);
        assert!(!s.filter().text_hit(&display), "{display} is itself clean");
        let mut d = NameDraft::simple(&display, &display, Gender::M);
        d.phonemes = Some(morph(p));
        d
    };
    // "Reba..." is forbidden: the link vowel and a link consonant part the stem and the morpheme.
    let parted = child_of(given(&[R, E, B, O])).unwrap();
    assert!(has_part(&parted, PartRole::Patronymic));
    // With the stem itself reserved no form is left.
    let reserved = NameService::new(NamesSettings {
        reserved_substrings: vec!["reb".into()],
        ..NamesSettings::default()
    })
    .unwrap();
    assert!(is_exhausted(
        child_in(&reserved, given(&[R, E, B, O])),
        "patronymic"
    ));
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
    for marriage in [MarriageRule::Keep, MarriageRule::Take, MarriageRule::Double] {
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
    // No field of `GeneratorFacts` can fail today, so the hashing step gets a value that does.
    assert_eq!(facts_hash(&("a", f64::NAN)), Err(CanonError::NonFinite));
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
        facts_hash(&s.generator_facts(t, generator, rng)).unwrap()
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
