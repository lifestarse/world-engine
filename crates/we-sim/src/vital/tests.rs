//! Tests of newborns, their names and home, name gaps, completed years, sky classes, and rain or snow by the wettest sample.

use super::*;
use crate::oracles::{WeatherOracle, WeatherSample};
use crate::state::SiteState;
use crate::tests::{oracles, site_a, world};
use std::collections::BTreeMap;
use std::sync::Arc;
use we_contracts::scales::MemorySource;
use we_core::id::{CellId, PlaceId, SceneId, WorldSeed};
use we_names::{
    Convention, LanguageId, MarriageRule, NameKey, NameKind, NameService, NamesSettings,
    ParentName, PartRole, PersonNameRequest, SurnameRule,
};

/// The child of `father` that `mother` carries is due at `due`.
fn carry(st: &mut WorldState, mother: PersonId, father: PersonId, due: Instant) {
    let conceived = due.saturating_add(Span::minutes(-GESTATION_DAYS * 1440));
    let m = st.people.get_mut(mother).expect("mother");
    m.ext.maternity = Some(Maternity::Pregnant {
        father,
        conceived,
        due,
    });
    // The clock of a test leaps to the birth; the months before it she lived and ate like everybody.
    m.cursor = m.cursor.max(due.saturating_add(Span::minutes(-1440)));
    // Nor does she die of age on a day the test leaps over.
    m.core.dies = m.core.dies.max(due.saturating_add(Span::minutes(1440)));
}

/// Runs a birth day of the couple of site a, the mother at place 1, and returns the state, the
/// child and the events. The site speaks the base language `lang`. With `taken` the child's id
/// already has a row at that place.
fn a_birth(
    or: &WorldOracles,
    lang: u32,
    taken: Option<PlaceId>,
) -> (WorldState, PersonId, Vec<SimEvent>) {
    let (mut st, ids) = world(46, or);
    st.sites.get_mut(site_a()).expect("a").name_lang = Some(lang);
    let (father, mother) = (ids[0], ids[1]);
    for (p, sex, rel, head) in [
        (father, Sex::Male, Relation::Head, None),
        (mother, Sex::Female, Relation::Wife, Some(father)),
    ] {
        let c = &mut st.people.get_mut(p).expect("p").core;
        (c.sex, c.relation, c.head) = (Some(sex), Some(rel), head);
    }
    st.whereabouts
        .place(ActorId::Person(mother), PlaceId(1), None, None)
        .expect("mother placed");
    let due = st.now.minute().0;
    let child = crate::det::person_id(st.seed, &format!("born.{}.{due}", mother.0));
    if let Some(pl) = taken {
        st.whereabouts
            .place(ActorId::Person(child), pl, None, None)
            .expect("row of the child's id");
    }
    let at = st.now;
    carry(&mut st, mother, father, at);
    let ev = births(&mut st, or, site_a(), at);
    assert!(
        ev.iter()
            .any(|e| matches!(e, SimEvent::PersonBorn { who, .. } if *who == child)),
        "{ev:?}"
    );
    (st, child, ev)
}

fn gaps(ev: &[SimEvent], code: &str, child: PersonId) -> usize {
    let prefix = format!("{code}:{child:?}:");
    ev.iter()
        .filter(|e| matches!(e, SimEvent::Gap { code } if code.starts_with(&prefix)))
        .count()
}

/// C6: a newborn is where its mother is; when the registry refuses the placement the refusal
/// is a gap that names the child (it used to vanish), and the row it already had stands.
#[test]
fn c6_a_refused_placement_of_a_newborn_is_a_gap() {
    let (st, child, ev) = a_birth(&oracles(false), 0, None);
    assert_eq!(
        st.whereabouts.bound_for(ActorId::Person(child)),
        Some(PlaceId(1))
    );
    assert_eq!(gaps(&ev, "sim.vital.place", child), 0, "{ev:?}");
    let (st, child, ev) = a_birth(&oracles(false), 0, Some(PlaceId(2)));
    assert_eq!(gaps(&ev, "sim.vital.place", child), 1, "{ev:?}");
    assert_eq!(
        st.whereabouts.bound_for(ActorId::Person(child)),
        Some(PlaceId(2))
    );
}

/// A newborn the names service refuses is born nameless, and a gap names the child and the
/// cause (the refusal used to vanish).
#[test]
fn a_refused_name_of_a_newborn_is_a_gap() {
    let name_of = |ev: &[SimEvent], child: PersonId| {
        ev.iter()
            .find_map(|e| match e {
                SimEvent::PersonBorn { who, name, .. } if *who == child => Some(name.clone()),
                _ => None,
            })
            .expect("born")
    };
    let named = |or: &WorldOracles, lang: u32| {
        let (st, child, ev) = a_birth(or, lang, None);
        let name = st.people.get(child).expect("child").core.name.clone();
        assert_eq!(name_of(&ev, child), name, "{lang}");
        assert_eq!(
            gaps(&ev, NAME_GAP, child),
            usize::from(name.is_none()),
            "{lang}: {ev:?}"
        );
        name.is_some()
    };
    assert!(named(&oracles(false), 0));
    // One syllable of at most two phonemes in one attempt: most languages have no such name.
    let tight = oracles_named(NamesSettings {
        max_syllables: 1,
        max_phonemes: 2,
        attempts: 1,
        ..NamesSettings::default()
    });
    assert!(!(0..40).all(|lang| named(&tight, lang)));
}

/// Oracles whose names service has these settings.
fn oracles_named(settings: NamesSettings) -> WorldOracles {
    let mut or = oracles(false);
    or.names = Arc::new(NameService::new(settings).expect("names service"));
    or
}

/// The test world with its first two persons as a couple: the husband heads the household.
fn couple(or: &WorldOracles) -> (WorldState, Vec<PersonId>) {
    let (mut st, ids) = world(46, or);
    for (p, sex, rel, head) in [
        (ids[0], Sex::Male, Relation::Head, None),
        (ids[1], Sex::Female, Relation::Wife, Some(ids[0])),
    ] {
        let x = st.people.get_mut(p).expect("person");
        x.core.sex = Some(sex);
        x.core.relation = Some(rel);
        x.core.head = head;
    }
    (st, ids)
}

/// A birth of `wife` of the first person of site a at the end of the local day `from`, when she is 20: the day, the child,
/// the name in the event and the name gaps of the day.
fn birth_from(
    st: &mut WorldState,
    or: &WorldOracles,
    wife: PersonId,
    from: i64,
) -> (i64, PersonId, Option<String>, Vec<String>) {
    let d = from;
    let at = st
        .sites
        .get(site_a())
        .expect("site")
        .clock(st.epoch)
        .day_start(LocalDay(d + 1));
    let father = spouse_of(st, wife).expect("husband");
    st.people.get_mut(wife).expect("wife").core.born =
        at.saturating_add(Span::minutes(-20 * MINUTES_PER_YEAR));
    carry(st, wife, father, at);
    let ev = births(st, or, site_a(), at);
    let (child, told) = ev
        .iter()
        .find_map(|e| match e {
            SimEvent::PersonBorn {
                who, mother, name, ..
            } if *mother == wife => Some((*who, name.clone())),
            _ => None,
        })
        .expect("a birth");
    let gaps = ev
        .iter()
        .filter_map(|e| match e {
            SimEvent::Gap { code } if code.starts_with(NAME_GAP) => Some(code.clone()),
            _ => None,
        })
        .collect();
    (d, child, told, gaps)
}

fn today(st: &WorldState) -> i64 {
    st.sites
        .get(site_a())
        .expect("site")
        .clock(st.epoch)
        .local(st.now)
        .day
        .0
}

/// The first birth of a couple under `or` at a site whose names are in the base language `lang`: the
/// child, its stored name, the name in the event and the name gaps of the day.
fn first_birth(
    or: &WorldOracles,
    lang: u32,
) -> (PersonId, Option<String>, Option<String>, Vec<String>) {
    let (mut st, ids) = couple(or);
    st.sites.get_mut(site_a()).expect("site").name_lang = Some(lang);
    let from = today(&st);
    let (_, child, told, gaps) = birth_from(&mut st, or, ids[1], from);
    (
        child,
        st.people.get(child).expect("child").core.name.clone(),
        told,
        gaps,
    )
}

#[test]
fn a_newborn_the_names_service_cannot_name_is_a_gap() {
    let plain = oracles(false);
    // One syllable of at most two phonemes in one attempt. A short root with a short morpheme can
    // still fit ("An"), so the language is one in which this child's given name does not.
    let tight = oracles_named(NamesSettings {
        max_syllables: 1,
        max_phonemes: 2,
        attempts: 1,
        ..NamesSettings::default()
    });
    // Who is born, and of which sex, does not depend on the names.
    let (mut st, ids) = couple(&plain);
    let from = today(&st);
    let (_, child, _, _) = birth_from(&mut st, &plain, ids[1], from);
    let sex = st.people.get(child).and_then(|p| p.core.sex).expect("sex");
    let (lang, full, error) = (0..400u32)
        .find_map(|k| {
            let id = LanguageId::base(st.lang_seed, k);
            // Without a patronymic the given name is the first word asked for.
            if Convention::draw(id).patronymic != ParentName::None {
                return None;
            }
            st.sites.get_mut(site_a()).expect("site").name_lang = Some(k);
            let full = name_record(&st, &plain, site_a(), child, sex)
                .ok()?
                .1
                .display()
                .to_string();
            let error = tight
                .names
                .word(
                    id,
                    NameKind::Person,
                    &NameKey::person(child),
                    Some(name_sex(sex)),
                )
                .err()?;
            Some((k, full, error))
        })
        .expect("a language in which only the tight settings leave the child without a given name");
    assert!(
        matches!(&error, we_names::NameError::Exhausted { .. }),
        "{error:?}"
    );
    assert_eq!(
        first_birth(&tight, lang),
        (
            child,
            None,
            None,
            vec![format!("{NAME_GAP}:{child:?}:{error}")]
        )
    );
    // With the default settings the same child has a name and no gap.
    assert_eq!(
        first_birth(&plain, lang),
        (child, Some(full.clone()), Some(full), Vec::new())
    );
}

