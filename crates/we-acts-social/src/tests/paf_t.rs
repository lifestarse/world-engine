//! Tests of play, art and faith acts: catalogue, customs, judging, durations, checks, outcomes and offers.

use super::*;
use crate::paf::*;

#[test]
fn catalogue_sound() {
    assert!(data_errors().is_empty(), "{:?}", data_errors());
    let c = catalogue();
    assert!(c.len() >= 60);
    assert_eq!(c.len(), 73);
    for k in c {
        assert!(k.id().starts_with("play_art_faith."));
        assert!(!k.plan.is_empty() || k.delegate.is_some(), "{}", k.name);
    }
    for code in ["12", "13", "14"] {
        assert!(c.iter().any(|k| k.atus.starts_with(code)), "atus {code}");
    }
    let del = |n: &str| class(n).and_then(|c| c.delegate.clone()).map(|d| d.family);
    assert_eq!(del("sing").as_deref(), Some("talk_society"));
    assert_eq!(del("draw").as_deref(), Some("knowledge"));
    assert_eq!(del("play_with_child").as_deref(), Some("body_care"));
    assert!(!traces_table().is_empty());
    assert!(!society_table().is_empty());
    for k in c {
        for t in &k.traces {
            assert!(traces_table().contains_key(t), "trace {t}");
        }
        for s in &k.society {
            assert!(society_table().contains_key(s), "society {s}");
        }
    }
}

#[test]
fn customs_every_kind_has_festivals_and_burial() {
    for k in FaithKind::ALL {
        let c = customs_of("f1", k.key(), 7, None, 365.0).unwrap();
        assert!(!c.festivals.is_empty(), "{}", k.key());
        assert!(!c.burial.is_empty(), "{}", k.key());
    }
    assert!(customs_of("f1", "no_such", 7, None, 365.0).is_none());
}

#[test]
fn customs_deterministic_and_seed_dependent() {
    assert_eq!(
        customs_of("f1", "earth_cult", 3, None, 365.0),
        customs_of("f1", "earth_cult", 3, None, 365.0)
    );
    let lists: BTreeSet<Vec<String>> = (0..12)
        .map(|s| {
            customs_of("f1", "earth_cult", s, None, 365.0)
                .unwrap()
                .festivals
                .iter()
                .map(|f| f.key.clone())
                .collect()
        })
        .collect();
    assert!(lists.len() > 1);
    let mut o = customs_of("f1", "earth_cult", 3, None, 365.0).unwrap();
    o.fast_days = 99;
    assert_eq!(
        customs_of("f1", "earth_cult", 3, Some(&o), 365.0)
            .unwrap()
            .fast_days,
        99
    );
}

#[test]
fn festival_on_and_omen() {
    let c = customs_of("f1", "sky_cult", 1, None, 365.0).unwrap();
    let f0 = &c.festivals[0];
    assert_eq!(
        festival_on(&c, f0.at, 360.0).map(|f| f.key.clone()),
        Some(f0.key.clone())
    );
    assert_eq!(omen_of(4, -1), "unclear");
    assert!(["good", "bad"].contains(&omen_of(4, 2)));
}

fn f(cls: &str) -> PafFrame {
    PafFrame::new(cls, p(1))
}

#[test]
fn judge_spec_cases() {
    let x = PafFacts::default();
    assert_eq!(judge(&f("no_such"), &x), Some(PReason::Unknown));
    let mut y = x.clone();
    y.flags.insert("legs".into(), false);
    assert_eq!(judge(&f("dance"), &y), Some(PReason::Legs));
    let mut y = x.clone();
    y.flags.insert("awake".into(), false);
    assert_eq!(judge(&f("dance"), &y), Some(PReason::Awake));
    let mut y = x.clone();
    y.hands_free = Some(1);
    assert_eq!(judge(&f("juggle"), &y), Some(PReason::Hands2));
    let mut y = x.clone();
    y.caps = Some([Caps::Any, Caps::Legs, Caps::Voice].into_iter().collect());
    assert_eq!(judge(&f("pray"), &y), Some(PReason::Species));
    assert_eq!(judge(&f("beast_play"), &y), None);
    let mut y = x.clone();
    y.partners = Some(vec![]);
    assert_eq!(judge(&f("race"), &y), Some(PReason::Partner));
    y.partners = Some(vec![p(2)]);
    assert_eq!(judge(&f("race"), &y), None);
    let mut y = x.clone();
    y.partners = Some(vec![p(2)]);
    y.have = Some(BTreeSet::new());
    assert_eq!(judge(&f("dice"), &y), Some(PReason::NoInstrument));
    y.have = Some(["pebbles".to_string()].into_iter().collect());
    assert_eq!(judge(&f("dice"), &y), None);
}

