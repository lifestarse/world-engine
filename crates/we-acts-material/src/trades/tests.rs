use super::*;
use we_contracts::actions::TargetRef;
use we_core::id::{PersonId, PlaceId};

const DWA: &str = include_str!("../../data/fixtures/dwa_sample.tsv");
const IWA: &str = include_str!("../../data/fixtures/iwa_sample.tsv");

fn me() -> ActorId {
    ActorId::Person(PersonId(1))
}

#[test]
fn tables_validate() {
    let d = data();
    assert_eq!(d.classes.len(), 120);
    assert!(d.validate().is_empty());
    assert_eq!(d.gwa.len(), 37);
    let p = TradesPack::parse(DWA, IWA).unwrap();
    assert!(p.validate().is_empty(), "{:?}", p.validate());
    assert!(p.dwa.len() >= 24 && p.iwa.len() >= 24);
}

#[test]
fn a_trace_row_with_an_unknown_life_does_not_load() {
    let load = |text: &str| serde_json::from_str::<BTreeMap<String, TrTrace>>(text);
    assert_eq!(load(TRACES_JSON).unwrap(), data().traces);
    let row = |life: &str| {
        load(&format!(
            r#"{{"dust": {{"sense": "see", "fade": "wind", "life": "{life}"}}}}"#
        ))
    };
    assert_eq!(trace_hours(&row("days").unwrap()["dust"].life), 72.0);
    assert_eq!(trace_hours(&row("season").unwrap()["dust"].life), 2160.0);
    for bad in ["day", "hour", "Days", ""] {
        assert!(row(bad).is_err(), "{bad:?}");
    }
}

#[test]
fn routing_and_plans() {
    let p = TradesPack::parse(DWA, IWA).unwrap();
    let (t, _, table) = target_of("050101", Some(&p)).unwrap();
    assert_eq!(t, Target::Own("tr.shift".into()));
    assert!(table);
    for row in p.dwa.values() {
        assert_eq!(target_of(&row.key, Some(&p)).unwrap().0, row.target);
    }
    for id in data().classes.keys() {
        let steps = plan(&Target::Own(id.clone()), 0).unwrap();
        let total: f64 = steps.iter().map(PlanStep::share).sum();
        assert!((total - 1.0).abs() < 1e-9, "{id}");
    }
    let haircut = plan(&Target::Own("tr.cut_hair_client".into()), 0).unwrap();
    assert!(
        matches!(&haircut[0], PlanStep::Ref { target: Target::Ref { family, .. }, .. } if family == "body_care")
    );
}

#[test]
fn missing_tool_refuses_with_its_name() {
    let mut f = TradesFacts::new(me());
    f.have = Some(BTreeSet::new());
    let fr = frame("tr.use_computer", BTreeMap::new(), None).unwrap();
    assert_eq!(judge(&fr, &f).as_deref(), Some("no_tool:computer"));
    let r = resolve(&fr, &f, None).unwrap();
    assert!(r.minutes > 0.0);
}

#[test]
fn mine_ore_makes_ore_and_qualifies_trespass() {
    let mut f = TradesFacts::new(me());
    f.permitted = Some(false);
    f.place_id = Some(TargetRef::Place(PlaceId(3)));
    let mut roles = BTreeMap::new();
    roles.insert("patient".to_string(), TargetRef::Place(PlaceId(3)));
    let fr = frame("tr.mine_ore", roles, None).unwrap();
    assert!(resolve(&fr, &f, None).is_err());
    let r = resolve(&fr, &f, Some(Degree::Success)).unwrap();
    assert_eq!(r.made.as_deref(), Some("ore"));
    assert!(r.quals.iter().any(|q| q.key == "trespass"));
    assert!(r
        .effects
        .iter()
        .any(|e| matches!(e, MatEffect::Symbolic { key, .. } if key == "a3.face")));
    let a = conditions(&data().classes["tr.mine_ore"], &f);
    f.domains = Some(domains_of("miner"));
    let b = conditions(&data().classes["tr.mine_ore"], &f);
    assert!(!a.contains("own_trade") && b.contains("own_trade"));
}

