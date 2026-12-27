use super::*;
use crate::knowledge::*;
use we_contracts::scales::Role;
use we_core::id::PlaceId;
use we_core::scale::SkillId;

fn it(n: u64) -> Ent {
    Ent::Item(ItemId(n))
}
fn book() -> KEnt {
    let mut b = KEnt::thing().prop(KProp::Text);
    b.chars = Some(1200);
    b.lang = Some("l0".into());
    b.spec = Some("book".into());
    b
}
fn desk() -> KFacts {
    KFacts::human(p(1))
        .with(it(1), book())
        .with(it(2), KEnt::thing().prop(KProp::Writing))
        .with(it(3), KEnt::thing().prop(KProp::Writable))
}
fn copy() -> KFrame {
    KFrame::new(KCls::CopyText, p(1)).patient(it(1))
}

#[test]
fn copy_binds_pen_and_paper() {
    let v = judge(&copy(), &desk());
    assert!(v.ok(), "{v:?}");
    assert_eq!(v.bind.get(&Role::Instrument), Some(&it(2)));
    assert_eq!(v.bind.get(&Role::Destination), Some(&it(3)));
}

#[test]
fn copy_missing_pen_paper_and_literacy() {
    let mut x = desk();
    x.entities.remove(&it(2));
    assert_eq!(
        judge(&copy(), &x).refusal.map(|r| r.reason),
        Some(KReason::NoTool)
    );
    let mut y = desk();
    y.entities.remove(&it(3));
    assert_eq!(
        judge(&copy(), &y).refusal.map(|r| r.reason),
        Some(KReason::NoMaterial)
    );
    let mut z = desk();
    z.mind.literacy = Some(Some(2));
    assert_eq!(
        judge(&copy(), &z).refusal.map(|r| r.reason),
        Some(KReason::CannotWrite)
    );
}

#[test]
fn copy_makes_text_and_writes_destination() {
    let x = desk();
    let v = judge(&copy(), &x);
    let o = outcome(&copy(), &x, &v, Some(1), 1.0, 0);
    assert!(o.effects.iter().any(|e| matches!(e, SocEffect::Made { spec, on: Some(d), .. } if spec == "text" && *d == it(3))), "{:?}", o.effects);
    assert!(o.effects.iter().any(|e| matches!(e, SocEffect::State { who, key, on: true, .. } if *who == it(3) && key == "written")));
}

#[test]
fn draw_sign_outdoors_on_ground_indoors_wall_needs_tool() {
    let mut x = KFacts::human(p(1));
    x.place.surfaces.insert(SurfaceKind::Ground);
    let v = judge(&KFrame::new(KCls::DrawSign, p(1)), &x);
    assert!(v.ok(), "{v:?}");
    assert_eq!(v.surface, Some(MarkSurface::Place(SurfaceKind::Ground)));
    let mut y = KFacts::human(p(1));
    y.place.indoors = true;
    y.place.surfaces.insert(SurfaceKind::Wall);
    assert_eq!(
        judge(&KFrame::new(KCls::DrawSign, p(1)), &y)
            .refusal
            .map(|r| r.reason),
        Some(KReason::NoTool)
    );
}

#[test]
fn weigh_heavy_sack_without_scales_is_weak_attempt() {
    let mut sack = KEnt::thing();
    sack.mass_kg = Some(90.0);
    let x = KFacts::human(p(1)).with(it(4), sack);
    let r = judge(&KFrame::new(KCls::Weigh, p(1)).patient(it(4)), &x)
        .refusal
        .unwrap();
    assert_eq!(r.reason, KReason::Weak);
    assert!(r.attempt);
}

fn beast() -> KFacts {
    let mut x = KFacts::human(p(1));
    x.species = KSpecies {
        hands: Some(0),
        fine: Some(false),
        speech: Some(false),
        beast: true,
        nose: true,
    };
    x.mind.literacy = Some(None);
    x
}

