use super::*;

// ------------------------------------------------------------------------------- pass 2 additions

#[test]
pub(in super::super) fn grasp_slots_two_handed_and_torch() {
    // s11 8.4: Hands(n) consumes hand slots; the thing the step acts on does not block its own slot.
    let c = cat();
    let clay = item(4);
    let torch = item(7);
    let f0 = kitchen()
        .with_entity(
            clay.clone(),
            entity(EntityKind::Thing, &["grabbable", "deformable"]),
        )
        .with_entity(
            torch.clone(),
            held(entity(EntityKind::Thing, &["grabbable", "flammable"])),
        );
    let p = plan_of(&c, &frame("deform", &[(Role::Patient, clay.clone())]));
    // derived slots: two free hands -> fine
    assert_eq!(f0.grasp_slots().len(), 3);
    assert_eq!(f0.hands_for(&[]), 2);
    assert!(judge(&c, &p, &f0).ok);
    // holding a torch in the right hand: a two-handed act is refused
    let mut f = f0.clone();
    f.body.slots = Some(
        [
            GraspSlot::new(SlotKind::RightHand, SlotUse::Holds(torch.clone())),
            GraspSlot::new(SlotKind::LeftHand, SlotUse::Free),
            GraspSlot::new(SlotKind::Mouth, SlotUse::Free),
        ]
        .into_iter()
        .collect(),
    );
    assert_eq!(f.hands_for(&[]), 1);
    assert_eq!(judge(&c, &p, &f).reason, Some(RefuseReason::BodyNoHands));
    // a one-handed grasp still works
    assert!(
        judge(
            &c,
            &plan_of(&c, &frame("grasp", &[(Role::Patient, item(3))])),
            &f
        )
        .ok
    );
    // the right hand already holds the clay: the slot counts for the act on it
    f.body.slots.as_mut().unwrap()[0].state = SlotUse::Holds(clay.clone());
    assert!(judge(&c, &p, &f).ok);
    // a lost left hand
    f.body.slots.as_mut().unwrap()[1].state = SlotUse::Lost;
    assert_eq!(f.hands_for(&[&clay]), 1);
    assert_eq!(judge(&c, &p, &f).reason, Some(RefuseReason::BodyNoHands));
    // derived slots of a handless beast: mouth only
    let mut b = kitchen();
    b.species = beast_caps();
    b.body.free_hands = 0;
    let s = b.grasp_slots();
    assert!(s.iter().all(|s| !s.kind.is_hand()));
    assert!(b.mouth_for(&[]));
    // serde round trip keeps the slots
    let js = serde_json::to_string(&f).unwrap();
    let back: Facts = serde_json::from_str(&js).unwrap();
    assert_eq!(back, f);
}

#[test]
pub(in super::super) fn hand_wound_lands_on_the_working_arm() {
    let knife = item(2);
    let mut f = kitchen();
    let w = ActEffect::Wound {
        who: person(1),
        by: person(1),
        n: 1,
        kind: ActWound::Cut,
        site: WoundSite::Hand,
        severity: Severity::Minor,
    };
    let part = |f: &Facts| match lower(std::slice::from_ref(&w), f).as_slice() {
        [Effect::Wound { wound, .. }] => wound.part,
        other => panic!("{other:?}"),
    };
    // derived slots: right arm (Python's choice)
    assert_eq!(part(&f), Some(BodyPart::RightArm));
    f.body.slots = Some(
        [
            GraspSlot::new(SlotKind::RightHand, SlotUse::Free),
            GraspSlot::new(SlotKind::LeftHand, SlotUse::Holds(knife.clone())),
        ]
        .into_iter()
        .collect(),
    );
    assert_eq!(f.working_arm(Some(&knife)), BodyPart::LeftArm);
    assert_eq!(part(&f), Some(BodyPart::LeftArm));
    f.body.slots = Some(
        [
            GraspSlot::new(SlotKind::RightHand, SlotUse::Lost),
            GraspSlot::new(SlotKind::LeftHand, SlotUse::Free),
        ]
        .into_iter()
        .collect(),
    );
    assert_eq!(part(&f), Some(BodyPart::LeftArm));
}