#[test]
fn a_world_without_names_reports_no_name_gap() {
    let (_, stored, told, gaps) = first_birth(
        &oracles_named(NamesSettings {
            enabled: false,
            ..NamesSettings::default()
        }),
        0,
    );
    assert_eq!((stored, told, gaps), (None, None, Vec::new()));
}

/// The relative who cannot be named in the test below.
#[derive(Copy, Clone, Debug, PartialEq)]
enum Kin {
    Husband,
    Father,
    Grandfather,
}

/// A relative who cannot be named fails the name that needs him (the married surname, the
/// patronymic or the namesake is not left out silently), and only that name: where the
/// convention does not use his word, the person is named.
#[test]
fn a_relative_who_cannot_be_named_matters_only_where_the_name_uses_him() {
    for (kin, used) in [Kin::Husband, Kin::Father, Kin::Grandfather]
        .into_iter()
        .flat_map(|k| [(k, true), (k, false)])
    {
        let (mut st, ids) = world(46, &oracles(false));
        let (man, between, woman) = (
            ids[0],
            ids[3],
            if kin == Kin::Husband { ids[1] } else { ids[2] },
        );
        st.people.get_mut(man).expect("man").core.sex = Some(Sex::Male);
        let w = &mut st.people.get_mut(woman).expect("woman").core;
        w.sex = Some(Sex::Female);
        match kin {
            Kin::Husband => {
                w.relation = Some(Relation::Wife);
                w.head = Some(man);
            }
            Kin::Father => w.father = Some(man),
            Kin::Grandfather => {
                w.father = Some(between);
                let b = &mut st.people.get_mut(between).expect("father").core;
                b.sex = Some(Sex::Male);
                b.father = Some(man);
            }
        }
        // Limits and a language in which her own words compose and his word does not.
        let find = |or: &WorldOracles, k: u32| {
            let id = LanguageId::base(st.lang_seed, k);
            let conv = Convention::draw(id);
            let (his_kind, his_key, his_sex) = match kin {
                // In a house language his family name is hers too.
                Kin::Husband if conv.surname == SurnameRule::House => return None,
                Kin::Husband => (NameKind::Family, NameKey::Family(man.0), None),
                // Her father's own name must play no part.
                Kin::Grandfather if conv.patronymic == ParentName::Father => return None,
                Kin::Father | Kin::Grandfather => (
                    NameKind::Person,
                    NameKey::person(man),
                    Some(we_names::Sex::M),
                ),
            };
            let uses = match kin {
                Kin::Husband => {
                    conv.surname != SurnameRule::None && conv.marriage != MarriageRule::Keep
                }
                Kin::Father => conv.patronymic == ParentName::Father,
                Kin::Grandfather => {
                    let l = or.names.language(id).ok()?;
                    let offered = [we_names::NameDraft::simple("x", "x", we_names::Gender::M)];
                    we_names::convention::namesake(&l, &NameKey::person(woman), &conv, &offered)
                        .is_some()
                }
            };
            if uses != used {
                return None;
            }
            let mut hers = PersonNameRequest::new(id, NameKey::person(woman), we_names::Sex::F);
            if kin != Kin::Husband {
                hers.father_line = Some(NameKey::Family(man.0));
                hers.house = hers.father_line.clone();
            }
            or.names.person_name(st.names.languages(), &hers).ok()?;
            or.names
                .word(id, his_kind, &his_key, his_sex)
                .err()
                .map(|e| (k, e))
        };
        let (or, k, want) = (4..=12u8)
            .find_map(|max_phonemes| {
                let or = oracles_named(NamesSettings {
                    max_phonemes,
                    attempts: 1,
                    ..NamesSettings::default()
                });
                let (k, e) = (0..400u32).find_map(|k| find(&or, k))?;
                Some((or, k, e))
            })
            .unwrap_or_else(|| panic!("no such limits and language: {kin:?} used={used}"));
        st.sites.get_mut(site_a()).expect("site").name_lang = Some(k);
        let rec = name_record(&st, &or, site_a(), woman, Sex::Female);
        st.people.get_mut(woman).expect("woman").core.name = None;
        let gap = name_person(&mut st, &or, site_a(), woman, Sex::Female);
        let name = st.people.get(woman).and_then(|p| p.core.name.clone());
        if used {
            assert_eq!(rec.err(), Some(want.clone()), "{kin:?}");
            assert_eq!(name, None, "{kin:?}");
            let text = format!("{NAME_GAP}:{woman:?}:{want}");
            assert!(
                matches!(&gap, Some(SimEvent::Gap { code }) if *code == text),
                "{kin:?}: {gap:?}"
            );
        } else {
            assert_eq!(
                name.as_deref(),
                Some(rec.expect("a name").1.display()),
                "{kin:?}"
            );
            assert!(gap.is_none(), "{kin:?}: {gap:?}");
        }
    }
}

/// The given name in a full name of several parts.
fn given_part(rec: &we_names::NameRecord) -> we_names::NameDraft {
    rec.draft
        .parts
        .iter()
        .find(|x| x.role == PartRole::Given)
        .expect("a given name")
        .draft
        .clone()
}

/// The family names in a full name, in order.
fn family_parts(rec: &we_names::NameRecord) -> Vec<String> {
    rec.draft
        .parts
        .iter()
        .filter(|x| x.role == PartRole::Family)
        .map(|x| x.draft.display.clone())
        .collect()
}

/// The family name of the line or house that `root` heads.
fn family_word(
    or: &WorldOracles,
    id: LanguageId,
    root: PersonId,
) -> Result<String, we_names::NameError> {
    Ok(or
        .names
        .word(id, NameKind::Family, &NameKey::Family(root.0), None)?
        .display)
}

/// Room for every word in one attempt, and one text no name may contain: a word with that text
/// cannot be composed unless a linking consonant changes it.
fn oracles_without(text: Option<String>) -> WorldOracles {
    oracles_named(NamesSettings {
        max_syllables: 20,
        max_phonemes: 40,
        attempts: 1,
        reserved_substrings: text.into_iter().collect(),
        ..NamesSettings::default()
    })
}

/// s05 8.5, 8.6: a brother whose patronymic cannot be composed is unnamed himself; his sister, whose
/// patronymic has another morpheme, is named as if he were not there.
#[test]
fn a_sibling_who_cannot_be_named_does_not_unname_the_others() {
    let plain = oracles_without(None);
    let (mut st, ids) = world(46, &plain);
    let father = ids[0];
    let (brother, sister) = (ids[2].min(ids[3]), ids[2].max(ids[3]));
    for (p, sex) in [
        (father, Sex::Male),
        (brother, Sex::Male),
        (sister, Sex::Female),
    ] {
        st.people.get_mut(p).expect("person").core.sex = Some(sex);
    }
    st.people.get_mut(sister).expect("sister").core.father = Some(father);
    let (or, alone, error) = (0..400u32)
        .find_map(|k| {
            let id = LanguageId::base(st.lang_seed, k);
            if Convention::draw(id).patronymic != ParentName::Father {
                return None;
            }
            let l = plain.names.language(id).ok()?;
            let his = plain
                .names
                .word(
                    id,
                    NameKind::Person,
                    &NameKey::person(father),
                    Some(we_names::Sex::M),
                )
                .ok()?;
            let text = we_names::convention::patronymic(
                &l,
                &his,
                we_names::Sex::M,
                plain.names.filter(),
                plain.names.limits(),
            )?
            .display;
            let or = oracles_without(Some(text));
            st.sites.get_mut(site_a()).expect("site").name_lang = Some(k);
            st.people.get_mut(brother).expect("brother").core.father = None;
            let alone = name_record(&st, &or, site_a(), sister, Sex::Female).ok()?;
            st.people.get_mut(brother).expect("brother").core.father = Some(father);
            let error = name_record(&st, &or, site_a(), brother, Sex::Male).err()?;
            // Where a son is called like his father alone, the forbidden text is a given name too.
            matches!(&error, we_names::NameError::Exhausted { kind, .. } if kind == "patronymic")
                .then_some((or, alone, error))
        })
        .expect("a language in which only the son's patronymic fails");
    assert!(
        matches!(&error, we_names::NameError::Exhausted { kind, .. } if kind == "patronymic"),
        "{error:?}"
    );
    assert_eq!(
        name_record(&st, &or, site_a(), sister, Sex::Female),
        Ok(alone.clone())
    );
    let gap = name_person(&mut st, &or, site_a(), sister, Sex::Female);
    assert_eq!(
        st.people.get(sister).and_then(|p| p.core.name.as_deref()),
        Some(alone.1.display())
    );
    assert!(gap.is_none(), "{gap:?}");
}

