use super::*;
use crate::oracles::{WeatherOracle, WeatherSample};
use crate::state::SiteState;
use crate::tests::{oracles, site_a, world};
use std::sync::Arc;
use we_core::id::{CellId, PlaceId, WorldSeed};
use we_names::{
    Convention, LanguageId, MarriageRule, NameKey, NameKind, NameService, NamesSettings,
    ParentName, PartRole, PersonNameRequest, SurnameRule,
};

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
    let day_min = st.sites.get(site_a()).expect("a").day_min;
    let p_day = BIRTHS_PER_WOMAN_YEAR * f64::from(day_min) / MINUTES_PER_YEAR as f64;
    let day = (0..200_000i64)
        .find(|d| stream(st.seed, D_VITAL).sub(mother).sub(*d).unit("birth") < p_day)
        .expect("a birth day");
    let child = crate::det::person_id(st.seed, &format!("born.{}.{day}", mother.0));
    if let Some(pl) = taken {
        st.whereabouts
            .place(ActorId::Person(child), pl, None, None)
            .expect("row of the child's id");
    }
    let at = st.now;
    let ev = births(&mut st, or, site_a(), LocalDay(day), at);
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
        st.whereabouts.place_of(ActorId::Person(child)),
        Some(PlaceId(1))
    );
    assert_eq!(gaps(&ev, "sim.vital.place", child), 0, "{ev:?}");
    let (st, child, ev) = a_birth(&oracles(false), 0, Some(PlaceId(2)));
    assert_eq!(gaps(&ev, "sim.vital.place", child), 1, "{ev:?}");
    assert_eq!(
        st.whereabouts.place_of(ActorId::Person(child)),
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

/// The first birth of `wife` on or after the local day `from`, when she is 20: the day, the child,
/// the name in the event and the name gaps of the day.
fn birth_from(
    st: &mut WorldState,
    or: &WorldOracles,
    wife: PersonId,
    from: i64,
) -> (i64, PersonId, Option<String>, Vec<String>) {
    let s = st.sites.get(site_a()).expect("site");
    let (clock, day_min) = (s.clock(st.epoch), s.day_min);
    let p_day = BIRTHS_PER_WOMAN_YEAR * f64::from(day_min) / MINUTES_PER_YEAR as f64;
    let d = (from..from + 200_000)
        .find(|d| stream(st.seed, D_VITAL).sub(wife).sub(*d).unit("birth") < p_day)
        .expect("a birth day");
    let at = clock.day_start(LocalDay(d + 1));
    st.people.get_mut(wife).expect("wife").core.born =
        at.saturating_add(Span::minutes(-20 * MINUTES_PER_YEAR));
    let ev = births(st, or, site_a(), LocalDay(d), at);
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
            let id = LanguageId::base(st.seed, k);
            // Without a patronymic the given name is the first word asked for.
            if Convention::draw(id).patronymic != ParentName::None {
                return None;
            }
            st.sites.get_mut(site_a()).expect("site").name_lang = Some(k);
            let full = name_record(&st, &plain, site_a(), child, sex)
                .ok()?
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
            let id = LanguageId::base(st.seed, k);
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
        let (name, gap) = person_name(&mut st, &or, site_a(), woman, Sex::Female);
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
                Some(rec.expect("a name").display()),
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
            let id = LanguageId::base(st.seed, k);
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
            Some((or, alone, error))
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
    let (name, gap) = person_name(&mut st, &or, site_a(), sister, Sex::Female);
    assert_eq!(name.as_deref(), Some(alone.display()));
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
            let id = LanguageId::base(st.seed, k);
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
            let hers = name_record(&st, &or, site_a(), sister, Sex::Female).ok()?;
            let want = name_record(&st, &or, site_a(), child, Sex::Female).ok()?;
            assert_eq!(given_part(&hers), his);
            Some((or, want, his))
        })
        .expect("a language with two namesakes and an impossible married name");
    assert_ne!(given_part(&want).display, his.display);
    let c = &mut st.people.get_mut(sister).expect("sister").core;
    c.relation = Some(Relation::Wife);
    c.head = Some(husband);
    assert!(
        name_record(&st, &or, site_a(), sister, Sex::Female).is_err(),
        "her married name fails"
    );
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
        let id = LanguageId::base(st.seed, k);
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
        let rec = name_record(&st, &or, site_a(), child, Sex::Female).expect("a name");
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
                    let id = LanguageId::base(st.seed, k);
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
            let rec = name_record(&st, &or, site_a(), wife, Sex::Female).expect("a name");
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
            let id = LanguageId::base(st.seed, k);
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
    let rec = name_record(&st, &or, site_a(), child, sex).expect("a name");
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
                let c = Convention::draw(LanguageId::base(st.seed, *k));
                (c.surname, c.patronymic, c.marriage)
                    == (SurnameRule::House, ParentName::None, marriage)
            })
            .expect("a house language");
        st.sites.get_mut(site_a()).expect("site").name_lang = Some(k);
        let from = today(&st);
        let (d, first, _, _) = birth_from(&mut st, &or, wife, from);
        let gap_days =
            BIRTH_GAP_DAYS * 1440 / i64::from(st.sites.get(site_a()).expect("site").day_min) + 2;
        let (_, second, _, _) = birth_from(&mut st, &or, wife, d + gap_days);
        assert_ne!(first, second);
        let word =
            |p: PersonId| family_word(&or, LanguageId::base(st.seed, k), p).expect("a family name");
        let family = |p: PersonId| -> Vec<String> {
            let sex = st.people.get(p).and_then(|x| x.core.sex).expect("sex");
            family_parts(&name_record(&st, &or, site_a(), p, sex).expect("a name"))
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
        st.add_site(SiteState::new(site, 45.0, 10.0, at));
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
        // a day on which the mother bears a child whose id is below both parents' ids
        let p_day = BIRTHS_PER_WOMAN_YEAR * f64::from(st.sites.get(site).expect("site").day_min)
            / MINUTES_PER_YEAR as f64;
        let dice = stream(st.seed, D_VITAL).sub(mother);
        let first = |d: i64| {
            crate::det::person_id(st.seed, &format!("born.{}.{d}", mother.0)) < father.min(mother)
        };
        let Some(day) = (0..200_000i64)
            .find(|d| dice.sub(*d).unit("birth") < p_day && first(*d))
            .map(LocalDay)
        else {
            continue;
        };
        tried += 1;
        let address = |st: &WorldState, p: PersonId| {
            st.people
                .get(p)
                .and_then(|p| p.ext.address)
                .expect("address")
        };
        for pid in [father, mother] {
            let from = address(&st, pid);
            let ext = &mut st.people.get_mut(pid).expect("parent").ext;
            ext.home = Some(PlaceId(900));
            ext.displaced = Some(crate::wide::Displaced {
                day,
                cause: "house_fire".to_string(),
                from,
                home: ext.home,
            });
        }
        crate::homes::assign(&mut st);
        let new = address(&st, father);
        assert_eq!(
            address(&st, mother),
            new,
            "seed {seed}: the parents stay together"
        );
        let at = st.now;
        let ev = births(&mut st, &or, site, day, at);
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