#[test]
fn beast_cannot_copy_but_studies_paw_trace() {
    let x = {
        let mut b = beast();
        b.entities = desk().entities;
        b
    };
    assert_eq!(
        judge(&copy(), &x).refusal.map(|r| r.reason),
        Some(KReason::SpeciesCannot)
    );
    let mut y = beast();
    y.traces.push(TraceFact {
        id: we_contracts::keys::TraceId(1).to_string(),
        kind: "paw".into(),
        by: p(5),
        by_kind: ByKind::Beast,
        age_min: 10.0,
        fade_min: 600.0,
        meaning: None,
        places: Vec::new(),
        on: None,
    });
    let v = judge(&KFrame::new(KCls::StudyTrace, p(1)), &y);
    assert!(v.ok(), "{v:?}");
}

#[test]
fn learn_without_teacher() {
    let x = KFacts::human(p(1));
    let r = judge(&KFrame::new(KCls::Learn, p(1)).topic("melee"), &x)
        .refusal
        .unwrap();
    assert_eq!(r.reason, KReason::NoTeacher);
}

#[test]
fn someone_elses_book_is_private_text() {
    let mut b = book();
    b.owner = Some(p(9));
    b.mine = false;
    let x = desk().with(it(1), b);
    let v = judge(&copy(), &x);
    assert!(
        v.quals
            .iter()
            .any(|q| matches!(q, CustomQual::PrivateText { owner, .. } if *owner == p(9))),
        "{:?}",
        v.quals
    );
}

fn sheep(n: u32, moving: bool) -> KFacts {
    let mut s = KEnt::thing();
    s.kind = KKind::Group;
    s.count = Some(n);
    s.moving = moving;
    KFacts::human(p(1)).with(it(6), s)
}

#[test]
fn count_moving_flock_is_harder() {
    let x = sheep(80, true);
    let f = KFrame::new(KCls::Count, p(1)).patient(it(6));
    let v = judge(&f, &x);
    let s = check_spec(&f, &x, &v).unwrap();
    assert_eq!(s.skill, SkillId::ATTENTION);
    assert!(s.modifier < 0, "{s:?}");
}

#[test]
fn count_good_vs_wrong_buckets_differ() {
    let x = sheep(40, false);
    let f = KFrame::new(KCls::Count, p(1)).patient(it(6));
    let v = judge(&f, &x);
    let mut phys = FixedPhysics::degree(Degree::Failure);
    phys.dies.insert(2, 2); // the error shift goes up (roll 71 > 50)
    let shift = shift_of(grade(Some(-2), 1.0), &phys, &rc("knowledge", "count"));
    assert_ne!(shift, 0);
    let b = |o: &Outcome| {
        o.effects
            .iter()
            .find_map(|e| {
                if let SocEffect::Estimate { est, .. } = e {
                    Some(est.bucket)
                } else {
                    None
                }
            })
            .unwrap()
    };
    let good = outcome(&f, &x, &v, Some(1), 1.0, 0);
    let bad = outcome(&f, &x, &v, Some(-2), 1.0, shift);
    assert_ne!(b(&good), b(&bad));
}

#[test]
fn long_text_costs_more_and_is_process_cold_hands_slower() {
    let x = desk();
    let short = {
        let mut y = x.clone();
        y.entities.get_mut(&it(1)).unwrap().chars = Some(100);
        y
    };
    let kl = cost(&copy(), &x);
    let ks = cost(&copy(), &short);
    assert!(kl.seconds > ks.seconds);
    assert!(kl.process);
    let mut cold = x.clone();
    cold.body.cold_hands = true;
    assert!(cost(&copy(), &cold).seconds > kl.seconds);
}

#[test]
fn practice_melee_met_is_fight() {
    let k = cost(
        &KFrame::new(KCls::Practice, p(1)).topic("melee"),
        &KFacts::human(p(1)),
    );
    assert_eq!(k.met, Met::Fight);
}

#[test]
fn measure_with_ruler_fine_bucket() {
    let mut rod = KEnt::thing();
    rod.size_m = Some(0.8);
    let x = KFacts::human(p(1))
        .with(it(7), rod)
        .with(it(8), KEnt::thing().prop(KProp::Ruler));
    let f = KFrame::new(KCls::Measure, p(1)).patient(it(7));
    let v = judge(&f, &x);
    assert_eq!(v.bind.get(&Role::Instrument), Some(&it(8)));
    let o = outcome(&f, &x, &v, Some(2), 1.0, 0);
    let est = o
        .effects
        .iter()
        .find_map(|e| {
            if let SocEffect::Estimate { est, .. } = e {
                Some(est.clone())
            } else {
                None
            }
        })
        .unwrap();
    assert_eq!(est.scale, Scale::LengthFine);
    assert_eq!(est.bucket, bucket(Scale::LengthFine, 0.8, 0));
}

