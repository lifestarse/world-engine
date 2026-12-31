//! Tests of the seconds a short act takes with the actor's body, wounds, posture and carried things.

use super::*;
use crate::ports::LocalExecutor;
use crate::tests::{oracles, req, with_args, world};
use we_body::types::Wound;
use we_contracts::keys::SpecKey;
use we_contracts::scales::{ItemKind, ItemSize, Posture, WoundKind};
use we_core::id::WoundId;
use we_core::scale::BodyPart;

/// The postman of the shared world (27 years), his hands covered (0) or bare (1).
fn postman(or: &WorldOracles, hand_exposure: f64) -> (WorldState, PersonId) {
    let (mut st, ids) = world(91, or);
    body(&mut st, ids[2]).thermal.hand_exposure = hand_exposure;
    (st, ids[2])
}

fn body(st: &mut WorldState, who: PersonId) -> &mut we_body::body::Body {
    st.people
        .get_mut(who)
        .and_then(|p| p.body.as_mut())
        .expect("body")
}

fn wounded(st: &mut WorldState, who: PersonId, severity: u8) {
    let w = Wound::new(
        WoundId(1),
        BodyPart::LeftLeg,
        WoundKind::Cut,
        severity,
        5.0,
        st.now,
    );
    body(st, who).wounds.push(w);
}

fn thing_in(st: &mut WorldState, who: PersonId, slot: PersonSlot) -> ItemId {
    let (key, me) = (SpecKey::new("knife").expect("key"), ActorId::Person(who));
    st.items.create(
        &mut st.ids,
        ItemKind::Weapon,
        key,
        0.3,
        ItemSize::Small,
        ItemAt::Person { slot, holder: me },
        Some(me),
    )
}

/// Seconds of the act, which has to succeed.
fn seconds(mut st: WorldState, or: &WorldOracles, r: &ActionRequest) -> f64 {
    let (out, ev) = run(&mut st, or, &mut LocalExecutor, r, None);
    assert!(out.done, "{:?}", out.verdict);
    assert!(
        !ev.iter()
            .any(|e| matches!(e, SimEvent::Gap { code } if code.starts_with("sim.action"))),
        "{ev:?}"
    );
    out.cost.seconds
}

#[test]
fn cold_hands_bandage_and_draw_slower() {
    let or = oracles(false);
    for verb in ["bandage", "draw"] {
        // Hands that have lost more than four tenths of their skill dress no wound at all (surgery).
        let numb = if verb == "bandage" { 0.4 } else { 1.0 };
        let [warm, cold] = [0.0, numb].map(|exposure| {
            let (mut st, me) = postman(&or, exposure);
            wounded(&mut st, me, 2);
            if verb == "bandage" {
                let me_a = ActorId::Person(me);
                st.items.create(
                    &mut st.ids,
                    ItemKind::Misc,
                    SpecKey::new("bandage").expect("key"),
                    0.1,
                    ItemSize::Small,
                    ItemAt::Person {
                        slot: PersonSlot::Bag,
                        holder: me_a,
                    },
                    Some(me_a),
                );
            }
            let knife = thing_in(&mut st, me, PersonSlot::Belt);
            let r = if verb == "draw" {
                with_args(req(me, verb), serde_json::json!({ "item": knife }))
            } else {
                req(me, verb)
            };
            seconds(st, &or, &r)
        });
        let table = if verb == "draw" {
            1.0
        } else {
            or.body.cfg.action_s.pressure_bandage
        };
        assert!(warm >= table && warm < 1.5 * table, "{verb}: {warm}");
        assert!(
            cold > 1.5 * warm && cold.is_finite(),
            "{verb}: {warm} -> {cold}"
        );
    }
}

#[test]
fn a_draw_takes_the_time_of_the_slot_the_thing_is_in() {
    let or = oracles(false);
    let from = |slot: PersonSlot| {
        let (mut st, me) = postman(&or, 0.0);
        let knife = thing_in(&mut st, me, slot);
        seconds(
            st,
            &or,
            &with_args(req(me, "draw"), serde_json::json!({ "item": knife })),
        )
    };
    let (belt, bag) = (from(PersonSlot::Belt), from(PersonSlot::Bag));
    // whole milliseconds
    assert!((bag - 8.0 * belt).abs() < 0.01, "{belt}, {bag}");
    // a thing in no carry slot has no time: that is told
    let (mut st, me) = postman(&or, 0.0);
    let worn = thing_in(&mut st, me, PersonSlot::Worn);
    let (out, ev) = run(
        &mut st,
        &or,
        &mut LocalExecutor,
        &with_args(req(me, "draw"), serde_json::json!({ "item": worn })),
        None,
    );
    assert!(out.done && out.cost.seconds == 0.0, "{out:?}");
    assert!(
        ev.iter().any(
            |e| matches!(e, SimEvent::Gap { code } if code.starts_with("sim.action.no_seconds"))
        ),
        "{ev:?}"
    );
}

/// Who lies takes time to stand up, who does not needs none, and who has no leg to stand on stays down.
#[test]
fn who_cannot_rise_stays_down() {
    let or = oracles(false);
    let lying = |severity: Option<u8>| {
        let (mut st, me) = postman(&or, 0.0);
        body(&mut st, me).posture = Posture::LieDown;
        if let Some(s) = severity {
            wounded(&mut st, me, s);
        }
        (st, me)
    };
    let (st, me) = lying(None);
    assert!(seconds(st, &or, &req(me, "stand")) > 0.0);
    // laid down by an act of the world
    let (mut st, me) = postman(&or, 0.0);
    assert!(
        run(&mut st, &or, &mut LocalExecutor, &req(me, "lie_down"), None)
            .0
            .done
    );
    assert!(seconds(st, &or, &req(me, "stand")) > 0.0);
    let (st, me) = postman(&or, 0.0);
    assert_eq!(seconds(st, &or, &req(me, "stand")), 0.0);
    let (mut st, me) = lying(Some(5));
    let (out, _) = run(&mut st, &or, &mut LocalExecutor, &req(me, "stand"), None);
    assert!(!out.done && out.effects.is_empty(), "{out:?}");
    assert_eq!(
        out.verdict.reason.as_ref().map(|c| c.as_str()),
        Some("body.impossible")
    );
    assert_eq!(
        st.people
            .get(me)
            .and_then(|p| p.body.as_ref())
            .map(|b| b.posture),
        Some(Posture::LieDown)
    );
}

#[test]
fn a_person_without_a_body_takes_the_time_of_the_reference_body() {
    let or = oracles(false);
    let (mut st, me) = postman(&or, 1.0);
    let r = req(me, "take");
    let own = person_seconds(&st, &or, me, &r, "take", st.now).expect("a known key");
    st.people.get_mut(me).expect("postman").body = None;
    let reference = person_seconds(&st, &or, me, &r, "take", st.now);
    assert_eq!(reference, Some(or.body.cfg.action_s.take));
    assert!(
        own > or.body.cfg.action_s.take,
        "cold hands of his own: {own}"
    );
    assert_eq!(
        person_seconds(&st, &or, me, &r, "no_such_key", st.now),
        None
    );
}
