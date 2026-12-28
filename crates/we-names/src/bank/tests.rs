//! Tests of loading a name bank, surname and patronymic forms, person names, lookup, culture choice and bad data.

use super::*;

/// A synthetic two-culture bank: "aa" (given-family, gendered surnames, patronymics) and "bb"
/// (family-given, joined native script).
pub(crate) fn sample_bank() -> RealNameBank {
    let conv = r#"{"cultures": [
            {"code": "aa", "order": "given_family",
             "feminine_surname": [{"ending": "ov", "replace": "ova"}, {"ending": "sky", "replace": "ska"}],
             "patronymic": {"exceptions": {"Ilya": ["Ilyich", "Ilyinichna"]},
                            "male": [{"ending": "y", "replace": "yevich", "min_len": 3}, {"ending": "", "replace": "ovich"}],
                            "female": [{"ending": "y", "replace": "yevna", "min_len": 3}, {"ending": "", "replace": "ovna"}]}},
            {"code": "bb", "order": "family_given", "joined_src": true, "wife_keeps_surname": true},
            {"code": "cc", "order": "given_family"}
        ]}"#;
    let mut aa =
        String::from("# source: synthetic test data\n# below-target-kept: tiny test pools\n");
    aa.push_str(BANK_HEADER);
    aa.push('\n');
    for (i, n) in ["Ivan", "Pyotr", "Sergey", "Ilya"].iter().enumerate() {
        aa.push_str(&format!("given,m,{n},{n},,0,{},label\n", 40 - i * 5));
    }
    for (i, n) in ["Anna", "Olga", "Galina"].iter().enumerate() {
        aa.push_str(&format!("given,f,{n},{n},,0,{},label\n", 30 - i * 5));
    }
    for (i, n) in ["Petrov", "Popov", "Dostoevsky", "Shevchenko"]
        .iter()
        .enumerate()
    {
        aa.push_str(&format!("family,,{n},{n},,0,{},label\n", 50 - i * 5));
    }
    let mut bb = String::from("# below-target-kept: test\n");
    bb.push_str(BANK_HEADER);
    bb.push('\n');
    bb.push_str("given,m,건희,Gonhi,,0,10,translit\ngiven,f,지우,Jiu,,0,10,translit\nfamily,,윤,Yun,,0,10,translit\nfamily,,김,Kim,,0,9,translit\n");
    let mut cc = String::from(BANK_HEADER);
    cc.push_str("\ngiven,m,Tom,Tom,,0,1,native\ngiven,f,Ann,Ann,,0,1,native\nfamily,,Smith,Smith,,0,1,native\n");
    RealNameBank::from_texts(conv, &[("aa", &aa), ("bb", &bb), ("cc", &cc)]).unwrap()
}

#[test]
fn loads_and_excludes_short_unmarked_cultures() {
    let b = sample_bank();
    let codes: Vec<&str> = b.cultures().iter().map(|c| c.as_str()).collect();
    assert_eq!(codes, vec!["aa", "bb"]); // cc is short and not marked below-target-kept
    assert!(
        b.culture(&CultureCode::new("cc").unwrap())
            .unwrap()
            .excluded
    );
    assert!(b
        .validate()
        .iter()
        .any(|i| matches!(i, BankIssue::Excluded { culture } if culture == "cc")));
    assert!(b
        .validate()
        .iter()
        .any(|i| matches!(i, BankIssue::OverShare { .. })));
}

#[test]
fn feminine_surname_src_follows_the_display() {
    // B2: native spelling in another script gets its own rule, so the whole src is feminine too.
    let conv = r#"{"cultures": [{"code": "dd", "order": "given_family",
            "feminine_surname": [{"ending": "ov", "replace": "ova"}],
            "feminine_surname_src": [{"ending": "ов", "replace": "ова"}]}]}"#;
    let csv = format!(
        "# below-target-kept: t\n{BANK_HEADER}\ngiven,m,Иван,Ivan,,0,5,label\ngiven,f,Анна,Anna,,0,5,label\nfamily,,Петров,Petrov,,0,5,label\n"
    );
    let b = RealNameBank::from_texts(conv, &[("dd", &csv)]).unwrap();
    let dd = CultureCode::new("dd").unwrap();
    let d = b.person(WorldSeed(1), &dd, "k", Sex::F, None).unwrap();
    assert_eq!(d.display, "Anna Petrova");
    assert_eq!(d.src, "Анна Петрова");
    let fam = &d.parts[1].draft;
    let lex = fam.lexeme.as_ref().unwrap();
    assert_eq!(
        (lex.src.as_str(), lex.display.as_str()),
        ("Петров", "Petrov")
    );
    let m = b.person(WorldSeed(1), &dd, "k", Sex::M, None).unwrap();
    assert_eq!(m.src, "Иван Петров");
    assert!(m.parts[1].draft.lexeme.is_none());
    // Without src rules the display rules apply to src (same script).
    assert_eq!(b.surname_src_form("Petrov", Sex::F, &dd), "Petrov");
    let s = sample_bank();
    let aa = CultureCode::new("aa").unwrap();
    assert_eq!(s.surname_src_form("Petrov", Sex::F, &aa), "Petrova");
}