/// s05 8.6: a sister whose married name cannot be composed keeps the given name she had before the
/// marriage, so a sibling still gets another one.
#[test]
fn a_sister_without_a_married_name_still_holds_her_given_name() {
    let plain = oracles_without(None);
    let (mut st, ids) = world(46, &plain);
    let (grandfather, husband, father) = (ids[0], ids[1], ids[4]);
    let (sister, child) = (ids[2].min(ids[3]), ids[2].max(ids[3]));
    for (p, sex, dad) in [
        (grandfather, Sex::Male, None),
        (husband, Sex::Male, None),
        (father, Sex::Male, Some(grandfather)),
        (sister, Sex::Female, Some(father)),
        (child, Sex::Female, Some(father)),
    ] {
        let c = &mut st.people.get_mut(p).expect("person").core;
        c.sex = Some(sex);
        c.father = dad;
    }
    // Both sisters are named after the grandfather, so the second one must get another name; the
    // husband's family name cannot be composed.
    let (or, want, his) = (0..4000u32)
        .find_map(|k| {
            let id = LanguageId::base(st.lang_seed, k);
            let conv = Convention::draw(id);
            if conv.patronymic != ParentName::None
                || conv.marriage == MarriageRule::Keep
                || !matches!(
                    conv.surname,
                    SurnameRule::Patrilineal | SurnameRule::Matrilineal
                )
            {
                return None;
            }
            let l = plain.names.language(id).ok()?;
            let offered = [we_names::NameDraft::simple("x", "x", we_names::Gender::M)];
            if [sister, child].into_iter().any(|p| {
                we_names::convention::namesake(&l, &NameKey::person(p), &conv, &offered).is_none()
            }) {
                return None;
            }
            let family = NameKey::Family(husband.0);
            let or = oracles_without(Some(
                plain
                    .names
                    .word(id, NameKind::Family, &family, None)
                    .ok()?
                    .display,
            ));
            or.names.word(id, NameKind::Family, &family, None).err()?;
            let his = or
                .names
                .word(
                    id,
                    NameKind::Person,
                    &NameKey::person(grandfather),
                    Some(we_names::Sex::M),
                )
                .ok()?;
            st.sites.get_mut(site_a()).expect("site").name_lang = Some(k);
            st.people.get_mut(sister).expect("sister").core.given = None;
            let hers = name_record(&st, &or, site_a(), sister, Sex::Female).ok()?;
            // She was named before; the sister after her asks for the stored name.
            st.people.get_mut(sister).expect("sister").core.given =
                Some(hers.1.given().to_string());
            let want = name_record(&st, &or, site_a(), child, Sex::Female);
            if want.is_err() {
                st.people.get_mut(sister).expect("sister").core.given = None;
            }
            let want = want.ok()?;
            assert_eq!(given_part(&hers.1), his);
            Some((or, want, his))
        })
        .expect("a language with two namesakes and an impossible married name");
    assert_ne!(given_part(&want.1).display, his.display);
    let c = &mut st.people.get_mut(sister).expect("sister").core;
    c.relation = Some(Relation::Wife);
    c.head = Some(husband);
    assert!(
        name_record(&st, &or, site_a(), sister, Sex::Female).is_err(),
        "her married name fails"
    );
    assert!(want.0 > 0, "another variant");
    assert_eq!(
        name_record(&st, &or, site_a(), child, Sex::Female),
        Ok(want)
    );
}

/// s05 8.5: a child named after a grandparent has the given name of the one drawn from the four in
/// kin order (father's father, father's mother, mother's father, mother's mother).
#[test]
fn a_namesake_has_the_given_name_of_the_grandparent_drawn() {
    let or = oracles(false);
    let (mut st, ids) = world(46, &or);
    let (father, mother, child) = (ids[0], ids[1], ids[2]);
    let grandparents = [
        (ids[3], Sex::Male),
        (ids[4], Sex::Female),
        (ids[5], Sex::Male),
        (ids[6], Sex::Female),
    ];
    for (p, sex) in grandparents.into_iter().chain([
        (father, Sex::Male),
        (mother, Sex::Female),
        (child, Sex::Female),
    ]) {
        st.people.get_mut(p).expect("person").core.sex = Some(sex);
    }
    for (p, dad, mum) in [
        (child, father, mother),
        (father, ids[3], ids[4]),
        (mother, ids[5], ids[6]),
    ] {
        let c = &mut st.people.get_mut(p).expect("person").core;
        c.father = Some(dad);
        c.mother = Some(mum);
    }
    let mut drawn = std::collections::BTreeSet::new();
    for k in 0..600u32 {
        let id = LanguageId::base(st.lang_seed, k);
        let conv = Convention::draw(id);
        // A name of a given and a family part only.
        if conv.patronymic != ParentName::None || conv.surname == SurnameRule::None {
            continue;
        }
        let l = or.names.language(id).expect("language");
        let given = grandparents.map(|(g, s)| {
            or.names
                .word(id, NameKind::Person, &NameKey::person(g), Some(name_sex(s)))
                .expect("a given name")
        });
        let Some(want) = we_names::convention::namesake(&l, &NameKey::person(child), &conv, &given)
        else {
            continue;
        };
        st.sites.get_mut(site_a()).expect("site").name_lang = Some(k);
        let rec = name_record(&st, &or, site_a(), child, Sex::Female)
            .expect("a name")
            .1;
        assert_eq!(given_part(&rec), want, "language {k}");
        drawn.extend(given.iter().position(|d| *d == want));
    }
    assert_eq!(
        drawn.into_iter().collect::<Vec<_>>(),
        vec![0, 1, 2, 3],
        "every grandparent is drawn in some language"
    );
}

/// s05 8.5: a wife keeps the surname of her line, takes her husband's or has both, as the marriage
/// rule of the language says.
#[test]
fn a_wife_has_the_surname_the_marriage_rule_gives() {
    let or = oracles(false);
    let (mut st, ids) = couple(&or);
    let (husband, wife) = (ids[0], ids[1]);
    for surname in [SurnameRule::Patrilineal, SurnameRule::Matrilineal] {
        for marriage in [MarriageRule::Keep, MarriageRule::Take, MarriageRule::Double] {
            let (k, hers, his) = (0..4000u32)
                .find_map(|k| {
                    let id = LanguageId::base(st.lang_seed, k);
                    let c = Convention::draw(id);
                    if (c.surname, c.marriage) != (surname, marriage) {
                        return None;
                    }
                    let (hers, his) = (
                        family_word(&or, id, wife).ok()?,
                        family_word(&or, id, husband).ok()?,
                    );
                    (hers != his).then_some((k, hers, his))
                })
                .unwrap_or_else(|| {
                    panic!("no language with two surnames: {surname:?} {marriage:?}")
                });
            st.sites.get_mut(site_a()).expect("site").name_lang = Some(k);
            let want = match marriage {
                MarriageRule::Keep => vec![hers],
                MarriageRule::Take => vec![his],
                MarriageRule::Double => vec![hers, his],
            };
            let rec = name_record(&st, &or, site_a(), wife, Sex::Female)
                .expect("a name")
                .1;
            assert_eq!(family_parts(&rec), want, "{surname:?} {marriage:?}");
        }
    }
}

/// s05 8.5: in a matrilineal language with matronymics a newborn has the surname of the mother's
/// mother, who heads the line, and a matronymic from the mother's given name; nothing comes from
/// the father's side.
#[test]
fn a_newborn_of_a_matrilineal_language_is_named_from_the_mothers_side() {
    let or = oracles(false);
    let (mut st, ids) = couple(&or);
    let (husband, wife) = (ids[0], ids[1]);
    let (her_mother, her_father, his_mother, his_father) = (ids[2], ids[3], ids[4], ids[5]);
    for (p, sex) in [
        (her_mother, Sex::Female),
        (her_father, Sex::Male),
        (his_mother, Sex::Female),
        (his_father, Sex::Male),
    ] {
        st.people.get_mut(p).expect("grandparent").core.sex = Some(sex);
    }
    for (p, dad, mum) in [
        (wife, her_father, her_mother),
        (husband, his_father, his_mother),
    ] {
        let c = &mut st.people.get_mut(p).expect("parent").core;
        c.father = Some(dad);
        c.mother = Some(mum);
    }
    // A language in which no other relative gives the same surname, nor the father the same
    // parent name, for a daughter or a son.
    let (k, line, matronymics) = (0..4000u32)
        .find_map(|k| {
            let id = LanguageId::base(st.lang_seed, k);
            let c = Convention::draw(id);
            if (c.surname, c.patronymic) != (SurnameRule::Matrilineal, ParentName::Mother) {
                return None;
            }
            let line = family_word(&or, id, her_mother).ok()?;
            for p in [husband, wife, her_father, his_mother, his_father] {
                if family_word(&or, id, p).ok()? == line {
                    return None;
                }
            }
            let l = or.names.language(id).ok()?;
            let from = |parent: PersonId, sex: we_names::Sex| {
                let given = or
                    .names
                    .word(id, NameKind::Person, &NameKey::person(parent), Some(sex))
                    .ok()?;
                let of = |child: we_names::Sex| {
                    we_names::convention::patronymic(
                        &l,
                        &given,
                        child,
                        or.names.filter(),
                        or.names.limits(),
                    )
                    .map(|d| d.display)
                };
                Some([of(we_names::Sex::F)?, of(we_names::Sex::M)?])
            };
            let (hers, his) = (
                from(wife, we_names::Sex::F)?,
                from(husband, we_names::Sex::M)?,
            );
            (hers[0] != his[0] && hers[1] != his[1]).then_some((k, line, hers))
        })
        .expect("a matrilineal language with matronymics");
    st.sites.get_mut(site_a()).expect("site").name_lang = Some(k);
    let from = today(&st);
    let (_, child, told, gaps) = birth_from(&mut st, &or, wife, from);
    assert_eq!(gaps, Vec::<String>::new());
    let sex = st.people.get(child).and_then(|x| x.core.sex).expect("sex");
    let rec = name_record(&st, &or, site_a(), child, sex)
        .expect("a name")
        .1;
    assert_eq!(told.as_deref(), Some(rec.display()));
    assert_eq!(family_parts(&rec), vec![line]);
    let parent_names: Vec<&str> = rec
        .draft
        .parts
        .iter()
        .filter(|x| x.role == PartRole::Patronymic)
        .map(|x| x.draft.display.as_str())
        .collect();
    assert_eq!(
        parent_names,
        vec![matronymics[usize::from(sex == Sex::Male)].as_str()]
    );
}