#[test]
fn delegate_and_ref_results() {
    let f = TradesFacts::new(me());
    let r = resolve(&frame("tr.shift", BTreeMap::new(), None).unwrap(), &f, None).unwrap();
    assert_eq!(r.done, None);
    assert_eq!(r.reason.as_deref(), Some("delegate"));
    let r = resolve(
        &frame("craft:build", BTreeMap::new(), None).unwrap(),
        &f,
        None,
    )
    .unwrap();
    assert_eq!(r.refs, vec!["craft:build".to_string()]);
    // A chain names its unrun steps, a chained trades class among them; the related classes of
    // the 'refs' column are no steps.
    let client = TargetRef::Actor(ActorId::Person(PersonId(2)));
    let roles = BTreeMap::from([
        ("patient".to_string(), client.clone()),
        ("recipient".to_string(), client),
    ]);
    let r = resolve(
        &frame("tr.shave_client", roles.clone(), None).unwrap(),
        &f,
        Some(Degree::Success),
    )
    .unwrap();
    assert_eq!(
        r.refs,
        vec![
            "body_care:shave_other".to_string(),
            "tr.take_payment".to_string()
        ]
    );
    assert!(!data().classes["tr.take_payment"].refs.is_empty());
    let r = resolve(
        &frame("tr.take_payment", roles, None).unwrap(),
        &f,
        Some(Degree::Success),
    )
    .unwrap();
    assert!(r.refs.is_empty(), "{:?}", r.refs);
}

fn full() -> TradesPack {
    TradesPack::from_dir(&TradesPack::bundled_dir()).unwrap()
}

/// s12 6.2: all 2 087 DWA rows present exactly once, each with a target here or in a sibling family.
#[test]
fn full_onet_pack_loads_with_checksums_and_covers_every_row() {
    let p = full();
    assert_eq!(p.dwa.len(), DWA_ROWS);
    assert_eq!(p.iwa.len(), IWA_ROWS);
    assert_eq!(p.rules.len(), DWA_RULE_ROWS);
    assert!(p.validate().is_empty(), "{:?}", p.validate());
    // exactly once: the raw file has as many data rows as distinct keys
    let raw = std::fs::read_to_string(TradesPack::bundled_dir().join("dwa.tsv")).unwrap();
    assert_eq!(tsv_rows(&raw).len(), DWA_ROWS);
    // every DWA's IWA parent exists
    for r in p.dwa.values() {
        assert!(
            p.iwa.contains_key(r.parent.as_deref().unwrap_or("")),
            "{}",
            r.key
        );
    }
    // refs into this crate's families name a real class
    let fams = crate::family::MaterialFamily::all().unwrap();
    let ids: BTreeSet<String> = fams
        .iter()
        .flat_map(|f| {
            we_acts::ActFamily::classes(f)
                .iter()
                .map(|c| c.id.to_string())
        })
        .collect();
    let mut missing = Vec::new();
    for r in p.dwa.values().chain(p.iwa.values()) {
        if let Target::Ref { family, class } = &r.target {
            let id = match family.as_str() {
                "food" => format!("food.{class}"),
                "body_care" => format!("body_care.{class}"),
                "craft" => format!("craft.{class}"),
                "elements" => class.clone(),
                "land_animals" => format!("land.{class}"),
                _ => continue,
            };
            if !ids.contains(&id) {
                missing.push(format!("{} -> {id}", r.key));
            }
        }
    }
    missing.dedup();
    assert!(missing.is_empty(), "{missing:?}");
    let cov = coverage(Some(&p));
    assert_eq!(
        cov.iter()
            .filter(|(k, _)| k.starts_with("dwa:"))
            .map(|(_, v)| v)
            .sum::<usize>(),
        DWA_ROWS
    );
}

