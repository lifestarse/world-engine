use super::*;
use crate::state::{PersonInit, SiteState};
use we_contracts::effect::WoundSpec;
use we_contracts::keys::WoundId;
use we_contracts::scales::{AidKind, WoundKind};
use we_core::id::{CellId, SiteId, WorldSeed};
use we_core::scale::{BodyPart, Degree};

/// A world of one person with one bleeding cut of severity 3 on `part`: the state, the patient, the wound.
fn wounded(or: &WorldOracles, part: BodyPart) -> (WorldState, PersonId, WoundId) {
    let now = Instant::at_minute(10_000);
    let site = SiteId {
        cell: CellId(9),
        nth: 1,
    };
    let mut st = WorldState::new(WorldSeed(21), now);
    st.add_site(SiteState::new(site, 45.0, 10.0, now));
    let mut init = PersonInit::new("patient".to_string(), site);
    init.age = Some(30.0);
    let pid = st.add_person(or, init).expect("person").0;
    let cut = WoundSpec {
        id: None,
        part: Some(part),
        kind: WoundKind::Cut,
        severity: 3,
        bleed_ml_min: 60.0,
        dirty_water: false,
    };
    apply_effects(
        &mut st,
        or,
        &[Effect::Wound {
            who: ActorId::Person(pid),
            wound: cut,
        }],
        None,
        now,
    )
    .expect("wound");
    let wounds = &st
        .people
        .get(pid)
        .and_then(|p| p.body.as_ref())
        .expect("body")
        .wounds;
    assert_eq!(wounds.len(), 1);
    let id = wounds[0].id;
    (st, pid, id)
}

fn bleed(st: &WorldState, pid: PersonId) -> f64 {
    st.people
        .get(pid)
        .and_then(|p| p.body.as_ref())
        .expect("body")
        .wounds[0]
        .bleed_ml_min
}

/// REQ-BODY-10: the factor is the one of the rolled degree, not of a plain success or failure.
#[test]
fn a_bandage_leaves_the_share_of_its_degree() {
    let or = WorldOracles::bare();
    for (degree, share) in [(Degree::Great, 0.2), (Degree::Failure, 0.7)] {
        let (mut st, pid, wound) = wounded(&or, BodyPart::LeftArm);
        let before = bleed(&st, pid);
        assert!(before > 0.0);
        let aid = Effect::Aid {
            who: ActorId::Person(pid),
            wound,
            kind: AidKind::Bandage,
            degree,
        };
        let at = st.now;
        let ev = apply_effects(&mut st, &or, std::slice::from_ref(&aid), None, at).expect("aid");
        assert_eq!(
            ev,
            vec![SimEvent::Applied {
                owner: "body".to_string(),
                effect: Box::new(aid)
            }]
        );
        assert!(
            (bleed(&st, pid) - share * before).abs() < 1e-9,
            "{degree:?}: {before} -> {}",
            bleed(&st, pid)
        );
    }
}

/// REQ-BODY-10: a fight strikes and bandages in one batch, and names the new wound by its own id. The
/// body keeps the wound under that id, so the bandage reaches it and not an older wound.
#[test]
fn a_bandage_reaches_a_wound_of_the_same_batch() {
    let or = WorldOracles::bare();
    let (mut st, pid, old) = wounded(&or, BodyPart::LeftArm);
    let old_bleed = bleed(&st, pid);
    let who = ActorId::Person(pid);
    let new = WoundId(0x1234_5678_9abc);
    let cut = WoundSpec {
        id: Some(new),
        part: Some(BodyPart::RightLeg),
        kind: WoundKind::Cut,
        severity: 3,
        bleed_ml_min: 90.0,
        dirty_water: false,
    };
    let aid = Effect::Aid {
        who,
        wound: new,
        kind: AidKind::Bandage,
        degree: Degree::Success,
    };
    let at = st.now;
    let ev = apply_effects(
        &mut st,
        &or,
        &[Effect::Wound { who, wound: cut }, aid.clone()],
        None,
        at,
    )
    .expect("batch");
    assert_eq!(
        ev,
        vec![SimEvent::Applied {
            owner: "body".to_string(),
            effect: Box::new(aid)
        }]
    );
    let wounds = &st
        .people
        .get(pid)
        .and_then(|p| p.body.as_ref())
        .expect("body")
        .wounds;
    let rates: Vec<(WoundId, f64)> = wounds.iter().map(|w| (w.id, w.bleed_ml_min)).collect();
    let factor = we_body::bleeding::bandage_bleed_factor(3, Degree::Success);
    assert!(factor < 1.0);
    assert_eq!(rates, vec![(old, old_bleed), (new, 90.0 * factor)]);
}