/// s05 8.5, `SurnameRule::House`: the head, the partner who married in and the children born to
/// them have the one house name, whatever the marriage rule; a neighbour has another.
#[test]
fn a_household_shares_its_house_name() {
    let or = oracles(false);
    for marriage in [MarriageRule::Keep, MarriageRule::Take, MarriageRule::Double] {
        let (mut st, ids) = couple(&or);
        let (husband, wife, neighbour) = (ids[0], ids[1], ids[2]);
        let k = (0..4000u32)
            .find(|k| {
                let c = Convention::draw(LanguageId::base(st.lang_seed, *k));
                (c.surname, c.patronymic, c.marriage)
                    == (SurnameRule::House, ParentName::None, marriage)
            })
            .expect("a house language");
        st.sites.get_mut(site_a()).expect("site").name_lang = Some(k);
        let from = today(&st);
        let (d, first, _, _) = birth_from(&mut st, &or, wife, from);
        let (_, second, _, _) = birth_from(&mut st, &or, wife, d + GESTATION_DAYS + NURSING_DAYS);
        assert_ne!(first, second);
        let word = |p: PersonId| {
            family_word(&or, LanguageId::base(st.lang_seed, k), p).expect("a family name")
        };
        let family = |p: PersonId| -> Vec<String> {
            let sex = st.people.get(p).and_then(|x| x.core.sex).expect("sex");
            family_parts(&name_record(&st, &or, site_a(), p, sex).expect("a name").1)
        };
        let house = word(husband);
        for p in [husband, wife, first, second] {
            assert_eq!(family(p), vec![house.clone()], "{marriage:?} {p:?}");
        }
        for p in [first, second] {
            let stored = st
                .people
                .get(p)
                .and_then(|x| x.core.name.clone())
                .expect("a stored name");
            assert!(stored.contains(&house), "{stored} of the house {house}");
        }
        assert_eq!(family(neighbour), vec![word(neighbour)]);
        assert_ne!(word(neighbour), house);
    }
}

#[test]
fn a_house_is_named_after_the_head_at_its_root() {
    let (mut st, ids) = couple(&oracles(false));
    let (husband, wife, neighbour, elder, son) = (ids[0], ids[1], ids[2], ids[3], ids[4]);
    // The head's father lives with him; a grown son heads a household of his own; the wife's
    // father is known.
    let e = &mut st.people.get_mut(elder).expect("elder").core;
    e.relation = Some(Relation::Father);
    e.head = Some(husband);
    st.people.get_mut(husband).expect("husband").core.father = Some(elder);
    let s = &mut st.people.get_mut(son).expect("son").core;
    s.relation = Some(Relation::Head);
    s.head = None;
    s.father = Some(husband);
    st.people.get_mut(wife).expect("wife").core.father = Some(neighbour);
    for p in [husband, wife, elder, son] {
        assert_eq!(house_of(&st, p), NameKey::Family(husband.0), "{p:?}");
    }
    // A neighbour is not of the household, though the state records its head.
    assert_eq!(
        st.people.get(neighbour).expect("neighbour").core.head,
        Some(husband)
    );
    assert_eq!(house_of(&st, neighbour), NameKey::Family(neighbour.0));
    // A head whose father is unknown belongs to the mother's house; one with parents of two houses
    // to the father's.
    let (of_mother, of_both) = (ids[5], ids[6]);
    for (p, dad) in [(of_mother, None), (of_both, Some(son))] {
        let c = &mut st.people.get_mut(p).expect("head").core;
        c.relation = Some(Relation::Head);
        c.head = None;
        c.father = dad;
        c.mother = Some(neighbour);
    }
    assert_eq!(house_of(&st, of_mother), NameKey::Family(neighbour.0));
    assert_eq!(house_of(&st, of_both), NameKey::Family(husband.0));
    // The house keeps its name after the head's death.
    st.people.get_mut(husband).expect("husband").core.alive = false;
    assert_eq!(house_of(&st, son), NameKey::Family(husband.0));
}

#[test]
fn sky_classes_follow_the_strongest_sign() {
    assert_eq!(sky_class(30.0, 5.0, 0.0, 1.0), "storm");
    assert_eq!(sky_class(18.0, 0.0, 5.0, 1.0), "gale");
    assert_eq!(sky_class(2.0, 0.0, 0.4, 1.0), "snow");
    assert_eq!(sky_class(2.0, 0.0, 3.0, 1.0), "snow");
    assert_eq!(sky_class(2.0, 1.0, 1.0, 1.0), "snow");
    assert_eq!(sky_class(2.0, 3.0, 0.0, 1.0), "heavy_rain");
    assert_eq!(sky_class(2.0, 2.0, 1.0, 1.0), "heavy_rain");
    assert_eq!(sky_class(2.0, 0.4, 0.0, 1.0), "rain");
    assert_eq!(sky_class(2.0, 0.0, 0.0, 0.9), "overcast");
    assert_eq!(sky_class(2.0, 0.0, 0.0, 0.5), "cloudy");
    assert_eq!(sky_class(2.0, 0.0, 0.0, 0.1), "clear");
}

/// The four quarters of the local day that begins at `start`: (air C, precipitation, its snow part).
struct Quarters {
    start: Instant,
    rows: [(f64, f64, f64); 4],
}
impl WeatherOracle for Quarters {
    fn at(&self, _lat: f64, _lon: f64, at: Instant) -> Option<WeatherSample> {
        let k = usize::try_from(at.since(self.start).as_minutes_floor() / 360).ok()?;
        let &(air_c, precip_mm_h, snow_mm_h) = self.rows.get(k)?;
        Some(WeatherSample {
            air_c,
            rh: 0.8,
            wind_m_s: 3.0,
            cloud: 0.5,
            precip_mm_h,
            snow_mm_h,
            fog: false,
        })
    }
}

#[test]
fn the_wettest_sample_decides_between_rain_and_snow_not_the_mean_air() {
    let dry = |air_c: f64| (air_c, 0.0, 0.0);
    for (rows, want_sky, want_precip) in [
        // Snow in the frost of a day with a mean of 2 C.
        (
            [(-2.0, 1.0, 1.0), dry(2.0), dry(6.0), dry(2.0)],
            "snow",
            1.0,
        ),
        // The same from a sample that gives no split.
        (
            [(-2.0, 1.0, 0.0), dry(2.0), dry(6.0), dry(2.0)],
            "snow",
            1.0,
        ),
        // Rain at 3 C on a day with a mean of 0.4 C.
        (
            [dry(-1.0), dry(-0.2), (3.0, 1.0, 0.0), dry(-0.2)],
            "rain",
            1.0,
        ),
        // Little snow does not name a day of heavy rain, nor drizzle a day of snow.
        (
            [(-2.0, 0.5, 0.5), dry(2.0), (6.0, 3.0, 0.0), dry(2.0)],
            "heavy_rain",
            3.0,
        ),
        (
            [(-2.0, 2.0, 2.0), dry(2.0), (6.0, 0.5, 0.0), dry(2.0)],
            "snow",
            2.0,
        ),
        // Wet snow above freezing: the larger part decides.
        ([dry(1.0), (1.0, 2.0, 1.2), dry(1.0), dry(1.0)], "snow", 2.0),
        ([dry(1.0), (1.0, 2.0, 0.8), dry(1.0), dry(1.0)], "rain", 2.0),
        ([dry(-2.0), dry(-2.0), dry(-2.0), dry(-2.0)], "cloudy", 0.0),
    ] {
        let start = Instant::at_minute(10_000);
        let at = start.saturating_add(Span::minutes(1440));
        let site = SiteId {
            cell: CellId(7),
            nth: 0,
        };
        let mut st = WorldState::new(WorldSeed(1), at);
        st.add_site(SiteState::new(site, 45.0, 10.0, at, 1440));
        let mut or = WorldOracles::bare();
        or.weather = Some(Arc::new(Quarters { start, rows }));
        let ev = weather_day(&mut st, &or, site, LocalDay(6), at);
        let [SimEvent::Weather {
            sky, precip_mm_h, ..
        }] = ev.as_slice()
        else {
            panic!("one weather event for {rows:?}: {ev:?}")
        };
        assert_eq!(
            (sky.as_str(), *precip_mm_h),
            (want_sky, want_precip),
            "{rows:?}"
        );
    }
}