#[test]
fn bury_living_and_corpse() {
    let mut x = PafFacts::default();
    let mut fr = f("bury");
    fr.patient = Some(Ent::Actor(p(2)));
    x.flags.insert("patient_dead".into(), false);
    assert_eq!(judge(&fr, &x), Some(PReason::PatientDead));
    x.flags.insert("patient_dead".into(), true);
    x.kinds.insert(Ent::Actor(p(2)), EKind::Corpse);
    assert_eq!(judge(&fr, &x), None);
}

#[test]
fn offering_under_philosophy_strange() {
    let mut x = PafFacts::default();
    x.customs = customs_of("f", "philosophy", 1, None, 365.0);
    let mut fr = f("offering");
    fr.material = Some(Ent::Item(ItemId(1)));
    assert_eq!(judge(&fr, &x), None);
    let c = class("offering").unwrap();
    let st = state_of(c, &fr, &x, variant_of(c, &fr, &x).as_deref());
    assert!(conditions(c, &fr, &x, st).contains("custom_strange"));
}

#[test]
fn pilgrimage_destination_known() {
    let mut x = PafFacts::default();
    x.customs = customs_of("f", "earth_cult", 1, None, 365.0);
    x.flags.insert("destination_known".into(), false);
    assert_eq!(judge(&f("pilgrimage"), &x), Some(PReason::DestinationKnown));
    let mut fr = f("pilgrimage");
    let sacred = x.customs.as_ref().unwrap().sacred[0].key.clone();
    fr.topic = Some(sacred);
    assert_eq!(judge(&fr, &x), None);
}

#[test]
fn bury_variant_by_custom_and_strange_manner() {
    let mut cu = customs_of("f", "earth_cult", 1, None, 365.0).unwrap();
    cu.burial = vec!["cremate".into(), "inhume".into()];
    let mut x = PafFacts::default();
    x.customs = Some(cu.clone());
    x.place = Some(
        ["fire".to_string(), "ground".to_string()]
            .into_iter()
            .collect(),
    );
    x.have = Some(["fuel".to_string()].into_iter().collect());
    let c = class("bury").unwrap();
    let mut fr = f("bury");
    fr.patient = Some(Ent::Actor(p(2)));
    assert_eq!(variant_of(c, &fr, &x).as_deref(), Some("cremate"));
    cu.burial = vec!["inhume".into()];
    x.customs = Some(cu);
    fr.manner = Some("cremate".into());
    let v = variant_of(c, &fr, &x);
    assert_eq!(
        state_of(c, &fr, &x, v.as_deref()),
        Some(CustomState::Strange)
    );
}

#[test]
fn festival_adds_steps() {
    let mut x = PafFacts::default();
    let cu = customs_of("f", "earth_cult", 2, None, 365.0).unwrap();
    x.year_frac = Some(cu.festivals[0].at);
    x.year_days = Some(365.0);
    x.customs = Some(cu);
    let c = class("celebrate").unwrap();
    let base = c.plan.len();
    assert!(plan_of(c, &f("celebrate"), &x).len() > base);
}

/// The year of the planet is no guess: without it the act that asks for the festival of the day is a gap.
#[test]
fn a_festival_needs_the_year_of_the_planet() {
    let mut x = PafFacts::default();
    let cu = customs_of("f", "earth_cult", 2, None, 365.0).unwrap();
    x.year_frac = Some(cu.festivals[0].at);
    x.customs = Some(cu);
    let play = |x: &PafFacts| {
        resolve(
            &f("celebrate"),
            x,
            &FixedPhysics::degree(Degree::Great),
            &rc(FAMILY, "celebrate"),
        )
    };
    assert_eq!(play(&x).gaps, vec![Gap::new("planet", &["year_days"])]);
    x.year_days = Some(200.0);
    assert!(play(&x).gaps.is_empty());
    // A faith nobody knows asks for no festival, so nothing is missing.
    assert!(play(&PafFacts::default()).gaps.is_empty());
}

