//! Pass-4 tests: hazard wounds land on the scene sheet once (w2 3.6 [NEW]) and invalid wounds are skipped.

use crate::fixtures::*;
use crate::hazards;
use crate::ids::{ActionId, Target};
use we_contracts::effect::WoundSpec;
use we_contracts::scales::WoundKind;
use we_core::scale::BodyPart;

fn reg() -> &'static crate::registry::LinkRegistry {
    crate::registry::standard()
}
fn offered(s: &crate::scene::Scene, a: we_core::id::ActorId, action: ActionId) -> Vec<Target> {
    reg().offers(s, a).into_iter().filter(|r| r.action == action).map(|r| r.target).collect()
}

fn spec(sev: u8, bleed: f64) -> WoundSpec {
    WoundSpec { id: None, part: Some(BodyPart::Chest), kind: WoundKind::Blunt, severity: sev, bleed_ml_min: bleed, dirty_water: false }
}

#[test]
fn a_hazard_wound_lands_on_the_sheet_once_and_can_be_pressed() {
    let mut s = scene("hz-wound");
    let a = add(&mut s, 1, 5.0, 5.0);
    assert!(offered(&s, a, ActionId::PressWound).is_empty());
    assert!(hazards::put_wound(&mut s, a, "quake.d0.0", 0, &spec(3, 40.0)));
    assert!(!hazards::put_wound(&mut s, a, "quake.d0.0", 0, &spec(3, 40.0)), "same harm, same id: not doubled");
    assert!(hazards::put_wound(&mut s, a, "quake.d0.0", 1, &spec(2, 0.0)));
    let x = s.actor(a).unwrap();
    assert_eq!(x.sheet.wounds.len(), 2);
    assert_eq!(x.sheet.wounds[0].id, hazards::hazard_wound_id(a, "quake.d0.0", 0));
    assert_eq!(x.sheet.wounds[0].bleed_ml_min, 40.0);
    assert_ne!(hazards::hazard_wound_id(a, "quake.d0.0", 0), hazards::hazard_wound_id(a, "quake.d0.0", 1));
    assert_eq!(offered(&s, a, ActionId::PressWound), vec![Target::Myself]);
}

#[test]
fn an_invalid_hazard_wound_is_skipped_with_a_gap() {
    let mut s = scene("hz-bad");
    let a = add(&mut s, 1, 5.0, 5.0);
    assert!(!hazards::put_wound(&mut s, a, "flood.d0.0", 0, &spec(9, 1.0)));
    assert!(!hazards::put_wound(&mut s, a, "flood.d0.0", 1, &spec(2, f64::NAN)));
    assert!(!hazards::put_wound(&mut s, a, "flood.d0.0", 2, &spec(2, -1.0)));
    assert!(s.actor(a).unwrap().sheet.wounds.is_empty());
    assert_eq!(s.diag.iter().filter(|d| d.code == "hazards.wound_invalid").count(), 1, "one gap per event");
}
