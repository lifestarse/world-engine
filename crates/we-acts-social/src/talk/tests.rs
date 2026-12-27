use super::*;
use we_core::id::{PersonId, WorldSeed};

fn p(n: u64) -> ActorId {
    ActorId::Person(PersonId(n))
}

fn facts() -> TFacts {
    let mut x = TFacts::new(TActor::person(p(1)));
    x.recipient = Some(TRecipient::near(p(2)));
    x
}

fn rc(cls: TCls) -> RollCtx {
    RollCtx::new(FAMILY, cls.key(), p(1), None, 1000, 7)
}

/// Only the actor has a sheet.
fn actor_only() -> JudgePhysics {
    JudgePhysics::new(WorldSeed(11)).with_sheet(p(1), 30.0, &[(SkillId::PERSUASION, 60)])
}

/// The act does nothing and reports exactly this gap.
fn assert_gap(cls: TCls, missing: &str) {
    let (_, o) = run(
        &TFrame::new(cls, p(1), Some(p(2))),
        &facts(),
        &actor_only(),
        &rc(cls),
    )
    .unwrap();
    assert_eq!(o.result, "gap", "{cls:?}");
    assert_eq!(o.gaps, vec![Gap::new("sheet", &[missing])], "{cls:?}");
    assert!(
        o.effects.is_empty() && o.law.is_empty() && o.traces.is_empty(),
        "{cls:?}: {o:?}"
    );
}

#[test]
fn persuasion_without_the_recipients_sheet_is_a_gap_not_a_refusal() {
    // Request and Reconcile persuade, Marry and Hire ask for consent.
    for cls in [TCls::Request, TCls::Reconcile, TCls::Marry, TCls::Hire] {
        assert_gap(cls, "persuasion");
        // With both sheets the recipient answers.
        let raw = roll(
            &TFrame::new(cls, p(1), Some(p(2))),
            &facts(),
            &actor_only().with_sheet(p(2), 30.0, &[]),
            &rc(cls),
        );
        assert!(
            raw.agreed.is_some() && raw.gap.is_none(),
            "{cls:?}: {raw:?}"
        );
    }
}

/// The hearer of an oath knows who swore it by the id text, which an observation turns into a handle.
#[test]
fn an_oath_is_known_to_its_hearer_by_the_id_text_of_the_swearer() {
    let (_, o) = run(
        &TFrame::new(TCls::Oath, p(1), Some(p(2))),
        &facts(),
        &actor_only(),
        &rc(TCls::Oath),
    )
    .unwrap();
    let known: Vec<_> = o
        .effects
        .iter()
        .filter_map(|e| {
            if let SocEffect::Known { who, key, .. } = e {
                Some((*who, key.clone()))
            } else {
                None
            }
        })
        .collect();
    assert_eq!(known, vec![(p(2), format!("said.{}.oath", p(1)))], "{o:?}");
    assert!(we_contracts::control::has_id_text(&known[0].1));
}

#[test]
fn opposed_act_without_the_opponents_sheet_is_a_gap_not_a_plain_check() {
    for cls in [TCls::Flatter, TCls::Threaten] {
        assert_gap(cls, "skill");
        // With both sheets the contest is rolled.
        let raw = roll(
            &TFrame::new(cls, p(1), Some(p(2))),
            &facts(),
            &actor_only().with_sheet(p(2), 30.0, &[]),
            &rc(cls),
        );
        assert!(
            raw.degree.is_some() && raw.versus_won.is_some() && raw.gap.is_none(),
            "{cls:?}: {raw:?}"
        );
        // With nobody to oppose it the actor's own check stands.
        let raw = roll(
            &TFrame::new(cls, p(1), None),
            &TFacts::new(TActor::person(p(1))),
            &actor_only(),
            &rc(cls),
        );
        assert!(
            raw.degree.is_some() && raw.versus_won.is_none() && raw.gap.is_none(),
            "{cls:?}: {raw:?}"
        );
    }
}
