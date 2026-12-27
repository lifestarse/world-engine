use super::*;
use we_core::id::{ItemId, PersonId, PlaceId};

fn item(n: u64, spec: &str) -> ElItem {
    ElItem::of(EntityId::Item(ItemId(n)), spec, None, 1.0)
}

/// At a place of this kind, by a lit fire, with a flint and these things in the hands.
fn at(kind: &str, held: Vec<ElItem>) -> ElFacts {
    let mut f = ElFacts::human(ActorId::Person(PersonId(1)));
    let here = EntityId::Place(PlaceId(4));
    f.at = Some(here.clone());
    f.materials = ElFacts::place_materials(kind, None, false);
    f.fires.push(ElFire {
        id: here,
        lit: true,
        smoulder: false,
        dist_m: Some(0.0),
    });
    f.held = held;
    f.held.push(item(9, "flint_steel"));
    f
}

/// Whether the act has fuel at hand, and the code of its refusal.
fn fuel(fr: &ElFrame, f: &ElFacts) -> (bool, Option<String>) {
    (
        fuel_at_hand(&data().classes[&fr.class], &bind(fr, f), f),
        judge(fr, f).err().map(|r| r.code),
    )
}

/// The grass of a field and the branches of a forest allow the act (s12 3.5.2) but are not at hand, so a
/// world whose places give no fuel can tell the two apart.
#[test]
fn the_fuel_of_the_place_is_not_fuel_at_hand() {
    let (kindle, feed) = (ElFrame::new("kindle"), ElFrame::new("feed"));
    for kind in ["field", "forest"] {
        for fr in [&kindle, &feed] {
            assert_eq!(
                fuel(fr, &at(kind, vec![])),
                (false, None),
                "{} {kind}",
                fr.class
            );
            assert_eq!(
                fuel(fr, &at(kind, vec![item(1, "firewood")])),
                (true, None),
                "{} {kind}",
                fr.class
            );
        }
    }
    // The stack that lies ready is lit, and is not fed to the fire.
    let mut laid = at("field", vec![]);
    laid.laid_fuel = true;
    assert_eq!(
        (fuel(&kindle, &laid).0, fuel(&feed, &laid).0),
        (true, false)
    );
    // A torch is its own fuel only when it is the thing named.
    let torch = at("field", vec![item(2, "torch")]);
    let mut named = kindle.clone();
    named
        .roles
        .insert("patient".into(), EntityId::Item(ItemId(2)));
    assert_eq!(
        (fuel(&named, &torch).0, fuel(&kindle, &torch).0),
        (true, false)
    );
}

/// What is worn is not burnt: neither 'bind' nor a port takes it, so it does not meet the need.
#[test]
fn what_is_worn_is_no_fuel() {
    let worn = || {
        vec![ElItem {
            worn: true,
            ..item(1, "paper")
        }]
    };
    for class in ["kindle", "feed"] {
        let fr = ElFrame::new(class);
        assert_eq!(
            fuel(&fr, &at("yard", worn())),
            (false, Some("no_fuel".into())),
            "{class}"
        );
        assert_eq!(
            fuel(&fr, &at("yard", vec![item(1, "paper")])),
            (true, None),
            "{class}"
        );
    }
}
