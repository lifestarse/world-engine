use super::*;
use we_core::id::{ItemId, PersonId};

fn p(n: u64) -> ActorId {
    ActorId::Person(PersonId(n))
}

/// The hand-over and owner rows of a dice game of person 1 with 'partners', person 2 the opponent, for a
/// stake of 'owner'.
fn stake_rows(partners: &[ActorId], owner: Option<ActorId>, won: bool) -> Vec<SocEffect> {
    let stake = Ent::Item(ItemId(4));
    let mut f = PafFrame::new("dice", p(1));
    f.recipient = Some(p(2));
    f.material = Some(stake.clone());
    let mut x = PafFacts {
        partners: Some(partners.to_vec()),
        ..PafFacts::default()
    };
    x.owners.extend(owner.map(|o| (stake, o)));
    let phys = FixedPhysics {
        versus_won: Some(won),
        ..FixedPhysics::degree(Degree::Success)
    };
    let r = resolve(
        &f,
        &x,
        &phys,
        &RollCtx::new(FAMILY, "dice", p(1), None, 1000, 7),
    );
    assert_eq!(
        r.grade,
        Some(if won { Grade::Win } else { Grade::Lose }),
        "{r:?}"
    );
    r.effects
        .into_iter()
        .filter(|e| matches!(e, SocEffect::Item { .. } | SocEffect::Owner { .. }))
        .collect()
}

fn handed(to: ActorId) -> SocEffect {
    SocEffect::Item {
        item: Ent::Item(ItemId(4)),
        from: None,
        to: Ent::Actor(to),
        slot: Some("hand".into()),
    }
}

#[test]
fn a_stake_is_handed_to_the_winner_with_its_ownership() {
    for (won, winner) in [(true, p(1)), (false, p(2))] {
        let owned = SocEffect::Owner {
            item: Ent::Item(ItemId(4)),
            to: Some(winner),
        };
        for owner in [None, Some(p(1)), Some(p(2))] {
            assert_eq!(
                stake_rows(&[p(2)], owner, won),
                [handed(winner), owned.clone()],
                "won={won} owner={owner:?}"
            );
        }
    }
}

#[test]
fn a_stake_of_any_partner_becomes_the_winners() {
    // Person 3 plays too, though the roll is against person 2: what he staked is his to lose.
    for (won, winner) in [(true, p(1)), (false, p(2))] {
        let owned = SocEffect::Owner {
            item: Ent::Item(ItemId(4)),
            to: Some(winner),
        };
        assert_eq!(
            stake_rows(&[p(2), p(3)], Some(p(3)), won),
            [handed(winner), owned],
            "won={won}"
        );
    }
}

#[test]
fn a_stake_of_a_third_person_keeps_its_owner() {
    for (won, winner) in [(true, p(1)), (false, p(2))] {
        assert_eq!(
            stake_rows(&[p(2)], Some(p(3)), won),
            [handed(winner)],
            "won={won}"
        );
    }
}

#[test]
fn every_trace_of_the_catalogue_has_a_row_and_an_unknown_one_has_no_life() {
    for c in catalogue() {
        for t in c.traces.iter().chain(
            c.variants
                .values()
                .filter_map(|v| v.traces.as_ref())
                .flatten(),
        ) {
            assert!(trace_life_min(t).is_ok(), "{}: {t}", c.name);
        }
    }
    assert_eq!(trace_life_min("smoke_smell"), Ok(360.0));
    let e = trace_life_min("smoke_smel").unwrap_err();
    assert!(e.contains("smoke_smel"), "{e}");
}

#[test]
fn a_trace_row_with_an_unknown_base_or_sense_does_not_parse() {
    let row = |base: &str, sense: &str| {
        serde_json::from_str::<TraceDef>(&format!(r#"{{"base":"{base}","sense":"{sense}"}}"#))
    };
    assert_eq!(
        row("debris", "see").unwrap(),
        TraceDef {
            base: TraceBase::Debris,
            sense: TraceSense::See
        }
    );
    assert!(row("debris", "hear").is_err());
    assert!(row("rubble", "see").is_err());
}