#[test]
pub(in super::super) fn walking_met_by_speed() {
    // s11 8.10: Compendium walking rows, interpolated.
    assert_eq!(walk_met(3.0 * MPH), Some(3.5));
    assert_eq!(walk_met(4.0 * MPH), Some(5.0));
    assert_eq!(walk_met(0.1), Some(2.0));
    assert_eq!(walk_met(10.0), Some(8.3));
    assert_eq!(walk_met(f64::NAN), None);
    assert_eq!(walk_met(0.0), None);
    let mid = walk_met(3.25 * MPH).unwrap();
    assert!((mid - 3.9).abs() < 1e-9, "{mid}");
    for w in WALK_MET.windows(2) {
        assert!(w[0].0 < w[1].0 && w[0].1 <= w[1].1);
    }
    // a walking plan uses the speed when the facts carry one, the flat 3.5 otherwise
    let c = cat();
    let f = kitchen();
    let p = plan_of(
        &c,
        &frame(
            "move_self",
            &[(Role::Destination, EntityId::Place(PlaceId(9)))],
        ),
    );
    let flat = plan_met(&c, &p, &f);
    let mut fast = f.clone();
    fast.body.speed_m_s = Some(4.0 * MPH);
    let mut bad = f.clone();
    bad.body.speed_m_s = Some(f64::INFINITY);
    if c.prim(Prim::MoveSelf).met == Some(MetKey::Walk) {
        assert_eq!(flat, Some(3.5));
        assert_eq!(plan_met(&c, &p, &fast), Some(5.0));
        assert_eq!(plan_met(&c, &p, &bad), Some(3.5));
    }
}

#[test]
pub(in super::super) fn atus_codes_and_time_use() {
    use crate::timeuse::*;
    let c = cat();
    assert_eq!(
        c.class(&ClassId::new("cook").unwrap()).unwrap().atus,
        vec![20_201]
    );
    assert_eq!(
        c.class(&ClassId::new("sleep").unwrap()).unwrap().atus,
        vec![10_101]
    );
    for cl in c.classes() {
        for code in &cl.atus {
            assert!(valid_code(*code), "{} {code}", cl.id);
        }
    }
    // a bad code is a load error
    let mut core = CoreData::embedded();
    core.classes_tsv
        .push_str("odd\tgrasp(patient)\t1\t\tatus:12\n");
    assert!(ActsCatalog::load(&core, &[]).is_err());
    let mut core = CoreData::embedded();
    core.classes_tsv
        .push_str("odd\tgrasp(patient)\t1\t\tatus:990101\n");
    assert!(ActsCatalog::load(&core, &[]).is_err());
    // time use over a log
    let entry = |cls: &str, s: f64| ActLogEntry {
        n: 1,
        at: Instant::at_minute(0),
        actor: person(1),
        class: ClassId::new(cls).unwrap(),
        family: FamilyId::core(),
        ok: true,
        refusal: None,
        skill: None,
        difficulty: Difficulty::Average,
        degree: None,
        seconds: s,
        met: None,
        effects: vec![],
        quals: vec![],
        process: None,
    };
    let log = vec![
        entry("cook", 1800.0),
        entry("sleep", 3600.0),
        entry("look", 60.0),
        entry("sew", 600.0),
        entry("cook", f64::NAN),
    ];
    let t = time_use(&c, &log);
    assert_eq!(t.acts, 5);
    assert_eq!(t.total_s, 6060.0);
    assert_eq!(t.by_major.get(&2), Some(&2400.0));
    assert_eq!(t.by_major.get(&1), Some(&3600.0));
    assert_eq!(t.by_code.get(&20_201), Some(&1800.0));
    assert_eq!(t.uncoded_s, 60.0);
    assert_eq!(t.uncoded.len(), 1);
    assert!((t.share(1) - 3600.0 / 6060.0).abs() < 1e-12);
    assert_eq!(t.hours_per_day(1.0).get(&1), Some(&1.0));
    assert!(t.hours_per_day(0.0).is_empty());
    assert_eq!(major_name(18), Some("Traveling"));
    // the same log twice gives the same report
    assert_eq!(time_use(&c, &log), t);
}

