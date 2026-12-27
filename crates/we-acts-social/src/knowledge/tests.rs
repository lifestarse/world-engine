use super::*;
use we_contracts::control::has_id_text;
use we_contracts::keys::TraceId;
use we_core::id::{ItemId, PersonId};
use we_core::scale::Degree;

const ME: ActorId = ActorId::Person(PersonId(1));

fn it(n: u64) -> Ent {
    Ent::Item(ItemId(n))
}
fn rc(cls: KCls) -> RollCtx {
    RollCtx::new(FAMILY, cls.key(), ME, None, 1000, 7)
}
/// Run a frame with a full success.
fn done(f: &KFrame, x: &KFacts) -> Outcome {
    run(
        f,
        x,
        &FixedPhysics::degree(Degree::Success),
        &rc(f.cls),
        1.0,
    )
    .expect("not refused")
    .1
}
fn estimates(o: &Outcome) -> Vec<(&str, u8)> {
    o.effects
        .iter()
        .filter_map(|e| {
            if let SocEffect::Estimate { about, est, .. } = e {
                Some((about.as_str(), est.bucket))
            } else {
                None
            }
        })
        .collect()
}
fn paw(id: String, age_min: f64) -> TraceFact {
    TraceFact {
        id,
        kind: "paw".into(),
        by: ActorId::Person(PersonId(5)),
        by_kind: ByKind::Beast,
        age_min,
        fade_min: 600.0,
        meaning: None,
        places: Vec::new(),
        on: None,
    }
}

#[test]
fn weighing_a_thing_of_unknown_mass_is_a_gap_without_an_estimate() {
    let f = KFrame::new(KCls::Weigh, ME).patient(it(7));
    let mut boulder = KEnt::thing();
    boulder.held = true;
    let offered = |x: &KFacts| {
        offer(x)
            .iter()
            .any(|r| r.cls == "knowledge.weigh" && r.target == Some(it(7)))
    };
    let bare = KFacts::human(ME).with(it(7), boulder.clone());
    let scales = bare.clone().with(it(8), KEnt::thing().prop(KProp::Scales));
    for x in [&bare, &scales] {
        let o = done(&f, x);
        assert_eq!(o.result, "gap");
        assert_eq!(o.gaps, vec![Gap::new("mass", &["mass_kg"])]);
        assert!(o.effects.is_empty(), "the act did nothing: {o:?}");
        assert!(!offered(x), "an act that can only be a gap is not offered");
    }
    // The missing mass is told before the roll, so a missing sheet does not hide it.
    let (_, o) =
        run(&f, &bare, &FixedPhysics::default(), &rc(KCls::Weigh), 1.0).expect("not refused");
    assert_eq!(o.gaps, vec![Gap::new("mass", &["mass_kg"])]);
    // A known mass gets the band of that mass.
    boulder.mass_kg = Some(20.0);
    let x = bare.with(it(7), boulder);
    let o = done(&f, &x);
    assert!(o.gaps.is_empty(), "{o:?}");
    assert_eq!(
        estimates(&o),
        [(
            format!("mass:{}", it(7).fact_word()).as_str(),
            bucket(Scale::Mass, 20.0, 0)
        )]
    );
    assert!(offered(&x));
}

/// Every estimate key about an entity carries its id text, which an observation turns into a handle;
/// the raw short word ("t7") would reach the controller as it is.
#[test]
fn estimate_keys_about_an_entity_carry_its_id_text() {
    let mut e = KEnt::thing();
    e.count = Some(5);
    e.size_m = Some(0.8);
    e.mass_kg = Some(3.0);
    let mut x = KFacts::human(ME).with(it(7), e);
    x.truth.dest_dir = Some(2);
    let mut to = KFrame::new(KCls::Orient, ME);
    to.destination = Some(it(7));
    let word = it(7).fact_word();
    for (f, head) in [
        (KFrame::new(KCls::Count, ME).patient(it(7)), "count"),
        (KFrame::new(KCls::Measure, ME).patient(it(7)), "length"),
        (KFrame::new(KCls::Weigh, ME).patient(it(7)), "mass"),
        (to, "dir"),
    ] {
        let o = done(&f, &x);
        let about: Vec<&str> = estimates(&o).into_iter().map(|(a, _)| a).collect();
        assert_eq!(about, [format!("{head}:{word}")]);
        assert!(has_id_text(about[0]), "{about:?}");
    }
}

/// The same for the keys of the facts that reading aloud, examining and translating leave.
#[test]
fn fact_keys_about_an_entity_carry_its_id_text() {
    let hearer = |n: u64| KHearer {
        id: ActorId::Person(PersonId(n)),
        present: true,
        seen: true,
        hears: None,
        native: "l0".into(),
        langs: Vec::new(),
        skills: BTreeMap::new(),
    };
    let mut e = KEnt::thing().prop(KProp::Text);
    e.marks = vec![Mark {
        kind: "sign".into(),
        meaning: None,
        places: Vec::new(),
    }];
    let mut x = KFacts::human(ME).with(it(7), e);
    x.recipient = Some(hearer(2));
    x.audience = vec![hearer(3)];
    let (to, by) = (ActorId::Person(PersonId(2)), ActorId::Person(PersonId(3)));
    let about = |cls: KCls| KFrame::new(cls, ME).patient(it(7));
    let word = it(7).fact_word();
    let (text, props, mark, said) = (
        format!("text:{word}"),
        format!("props:{word}"),
        format!("mark:{word}"),
        format!("said:{ME}"),
    );
    for (f, want) in [
        (
            about(KCls::ReadAloud),
            vec![(to, &text), (by, &text), (ME, &text)],
        ),
        (about(KCls::Observe), vec![(ME, &props)]),
        (about(KCls::StudyThing), vec![(ME, &props), (ME, &mark)]),
        (about(KCls::Verify), vec![(ME, &props), (ME, &mark)]),
        (about(KCls::Translate), vec![(to, &text), (by, &text)]),
        // Spoken words have no entity: the fact is named by the speaker.
        (
            KFrame::new(KCls::Translate, ME).topic("hello"),
            vec![(to, &said), (by, &said)],
        ),
    ] {
        let o = done(&f, &x);
        let known: Vec<(ActorId, &String)> = o
            .effects
            .iter()
            .filter_map(|e| {
                if let SocEffect::Known { who, key, .. } = e {
                    Some((*who, key))
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(known, want, "{}", f.cls.key());
        assert!(known.iter().all(|(_, k)| has_id_text(k)), "{known:?}");
    }
}

#[test]
fn a_studied_trace_is_named_by_id_text_and_found_by_its_entity() {
    let mut x = KFacts::human(ME).with(it(7), KEnt::thing());
    // A fresher trace elsewhere: only the match by entity picks the older one.
    x.traces = vec![
        paw(TraceId(3).to_string(), 1.0),
        paw(it(7).fact_word(), 10.0),
    ];
    let key = |f: &KFrame| {
        let o = done(f, &x);
        o.effects
            .iter()
            .find_map(|e| {
                if let SocEffect::Known { key, .. } = e {
                    key.starts_with("trace:").then(|| key.clone())
                } else {
                    None
                }
            })
            .expect("a trace fact")
    };
    let on_item = key(&KFrame::new(KCls::StudyTrace, ME).patient(it(7)));
    assert_eq!(on_item, format!("trace:{}", it(7).fact_word()));
    let newest = key(&KFrame::new(KCls::StudyTrace, ME));
    assert_eq!(newest, format!("trace:{}", TraceId(3)));
    assert!(has_id_text(&on_item) && has_id_text(&newest));
}