/// Festivals are shares of the year of the planet: the same days of shift are a larger share of a short year.
#[test]
fn festivals_follow_the_year_of_the_planet() {
    let of = |year_days: f64| {
        customs_of("f1", "earth_cult", 3, None, year_days)
            .unwrap()
            .festivals
    };
    let share = |a: f64, b: f64| (a - b + 0.5).rem_euclid(1.0) - 0.5;
    // In a year without end no shift is left: the place of the kind itself.
    let (long, short, base) = (of(400.0), of(100.0), of(1.0e12));
    assert!(!base.is_empty());
    for ((l, s), b) in long.iter().zip(&short).zip(&base) {
        assert_eq!((&l.key, &s.key), (&b.key, &b.key));
        assert!(
            (share(s.at, b.at) - 4.0 * share(l.at, b.at)).abs() < 1e-9,
            "{}",
            b.key
        );
        assert!(
            (share(l.at, b.at) * 400.0).abs() <= 10.0 + 1e-6,
            "{}",
            b.key
        );
    }
    assert!([0.0, -1.0, f64::NAN]
        .iter()
        .all(|y| customs_of("f1", "earth_cult", 3, None, *y).is_none()));
}

#[test]
fn fast_and_pilgrimage_durations() {
    let mut cu = customs_of("f", "one_god", 1, None, 365.0).unwrap();
    cu.fast_days = 3;
    let mut x = PafFacts::default();
    x.customs = Some(cu);
    let c = class("fast").unwrap();
    let k = cost(c, &f("fast"), &x, None).unwrap();
    assert_eq!(k.minutes, 4320.0);
    assert!(k.process && k.passive);
    let pc = class("pilgrimage").unwrap();
    x.dest_km = Some(80.0);
    let a = cost(pc, &f("pilgrimage"), &x, None).unwrap().minutes;
    x.dest_km = Some(40.0);
    let b = cost(pc, &f("pilgrimage"), &x, None).unwrap().minutes;
    assert!(a > b);
}

#[test]
fn checks_race_archery_pray() {
    let mut x = PafFacts::default();
    x.partners = Some(vec![p(2)]);
    let race = class("race").unwrap();
    assert!(matches!(
        check_of(race, &f("race"), &x, &BTreeSet::new()),
        PCheck::Opposed(_)
    ));
    let y = PafFacts::default();
    let arch = class("archery_contest").unwrap();
    assert!(matches!(
        check_of(arch, &f("archery_contest"), &y, &BTreeSet::new()),
        PCheck::Skill(_)
    ));
    let pray = class("pray").unwrap();
    assert!(
        !matches!(
            check_of(pray, &f("pray"), &y, &BTreeSet::new()),
            PCheck::None
        ) || pray.skill.is_none()
    );
    let topic = topic_skill("a wrestling bout");
    assert_eq!(topic, Some(SkillId::WRESTLING));
}

#[test]
fn an_opponent_without_a_sheet_is_a_gap_not_a_plain_check() {
    let sheets = |ids: &[u64]| {
        ids.iter().fold(JudgePhysics::new(WorldSeed(3)), |ph, i| {
            ph.with_sheet(p(*i), 30.0, &[(SkillId::ATHLETICS, 50)])
        })
    };
    let mut x = PafFacts::default();
    x.partners = Some(vec![p(2)]);
    let roll = rc("play_art_faith", "race");
    let r = resolve(&f("race"), &x, &sheets(&[1]), &roll);
    assert_eq!(r.gaps, vec![Gap::new("sheet", &["skill"])], "{r:?}");
    let r = resolve(&f("race"), &x, &sheets(&[1, 2]), &roll);
    assert!(r.gaps.is_empty(), "{r:?}");
    // Nobody to run against is known: the actor rolls alone.
    let r = resolve(&f("race"), &PafFacts::default(), &sheets(&[1]), &roll);
    assert!(r.gaps.is_empty() && r.degree.is_some(), "{r:?}");
}