#[test]
pub(in super::super) fn translated_word_rows() {
    let c = cat();
    let props = |w: &str| c.thing_props(None, &[w.to_string()], None, &[]);
    assert!(props("scythe").contains(&pk("sharp")));
    assert!(props("rag").contains(&pk("dressing")));
    assert!(props("lantern").contains(&pk("flammable")));
    // same key rows union: the door is both lockable (hand-written) and breakable (Python)
    let door = props("door");
    assert!(door.contains(&pk("lockable")) && door.contains(&pk("breakable")));
    assert!(c
        .offers_of("word:broom")
        .contains(&ClassId::new("sweep").unwrap()));
    assert!(c
        .offers_of("word:bandage")
        .contains(&ClassId::new("treat").unwrap()));
    let words = include_str!("../../data/props.tsv")
        .lines()
        .filter_map(|l| l.strip_prefix("word:"))
        .map(|l| l.split('\t').next().unwrap())
        .collect::<std::collections::BTreeSet<_>>();
    assert!(words.len() >= 93, "{}", words.len());
    // every word row's props are clean keys (no Cyrillic left)
    assert!(include_str!("../../data/props.tsv")
        .lines()
        .filter(|l| !l.starts_with('#'))
        .all(|l| l.is_ascii()));
}

#[test]
pub(in super::super) fn coverage_report_on_samples() {
    use crate::coverage::*;
    let c = cat();
    let rows = parse_pred_prims(PRED_SAMPLE).unwrap();
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0].prims, vec![Prim::MoveSelf, Prim::Carry]);
    assert!(parse_pred_prims("a\tevent\t\t\na\tstate\t\t\n").is_err());
    assert!(parse_pred_prims("a\tnonsense\t\t\n").is_err());
    let bad = report(&c, "fly\tevent\t\t\nzap\tevent\tteleport\t\n", None, None).unwrap();
    // an event predicate whose only listed name is unknown has no primitive either
    assert_eq!(
        bad.event_without_prims,
        vec!["fly".to_string(), "zap".to_string()]
    );
    assert_eq!(
        bad.unknown_prims,
        vec![("zap".to_string(), "teleport".to_string())]
    );
    assert_eq!(bad.faults().len(), 3);
    let vn = r#"{"bring-11.3": {"preds": ["motion", "has_location"], "frames": [["NP V NP", "x", ["!cause(e1,Agent)", "motion(e2,Theme)"]]]}}"#;
    let atus = "code\tmajor\ttier2\ttitle\n020201\tHousehold Activities\tFood\tFood and drink preparation\n020101\tHousehold Activities\tHousework\tInterior cleaning\n130124\tSports\tSports\tRunning\n";
    let r = report(&c, PRED_SAMPLE, Some(vn), Some(atus)).unwrap();
    assert!(r.missing_preds.is_empty(), "{:?}", r.missing_preds);
    assert!(r.missing_vn_classes.iter().any(|(cl, _)| cl == "cook"));
    let a = r.atus.as_ref().unwrap();
    assert_eq!(a.codes, 3);
    assert!(a
        .covered
        .get(&20_201)
        .unwrap()
        .contains(&"cook".to_string()));
    assert_eq!(a.by_major.get(&2), Some(&(2, 2)));
    assert_eq!(a.by_major.get(&13), Some(&(1, 0)));
    assert!(!a.unknown_refs.is_empty()); // codes the 3-row sample lexicon lacks
    let missing = report(&c, "cause\tabstract\t\t\n", Some(vn), None).unwrap();
    assert!(missing.missing_preds.iter().any(|(_, _, p)| p == "motion"));
    assert_eq!(report(&c, PRED_SAMPLE, Some(vn), Some(atus)).unwrap(), r);
}