/// A wound with an id keeps it, whatever its kind; one without gets an id no wound of the body has, also
/// after an older wound left the list.
#[test]
fn a_new_wound_never_replaces_another() {
    let or = WorldOracles::bare();
    let (mut st, pid, first) = wounded(&or, BodyPart::LeftArm);
    let at = st.now;
    let deal = |st: &mut WorldState, id: Option<WoundId>, kind: WoundKind| {
        let wound = WoundSpec {
            id,
            part: Some(BodyPart::RightLeg),
            kind,
            severity: 2,
            bleed_ml_min: 0.0,
            dirty_water: false,
        };
        apply_effects(
            st,
            &or,
            &[Effect::Wound {
                who: ActorId::Person(pid),
                wound,
            }],
            None,
            at,
        )
        .expect("wound");
    };
    deal(&mut st, None, WoundKind::Cut);
    st.people
        .get_mut(pid)
        .and_then(|p| p.body.as_mut())
        .expect("body")
        .wounds
        .retain(|w| w.id != first);
    deal(&mut st, None, WoundKind::Cut);
    deal(&mut st, None, WoundKind::Burn);
    deal(&mut st, Some(WoundId(900)), WoundKind::Burn);
    deal(&mut st, Some(WoundId(901)), WoundKind::Cut);
    let ids: Vec<WoundId> = st
        .people
        .get(pid)
        .and_then(|p| p.body.as_ref())
        .expect("body")
        .wounds
        .iter()
        .map(|w| w.id)
        .collect();
    assert_eq!(ids.len(), 5, "{ids:?}");
    assert_eq!(ids[3..], [WoundId(900), WoundId(901)]);
    assert_eq!(
        ids.iter().collect::<std::collections::BTreeSet<_>>().len(),
        5,
        "{ids:?}"
    );
}

/// An aid the body refuses changes nothing, is not reported as applied and is a gap.
#[test]
fn an_aid_the_body_refuses_is_not_applied() {
    let or = WorldOracles::bare();
    let (mut st, pid, chest) = wounded(&or, BodyPart::Chest);
    let before = st
        .people
        .get(pid)
        .and_then(|p| p.body.clone())
        .expect("body");
    let at = st.now;
    let who = ActorId::Person(pid);
    for (wound, kind) in [
        (chest, AidKind::Tourniquet),
        (WoundId(chest.0 + 1), AidKind::Bandage),
    ] {
        let aid = Effect::Aid {
            who,
            wound,
            kind,
            degree: Degree::Success,
        };
        let ev = apply_effects(&mut st, &or, std::slice::from_ref(&aid), None, at).expect("batch");
        let gap = SimEvent::Gap {
            code: format!("sim.effects.aid:{pid:?}:{wound:?}:{}", kind.key()),
        };
        assert_eq!(
            ev,
            vec![
                SimEvent::Routed {
                    owner: "body".to_string(),
                    effect: Box::new(aid)
                },
                gap
            ]
        );
    }
    let after = st
        .people
        .get(pid)
        .and_then(|p| p.body.as_ref())
        .expect("body");
    assert_eq!(
        serde_json::to_string(after).expect("json"),
        serde_json::to_string(&before).expect("json")
    );
}