#[test]
fn grade_rules() {
    let dice = class("dice").unwrap();
    assert_eq!(grade_of(dice, Some(2), Some(true), false), Grade::Win);
    let pray = class("pray").unwrap();
    assert_eq!(grade_of(pray, None, None, true), Grade::FullCustom);
    assert_eq!(grade_of(pray, Some(1), None, false), Grade::Part);
    assert_eq!(grade_of(pray, Some(-1), None, false), Grade::Fail);
}

#[test]
fn resolve_dice_stake_and_gamble_rumour() {
    let mut x = PafFacts::default();
    x.partners = Some(vec![p(2)]);
    x.bans.insert("gamble".into());
    let mut fr = f("dice");
    fr.material = Some(Ent::Item(ItemId(4)));
    let phys = FixedPhysics::degree(Degree::Success);
    let r = resolve(&fr, &x, &phys, &rc(FAMILY, "dice"));
    assert_eq!(r.grade, Some(Grade::Win));
    // The stake goes to the winner's hand and is his; the lost one to the other player.
    let stake = |r: &PResult| -> Vec<SocEffect> {
        r.effects
            .iter()
            .filter(|e| matches!(e, SocEffect::Item { .. } | SocEffect::Owner { .. }))
            .cloned()
            .collect()
    };
    let to = |a: ActorId| {
        let item = Ent::Item(ItemId(4));
        vec![
            SocEffect::Item {
                item: item.clone(),
                from: None,
                to: Ent::Actor(a),
                slot: Some("hand".into()),
            },
            SocEffect::Owner { item, to: Some(a) },
        ]
    };
    assert_eq!(stake(&r), to(p(1)));
    let lost = FixedPhysics {
        versus_won: Some(false),
        ..FixedPhysics::degree(Degree::Failure)
    };
    assert_eq!(
        stake(&resolve(&fr, &x, &lost, &rc(FAMILY, "dice"))),
        to(p(2))
    );
    assert!(r
        .quals
        .iter()
        .any(|q| q.key == "gamble" && q.event.is_none()));
    assert_eq!(r, resolve(&fr, &x, &phys, &rc(FAMILY, "dice")));
}

/// Tricks are rolled against who watches them: he is no partner, so the rows for the audience are his.
#[test]
fn tricks_are_against_a_spectator_who_stays_in_the_audience() {
    let x = PafFacts {
        audience: Some(vec![p(1), p(2), p(3)]),
        ..PafFacts::default()
    };
    let c = class("tricks").unwrap();
    assert_eq!(opponent(c, &f("tricks"), &x), Some(p(2)));
    assert!(
        matches!(check_of(c, &f("tricks"), &x, &BTreeSet::new()), PCheck::Opposed(s) if s.opponent == Some(p(2)))
    );
    // A game that needs a partner is not played against somebody who only watches.
    assert_eq!(opponent(class("dice").unwrap(), &f("dice"), &x), None);
    let moods = |won: bool, d: Degree| {
        let phys = FixedPhysics {
            versus_won: Some(won),
            ..FixedPhysics::degree(d)
        };
        let r = resolve(&f("tricks"), &x, &phys, &rc(FAMILY, "tricks"));
        let rows: Vec<(Ent, String, String)> = r
            .effects
            .iter()
            .filter_map(|e| match e {
                SocEffect::Fx {
                    who,
                    what,
                    key,
                    delta,
                } if what == FxWhat::Mood.key() => Some((who.clone(), key.clone(), delta.clone())),
                _ => None,
            })
            .collect();
        (r.grade, rows)
    };
    let row =
        |n: u64, key: &str, delta: &str| (Ent::Actor(p(n)), key.to_string(), delta.to_string());
    assert_eq!(
        moods(true, Degree::Great),
        (
            Some(Grade::Win),
            vec![
                row(2, "p", "improve"),
                row(3, "p", "improve"),
                row(2, "a", "up"),
                row(3, "a", "up")
            ]
        )
    );
    assert_eq!(
        moods(false, Degree::Failure),
        (Some(Grade::Lose), vec![row(1, "p", "worsen")])
    );
}