/// Invariant 6 over the real reference corpora when they are present (read-only, never embedded).
#[test]
pub(in super::super) fn coverage_invariant_on_reference_corpora() {
    use crate::coverage::*;
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../books/ryu-an/engine/sim/acts/data/sources");
    let (Ok(pp), Ok(vn), Ok(at)) = (
        std::fs::read_to_string(dir.join("vn_pred_prims.tsv")),
        std::fs::read_to_string(dir.join("verbnet.json")),
        std::fs::read_to_string(dir.join("atus.tsv")),
    ) else {
        return;
    };
    let r = report(&cat(), &pp, Some(&vn), Some(&at)).unwrap();
    assert!(r.pred_rows >= 150, "{}", r.pred_rows);
    assert!(
        r.missing_vn_classes.is_empty(),
        "{:?}",
        r.missing_vn_classes
    );
    assert_eq!(r.faults(), Vec::<String>::new());
}

#[test]
pub(in super::super) fn bls_comparison() {
    use crate::timeuse::*;
    let total: f64 = BLS_2023.iter().map(|g| g.hours).sum();
    // published ATUS 2023 Table 1 anchors
    let h = |k: &str| BLS_2023.iter().find(|g| g.key == k).unwrap().hours;
    assert_eq!(
        (h("personal_care"), h("work"), h("leisure")),
        (9.84, 3.56, 5.15)
    );
    assert!((total - 24.0).abs() < 1e-9, "{total}");
    // every lexicon major except travel falls in exactly one group
    for (m, _) in ATUS_MAJORS {
        let n = BLS_2023.iter().filter(|g| g.majors.contains(m)).count();
        assert_eq!(n, usize::from(*m != 18), "major {m}");
    }
    let mut t = TimeUse::default();
    t.by_major.insert(1, 10.0 * 3600.0);
    t.by_major.insert(5, 4.0 * 3600.0);
    t.by_major.insert(18, 1.4 * 3600.0);
    t.total_s = 15.4 * 3600.0;
    let c = compare_bls(&t, 1.0);
    assert_eq!(c.rows.len(), BLS_2023.len());
    let row = |k: &str| c.rows.iter().find(|r| r.key == k).unwrap().clone();
    // travel 1.4 h spread 10:4 over personal care and work
    assert!((row("personal_care").sim_h - 11.0).abs() < 1e-9);
    assert!((row("work").sim_h - 4.4).abs() < 1e-9);
    assert!((row("leisure").diff_h + 5.15).abs() < 1e-9);
    assert!((c.travel_h - 1.4).abs() < 1e-9);
    assert!((c.unlogged_h - 8.6).abs() < 1e-9);
    let spread: f64 = c.rows.iter().map(|r| r.sim_h).sum();
    assert!((spread - 15.4).abs() < 1e-9);
    // two actor-days halve the hours
    assert!((compare_bls(&t, 2.0).rows[0].sim_h - 5.5).abs() < 1e-9);
    assert_eq!(compare_bls(&t, 0.0), BlsComparison::default());
    assert_eq!(compare_bls(&t, f64::NAN), BlsComparison::default());
    assert_eq!(compare_bls(&t, 1.0), c);
}

#[test]
pub(in super::super) fn verb_lemmas_and_text_verbs() {
    use crate::coverage::*;
    let verbs = [
        "sleep", "cook", "make", "run", "take", "take_off", "dress", "fry", "chop", "wash",
    ];
    let is = |w: &str| verbs.contains(&w);
    assert_eq!(verb_lemma("Sleeping", is).as_deref(), Some("sleep"));
    assert_eq!(verb_lemma("making", is).as_deref(), Some("make"));
    assert_eq!(verb_lemma("running", is).as_deref(), Some("run"));
    assert_eq!(verb_lemma("chopped", is).as_deref(), Some("chop"));
    assert_eq!(verb_lemma("fried", is).as_deref(), Some("fry"));
    assert_eq!(verb_lemma("took", is).as_deref(), Some("take"));
    assert_eq!(verb_lemma("washes", is).as_deref(), Some("wash"));
    assert_eq!(verb_lemma("table", is), None);
    assert_eq!(verb_lemma("", is), None);
    let v = text_verbs(
        "Food preparation | cooking dinner, washing dishes / taking off coat",
        is,
        true,
    );
    assert_eq!(
        v,
        vec![
            "cook".to_string(),
            "wash".to_string(),
            "take_off".to_string()
        ]
    );
    // first words count unless gerund_only
    assert_eq!(text_verbs("chop wood", is, true), Vec::<String>::new());
    assert_eq!(text_verbs("chop wood", is, false), vec!["chop".to_string()]);
}

