use super::*;
use crate::family::SocialFamily;
use crate::staging::*;
use crate::talk::*;
use std::collections::BTreeMap;
use we_acts::{ActFamily, ActRuling, Facts, Plan};
use we_contracts::acts::{ActFrame, EntityFacts};
use we_contracts::keys::ClassId;
use we_contracts::scales::{EntityKind, FrameSource, RefuseReason};

fn facts(me: ActorId) -> Facts {
    we_acts::human_facts().with_entity(
        Ent::Actor(me),
        EntityFacts {
            kind: EntityKind::Myself,
            words: vec![],
            props: vec![],
            reach: true,
            held: false,
            mass_kg: None,
            owner: None,
            state: None,
            mine: true,
            item_kind: None,
        },
    )
}
fn plan(cls: &str) -> Plan {
    Plan {
        frame: ActFrame {
            cls: ClassId::new(cls).unwrap(),
            lemma: None,
            roles: BTreeMap::new(),
            unbound: vec![],
            source: FrameSource::Menu,
        },
        steps: vec![],
    }
}
fn insult_staged() -> Staged {
    let mut x = TFacts::new(TActor::person(p(1)));
    x.recipient = Some(TRecipient::near(p(2)));
    Staged::Talk {
        f: TFrame::new(TCls::Insult, p(1), Some(p(2))),
        x,
        roll: rc("talk", "insult"),
    }
}

#[test]
fn stage_checks_family_and_class() {
    let talk = SocialFamily::talk().unwrap();
    let motion = SocialFamily::motion().unwrap();
    assert!(motion.stage(insult_staged()).is_err());
    let c = talk.stage(insult_staged()).unwrap();
    assert_eq!(c.as_str(), "talk_society.insult");
    assert!(talk.staged(p(1), &c).is_some());
    assert!(talk.unstage(p(1), &c).is_some());
    assert!(talk.staged(p(1), &c).is_none());
}

#[test]
fn staged_talk_runs_typed_engine_in_outcome_hook() {
    let fam = SocialFamily::talk().unwrap();
    let c = fam.stage(insult_staged()).unwrap();
    let pl = plan(c.as_str());
    let fx = facts(p(1));
    // Typed price replaces the class-table price.
    let (want_s, _, _) = crate::talk::cost(&TFrame::new(TCls::Insult, p(1), Some(p(2))), &{
        let mut x = TFacts::new(TActor::person(p(1)));
        x.recipient = Some(TRecipient::near(p(2)));
        x
    });
    assert!((fam.cost_extra(&pl, &fx, 999.0) - want_s).abs() < 1e-9);
    assert!(fam.met_extra(&pl, &fx, None).is_some());
    // Allowed by the typed judge.
    let r = fam.judge_extra(&pl, &fx, &ActRuling::allow()).unwrap();
    assert!(r.ok);
    let mut out = Vec::new();
    fam.outcome_extra(&pl, Degree::Success, &fx, p(1), 1, &mut out);
    let run = fam.take_outcome(p(1), &c).expect("typed run kept");
    let o = run.outcome.expect("outcome");
    assert!(
        o.effects.iter().any(|e| matches!(
            e,
            SocEffect::Tie {
                axis: TieAxis::Grudge,
                ..
            }
        )),
        "{o:?}"
    );
    assert!(o
        .law
        .iter()
        .any(|l| l.kind.kind() == we_contracts::effect::OffenceKind::Insulted));
    // Staged facts are consumed, the run is taken once.
    assert!(fam.staged(p(1), &c).is_none());
    assert!(fam.take_outcome(p(1), &c).is_none());
    // Determinism: the same staging and degree give the same typed run.
    let a = insult_staged().run_at(Degree::Success);
    let b = insult_staged().run_at(Degree::Success);
    assert_eq!(a, b);
}