#[test]
fn whole_years_count_completed_years_only() {
    let born = Instant::at_minute(1000);
    assert_eq!(whole_years(born, Instant::at_minute(999)), 0);
    assert_eq!(
        whole_years(born, Instant::at_minute(1000 + MINUTES_PER_YEAR - 1)),
        0
    );
    assert_eq!(
        whole_years(born, Instant::at_minute(1000 + MINUTES_PER_YEAR)),
        1
    );
    assert_eq!(
        whole_years(born, Instant::at_minute(1000 + 30 * MINUTES_PER_YEAR + 5)),
        30
    );
}

/// Review pass 3: a child born before the place graph is rebuilt inherits the record of the lost
/// home. With an id below both parents' ids it used to be rehoused first, and the next
/// `homes::assign` moved the whole family out of an undamaged house to one hashed from the child.
#[test]
fn a_child_born_after_the_loss_of_the_home_does_not_move_its_family() {
    use we_core::id::PlaceId;
    let or = crate::tests::oracles(false);
    let site = crate::tests::site_a();
    let mut tried = 0;
    for seed in 1..9 {
        let (mut st, _) = crate::tests::world(seed, &or);
        let mut add = |natural: &str, relation: Relation, sex: Sex, head: Option<PersonId>| {
            let mut init = PersonInit::new(natural, site);
            (init.relation, init.sex, init.head, init.age) =
                (Some(relation), Some(sex), head, Some(28.0));
            st.add_person(&or, init).expect("parent").0
        };
        let father = add("fire.father", Relation::Head, Sex::Male, None);
        let mother = add("fire.mother", Relation::Wife, Sex::Female, Some(father));
        crate::homes::assign(&mut st);
        // a minute at which the mother bears a child whose id is below both parents' ids
        let first = |m: i64| {
            crate::det::person_id(st.seed, &format!("born.{}.{m}", mother.0)) < father.min(mother)
        };
        let now = st.now.minute().0;
        let Some(due) = (now..now + 64).find(|m| first(*m)).map(Instant::at_minute) else {
            continue;
        };
        let day = LocalDay(0);
        tried += 1;
        let address = |st: &WorldState, p: PersonId| {
            st.people
                .get(p)
                .and_then(|p| p.ext.address)
                .expect("address")
        };
        let lost_at = st.now;
        for pid in [father, mother] {
            let from = address(&st, pid);
            let ext = &mut st.people.get_mut(pid).expect("parent").ext;
            ext.home = Some(PlaceId(900));
            ext.displaced = Some(crate::wide::Displaced {
                day,
                cause: "house_fire".to_string(),
                from,
                home: ext.home,
                at: lost_at,
            });
        }
        crate::homes::assign(&mut st);
        let new = address(&st, father);
        assert_eq!(
            address(&st, mother),
            new,
            "seed {seed}: the parents stay together"
        );
        carry(&mut st, mother, father, due);
        let ev = births(&mut st, &or, site, due);
        let child = ev
            .iter()
            .find_map(|e| match e {
                SimEvent::PersonBorn { who, mother: m, .. } if *m == mother => Some(*who),
                _ => None,
            })
            .expect("a birth");
        assert!(child < father.min(mother), "seed {seed}");
        assert!(
            st.people
                .get(child)
                .is_some_and(|c| c.ext.displaced.is_some()),
            "seed {seed}: the loss is recorded on the child"
        );
        // any later loss at any site recomputes every address
        crate::homes::assign(&mut st);
        for pid in [father, mother, child] {
            assert_eq!(
                address(&st, pid),
                new,
                "seed {seed}: {pid:?} was moved by the birth"
            );
        }
    }
    assert!(tried > 0, "a birth with an id below both parents' ids");
}

/// Gives a person an age at `at` and a life long enough for the test.
fn aged(st: &mut WorldState, pid: PersonId, years: f64, at: Instant) {
    let c = &mut st.people.get_mut(pid).expect("p").core;
    c.born = at.saturating_add(Span::minutes(-(years * MINUTES_PER_YEAR as f64) as i64));
    c.dies = at.saturating_add(Span::saturating_years(60));
}

/// Adds a person of site a.
fn add(
    st: &mut WorldState,
    or: &WorldOracles,
    key: &str,
    sex: Sex,
    age: f64,
    head: Option<(PersonId, Relation)>,
) -> PersonId {
    let mut init = PersonInit::new(key, site_a());
    (init.sex, init.age) = (Some(sex), Some(age));
    init.relation = Some(head.map_or(Relation::Head, |h| h.1));
    init.head = head.map(|h| h.0);
    let pid = st.add_person(or, init).expect("person").0;
    st.people.get_mut(pid).expect("p").core.dies =
        st.now.saturating_add(Span::saturating_years(60));
    pid
}

fn core(st: &WorldState, pid: PersonId) -> &crate::state::PersonCore {
    &st.people.get(pid).expect("p").core
}

/// By hand: 1 / 0.2544 = 3.931 years between births, 610 / 365 of them taken, 2.260 years of waiting.
#[test]
fn the_chance_of_a_day_gives_the_births_of_a_life() {
    let kind = PersonKind::human();
    let p = conception_chance(TechTier::Medieval, &kind, 1440).expect("a chance");
    assert!((p - 0.001_212).abs() < 5e-6, "{p}");
    // A day twice as long has the chance of two.
    let long = conception_chance(TechTier::Medieval, &kind, 2880).expect("a chance");
    assert!((long - (1.0 - (1.0 - p) * (1.0 - p))).abs() < 1e-12);
    // Both of a couple bear: each waits for half as many children.
    let both = conception_chance(
        TechTier::Medieval,
        &PersonKind {
            one_sex: true,
            ..kind
        },
        1440,
    )
    .expect("a chance");
    let per_year =
        |p: f64, bearers: f64| bearers / (610.0 / 365.0 + 1.0 / (-(1.0 - p).ln() * 365.0));
    let year = MINUTES_PER_YEAR as f64 / 1440.0 / 365.0;
    assert!((year - 1.0).abs() < 1e-2);
    assert!((per_year(both, 2.0) - per_year(p, 1.0)).abs() < 1e-3);
    assert!((per_year(p, 1.0) - birth_rate(TechTier::Medieval)).abs() < 1e-3);
}

/// The days draw the conceptions that make the births of the table (`a_settlement_lasts` counts them over generations):
/// couples whose women are free again as soon as they conceive, so every day is a day of waiting.
#[test]
fn the_draws_of_the_days_give_the_births_of_the_table() {
    const COUPLES: usize = 60;
    const DAYS: i64 = 8000;
    let or = oracles(false);
    for (tech, rate) in [(TechTier::Medieval, 0.254), (TechTier::Modern, 0.120)] {
        let (mut st, _) = world(5, &or);
        st.sites.get_mut(site_a()).expect("a").set_tech(tech);
        let mut wives = Vec::new();
        for i in 0..COUPLES {
            let man = add(&mut st, &or, &format!("m{i}"), Sex::Male, 27.0, None);
            let wife = Some((man, Relation::Wife));
            wives.push(add(&mut st, &or, &format!("w{i}"), Sex::Female, 25.0, wife));
        }
        let at = st.now;
        let mut n = 0;
        for day in 0..DAYS {
            n += conceptions(&mut st, &or, site_a(), LocalDay(day), at, &wives).len();
            for w in &wives {
                st.people.get_mut(*w).expect("wife").ext.maternity = None;
            }
        }
        let year = MINUTES_PER_YEAR as f64 / 1440.0;
        let waits = COUPLES as f64 * DAYS as f64 / n as f64;
        let per = year / (waits + (GESTATION_DAYS + NURSING_DAYS) as f64);
        assert!(
            (per / rate - 1.0).abs() < 0.08,
            "{tech:?}: {per} births a year of a married woman, {rate} in the table"
        );
    }
}