#[test]
pub(in super::super) fn verb_coverage_on_samples() {
    use crate::coverage::*;
    let c = cat();
    let pp = "motion\tevent\tmove_self\t\nheat\tevent\theat\t\nhas_location\tstate\t\t\nalive\tstate\t\t\nzorp\tevent\t\t\n";
    let vn = r#"{
      "cooking-45.3": {"preds": ["heat"], "parent": null, "members": [["cook", ""], ["fry", ""]]},
      "run-51.3.2": {"preds": ["motion"], "parent": null, "members": [["run", ""], ["jog", ""]]},
      "run-51.3.2-1": {"preds": [], "parent": "run-51.3.2", "members": [["sprint", ""]]},
      "exist-47.1": {"preds": ["alive"], "parent": null, "members": [["exist", ""]]},
      "odd-1": {"preds": ["zorp"], "parent": "odd-1", "members": [["zorp", ""]]},
      "nod-40.3": {"preds": ["bow"], "parent": null, "members": [["nod", ""]]}
    }"#;
    let ix = VnIndex::parse(vn).unwrap();
    assert_eq!(
        ix.lineage("run-51.3.2-1"),
        vec!["run-51.3.2-1", "run-51.3.2"]
    );
    assert_eq!(ix.lineage("odd-1"), vec!["odd-1"]); // self-parent dropped, no loop
    let atus = "code\tmajor\ttier2\ttitle\tnote\texamples\n020201\tHousehold Activities\tFood\tFood and drink preparation\t\tcooking | frying eggs\n130124\tSports\tSports\tRunning\t\tsprinting | jogging\n010101\tPersonal Care Activities\tSleeping\tSleeping\t\tdozing\n120399\tSocializing\tRelaxing\tBeing\t\texisting\n";
    let comp = "code\tmet\theading\tactivity\n05050\t2.0\thome activities\tCooking or food preparation\n12150\t8.0\trunning\tRunning, general\n99999\t1.0\tmisc\tzorping about\n";
    let r = verb_coverage(&c, pp, vn, Some(atus), Some(comp)).unwrap();
    assert_eq!(r.verbnet["cooking-45.3"].0, VnStatus::Prims);
    assert_eq!(r.verbnet["run-51.3.2-1"].1, vec![Prim::MoveSelf]); // inherited from the parent
    assert!(r.verbnet["run-51.3.2-1"].2.contains(&"climb".to_string())); // engine class on the parent
    assert_eq!(r.verbnet["exist-47.1"].0, VnStatus::StateOnly);
    assert_eq!(r.verbnet["odd-1"].0, VnStatus::Gap);
    assert_eq!(r.verbnet["nod-40.3"].0, VnStatus::Gap); // unmapped predicate
    let a = r.atus.as_ref().unwrap();
    assert_eq!(a.total, 4);
    assert_eq!(a.items["020201"].level, Reach::Class); // cook carries 020201
    assert_eq!(a.items["130124"].level, Reach::VnClass); // sprinting -> run-51.3.2-1 -> climb, crawl
    assert_eq!(a.items["010101"].level, Reach::Class); // sleep class
    assert_eq!(a.items["120399"].level, Reach::Gap); // state-only class gives no primitive
    let cp = r.compendium.as_ref().unwrap();
    assert_eq!(cp.items["05050"].level, Reach::VnClass);
    assert_eq!(cp.items["99999"].level, Reach::Gap);
    assert_eq!(cp.levels.values().sum::<usize>(), 3);
    assert!(parse_compendium("x\tnope\th\ta\n").is_err());
    assert_eq!(
        verb_coverage(&c, pp, vn, Some(atus), Some(comp)).unwrap(),
        r
    );
}