#[test]
fn staged_motion_refusal_replaces_core_ruling() {
    use crate::motion::*;
    let fam = SocialFamily::motion().unwrap();
    let mut zone = PEnt::new(EntKind::Zone, Ent::Item(ItemId(1))).at(10.0);
    zone.depth_m = Some(2.0);
    zone.flow_ms = Some(0.2);
    zone.crossing_m = Some(20.0);
    let x = MFacts::new(MActor::human(p(1))).with(zone);
    let s = Staged::Motion {
        f: MFrame::new(MCls::Ford, p(1)).dest(Ent::Item(ItemId(1))),
        x,
        roll: rc("motion", "ford"),
    };
    let want = s.refusal().expect("too deep");
    assert_eq!(want.key, "too_deep");
    let c = fam.stage(s).unwrap();
    let r = fam
        .judge_extra(&plan(c.as_str()), &facts(p(1)), &ActRuling::allow())
        .unwrap();
    assert!(!r.ok);
    assert_eq!(r.reason, Some(want.coarse));
    assert_ne!(r.reason, Some(RefuseReason::Unclear));
    // An unstaged actor keeps the class-table adapter (allowed for a human).
    let r2 = fam
        .judge_extra(&plan(c.as_str()), &facts(p(7)), &ActRuling::allow())
        .unwrap();
    assert!(r2.ok);
}

#[test]
fn generic_traces_name_the_actor() {
    // C5, ACTS-2: the hook is told the actor, so with no Myself entity and no core effect the trace
    // still names him (it used to name person 0). REQ-TRACEKEY: the class's exact key survives.
    use we_acts::ActEffect;
    let fam = SocialFamily::talk().unwrap();
    let pl = plan("talk_society.hug");
    let keys: Vec<&str> = fam
        .meta(&pl.frame.cls)
        .unwrap()
        .traces
        .iter()
        .map(|(k, _)| k.as_str())
        .collect();
    assert_eq!(keys, vec!["scent_transfer"]);
    let bare = we_acts::human_facts();
    let mut out = Vec::new();
    fam.outcome_extra(&pl, Degree::Success, &bare, p(7), 1, &mut out);
    assert!(
        matches!(out.as_slice(), [ActEffect::Trace { by, key, .. }] if *by == p(7) && key.as_str() == "scent_transfer"),
        "{out:?}"
    );
    let mut out = Vec::new();
    fam.outcome_extra(&pl, Degree::Success, &facts(p(3)), p(3), 1, &mut out);
    assert!(
        out.iter()
            .any(|e| matches!(e, ActEffect::Trace { by, .. } if *by == p(3))),
        "{out:?}"
    );
    assert!(
        !out.iter()
            .any(|e| matches!(e, ActEffect::Trace { by, .. } if *by == p(0))),
        "{out:?}"
    );
}

#[test]
fn hooks_without_an_actor_find_no_staging() {
    // C5: a frame that names no actor used to read person 0's staged act.
    use crate::motion::*;
    let fam = SocialFamily::motion().unwrap();
    let mut zone = PEnt::new(EntKind::Zone, Ent::Item(ItemId(1))).at(10.0);
    zone.depth_m = Some(2.0);
    zone.flow_ms = Some(0.2);
    zone.crossing_m = Some(20.0);
    let x = MFacts::new(MActor::human(p(0))).with(zone);
    let s = Staged::Motion {
        f: MFrame::new(MCls::Ford, p(0)).dest(Ent::Item(ItemId(1))),
        x,
        roll: rc("motion", "ford"),
    };
    assert!(s.refusal().is_some());
    let c = fam.stage(s).unwrap();
    let r = fam
        .judge_extra(
            &plan(c.as_str()),
            &we_acts::human_facts(),
            &ActRuling::allow(),
        )
        .unwrap();
    assert!(r.ok, "{r:?}");
    assert!(fam.staged(p(0), &c).is_some());
}

#[test]
fn lower_act_maps_expressible_rows() {
    use we_acts::ActEffect;
    assert!(matches!(
        crate::family::lower_act(&SocEffect::Known {
            who: p(1),
            key: format!("item:{}", Ent::Item(ItemId(2)).fact_word()),
            vals: Vals::new()
        }),
        Some(ActEffect::Learn { .. })
    ));
    // A heard fact has a teller, which 'Learn' cannot name: it stays in the typed outcome.
    assert!(crate::family::lower_act(&SocEffect::Known {
        who: p(1),
        key: format!("said.{}.oath", p(2)),
        vals: Vals::new()
    })
    .is_none());
    assert!(matches!(
        crate::family::lower_act(&SocEffect::State {
            who: Ent::Item(ItemId(2)),
            key: "broken".into(),
            on: true,
            vals: Vals::new()
        }),
        Some(ActEffect::StateChange { .. })
    ));
    assert!(crate::family::lower_act(&SocEffect::Time {
        who: p(1),
        seconds: 3.0
    })
    .is_none());
}