#[test]
fn suffix_rules() {
    let b = sample_bank();
    let aa = CultureCode::new("aa").unwrap();
    assert_eq!(b.surname_form("Petrov", Sex::F, &aa), "Petrova");
    assert_eq!(b.surname_form("Dostoevsky", Sex::F, &aa), "Dostoevska");
    assert_eq!(b.surname_form("Shevchenko", Sex::F, &aa), "Shevchenko");
    assert_eq!(b.surname_form("Petrov", Sex::M, &aa), "Petrov");
    assert_eq!(
        b.patronymic("Ivan", Sex::M, &aa).as_deref(),
        Some("Ivanovich")
    );
    assert_eq!(
        b.patronymic("Ivan", Sex::F, &aa).as_deref(),
        Some("Ivanovna")
    );
    assert_eq!(
        b.patronymic("Sergey", Sex::M, &aa).as_deref(),
        Some("Sergeyevich")
    );
    assert_eq!(
        b.patronymic("Ilya", Sex::F, &aa).as_deref(),
        Some("Ilyinichna")
    );
    assert_eq!(
        b.patronymic("Ivan", Sex::M, &CultureCode::new("bb").unwrap()),
        None
    );
}

#[test]
fn persons_follow_conventions() {
    let b = sample_bank();
    let aa = CultureCode::new("aa").unwrap();
    let bb = CultureCode::new("bb").unwrap();
    for k in 0..30 {
        let key = format!("42-L0|person:{k}");
        let f = b.person(WorldSeed(42), &aa, &key, Sex::F, None).unwrap();
        assert_eq!(f.parts.len(), 3);
        assert_eq!(f.parts[1].role, PartRole::Patronymic);
        assert!(f.parts[1].draft.display.ends_with("na"));
        assert!(f
            .parts
            .iter()
            .all(|p| p.draft.gender == crate::key::Gender::F));
        let fam = &f.parts[2].draft;
        let base = fam
            .lexeme
            .as_ref()
            .map(|l| l.display.clone())
            .unwrap_or(fam.display.clone());
        assert_eq!(fam.display, b.surname_form(&base, Sex::F, &aa));
        assert_eq!(f, b.person(WorldSeed(42), &aa, &key, Sex::F, None).unwrap());
        let m = b.person(WorldSeed(42), &bb, &key, Sex::M, None).unwrap();
        assert_eq!(m.parts.len(), 2);
        assert_eq!(m.parts[0].role, PartRole::Family);
        assert_eq!(m.order, Some(NameOrder::FamilyGiven));
        assert!(!m.src.contains(' '));
    }
    let with_father = b
        .person(WorldSeed(42), &aa, "k", Sex::M, Some("Pyotr"))
        .unwrap();
    assert_eq!(with_father.parts[1].draft.display, "Pyotrovich");
}

#[test]
fn lineage_override_and_lookup() {
    let b = sample_bank();
    let aa = CultureCode::new("aa").unwrap();
    let d = b
        .person(WorldSeed(1), &aa, "x", Sex::F, Some("Ivan"))
        .unwrap();
    let o = b.with_lineage(&d, &aa, Sex::F, "Popov").unwrap();
    assert!(o.display.ends_with("Popova"));
    assert!(matches!(
        b.with_lineage(&d, &aa, Sex::F, "Popova"),
        Err(NameError::SurnameNotInBank { .. })
    ));
    assert!(matches!(
        b.with_lineage(&d, &aa, Sex::F, "Nobody"),
        Err(NameError::SurnameNotInBank { .. })
    ));
    assert_eq!(
        b.family_of("Anna Ivanovna Popova", &aa).as_deref(),
        Some("Popov")
    );
    assert_eq!(
        b.family_of("Yun Gonhi", &CultureCode::new("bb").unwrap())
            .as_deref(),
        Some("Yun")
    );
    assert_eq!(
        b.culture_of_name("Olga Petrova")
            .map(|c| c.to_string())
            .as_deref(),
        Some("aa")
    );
    assert_eq!(
        b.culture_of_name("Kim Jiu")
            .map(|c| c.to_string())
            .as_deref(),
        Some("bb")
    );
    assert_eq!(b.culture_of_name("Tavrisk Keladovich"), None);
    assert_eq!(b.culture_of_name(""), None);
}

#[test]
fn culture_for_is_deterministic() {
    let b = sample_bank();
    let a: Vec<_> = (0..20).map(|k| b.culture_for(WorldSeed(42), k)).collect();
    let c: Vec<_> = (0..20).map(|k| b.culture_for(WorldSeed(42), k)).collect();
    assert_eq!(a, c);
    assert!(a.iter().all(|x| x.is_some()));
    let set: std::collections::BTreeSet<_> = a.into_iter().flatten().collect();
    assert_eq!(set.len(), 2);
}

#[test]
fn bad_data_is_reported() {
    let conv = r#"{"cultures": [{"code": "aa", "order": "given_family"}]}"#;
    let bad = format!("{BANK_HEADER}\ngiven,x,A,A,,0,1,label\n");
    assert!(matches!(
        RealNameBank::from_texts(conv, &[("aa", &bad)]),
        Err(NameError::BankData { line: 2, .. })
    ));
    assert!(RealNameBank::from_texts(conv, &[("aa", "nope\n")]).is_err());
    assert!(CultureCode::new("EN").is_err());
}