/// Verb-level coverage over the real corpora when present: every ATUS row is classified and most
/// are reached by some engine class or primitive.
#[test]
pub(in super::super) fn verb_coverage_on_reference_corpora() {
    use crate::coverage::*;
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../books/ryu-an/engine/sim/acts/data/sources");
    let rd = |f: &str| std::fs::read_to_string(dir.join(f));
    let (Ok(pp), Ok(vn), Ok(at), Ok(cp)) = (
        rd("vn_pred_prims.tsv"),
        rd("verbnet.json"),
        rd("atus.tsv"),
        rd("compendium.tsv"),
    ) else {
        return;
    };
    let r = verb_coverage(&cat(), &pp, &vn, Some(&at), Some(&cp)).unwrap();
    let a = r.atus.as_ref().unwrap();
    assert!(a.total >= 400, "{}", a.total);
    assert_eq!(a.levels.values().sum::<usize>(), a.total);
    let gap = a.levels.get(&Reach::Gap).copied().unwrap_or(0);
    assert!(gap * 2 < a.total, "{:?}", a.levels);
    assert!(r.verbnet.len() >= 600);
    let c = r.compendium.as_ref().unwrap();
    assert!(c.total >= 1000, "{}", c.total);
    eprintln!(
        "atus {:?} verbnet {:?} compendium {:?}",
        a.levels, r.verbnet_levels, c.levels
    );
}

#[test]
pub(in super::super) fn state_changes_lower_in_batch_order() {
    // REQ-ACTS-2: open keys go to EntityState, closed ones to the item record; every step reads the
    // facts from before the act, so the second change expects what the first one left.
    let key = |s: &str| StateKey::new(s).unwrap();
    let change = |n: u64, from: Option<&str>, to: &str| ActEffect::StateChange {
        entity: item(n),
        from: from.map(key),
        to: key(to),
    };
    let open = |n: u64, from: Option<&str>, to: &str| Effect::EntityState {
        entity: item(n),
        from: from.map(key),
        to: key(to),
    };
    let f = kitchen();
    let low = lower(
        &[
            change(1, Some("cut"), "cooked"),
            change(1, Some("cut"), "coated"),
            change(1, Some("cut"), "wet"),
            change(1, Some("cut"), "worn"),
        ],
        &f,
    );
    let wet = Effect::ItemState {
        item: ItemId(1),
        from: None,
        to: ItemState::Wet,
    };
    assert_eq!(
        low,
        vec![
            open(1, Some("cut"), "cooked"),
            open(1, Some("cooked"), "coated"),
            wet,
            open(1, None, "worn")
        ]
    );
    // A closed 'from' is not in the open-state store.
    assert_eq!(
        lower(&[change(1, Some("wet"), "worn")], &f),
        vec![open(1, None, "worn")]
    );
    // What the act does to a thing is said before the product that uses it up, whatever the order of the rows.
    let mut crop = entity(EntityKind::Thing, &[]);
    crop.mass_kg = Some(2.0);
    let f = f.with_entity(item(6), crop);
    let made = ActEffect::Made {
        key: MadeKey { n: 1, k: 0 },
        kind: we_contracts::keys::SpecKey::new("mixture").unwrap(),
        from: vec![item(6)],
        by: person(1),
        at: Some(PlaceId(9)),
    };
    let low = lower(
        &[made, change(6, None, "cooked"), change(6, None, "wet")],
        &f,
    );
    assert_eq!(
        low[..2],
        [
            open(6, None, "cooked"),
            Effect::ItemState {
                item: ItemId(6),
                from: None,
                to: ItemState::Wet
            }
        ]
    );
    assert!(
        matches!(&low[2..], [Effect::ItemMade { spec, .. }] if spec.from == [ItemId(6)]),
        "{low:?}"
    );
}