#[test]
fn resolve_delegate_and_refusal_cost() {
    let x = PafFacts::default();
    let r = resolve(
        &f("sing"),
        &x,
        &FixedPhysics::degree(Degree::Success),
        &rc(FAMILY, "sing"),
    );
    assert_eq!(r.done, None);
    assert!(r.delegate.is_some());
    let mut y = x.clone();
    y.flags.insert("awake".into(), false);
    let r = resolve(
        &f("dance"),
        &y,
        &FixedPhysics::degree(Degree::Success),
        &rc(FAMILY, "dance"),
    );
    assert_eq!((r.done, r.minutes), (Some(false), 0.0));
}

#[test]
fn divine_omen_seeded() {
    let mut x = PafFacts::default();
    x.customs = customs_of("f", "sky_cult", 1, None, 365.0);
    let r = resolve(
        &f("divine"),
        &x,
        &FixedPhysics::degree(Degree::Great),
        &rc(FAMILY, "divine"),
    );
    assert!(matches!(r.omen.as_deref(), Some("good") | Some("bad")));
    let r = resolve(
        &f("divine"),
        &x,
        &FixedPhysics::degree(Degree::Failure),
        &rc(FAMILY, "divine"),
    );
    assert_eq!(r.omen.as_deref(), Some("unclear"));
}

#[test]
fn offer_rows_by_cues() {
    let cues: BTreeSet<String> = ["festival_today".to_string(), "partner_near".to_string()]
        .into_iter()
        .collect();
    let rows = offer_rows(&cues, &PafFacts::default());
    assert!(rows.iter().any(|r| r.cls == "play_art_faith.celebrate"));
    assert!(rows.windows(2).all(|w| w[0].score >= w[1].score));
}

#[test]
fn customs_follow_the_tales_and_the_land() {
    let creed = |power: &str, dead: &str| we_contracts::polity::Creed {
        kind: "sea_cult".to_string(),
        powers: [(power.to_string(), 0.6), ("ancestors".to_string(), 0.05)]
            .into_iter()
            .collect(),
        dead: dead.to_string(),
    };
    let met = |u: &[&str]| {
        u.iter()
            .map(|k| ((*k).to_string(), 1.0 / u.len() as f64))
            .collect::<BTreeMap<String, f64>>()
    };
    let of = |c: &we_contracts::polity::Creed, m: &BTreeMap<String, f64>, priest: bool| {
        crate::paf::customs_told(
            "f1",
            3,
            365.0,
            &crate::paf::Believes {
                creed: c,
                met: m,
                priest,
                lean_d: if priest { 0.0 } else { 80.0 },
                leisure: 0.4,
                lord: priest,
                far_lord: false,
                beasts: false,
                water: true,
                month_d: None,
            },
        )
        .unwrap()
    };
    let shore = of(&creed("sea", "sea"), &met(&["sea", "death"]), false);
    assert_eq!(
        shore
            .addressee
            .iter()
            .map(|a| a.key.as_str())
            .collect::<Vec<_>>(),
        ["sea"]
    );
    assert_eq!(shore.burial, ["water", "cremate"]);
    assert!(
        shore.festivals.iter().any(|f| f.key == "boats_blessing")
            && shore.festivals.iter().all(|f| f.key != "harvest")
    );
    assert_ne!(shore.officiant, "priest");
    // They pray where the sea is, as free people stand; they fast where the land does not feed them all the year.
    assert_eq!(
        (
            shore.prayer.place.as_slice(),
            shore.prayer.posture.as_slice()
        ),
        (&["shore".to_string()][..], &["stand".to_string()][..])
    );
    assert_eq!((shore.fast_days, shore.memorial_after_days), (20, 10));
    assert!(shore.mourning_days > 0 && shore.sacred.iter().all(|s| s.kind != "temple"));
    let fields = of(
        &creed("earth_mother", "ancestors"),
        &met(&["harvest", "death"]),
        true,
    );
    assert!(fields.officiant == "priest" && fields.prayer.place[0] == "temple");
    assert!(fields.fast_days == 0 && fields.prayer.posture[0] == "kneel");
    assert!(
        fields.festivals.iter().any(|f| f.key == "harvest")
            && fields.festivals.iter().all(|f| f.key != "boats_blessing")
    );
}
