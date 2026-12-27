use super::*;

pub(crate) fn sample_obs() -> Observation {
    let h = |n| Handle(n);
    Observation {
        tick: ObsTick {
            n: 7,
            mode: TickMode::Scene {
                step: Span::seconds(3),
            },
        },
        time: PerceivedTime {
            part: DayPart::Evening,
            season: Some(Season::Autumn),
            day_of_year: None,
            year: None,
        },
        me: SelfView {
            needs: [(NeedKey::Hunger, Band4::Mild)].into_iter().collect(),
            pain: PainBand::Mild,
            wounds: vec![WoundView {
                part: BodyPart::LeftArm,
                tier: WoundTier::Light,
                bleeding: true,
            }],
            posture: Posture::Stand,
            breath: Breath::Heavy,
            fear: FearState::Shaken,
            signs: vec![OwnSign::Bleeding, OwnSign::Wound(BodyPart::LeftArm)],
            held: vec![HeldView {
                thing: h(3),
                what: SpecKey::new("knife").unwrap(),
                slot: PersonSlot::Hand,
            }],
            coins: 12,
            max_volume: Some(Volume::Loud),
            speech_syllables: Some(6),
        },
        place: WhereView {
            here: EntityRef::Place(h(1)),
            kind: PlaceKind::Street,
            light: LightView::Dim,
            indoors: false,
            warmth: Some(WarmthView::Cool),
            wind: Some(WindView::Breeze),
            precip: None,
            exits: vec![ExitView {
                exit: EntityRef::Thing(h(9)),
                kind: LinkKind::Door,
                door: Some(DoorState::Closed),
                bearing: Some(BearingKey::Left),
                to: None,
            }],
            near: vec![EntityRef::Stranger(h(2))],
            far: vec![],
            traces: vec![],
        },
        seen: vec![SeenEntity {
            who: EntityRef::Stranger(h(2)),
            kind: EntityKind::Person,
            level: SightLevel::Face,
            bearing: Some(BearingKey::Ahead),
            distance: Some(DistBand::TwoSteps),
            signs: vec![VisibleSign::Blood],
            name: None,
            thing: None,
            what: None,
            side_sign: None,
        }],
        heard: vec![HeardItem {
            from: Some(EntityRef::Stranger(h(2))),
            level: HearLevel::Words,
            act: Some(SpeechAct::Threat),
            text: Some(SpeechText("give it".into())),
            lang: Some(LangView::Spoken(0)),
            sound: None,
            bearing: Some(BearingKey::Ahead),
            volume: Some(Volume::Loud),
            to_me: true,
        }],
        felt: vec![],
        results: vec![OutcomeView {
            verb: VerbKey::new("strike").unwrap(),
            feel: Feel::Partial,
            degree: Some(Degree::Failure),
            refusal: None,
            issues: vec![],
        }],
        knowledge: KnowledgeView::default(),
        pending: vec![],
        menu: vec![
            MenuItem {
                id: MoveId(0),
                verb: VerbKey::new("press").unwrap(),
                class: MoveClass::Urgent,
                target: Some(EntityRef::Me),
                target_kind: TargetKind::Person,
                cost: CostClass::Moments,
                rank: 0,
                urgent: true,
            },
            MenuItem {
                id: MoveId(1),
                verb: VerbKey::new("retreat").unwrap(),
                class: MoveClass::Retreat,
                target: Some(EntityRef::Stranger(h(2))),
                target_kind: TargetKind::Enemy,
                cost: CostClass::Moments,
                rank: 1,
                urgent: false,
            },
        ],
        classes: vec![ClassId::new("cut").unwrap()],
        numeric: None,
    }
}

#[test]
fn observation_detail_modes() {
    use crate::perception::LeakCode;
    let o = sample_obs();
    assert_eq!(o.detail(), ObservationDetail::Coarse);
    assert!(o.boundary_leaks(ObservationDetail::Coarse).is_empty());
    let dbg = Observation {
        numeric: Some(
            NumericDetail::default()
                .with("me.core_c", 36.6)
                .with("seen[0].distance_m", 1.4),
        ),
        ..o.clone()
    };
    assert_eq!(dbg.detail(), ObservationDetail::Numeric);
    assert!(dbg.boundary_leaks(ObservationDetail::Numeric).is_empty());
    let l = dbg.boundary_leaks(ObservationDetail::Coarse);
    assert_eq!(
        l,
        vec![ObservationLeak {
            code: LeakCode::EngineNumber,
            path: "numeric".into()
        }]
    );
    assert_eq!(dbg.clone().coarse(), o);
    let bad = Observation {
        numeric: Some(NumericDetail::default().with("x", f64::INFINITY)),
        ..o.clone()
    };
    assert!(bad
        .boundary_leaks(ObservationDetail::Numeric)
        .iter()
        .any(|l| l.code == LeakCode::NumberGap));
    assert!(crate::validate::Record::check(bad.numeric.as_ref().unwrap()).is_err());
    let mut unheard = o.clone();
    unheard.heard[0].level = HearLevel::Voice;
    assert_eq!(
        unheard.boundary_leaks(ObservationDetail::Coarse)[0].code,
        LeakCode::TextUnheard
    );
    let mut named = o.clone();
    named.seen[0].name = Some(format!("{}", we_core::id::PersonId(9)));
    assert!(named
        .boundary_leaks(ObservationDetail::Coarse)
        .iter()
        .any(|l| l.code == LeakCode::WorldId));
    // round trip keeps the debug block; the coarse form serializes without it
    let j = serde_json::to_string(&dbg).unwrap();
    assert_eq!(serde_json::from_str::<Observation>(&j).unwrap(), dbg);
    assert!(!serde_json::to_string(&o).unwrap().contains("numeric"));
}