#[test]
fn a_birth_reaches_the_body_the_minds_and_the_ledger() {
    let or = oracles(false);
    let (mut st, ids) = couple(&or);
    let (father, mother) = (ids[0], ids[1]);
    let at = st.now;
    aged(&mut st, mother, 30.0, at);
    let lost = st
        .people
        .get(mother)
        .and_then(|p| p.body.as_ref())
        .expect("body")
        .blood
        .lost_l;
    carry(&mut st, mother, father, at);
    let ev = births(&mut st, &or, site_a(), at);
    let child = ev
        .iter()
        .find_map(|e| match e {
            SimEvent::PersonBorn { who, .. } => Some(*who),
            _ => None,
        })
        .expect("a birth");
    let p = st.people.get(mother).expect("mother");
    let b = p.body.as_ref().expect("body");
    let milk = b.needs.reserves.brood.milk_kcal_day;
    assert!(milk > 0.0 && b.extra_kcal_day == 0.0);
    assert!((b.blood.lost_l - lost - BIRTH_BLOOD_SHARE * b.blood_volume_l()).abs() < 1e-12);
    let cuts: Vec<_> = b
        .wounds
        .iter()
        .map(|w| (w.part, w.kind, w.severity))
        .collect();
    assert_eq!(cuts, [(BodyPart::Abdomen, WoundKind::Cut, 1)]);
    let until = at.saturating_add(Span::minutes(330 * 1440));
    assert_eq!(p.ext.maternity, Some(Maternity::Nursing { child, until }));
    for pid in [father, mother] {
        use we_mind::events::MindEvent;
        assert!(ev.iter().any(|e| matches!(e, SimEvent::Mind(MindEvent::MoodChanged(m)) if m.pid == pid && m.dp > 0)), "{pid:?}: {ev:?}");
        assert!(ev.iter().any(|e| matches!(e, SimEvent::Mind(MindEvent::Memory(m)) if m.pid == pid && m.ev.who == Some(child))), "{pid:?}");
    }
    let fact = birth_fact(child).expect("fact");
    let source = |pid: PersonId| {
        st.knowledge
            .belief(ActorId::Person(pid), &fact, at)
            .map(|b| b.record.source)
    };
    assert_eq!(
        (source(mother), source(father)),
        (Some(MemorySource::Seen), Some(MemorySource::Heard))
    );
    // The child is her purse's guest: no money, no goods and no lease of its own.
    let c = st.people.get(child).expect("child");
    assert!(c.econ.wallet.cash.0 == 0 && c.econ.home.is_none() && c.econ.job.is_none());
    // Nothing but the clothes it is wrapped in, one of each (DECISIONS 166).
    assert!(
        c.econ
            .stock
            .0
            .iter()
            .all(|(g, n)| *n == 1 && crate::clothes::garment(g.as_str()).is_some()),
        "{:?}",
        c.econ.stock
    );
    assert_eq!(
        (c.core.mother, c.core.father, c.core.in_town),
        (Some(mother), Some(father), core(&st, mother).in_town)
    );
    // No child while she nurses, and an end to it.
    let kind = PersonKind::human();
    assert!(!fertile(st.people.get(mother).expect("p"), &kind, at));
    end_nursing(&mut st, until.saturating_add(Span::minutes(-1)), &[mother]);
    assert_eq!(
        st.people
            .get(mother)
            .and_then(|p| p.body.as_ref())
            .expect("body")
            .needs
            .reserves
            .brood
            .milk_kcal_day,
        milk
    );
    end_nursing(&mut st, until, &[mother]);
    let p = st.people.get(mother).expect("mother");
    assert_eq!(
        (
            p.ext.maternity.clone(),
            p.body.as_ref().expect("body").needs.reserves.brood.clone()
        ),
        (None, we_body::book::Brood::default())
    );
    assert!(fertile(p, &kind, until));
}

/// The wound and the blood of a birth are gone within 60 days.
#[test]
fn a_mother_recovers() {
    let or = oracles(true);
    let (mut st, ids) = couple(&or);
    let (father, mother) = (ids[0], ids[1]);
    let start = st.now;
    aged(&mut st, mother, 30.0, start);
    aged(&mut st, father, 32.0, start);
    st.set_site_lod(site_a(), we_core::sched::Lod::Background)
        .expect("site");
    st.people.get_mut(father).expect("p").econ.wallet.cash = we_core::units::Money(100_000);
    carry(&mut st, mother, father, start);
    let ev = crate::daily::advance(
        &mut st,
        &or,
        &mut crate::action::NoExecutor,
        start.saturating_add(Span::std_days(60)),
    )
    .expect("60 days");
    assert_eq!(
        ev.iter()
            .filter(|e| matches!(e, SimEvent::PersonBorn { mother: m, .. } if *m == mother))
            .count(),
        1
    );
    let p = st.people.get(mother).expect("mother");
    let b = p.body.as_ref().expect("body");
    assert!(
        p.core.alive && b.blood.lost_l < 0.05 && b.wounds.is_empty(),
        "{} l, {:?}",
        b.blood.lost_l,
        b.wounds
    );
}

#[test]
fn the_child_is_paid_for_in_food() {
    let or = oracles(false);
    let (st, ids) = couple(&or);
    let r = st
        .people
        .get(ids[1])
        .and_then(|p| p.body.as_ref())
        .expect("body")
        .needs
        .reserves
        .clone();
    let spent = |minutes: f64, extra: f64| r.spend_kcal(minutes, 1.0, extra);
    assert!((spent(1440.0, 300.0) - spent(1440.0, 0.0) - 300.0).abs() < 1e-9);
    assert!((spent(280.0 * 1440.0, 300.0) - spent(280.0 * 1440.0, 0.0) - 84_000.0).abs() < 1e-6);
}

#[test]
fn who_conceives() {
    use crate::law::{accept, surrender, Captor};
    let or = oracles(false);
    let (mut st, ids) = couple(&or);
    let (man, woman) = (ids[0], ids[1]);
    let at = st.now;
    let kind = PersonKind::human();
    let can = |st: &WorldState| can_conceive(st, &kind, woman, man, at);
    assert!(can(&st));
    assert!(
        !can_conceive(&st, &kind, man, woman, at),
        "he bears no child"
    );
    st.people.get_mut(man).expect("p").core.sex = Some(Sex::Female);
    assert!(!can(&st), "two women");
    assert!(
        can_conceive(
            &st,
            &PersonKind {
                one_sex: true,
                ..kind
            },
            woman,
            man,
            at
        ),
        "in a species of one sex they can"
    );
    st.people.get_mut(man).expect("p").core.sex = Some(Sex::Male);
    let squad = crate::polity::SquadMembership {
        unit: "2:0".into(),
        rank: crate::polity::Rank::Private,
        leader: man,
        enemy: we_core::id::PolityId(2),
        kit: false,
    };
    st.people.get_mut(man).expect("p").ext.squad = Some(squad);
    assert!(!can(&st), "he serves");
    st.people.get_mut(man).expect("p").ext.squad = None;
    let held = accept(Captor::Law, surrender(man, Captor::Law, at), at).expect("held");
    st.society.captives.insert(man, held);
    assert!(!can(&st), "he is held");
    st.society.captives.remove(&man);
    st.people.get_mut(woman).expect("p").scene_held = Some(SceneId(3));
    assert!(!can(&st), "she is in a scene");
    st.people.get_mut(woman).expect("p").scene_held = None;
    st.people.get_mut(man).expect("p").core.species = Some(SpeciesId(77));
    assert!(!can(&st), "two species");
    st.people.get_mut(man).expect("p").core.species = None;
    aged(&mut st, man, 61.0, at);
    assert!(!can(&st), "an old man");
    aged(&mut st, man, 41.0, at);
    assert!(can(&st), "free again");
}

/// Six children whatever their ids: no two of the living share a given name, and nobody is renamed by a later birth.
#[test]
fn brothers_never_share_a_name() {
    let or = oracles(false);
    for seed in 1..=40 {
        let (mut st, ids) = world(seed, &or);
        let (father, mother) = (ids[0], ids[1]);
        for (p, sex, rel, head) in [
            (father, Sex::Male, Relation::Head, None),
            (mother, Sex::Female, Relation::Wife, Some(father)),
        ] {
            let c = &mut st.people.get_mut(p).expect("p").core;
            (c.sex, c.relation, c.head) = (Some(sex), Some(rel), head);
        }
        let mut names: BTreeMap<PersonId, String> = BTreeMap::new();
        let from = today(&st);
        for k in 0..6 {
            let (_, child, _, _) = birth_from(&mut st, &or, mother, from + k * 620);
            for (pid, old) in &names {
                assert_eq!(
                    core(&st, *pid).given.as_ref(),
                    Some(old),
                    "seed {seed}: {pid:?} was renamed"
                );
            }
            if let Some(g) = core(&st, child).given.clone() {
                assert!(
                    names.values().all(|n| n.to_lowercase() != g.to_lowercase()),
                    "seed {seed}: {g} twice in {names:?}"
                );
                names.insert(child, g);
            }
        }
        assert!(names.len() >= 5, "seed {seed}: {names:?}");
    }
}

/// Two families of site a, each with a grown child: (father of the son, son, father of the daughter, daughter).
fn two_families(st: &mut WorldState, or: &WorldOracles) -> [PersonId; 4] {
    let his = add(st, or, "wed.f1", Sex::Male, 50.0, None);
    let son = add(
        st,
        or,
        "wed.son",
        Sex::Male,
        24.0,
        Some((his, Relation::Son)),
    );
    let hers = add(st, or, "wed.f2", Sex::Male, 48.0, None);
    let daughter = add(
        st,
        or,
        "wed.daughter",
        Sex::Female,
        21.0,
        Some((hers, Relation::Daughter)),
    );
    for (c, f) in [(son, his), (daughter, hers)] {
        st.people.get_mut(c).expect("child").core.father = Some(f);
    }
    crate::homes::assign(st);
    [his, son, hers, daughter]
}