/// s12 6.2: every rule row explains rows (port of test_rules_explain_rows).
#[test]
fn rules_explain_rows() {
    let p = full();
    let bad = p.provenance();
    assert!(
        bad.is_empty(),
        "{} mismatches, first: {:?}",
        bad.len(),
        &bad[..bad.len().min(5)]
    );
    // and the tagger reproduces the table from the titles alone
    for r in p.dwa.values() {
        let iwa = p
            .iwa
            .get(r.parent.as_deref().unwrap_or(""))
            .map(|i| &i.target);
        let t = p.tag(&r.title, iwa).unwrap();
        assert_eq!(t.how, r.how.clone().unwrap(), "{}", r.key);
        if t.how != "iwa" {
            assert_eq!(t.target, r.target, "{}", r.key);
        }
    }
}

#[test]
fn embedded_pack_equals_the_data_files() {
    assert_eq!(TradesPack::embedded().unwrap(), full());
}

#[test]
fn tampered_pack_is_refused() {
    let dir = std::env::temp_dir().join(format!("we-acts-material-onet-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    for n in PACK_FILES.iter().chain(["index.json"].iter()) {
        std::fs::copy(TradesPack::bundled_dir().join(n), dir.join(n)).unwrap();
    }
    assert!(TradesPack::from_dir(&dir).is_ok());
    let mut t = std::fs::read_to_string(dir.join("iwa.tsv")).unwrap();
    t.push_str("4.A.9\t4.A\ttr.inspect\tForged.\n");
    std::fs::write(dir.join("iwa.tsv"), t).unwrap();
    let e = TradesPack::from_dir(&dir).unwrap_err();
    assert!(e.contains("hash"), "{e}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn tagger_on_new_titles() {
    let p = full();
    let t = p
        .tag("Operate forklifts to move pallets in a warehouse.", None)
        .unwrap();
    assert_eq!(t.target, Target::Own("tr.operate_lift".into()));
    assert_eq!(t.req.tool, vec!["crane".to_string()]);
    let t = p.tag("Use explosives underground in mines.", None).unwrap();
    assert_eq!(t.target, Target::Own("tr.blast_rock".into()));
    assert_eq!(t.req.place, vec!["mine".to_string()]);
    assert!(t.req.material.contains(&"explosive".to_string()));
    assert!(p.tag("Ponder quietly.", None).is_none());
    let d = Target::Own("tr.inspect".into());
    assert_eq!(p.tag("Ponder quietly.", Some(&d)).unwrap().how, "iwa");
}

// ---- pass 2: s12 6 trades list ----

fn b() -> EntityId {
    TargetRef::Actor(ActorId::Person(PersonId(2)))
}
fn base() -> TradesFacts {
    let mut f = TradesFacts::new(me());
    for k in ["alive", "awake", "conscious"] {
        f.flags.insert(k.into(), true);
    }
    f.hands_free = Some(2);
    f.visible = Some([TargetRef::Actor(me()), b()].into_iter().collect());
    f.have = Some(BTreeSet::new());
    f.place = Some(BTreeSet::new());
    f.people = Some(vec![b()]);
    f.step_min = Some(1.0);
    f
}
fn set(xs: &[&str]) -> Option<BTreeSet<String>> {
    Some(xs.iter().map(|s| s.to_string()).collect())
}
fn fr(k: &str) -> TradesFrame {
    frame(k, BTreeMap::new(), None).unwrap()
}

#[test]
fn mine_needs_pick_and_mine() {
    let mut f = base();
    f.place = set(&["mine"]);
    assert_eq!(
        judge(&fr("tr.mine_ore"), &f).as_deref(),
        Some("no_tool:pick")
    );
    f.have = set(&["pick"]);
    f.place = set(&["room"]);
    assert_eq!(
        judge(&fr("tr.mine_ore"), &f).as_deref(),
        Some("no_place:mine")
    );
    f.place = set(&["mine"]);
    assert_eq!(judge(&fr("tr.mine_ore"), &f), None);
}

#[test]
fn dwa_without_world_thing_refuses_by_itself() {
    let p = full();
    let row = p
        .dwa
        .values()
        .find(|r| r.tool.iter().any(|t| t == "computer"))
        .unwrap();
    let f = frame(&row.key, BTreeMap::new(), Some(&p)).unwrap();
    assert_eq!(judge(&f, &base()).as_deref(), Some("no_tool:computer"));
}

#[test]
fn unknown_species_body_and_mind() {
    assert!(frame("tr.fly_through_walls", BTreeMap::new(), None).is_none());
    let mut f = base();
    f.caps = set(&["mouth"]);
    assert_eq!(judge(&fr("tr.keep_ledger"), &f).as_deref(), Some("species"));
    let mut f = base();
    f.have = set(&["writing", "paper"]);
    assert_eq!(judge(&fr("tr.keep_ledger"), &f), None);
    f.flags.insert("light".into(), false);
    assert_eq!(judge(&fr("tr.keep_ledger"), &f).as_deref(), Some("light"));
    f.flags.insert("light".into(), true);
    f.flags.insert("literate".into(), false);
    assert_eq!(
        judge(&fr("tr.keep_ledger"), &f).as_deref(),
        Some("literate")
    );
    let mut f = base();
    f.have = set(&["writing", "paper"]);
    f.hands_free = Some(0);
    assert_eq!(judge(&fr("tr.keep_ledger"), &f).as_deref(), Some("hands1"));
}

#[test]
fn recipient_needed_and_seen() {
    let mut f = base();
    f.people = Some(vec![]);
    assert_eq!(
        judge(&fr("tr.assign_work"), &f).as_deref(),
        Some("no_recipient")
    );
    let mut roles = BTreeMap::new();
    roles.insert(
        "recipient".to_string(),
        TargetRef::Actor(ActorId::Person(PersonId(77))),
    );
    let g = frame("tr.assign_work", roles, None).unwrap();
    assert_eq!(judge(&g, &base()).as_deref(), Some("recipient_unseen"));
    let mut roles = BTreeMap::new();
    roles.insert("recipient".to_string(), b());
    let g = frame("tr.assign_work", roles, None).unwrap();
    assert_eq!(judge(&g, &base()), None);
    // refusal without attempt costs nothing; after an attempt it costs time
    let mut f = base();
    f.people = Some(vec![]);
    assert_eq!(
        resolve(&fr("tr.assign_work"), &f, None).unwrap().minutes,
        0.0
    );
    let mut f = base();
    f.place = set(&["mine"]);
    assert!(resolve(&fr("tr.mine_ore"), &f, None).unwrap().minutes > 0.0);
}

#[test]
fn plans_contain_only_closed_primitives_or_refs() {
    let cat = we_acts::ActsCatalog::standard();
    let prims: BTreeSet<String> = cat
        .prims()
        .iter()
        .map(|p| p.prim.key().to_string())
        .collect();
    for id in data().classes.keys() {
        for s in plan(&Target::Own(id.clone()), 0).unwrap() {
            match s {
                PlanStep::Prim { prim, .. } => assert!(prims.contains(&prim), "{id}: {prim}"),
                PlanStep::Ref { .. } | PlanStep::Delegate => {}
            }
        }
    }
    let steps = plan(&Target::Own("tr.cut_hair_client".into()), 0).unwrap();
    assert!(
        matches!(&steps[0], PlanStep::Ref { target, .. } if target.key() == "body_care:cut_hair")
    );
    assert!(steps
        .iter()
        .any(|s| matches!(s, PlanStep::Prim { prim, .. } if prim == "exchange")));
}

#[test]
fn dwa_routed_to_a_sibling_is_a_ref() {
    let p = full();
    let row = p
        .dwa
        .values()
        .find(|r| {
            r.target.key() == "food:cook"
                && r.tool.is_empty()
                && r.place.is_empty()
                && r.material.is_empty()
        })
        .unwrap();
    let r = resolve(
        &frame(&row.key, BTreeMap::new(), Some(&p)).unwrap(),
        &base(),
        None,
    )
    .unwrap();
    assert_eq!(r.done, None);
    assert_eq!(r.refs, vec!["food:cook".to_string()]);
}

#[test]
fn check_spec_shifts() {
    let b0 = check_spec(&fr("tr.mine_ore"), &base()).unwrap();
    let mut own = base();
    own.domains = set(&["mining"]);
    let o = check_spec(&fr("tr.mine_ore"), &own).unwrap();
    let mut dark = base();
    dark.conditions = ["dark", "tired"].iter().map(|s| s.to_string()).collect();
    let d = check_spec(&fr("tr.mine_ore"), &dark).unwrap();
    assert!(o.difficulty < b0.difficulty);
    assert!(d.difficulty > b0.difficulty);
    assert!(check_spec(&fr("tr.stack_goods"), &base()).is_none());
}

#[test]
fn cost_scales_with_amount_and_tempo_and_process() {
    let c = &data().classes["tr.stack_goods"];
    let mut f1 = base();
    f1.amount = 1.0;
    let mut f3 = base();
    f3.amount = 3.0;
    let (m1, p1) = cost(c, &f1);
    let (m3, _) = cost(c, &f3);
    assert!(m3 > m1 && p1);
    let mut fast = f1.clone();
    fast.tempo = 2.0;
    assert!(cost(c, &fast).0 < m1);
    let mut slow_step = base();
    slow_step.step_min = Some(5.0);
    assert!(!cost(&data().classes["tr.challenge"], &slow_step).1);
}

#[test]
fn every_degree_resolves_and_is_deterministic() {
    let mut f = base();
    f.have = set(&["pick"]);
    f.place = set(&["mine"]);
    let mut roles = BTreeMap::new();
    roles.insert("patient".to_string(), TargetRef::Place(PlaceId(1)));
    f.visible
        .as_mut()
        .unwrap()
        .insert(TargetRef::Place(PlaceId(1)));
    let g = frame("tr.mine_ore", roles, None).unwrap();
    let mut grades = BTreeSet::new();
    for v in [-4i8, -3, -2, -1, 1, 2, 3] {
        let r = resolve(&g, &f, Some(Degree::from_value(v).unwrap())).unwrap();
        assert!(r.done.is_some(), "{v}: {:?}", r.reason);
        grades.insert(format!("{:?}/{:?}", r.grade, r.reason));
    }
    assert!(grades.len() >= 3, "{grades:?}");
    let full_r = resolve(&g, &f, Some(Degree::Success)).unwrap();
    assert_eq!(full_r.made.as_deref(), Some("ore"));
    assert!(full_r
        .effects
        .iter()
        .any(|e| matches!(e, MatEffect::Trace { .. })));
    let fail = resolve(&g, &f, Some(Degree::from_value(-1).unwrap())).unwrap();
    assert!(!fail
        .effects
        .iter()
        .any(|e| matches!(e, MatEffect::Trace { .. })));
    let mut l = base();
    l.have = set(&["writing", "paper"]);
    let k = fr("tr.keep_ledger");
    assert_eq!(
        resolve(&k, &l, Some(Degree::Success)),
        resolve(&k, &l, Some(Degree::Success))
    );
}

#[test]
fn world_props_and_place_caps() {
    assert!(props_of_item("pick", None, None).contains("pick"));
    assert!(props_of_item("knife", Some("knife"), Some("weapon")).contains("blade"));
    assert!(place_caps("cafe", None).contains("tavern"));
    assert!(!domains_of("miner").is_empty());
}

#[test]
fn offer_rows_with_mine_and_pick() {
    let mut f = base();
    f.have = set(&["pick"]);
    f.place = set(&["mine", "rock"]);
    f.domains = set(&["mining"]);
    f.flags.insert("light".into(), true);
    let rows = offer_rows(&f, OFFER_N);
    assert!(rows.iter().any(|(c, _)| c == "tr.mine_ore"), "{rows:?}");
    assert_eq!(rows, offer_rows(&f, OFFER_N));
    assert!(rows.len() <= OFFER_N);
}

#[test]
fn offers_by_occupation() {
    let mut f = TradesFacts::new(me());
    f.domains = Some(domains_of("miner"));
    f.place = Some(place_caps("yard", None));
    let rows = offer_rows(&f, OFFER_N);
    assert!(rows.iter().any(|(id, _)| id.starts_with("tr.")));
    assert!(rows.len() <= OFFER_N);
    assert!(props_of_item("axe", None, Some("weapon")).contains("weapon"));
    assert_eq!(coverage(None)["classes"], 120);
}