#[test]
fn map_retention_by_degree() {
    let mut x = KFacts::human(p(1))
        .with(it(3), KEnt::thing().prop(KProp::Writable))
        .with(it(2), KEnt::thing().prop(KProp::Writing));
    x.mind.places = (1..=6).map(PlaceId).collect();
    let f = KFrame::new(KCls::DrawMap, p(1));
    let v = judge(&f, &x);
    assert!(v.ok(), "{v:?}");
    let n = |o: &Outcome| {
        o.effects
            .iter()
            .find_map(|e| match e {
                SocEffect::Made { vals, .. } => match vals.get("places") {
                    Some(Val::Ents(v)) => Some(v.len()),
                    _ => None,
                },
                _ => None,
            })
            .unwrap()
    };
    let good = outcome(&f, &x, &v, Some(1), 1.0, 0);
    let bad = outcome(&f, &x, &v, Some(-2), 1.0, 1);
    assert!(n(&good) > n(&bad), "{} {}", n(&good), n(&bad));
}

#[test]
fn weaker_teacher_teaches_nothing() {
    let mut x = KFacts::human(p(1));
    x.skills.insert(SkillId::MELEE, 35);
    x.recipient = Some(KHearer {
        id: p(2),
        present: true,
        seen: true,
        hears: None,
        native: "l0".into(),
        langs: Vec::new(),
        skills: [(SkillId::MELEE, 41)].into_iter().collect(),
    });
    let f = KFrame::new(KCls::Learn, p(1)).topic("melee");
    let v = judge(&f, &x);
    assert!(v.ok(), "{v:?}");
    let o = outcome(&f, &x, &v, Some(1), 1.0, 0);
    assert!(o
        .effects
        .iter()
        .any(|e| matches!(e, SocEffect::Known { key, .. } if key == "learn.nothing")));
    assert!(!o
        .effects
        .iter()
        .any(|e| matches!(e, SocEffect::SkillMark { .. })));
}

#[test]
fn forecast_rain_and_noon() {
    let mut x = KFacts::human(p(1));
    x.truth.forecast = Trend::Rain;
    let f = KFrame::new(KCls::Forecast, p(1));
    let v = judge(&f, &x);
    let o = outcome(&f, &x, &v, Some(1), 1.0, 0);
    let b = o
        .effects
        .iter()
        .find_map(|e| {
            if let SocEffect::Estimate { est, .. } = e {
                Some(est.bucket)
            } else {
                None
            }
        })
        .unwrap();
    assert_eq!(trend_of(b), Trend::Rain);
    let f = KFrame::new(KCls::TimeBySky, p(1));
    let v = judge(&f, &x);
    let o = outcome(&f, &x, &v, Some(1), 1.0, 0);
    let b = o
        .effects
        .iter()
        .find_map(|e| {
            if let SocEffect::Estimate { est, .. } = e {
                Some(est.bucket)
            } else {
                None
            }
        })
        .unwrap();
    assert_eq!(b, 4, "noon bucket");
}

#[test]
fn tally_start_then_exact_five() {
    let f = KFrame::new(KCls::TallyDays, p(1));
    let x = KFacts::human(p(1));
    let v = judge(&f, &x);
    let o = outcome(&f, &x, &v, Some(1), 1.0, 0);
    assert!(o.effects.iter().any(|e| matches!(e, SocEffect::State { key, vals, .. } if key == "tally" && vals.get("notches") == Some(&Val::Int(1)))));
    let mut y = x.clone();
    y.mind.tally = Some(Tally {
        notches: 4,
        on: None,
    });
    let o = outcome(&f, &y, &v, Some(1), 1.0, 0);
    let e = o
        .effects
        .iter()
        .find_map(|e| {
            if let SocEffect::Estimate { est, .. } = e {
                Some(est.clone())
            } else {
                None
            }
        })
        .unwrap();
    assert_eq!(e.exact, Some(5));
}