#[test]
fn two_grown_children_found_a_household() {
    let or = oracles(false);
    let (mut st, _) = world(51, &or);
    let [his, son, hers, daughter] = two_families(&mut st, &or);
    let address = |st: &WorldState, p: PersonId| st.people.get(p).and_then(|p| p.ext.address);
    let cash = |st: &WorldState| {
        st.people
            .iter()
            .map(|(_, p)| p.econ.wallet.cash.0)
            .sum::<i64>()
    };
    let (before, at) = (cash(&st), st.now);
    let ev = wed(&mut st, &or, daughter, son, at).expect("a wedding");
    assert!(ev.iter().any(|e| matches!(e, SimEvent::Wed { a, b, head, .. } if (*a, *b, *head) == (daughter, son, son))), "{ev:?}");
    assert_eq!(
        (core(&st, son).relation, core(&st, son).head),
        (Some(Relation::Head), None)
    );
    assert_eq!(
        (core(&st, daughter).relation, core(&st, daughter).head),
        (Some(Relation::Wife), Some(son))
    );
    let new = address(&st, son);
    assert!(new.is_some() && new == address(&st, daughter));
    assert!(
        new != address(&st, his) && new != address(&st, hers),
        "a roof of their own"
    );
    assert!(st.people.get(daughter).expect("p").econ.home.is_none());
    assert_eq!(cash(&st), before);
    assert_eq!(
        (partner_of(&st, son), partner_of(&st, daughter)),
        (Some(daughter), Some(son))
    );
    let bases = pair_bases(&st, son, daughter);
    let close = st.ties.value(
        son,
        daughter,
        TieAxis::Close,
        at.minute().0,
        &bases,
        1440,
        &or.mind.ties,
    );
    assert!(close >= Relation::Wife.tie_start().0, "{close}");
    // Their child is one of their household.
    let due = at.saturating_add(Span::minutes(GESTATION_DAYS * 1440));
    carry(&mut st, daughter, son, due);
    let ev = births(&mut st, &or, site_a(), due);
    let child = ev
        .iter()
        .find_map(|e| match e {
            SimEvent::PersonBorn { who, .. } => Some(*who),
            _ => None,
        })
        .expect("a birth");
    assert_eq!(
        (core(&st, child).head, address(&st, child)),
        (Some(son), new)
    );
    // Refusals.
    assert_eq!(wed(&mut st, &or, son, son, at).err(), Some("self"));
    assert_eq!(wed(&mut st, &or, his, daughter, at).err(), Some("wedded"));
    assert_eq!(wed(&mut st, &or, his, PersonId(1), at).err(), Some("dead"));
}

/// Who is ready marries by himself: a year and more of looks brings the two together.
#[test]
fn people_who_are_ready_marry() {
    let or = oracles(false);
    let mut couples = 0;
    for seed in 1..=12 {
        let (mut st, _) = world(seed, &or);
        let [_, son, _, daughter] = two_families(&mut st, &or);
        let ids = [son, daughter];
        let at = st.now;
        for (pid, y) in [(son, 33.0), (daughter, 28.0)] {
            aged(&mut st, pid, y, at);
        }
        for look in 0..100 {
            if !marriages(&mut st, &or, site_a(), LocalDay(look * SEEK_DAYS), at, &ids).is_empty() {
                assert_eq!(partner_of(&st, son), Some(daughter));
                couples += 1;
                break;
            }
        }
    }
    // A tenth of either never marries: about 0.81 of the pairs.
    assert!((6..=12).contains(&couples), "{couples}");
}

#[test]
fn no_wedding_of_kin_or_of_the_unready() {
    use crate::law::{accept, surrender, Captor};
    let or = oracles(false);
    let (mut st, _) = world(52, &or);
    let p: Vec<PersonId> = (0..9)
        .map(|i| {
            add(
                &mut st,
                &or,
                &format!("kin{i}"),
                if i % 2 == 0 { Sex::Female } else { Sex::Male },
                30.0,
                None,
            )
        })
        .collect();
    let mut parents = |c: PersonId, m: Option<PersonId>, f: Option<PersonId>| {
        let x = &mut st.people.get_mut(c).expect("p").core;
        (x.mother, x.father) = (m, f);
    };
    // 0 and 1 are the grandparents, 2 and 3 their children, 4 a child of 2 and 5 of 3; 6 a half-sister of 2.
    parents(p[2], Some(p[0]), Some(p[1]));
    parents(p[3], Some(p[0]), Some(p[1]));
    parents(p[4], Some(p[2]), None);
    parents(p[5], None, Some(p[3]));
    parents(p[6], None, Some(p[1]));
    for (a, b, what) in [
        (2, 3, "brother and sister"),
        (6, 3, "half-siblings"),
        (4, 3, "uncle and niece"),
        (4, 5, "first cousins"),
        (0, 3, "mother and son"),
        (0, 5, "a grandchild"),
    ] {
        assert!(
            close_kin(&st, p[a], p[b]) && close_kin(&st, p[b], p[a]),
            "{what}"
        );
    }
    assert!(!close_kin(&st, p[8], p[7]) && !close_kin(&st, p[0], p[1]));
    // Whom nobody can marry in 100 looks: a soldier, a prisoner, somebody driven from outside.
    let at = st.now;
    let (her, him) = (p[8], p[7]);
    aged(&mut st, her, 33.0, at);
    aged(&mut st, him, 35.0, at);
    let looks = |st: &mut WorldState| {
        (0..100).any(|k| {
            !marriages(st, &or, site_a(), LocalDay(k * SEEK_DAYS), at, &[her, him]).is_empty()
        })
    };
    let squad = crate::polity::SquadMembership {
        unit: "2:0".into(),
        rank: crate::polity::Rank::Private,
        leader: him,
        enemy: we_core::id::PolityId(2),
        kit: false,
    };
    st.people.get_mut(him).expect("p").ext.squad = Some(squad);
    assert!(!looks(&mut st), "a soldier");
    st.people.get_mut(him).expect("p").ext.squad = None;
    let held = accept(Captor::Law, surrender(him, Captor::Law, at), at).expect("held");
    st.society.captives.insert(him, held);
    assert!(!looks(&mut st), "a prisoner");
    st.society.captives.remove(&him);
    st.people.get_mut(him).expect("p").control =
        ControlKind::External(we_contracts::keys::ControllerId(1));
    assert!(!looks(&mut st), "somebody else decides for him");
}

/// A widow with children takes in a man of another household; two households with other kin in both stay apart.
#[test]
fn whose_house_it_is() {
    let or = oracles(false);
    let (mut st, _) = world(53, &or);
    let widow = add(&mut st, &or, "h.widow", Sex::Female, 35.0, None);
    let girl = add(
        &mut st,
        &or,
        "h.girl",
        Sex::Female,
        9.0,
        Some((widow, Relation::Daughter)),
    );
    let man = add(&mut st, &or, "h.man", Sex::Male, 38.0, None);
    crate::homes::assign(&mut st);
    assert_eq!(movable(&st, widow, man), Some((widow, man, false)));
    let brother = add(
        &mut st,
        &or,
        "h.brother",
        Sex::Male,
        30.0,
        Some((man, Relation::Brother)),
    );
    let nephew = add(
        &mut st,
        &or,
        "h.sister",
        Sex::Female,
        28.0,
        Some((man, Relation::Sister)),
    );
    // His house is the greater one, and her daughter comes along.
    assert_eq!(movable(&st, widow, man), Some((man, widow, false)));
    crate::homes::assign(&mut st);
    let at = st.now;
    wed(&mut st, &or, man, widow, at).expect("a wedding");
    let of = |p: PersonId| {
        st.people
            .get(p)
            .map(|p| (p.core.head, p.core.relation, p.ext.address))
            .expect("p")
    };
    let roof = st.people.get(man).expect("p").ext.address;
    assert_eq!(of(widow), (Some(man), Some(Relation::Wife), roof));
    assert_eq!(of(girl), (Some(man), Some(Relation::Daughter), roof));
    assert_eq!([of(brother).0, of(nephew).0], [Some(man); 2]);
    let uncle = add(&mut st, &or, "h.uncle", Sex::Male, 40.0, None);
    let aunt = add(&mut st, &or, "h.aunt", Sex::Female, 41.0, None);
    add(
        &mut st,
        &or,
        "h.m1",
        Sex::Female,
        70.0,
        Some((uncle, Relation::Mother)),
    );
    add(
        &mut st,
        &or,
        "h.m2",
        Sex::Female,
        71.0,
        Some((aunt, Relation::Mother)),
    );
    assert_eq!(movable(&st, uncle, aunt), None);
    assert_eq!(wed(&mut st, &or, uncle, aunt, at).err(), Some("house"));
}

#[test]
fn a_child_takes_a_trade() {
    let or = oracles(false);
    let (mut st, _) = world(54, &or);
    let site = site_a();
    st.sites
        .get_mut(site)
        .expect("a")
        .set_tech(TechTier::Medieval);
    let work = work_age_y(TechTier::Medieval);
    let father = add(&mut st, &or, "t.father", Sex::Male, 40.0, None);
    st.people.get_mut(father).expect("p").core.occupation = Some("smith".into());
    let son = add(
        &mut st,
        &or,
        "t.son",
        Sex::Male,
        8.0,
        Some((father, Relation::Son)),
    );
    let clock = st.sites.get(site).expect("a").clock(st.epoch);
    let midnight = |k: i64| clock.day_start(LocalDay(20 + k));
    // He is of age at noon of day 20.
    aged(
        &mut st,
        son,
        work,
        midnight(0).saturating_add(Span::hours(12)),
    );
    let before = st.people.get(son).expect("p").econ.clone();
    let mut told = Vec::new();
    for k in 0..4 {
        told.extend(
            vital_day_of(&mut st, &or, site, LocalDay(19 + k), midnight(k), &[son])
                .into_iter()
                .filter(|e| matches!(e, SimEvent::CameOfAge { .. }))
                .map(|e| (k, e)),
        );
    }
    let [(
        1,
        SimEvent::CameOfAge {
            who, occupation, ..
        },
    )] = told.as_slice()
    else {
        panic!("once, at the midnight after it: {told:?}")
    };
    assert_eq!((*who, occupation.as_deref()), (son, Some("smith")));
    let p = st.people.get(son).expect("p");
    assert_eq!(p.core.occupation.as_deref(), Some("smith"));
    assert_eq!(
        p.econ.job.as_ref().map(|j| j.occupation.as_str()),
        Some("smith")
    );
    assert!(p.econ.income.0 > 0);
    assert_eq!(
        (&p.econ.wallet, &p.econ.stock, &p.econ.home),
        (&before.wallet, &before.stock, &before.home),
        "nothing from nowhere"
    );
    // The day is lived: nothing of it comes twice.
    assert!(vital_day_of(
        &mut st,
        &or,
        site,
        LocalDay(22),
        midnight(3),
        &[son, father]
    )
    .is_empty());
}

