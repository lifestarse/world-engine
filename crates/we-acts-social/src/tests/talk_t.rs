use super::*;
use crate::talk::*;
use we_contracts::scales::HearLevel;

fn facts() -> TFacts {
    let mut x = TFacts::new(TActor::person(p(1)));
    x.recipient = Some(TRecipient::near(p(2)));
    x
}

#[test]
fn whisper_delegates_with_volume() {
    let x = facts();
    match decompose(&TFrame::new(TCls::Whisper, p(1), Some(p(2))), &x) {
        TPlan::Delegate(d) => {
            assert_eq!(d.to, Subsystem::Speech);
            assert_eq!(d.args.get("volume").map(String::as_str), Some("whisper"));
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn beast_threaten_posture_and_oath_not_for_kind() {
    let mut x = facts();
    x.actor.speaks = false;
    assert_eq!(
        decompose(&TFrame::new(TCls::Threaten, p(1), Some(p(2))), &x),
        TPlan::Plan(vec![we_acts::Prim::Posture])
    );
    assert!(judge(&TFrame::new(TCls::Shout, p(1), None), &x).ok());
    assert_eq!(
        judge(&TFrame::new(TCls::Oath, p(1), None), &x)
            .refusal
            .map(|r| r.reason),
        Some(TReason::NotForKind)
    );
}

#[test]
fn judge_body_gates() {
    let mut x = facts();
    x.actor.air = false;
    assert_eq!(
        judge(&TFrame::new(TCls::Request, p(1), Some(p(2))), &x)
            .refusal
            .map(|r| r.reason),
        Some(TReason::NoAir)
    );
    let mut x = facts();
    x.actor.voice = false;
    assert_eq!(
        judge(&TFrame::new(TCls::Sing, p(1), None), &x)
            .refusal
            .map(|r| r.reason),
        Some(TReason::NoVoice)
    );
    let mut x = facts();
    x.actor.mobile = false;
    assert_eq!(
        judge(&TFrame::new(TCls::Bow, p(1), Some(p(2))), &x)
            .refusal
            .map(|r| r.reason),
        Some(TReason::CannotMove)
    );
    let mut x = facts();
    if let Some(r) = x.recipient.as_mut() {
        r.dist_m = 5.0;
    }
    assert_eq!(
        judge(&TFrame::new(TCls::Hug, p(1), Some(p(2))), &x)
            .refusal
            .map(|r| r.reason),
        Some(TReason::TooFar)
    );
}

#[test]
fn exile_without_authority_hollow() {
    let mut x = facts();
    x.authority = Some(false);
    let v = judge(&TFrame::new(TCls::Exile, p(1), Some(p(2))), &x);
    assert!(v.ok() && v.hollow);
    let o = outcome(
        &TFrame::new(TCls::Exile, p(1), Some(p(2))),
        &x,
        &v,
        &TRaw::default(),
    );
    assert_eq!(o.result, "hollow");
    assert!(!o.effects.iter().any(|e| matches!(e, SocEffect::Record(_))));
}

#[test]
fn judge_cost_process_sedentary_and_speech_slower() {
    let x = facts();
    let (s, met, process) = cost(&TFrame::new(TCls::Judge, p(1), Some(p(2))), &x);
    assert!(process && met == Met::Sedentary && s > 0.0);
    let mut y = facts();
    y.actor.speech = Some(0.5);
    assert!(
        cost(&TFrame::new(TCls::Request, p(1), Some(p(2))), &y).0
            > cost(&TFrame::new(TCls::Request, p(1), Some(p(2))), &x).0
    );
}

#[test]
fn insult_heard_vs_noise() {
    let mut x = facts();
    x.audience.push(TWitness {
        id: p(3),
        hears: Some(HearLevel::Words),
        sees: true,
    });
    let f = TFrame::new(TCls::Insult, p(1), Some(p(2)));
    let v = judge(&f, &x);
    assert_eq!(v.quals.first().map(|q| q.kind), Some(Offence::Insulted));
    let o = outcome(&f, &x, &v, &TRaw::default());
    assert_eq!(o.law.first().map(|l| l.kind), Some(Offence::Insulted));
    assert!(o.effects.iter().any(|e| matches!(e, SocEffect::Tie { who: Ent::Actor(w), axis: TieAxis::Grudge, .. } if *w == p(2))));
    assert!(o.effects.iter().any(|e| matches!(e, SocEffect::Tie { who: Ent::Actor(w), axis: TieAxis::Respect, .. } if *w == p(3))));
    let mut y = facts();
    if let Some(r) = y.recipient.as_mut() {
        r.hears = Some(HearLevel::Noise);
    }
    let o = outcome(&f, &y, &judge(&f, &y), &TRaw::default());
    assert_eq!(o.result, "unheard");
    assert!(o.law.is_empty());
}

#[test]
fn marry_agent_pending_then_accept() {
    let mut x = facts();
    if let Some(r) = x.recipient.as_mut() {
        r.agent = true;
    }
    let f = TFrame::new(TCls::Marry, p(1), Some(p(2)));
    let phys = FixedPhysics::degree(Degree::Success);
    let (_, o) = run(&f, &x, &phys, &rc(FAMILY, "marry")).unwrap();
    assert_eq!(o.result, "pending");
    assert!(o.effects.iter().any(|e| matches!(e, SocEffect::Record(r) if r.kind == RecordKind::Proposal && r.proposal == Some(RecordKind::Marriage))));
    // Accept without rite -> betrothal, with rite -> marriage.
    let mut y = TFacts::new(TActor::person(p(2)));
    y.pending = Some(Pending {
        id: 9,
        cls: TCls::Marry,
        proposal: Some(RecordKind::Marriage),
        from: p(1),
        to: p(2),
        topic: None,
        authority: false,
    });
    let fa = TFrame::new(TCls::Accept, p(2), None);
    let o = outcome(&fa, &y, &judge(&fa, &y), &TRaw::default());
    assert!(o
        .effects
        .iter()
        .any(|e| matches!(e, SocEffect::Record(r) if r.kind == RecordKind::Betrothal)));
    y.rite = true;
    let o = outcome(&fa, &y, &judge(&fa, &y), &TRaw::default());
    assert!(o.effects.iter().any(|e| matches!(e, SocEffect::Record(r) if r.kind == RecordKind::Marriage && r.answer_to == Some(9))));
}

#[test]
fn refuse_lawful_order_disobeyed() {
    let mut y = TFacts::new(TActor::person(p(2)));
    y.pending = Some(Pending {
        id: 1,
        cls: TCls::Order,
        proposal: None,
        from: p(1),
        to: p(2),
        topic: None,
        authority: true,
    });
    let f = TFrame::new(TCls::Refuse, p(2), None);
    let o = outcome(&f, &y, &judge(&f, &y), &TRaw::default());
    assert_eq!(o.law.first().map(|l| l.kind), Some(Offence::Disobeyed));
}

#[test]
fn unwanted_kiss() {
    let mut x = facts();
    if let Some(r) = x.recipient.as_mut() {
        r.close = -10;
        r.dist_m = 0.5;
    }
    let f = TFrame::new(TCls::Kiss, p(1), Some(p(2)));
    let phys = FixedPhysics::degree(Degree::Success);
    let (_, o) = run(&f, &x, &phys, &rc(FAMILY, "kiss")).unwrap();
    assert_eq!(o.result, "unwanted");
    assert_eq!(o.law.first().map(|l| l.kind), Some(Offence::Insulted));
    assert_eq!(o.traces.len(), 2);
}

#[test]
fn flatter_deterministic_and_ok() {
    let x = facts();
    let f = TFrame::new(TCls::Flatter, p(1), Some(p(2)));
    let phys = FixedPhysics::degree(Degree::Great);
    let a = run(&f, &x, &phys, &rc(FAMILY, "flatter")).unwrap();
    assert_eq!(a.1.result, "ok");
    assert_eq!(a, run(&f, &x, &phys, &rc(FAMILY, "flatter")).unwrap());
}

#[test]
fn request_with_trust_agreed() {
    let mut x = facts();
    if let Some(r) = x.recipient.as_mut() {
        r.trust = 10;
    }
    let f = TFrame::new(TCls::Request, p(1), Some(p(2)));
    let (_, o) = run(
        &f,
        &x,
        &FixedPhysics::degree(Degree::Success),
        &rc(FAMILY, "request"),
    )
    .unwrap();
    assert_eq!(o.result, "agreed");
}

#[test]
fn snub_on_ignored_greeting() {
    let mut x = facts();
    if let Some(r) = x.recipient.as_mut() {
        r.ignores = true;
    }
    let f = TFrame::new(TCls::Greet, p(1), Some(p(2)));
    let o = outcome(&f, &x, &judge(&f, &x), &TRaw::default());
    assert_eq!(o.result, "snub");
    assert!(o.effects.iter().any(|e| matches!(e, SocEffect::Tie { who: Ent::Actor(w), axis: TieAxis::Respect, delta: -2, .. } if *w == p(1))));
}

#[test]
fn qualify_insult_misdemeanour() {
    let e = LawEvent::new(Offence::Insulted, p(1), Some(Ent::Actor(p(2))));
    assert_eq!(qualify_all(&[e], &[p(3)])[0].step, "misdemeanour");
}

#[test]
fn class_counts() {
    assert_eq!(TCls::ALL.len(), 45);
    assert_eq!(
        TCls::ALL
            .iter()
            .filter(|c| class(**c).delegate.is_some())
            .count(),
        14
    );
}