#[test]
pub(in super::super) fn closed_states_never_reach_the_open_state_store() {
    // The keys of 'ItemState' and 'DoorState' are records of we-space: as 'to' they lower to its effects,
    // as 'from' of an open key they are not a state the open-state store can be expected to hold.
    let key = |s: &str| StateKey::new(s).unwrap();
    let door = EntityId::Door(DoorId(4));
    let f = kitchen();
    let check = |entity: &EntityId, from: Option<&str>, to: &str, want: Effect| {
        let fx = ActEffect::StateChange {
            entity: entity.clone(),
            from: from.map(key),
            to: key(to),
        };
        assert_eq!(lower(std::slice::from_ref(&fx), &f), vec![want], "{fx:?}");
    };
    let open = |entity: &EntityId, from: Option<&str>, to: &str| Effect::EntityState {
        entity: entity.clone(),
        from: from.map(key),
        to: key(to),
    };
    for &st in ItemState::ALL {
        check(
            &item(1),
            None,
            st.key(),
            Effect::ItemState {
                item: ItemId(1),
                from: None,
                to: st,
            },
        );
        check(
            &item(1),
            Some(st.key()),
            "struck",
            open(&item(1), None, "struck"),
        );
    }
    for &st in DoorState::ALL {
        check(
            &door,
            None,
            st.key(),
            Effect::Door {
                door: DoorId(4),
                to: st,
            },
        );
        check(&door, Some(st.key()), "struck", open(&door, None, "struck"));
    }
    // The rule keys that mean a closed item state are closed for items too.
    for k in ["apart", "spoiled", "burning", "dry", "out"] {
        check(&item(1), Some(k), "struck", open(&item(1), None, "struck"));
    }
    // A door has its own scale: an item key is open for it, and an open 'from' is kept.
    check(
        &door,
        Some("struck"),
        "wet",
        open(&door, Some("struck"), "wet"),
    );
}

#[test]
pub(in super::super) fn effect_owners_match_lowering() {
    use we_contracts::effect::StoreOwner;
    let me = person(1);
    let change = |entity: EntityId, to: &str| ActEffect::StateChange {
        entity,
        from: None,
        to: StateKey::new(to).unwrap(),
    };
    // A typed effect reaches the store that keeps its record by the owner of what it lowers to.
    for (fx, owners) in [
        (
            ActEffect::Time {
                who: me,
                seconds: 5.0,
            },
            vec![StoreOwner::Clock],
        ),
        (
            change(EntityId::Place(PlaceId(3)), "swept"),
            vec![StoreOwner::Acts],
        ),
        (change(item(1), "cut"), vec![StoreOwner::Acts]),
        (change(item(1), "wet"), vec![StoreOwner::Space]),
        (
            change(EntityId::Door(DoorId(4)), "open"),
            vec![StoreOwner::Space],
        ),
        (
            ActEffect::OwnerChange {
                entity: item(1),
                to: EntityId::Actor(person(2)),
            },
            vec![StoreOwner::Space],
        ),
        // No contract variant: the need stays typed, for the world to route.
        (
            ActEffect::Need {
                who: me,
                need: BodyNeed::Food,
                seconds: 60.0,
                source: None,
            },
            vec![],
        ),
    ] {
        assert_eq!(
            lower(std::slice::from_ref(&fx), &kitchen())
                .iter()
                .map(Effect::owner)
                .collect::<Vec<_>>(),
            owners,
            "{fx:?}"
        );
    }
}

// ----------------------------------------------------------------------------- review regressions

pub(in super::super) fn pers(n: u64) -> EntityId {
    EntityId::Actor(person(n))
}