/// Of many couples as many begin with a child as the time between two births says: 18.6 % carry one.
#[test]
fn a_settlement_does_not_wait_nine_months() {
    let or = oracles(false);
    let (mut st, ids) = couple(&or);
    let (man, woman) = (ids[0], ids[1]);
    st.sites
        .get_mut(site_a())
        .expect("a")
        .set_tech(TechTier::Medieval);
    let at = st.now;
    aged(&mut st, woman, 25.0, at);
    let mut carrying = 0;
    for seed in 0..2000 {
        st.seed = WorldSeed(seed);
        st.people.get_mut(woman).expect("p").ext.maternity = None;
        start_maternity(&mut st, &or, woman, at);
        match st.people.get(woman).expect("p").ext.maternity {
            Some(Maternity::Pregnant {
                father,
                conceived,
                due,
            }) => {
                assert!(
                    father == man && conceived <= at && at <= due,
                    "{conceived:?} {due:?}"
                );
                carrying += 1;
            }
            Some(Maternity::Nursing { .. }) => panic!("no child to nurse"),
            Some(Maternity::Labour { .. }) => panic!("nobody begins in the pains"),
            None => {}
        }
    }
    assert!((320..=425).contains(&carrying), "{carrying}");
    let baby = add(
        &mut st,
        &or,
        "s.baby",
        Sex::Male,
        0.5,
        Some((man, Relation::Son)),
    );
    st.people.get_mut(woman).expect("p").ext.maternity = None;
    start_maternity(&mut st, &or, woman, at);
    let until = core(&st, baby)
        .born
        .saturating_add(Span::minutes(NURSING_DAYS * 1440));
    let p = st.people.get(woman).expect("p");
    assert_eq!(
        p.ext.maternity,
        Some(Maternity::Nursing { child: baby, until })
    );
    let b = p.body.as_ref().expect("body");
    assert!(b.needs.reserves.brood.milk_kcal_day > 0.0);
}

/// Children of a parent nobody ever saw share his line; an heir belongs to the house of the head before him.
#[test]
fn a_parent_out_of_the_world_is_the_root_of_the_name() {
    let or = oracles(false);
    let (mut st, ids) = world(46, &or);
    let gone = PersonId(4242);
    for pid in [ids[0], ids[2]] {
        st.people.get_mut(pid).expect("p").core.father = Some(gone);
    }
    assert_eq!(
        [line_of(&st, ids[0], true), line_of(&st, ids[2], true)],
        [NameKey::Family(gone.0), NameKey::Family(gone.0)]
    );
    let c = &mut st.people.get_mut(ids[3]).expect("p").core;
    (c.relation, c.head, c.succeeded) = (Some(Relation::Head), None, Some(gone));
    assert_eq!(house_of(&st, ids[3]), NameKey::Family(gone.0));
    // A language with patronymics asks for his name all the same.
    let k = (0..400u32)
        .find(|k| {
            Convention::draw(LanguageId::base(st.lang_seed, *k)).patronymic == ParentName::Father
        })
        .expect("a language");
    st.sites.get_mut(site_a()).expect("a").name_lang = Some(k);
    let sex = core(&st, ids[2]).sex.expect("sex");
    let rec = name_record(&st, &or, site_a(), ids[2], sex)
        .expect("a name")
        .1;
    assert!(
        rec.draft
            .parts
            .iter()
            .any(|x| x.role == PartRole::Patronymic),
        "{}",
        rec.display()
    );
}

/// Hours of calm and a storm from 8 to 10.
struct Gust;
impl WeatherOracle for Gust {
    fn at(&self, _lat: f64, _lon: f64, _at: Instant) -> Option<WeatherSample> {
        Some(WeatherSample {
            air_c: 10.0,
            rh: 0.6,
            wind_m_s: 3.0,
            cloud: 0.2,
            precip_mm_h: 0.0,
            snow_mm_h: 0.0,
            fog: false,
        })
    }
    fn hazard_hours(
        &self,
        _lat: f64,
        _lon: f64,
        start: Instant,
        hours: u32,
    ) -> Option<Vec<we_hazards::local::HazardHour>> {
        let first = start.minute().0.div_euclid(60);
        Some(
            (0..i64::from(hours))
                .map(|h| {
                    let storm = (8..10).contains(&(first + h).rem_euclid(24));
                    let wind = if storm { 26.0 } else { 3.0 };
                    we_hazards::local::HazardHour {
                        temp_c: 10.0,
                        rh_pct: 60.0,
                        wind_ms: wind,
                        gust_ms: wind * 1.4,
                        wind_dir_deg: 270.0,
                        rain_mm: 0.0,
                        snow_mm: 0.0,
                        precip_mm: 0.0,
                        thunder: false,
                        storm,
                        vapor_hpa: 7.4,
                        pressure_hpa: 1013.0,
                        cloud: 0.2,
                        fog: false,
                        sun_elevation_deg: 0.0,
                        second_sun: None,
                        flux_ratio: 1.0,
                    }
                })
                .collect(),
        )
    }
}

/// The four quarters of the day are calm; the storm lies between two of them.
#[test]
fn a_short_storm_names_the_day() {
    let at = Instant::at_minute(8 * 1440);
    let site = SiteId {
        cell: CellId(7),
        nth: 0,
    };
    let mut st = WorldState::new(WorldSeed(1), at);
    st.add_site(SiteState::new(site, 45.0, 0.0, at, 1440));
    let mut or = WorldOracles::bare();
    or.weather = Some(Arc::new(Gust));
    let ev = weather_day(&mut st, &or, site, LocalDay(7), at);
    let [SimEvent::Weather { sky, wind_m_s, .. }] = ev.as_slice() else {
        panic!("one weather event: {ev:?}")
    };
    assert_eq!((sky.as_str(), *wind_m_s), ("storm", 26.0));
}

/// Two local days that meet share no birthday and lose none, also when the day is no whole number of minutes.
#[test]
fn a_birthday_is_told_once() {
    let or = oracles(false);
    let (mut st, ids) = world(55, &or);
    let site = site_a();
    st.sites.get_mut(site).expect("a").local_day.len = Span::ms(88_775_244);
    let start = st.now;
    for (i, pid) in ids[..5].iter().enumerate() {
        aged(
            &mut st,
            *pid,
            30.0,
            start.saturating_add(Span::hours(7 * i as i64 + 3)),
        );
    }
    let days: Vec<Instant> = (1..5)
        .map(|k| start.saturating_add(Span::ms(88_775_244 * k)))
        .collect();
    let told: Vec<PersonId> = days
        .iter()
        .flat_map(|at| birthdays(&st, site, *at))
        .filter_map(|e| match e {
            SimEvent::Birthday { who, .. } => Some(who),
            _ => None,
        })
        .collect();
    let mut sorted = told.clone();
    sorted.sort();
    sorted.dedup();
    assert_eq!((told.len(), sorted.len()), (5, 5));
}

/// A child of the world learns its address and its settlement at home from its fifth birthday on.
#[test]
fn a_born_child_knows_where_it_lives() {
    let or = oracles(false);
    let (mut st, ids) = couple(&or);
    let (father, mother) = (ids[0], ids[1]);
    st.sites.get_mut(site_a()).expect("a").name = Some("Alder".into());
    crate::homes::assign(&mut st);
    let at = st.now;
    carry(&mut st, mother, father, at);
    let ev = births(&mut st, &or, site_a(), at);
    let child = ev
        .iter()
        .find_map(|e| match e {
            SimEvent::PersonBorn { who, .. } => Some(*who),
            _ => None,
        })
        .expect("a birth");
    let known = |st: &WorldState, key: &str| {
        let fact = FactId::new(key).expect("fact");
        st.knowledge
            .belief(ActorId::Person(child), &fact, at)
            .map(|b| b.value)
    };
    aged(&mut st, child, 4.0, at);
    crate::daily::own_life_of(&mut st, &[child], at);
    assert!(known(&st, "home.address").is_none() && known(&st, "home.city").is_none());
    aged(&mut st, child, 5.0, at);
    crate::daily::own_life_of(&mut st, &[child], at);
    let address = st
        .people
        .get(child)
        .and_then(|p| p.ext.address)
        .expect("address")
        .to_string();
    assert!(known(&st, "home.address").is_some_and(|v| v.same(&Value::text(address))));
    assert!(known(&st, "home.city").is_some_and(|v| v.same(&Value::text("Alder"))));
}