#[test]
fn traces_reach_the_controller_by_exact_key() {
    use crate::perception::LeakCode;
    let mut o = sample_obs();
    o.place.traces = vec![
        TraceView {
            key: TraceKey::new("lock_scratches").unwrap(),
            channel: Channel::Sight,
            fresh: Band3::High,
        },
        TraceView {
            key: TraceKey::new("smoke_smell").unwrap(),
            channel: Channel::Smell,
            fresh: Band3::Low,
        },
    ];
    let j = serde_json::to_string(&o).unwrap();
    assert_eq!(serde_json::from_str::<Observation>(&j).unwrap(), o);
    assert!(o.boundary_leaks(ObservationDetail::Coarse).is_empty());
    // key, channel and a band: no engine number and no author
    let v = serde_json::to_value(&o).unwrap();
    assert_eq!(
        v["place"]["traces"][0],
        serde_json::json!({"key": "lock_scratches", "channel": "sight", "fresh": "high"})
    );
    assert!(serde_json::from_str::<TraceView>(
        r#"{"key":"lock_scratches","channel":"sight","fresh":"high","by":{"person":7}}"#
    )
    .is_err());
    assert!(serde_json::from_str::<TraceView>(
        r#"{"key":"lock_scratches","channel":"sight","fresh":0.5}"#
    )
    .is_err());
    // a world id is a well-formed key, so the boundary scan has to catch it
    let id = we_core::id::PersonId(9).to_string();
    o.place.traces[1].key = TraceKey::new(id).unwrap();
    assert_eq!(
        o.boundary_leaks(ObservationDetail::Coarse),
        vec![ObservationLeak {
            code: LeakCode::WorldId,
            path: "place.traces[1].key".into()
        }]
    );
}

#[test]
fn no_traces_leave_the_json_unchanged() {
    let o = sample_obs();
    assert!(o.place.traces.is_empty());
    let v = serde_json::to_value(&o).unwrap();
    assert!(v["place"].get("traces").is_none(), "{v}");
    // JSON written before the field existed still reads
    assert_eq!(serde_json::from_value::<Observation>(v).unwrap(), o);
}

#[test]
fn no_world_ids_leak() {
    let o = sample_obs();
    let j = we_core::canon::to_canon_string(&o).unwrap();
    let bytes = j.as_bytes();
    // world ids print as "<tag>_<16 hex>"; none may appear
    let leak = bytes.windows(18).any(|w| {
        w[1] == b'_' && w[2..18].iter().all(|c| c.is_ascii_hexdigit()) && w[0].is_ascii_lowercase()
    });
    assert!(!leak, "{j}");
    let back: Observation = serde_json::from_str(&j).unwrap();
    assert_eq!(back, o);
}