#[test]
pub(in super::super) fn derived_slots_name_what_they_hold() {
    // s11 8.4 under derived slots (body.slots None): a held patient does not block its own slot.
    let c = cat();
    let mut f = human_facts()
        .with_entity(item(1), held(entity(EntityKind::Thing, &["grabbable"])))
        .with_entity(item(2), held(entity(EntityKind::Thing, &["grabbable"])))
        .with_entity(
            item(5),
            entity(EntityKind::Thing, &["surface", "container"]),
        )
        .with_entity(pers(2), entity(EntityKind::Person, &[]));
    f.body.free_hands = 0;
    let slots = f.grasp_slots();
    assert_eq!(slots[0].state, SlotUse::Holds(item(1)));
    assert_eq!(slots[1].state, SlotUse::Holds(item(2)));
    for fr in [
        frame(
            "place",
            &[(Role::Patient, item(1)), (Role::Destination, item(5))],
        ),
        frame("throw", &[(Role::Patient, item(1))]),
        frame(
            "transfer_possession",
            &[(Role::Patient, item(2)), (Role::Recipient, pers(2))],
        ),
        frame(
            "show",
            &[(Role::Patient, item(1)), (Role::Recipient, pers(2))],
        ),
    ] {
        let r = judge(&c, &plan_of(&c, &fr), &f);
        assert_ne!(
            r.reason,
            Some(RefuseReason::BodyNoHands),
            "{}",
            fr.cls.as_str()
        );
    }
    // a new thing still needs a free hand.
    let f = f.with_entity(item(3), entity(EntityKind::Thing, &["grabbable"]));
    assert_eq!(
        judge(
            &c,
            &plan_of(&c, &frame("grasp", &[(Role::Patient, item(3))])),
            &f
        )
        .reason,
        Some(RefuseReason::BodyNoHands)
    );
}

#[test]
pub(in super::super) fn beast_grasps_then_carries_in_its_mouth() {
    // PY-BUG-5 across two acts: the mouth holds the stick, so carrying the stick is allowed.
    let c = cat();
    let mut f = human_facts()
        .with_entity(item(3), entity(EntityKind::Thing, &["grabbable"]))
        .with_entity(item(5), entity(EntityKind::Thing, &[]));
    f.species = beast_caps();
    f.body.free_hands = 0;
    assert!(
        judge(
            &c,
            &plan_of(&c, &frame("grasp", &[(Role::Patient, item(3))])),
            &f
        )
        .ok
    );
    f.entities.get_mut(&item(3)).unwrap().held = true;
    f.body.mouth_free = false;
    assert_eq!(
        f.grasp_slots().last().unwrap().state,
        SlotUse::Holds(item(3))
    );
    let r = judge(
        &c,
        &plan_of(
            &c,
            &frame(
                "carry",
                &[(Role::Patient, item(3)), (Role::Destination, item(5))],
            ),
        ),
        &f,
    );
    assert_ne!(r.reason, Some(RefuseReason::BodyNoHands));
    // something else cannot be picked up with a full mouth.
    let f = f.with_entity(item(4), entity(EntityKind::Thing, &["grabbable"]));
    assert_eq!(
        judge(
            &c,
            &plan_of(&c, &frame("grasp", &[(Role::Patient, item(4))])),
            &f
        )
        .reason,
        Some(RefuseReason::BodyNoHands)
    );
}

pub(in super::super) fn deferred(degree: Degree) -> (Process, Vec<ActEffect>) {
    let c = cat();
    let p0 = plan_of(&c, &frame("cook", &[(Role::Patient, item(1))]));
    let fx = vec![
        ActEffect::StateChange {
            entity: item(1),
            from: None,
            to: StateKey::new("spoiled").unwrap(),
        },
        ActEffect::SkillUsed {
            who: person(1),
            skill: SkillId::CRAFT,
        },
        ActEffect::Wait {
            who: person(1),
            seconds: 1.0,
        },
    ];
    let mut p = Process::start(
        we_contracts::keys::ProcessId(1),
        person(1),
        p0,
        100.0,
        None,
        fx.clone(),
        FamilyId::core(),
        SimpleValue::NULL,
        Instant::ZERO,
    );
    p.degree = Some(degree);
    (p, fx)
}