#[test]
fn free_string_id_scan() {
    use we_core::id::{ActorId, PersonId, SiteId};
    let p = PersonId(0xa1).to_string();
    assert!(has_id_text(&p) && has_id_text(&format!("see {p}, now")));
    assert!(has_id_text(
        &SiteId {
            cell: we_core::id::CellId(12),
            nth: 3
        }
        .to_string()
    ));
    assert!(has_id_text(&format!(
        "saw.lock_in.{}",
        crate::keys::DoorId(4)
    )));
    let a = serde_json::to_string(&ActorId::Person(PersonId(7))).unwrap();
    assert!(has_id_text(&a), "{a}");
    assert!(has_id_text(r#"{"creature": 3}"#));
    // Ordinary words, short hex and Latin names are not ids.
    for ok in [
        "p_beef",
        "Tamsin of the ford",
        "cafe_0000",
        "s_x_1",
        "g_0123456789abcdeg",
        "person 7",
    ] {
        assert!(!has_id_text(ok), "{ok}");
    }
    assert_eq!(redact_ids(&format!("ask {p} at s_4_1.")), "ask ? at ?.");
    let o = sample_obs();
    assert!(o.id_leaks().is_empty());
    let mut bad = o.clone();
    bad.seen[0].name = Some(format!("man {p}"));
    bad.knowledge.names.insert(Handle(9), "s_1_2".into());
    let l = bad.id_leaks();
    assert_eq!(l.len(), 2, "{l:?}");
    assert!(l.iter().any(|x| x.path == "seen[0].name" && x.text == p));
    assert_eq!(bad.id_leaks(), l);
}

/// Every entity id kind that this crate can name is caught and redacted in its real text form, and
/// ID_TAGS holds exactly those tags plus "ev" (EvidenceId of we-perception, checked there).
#[test]
fn id_tags_cover_every_entity_id() {
    use crate::keys::*;
    let texts = [
        PersonId(0xa1).to_string(),
        CreatureId(0xa1).to_string(),
        ItemId(0xa1).to_string(),
        PlaceId(0xa1).to_string(),
        SceneId(0xa1).to_string(),
        ProcessId(0xa1).to_string(),
        GroupId(0xa1).to_string(),
        PlanetId(0xa1).to_string(),
        WoundId(0xa1).to_string(),
        DoorId(0xa1).to_string(),
        SideId(0xa1).to_string(),
        ZoneId(0xa1).to_string(),
        ExitId(0xa1).to_string(),
        UnitId(0xa1).to_string(),
        OrderId(0xa1).to_string(),
        ObligationId(0xa1).to_string(),
        TraceId(0xa1).to_string(),
    ];
    for t in &texts {
        assert!(has_id_text(t), "{t}");
        assert_eq!(
            redact_ids(&format!("saw.{t}, then left")),
            "saw.?, then left",
            "{t}"
        );
    }
    let mut want: Vec<&str> = texts.iter().map(|t| t.split_once('_').unwrap().0).collect();
    want.push("ev");
    want.sort_unstable();
    let mut have = ID_TAGS.to_vec();
    have.sort_unstable();
    assert_eq!(have, want);
}

#[test]
fn intent_id_text_redacted() {
    let o = sample_obs();
    let p = we_core::id::PersonId(5).to_string();
    let say = Intent {
        speech: Some(Speech {
            act: SpeechAct::Call,
            text: Some(SpeechText(format!("hey {p}"))),
            volume: Volume::Normal,
            to: None,
            lang: None,
            about: None,
        }),
        ..Intent::wait()
    };
    assert_eq!(say.id_leaks().len(), 1);
    assert!(check_intent(&say, &o).contains(&IntentIssue::IdText));
    let (n, _) = normalize_intent(&say, &o);
    assert_eq!(n.speech.unwrap().text.unwrap().0, "hey ?");
}

#[test]
fn intent_checks() {
    let o = sample_obs();
    assert!(check_intent(&Intent::pick(MoveId(1)), &o).is_empty());
    assert_eq!(
        check_intent(&Intent::pick(MoveId(5)), &o),
        vec![IntentIssue::NoMove]
    );
    let stale = Intent {
        tick: Some(6),
        ..Intent::wait()
    };
    assert_eq!(check_intent(&stale, &o), vec![IntentIssue::Stale]);
    let shout = Intent {
        speech: Some(Speech {
            act: SpeechAct::Call,
            text: None,
            volume: Volume::Shout,
            to: Some(SpeechTo::One(EntityRef::Known(Handle(44)))),
            lang: None,
            about: None,
        }),
        ..Intent::wait()
    };
    let is = check_intent(&shout, &o);
    assert!(
        is.contains(&IntentIssue::NoBreathForShout) && is.contains(&IntentIssue::AddresseeUnknown),
        "{is:?}"
    );
    let long = Intent {
        speech: Some(Speech {
            act: SpeechAct::Statement,
            text: Some(SpeechText("one two three four five six seven".into())),
            volume: Volume::Normal,
            to: None,
            lang: None,
            about: None,
        }),
        ..Intent::wait()
    };
    assert_eq!(check_intent(&long, &o), vec![IntentIssue::SpeechTooLong]);
    let (n, _) = normalize_intent(&long, &o);
    let cut = n.speech.unwrap().text.unwrap();
    assert_eq!(cut.0, "one two three four");
    assert!(cut.syllables() <= 6);
    let mut roles = BTreeMap::new();
    roles.insert(Role::Patient, EntityRef::Thing(Handle(77)));
    let free = Intent {
        choice: Choice::Free(Frame {
            class: ClassId::new("cut").unwrap(),
            roles,
            amount: None,
        }),
        ..Intent::wait()
    };
    assert_eq!(check_intent(&free, &o), vec![IntentIssue::RoleNotPerceived]);
    let (n, _) = normalize_intent(&free, &o);
    assert_eq!(n.choice, Choice::Wait);
    let mut d = DeferAll;
    assert_eq!(d.decide(&o), Decision::Defer);
}
