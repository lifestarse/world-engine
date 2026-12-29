//! Items and exchange ports (w2 3.5, link_items_acts): items.act, items.props, exchange.transfer,
//! law.qualify.

use crate::error::LinkResult;
use crate::ids::{LinkId, PortFail, PortId, Target};
use crate::registry::{LawCase, Link, PortCall, PortFn, PortReply};
use crate::scene::{Scene, SceneItem};
use we_contracts::effect::{Effect, Party, Taken};
use we_contracts::items::ItemAt;
use we_contracts::keys::ItemId;
use we_contracts::scales::{ItemState, PersonSlot};
use we_core::id::ActorId;
use we_core::units::Money;

/// Item verbs of the core primitives (grasp -> pick_up, release / place -> put, transfer -> give, ...).
pub fn item_verb(prim: &str) -> Option<&'static str> {
    Some(match prim {
        "grasp" => "pick_up",
        "release" | "place" => "put",
        "transfer_possession" => "give",
        "throw" => "throw",
        "wear" => "wear",
        "doff" => "take_off",
        "search" => "search",
        "hide" => "hide",
        "stow" => "stow",
        _ => return None,
    })
}

fn party(a: ActorId) -> Party {
    match a.person() {
        Some(p) => Party::Person(p),
        None => Party::World,
    }
}

/// Moves an item to a slot, or to none (on the ground). The worn flag follows the slot, as in
/// `SceneItem::from_item`: an item is worn exactly while it is in the Worn slot.
fn set_slot(x: &mut SceneItem, slot: Option<PersonSlot>) {
    x.slot = slot;
    x.worn = slot == Some(PersonSlot::Worn);
}

fn unhand(s: &mut Scene, a: ActorId, i: ItemId) {
    if let Some(x) = s.actor_mut(a) {
        for h in x.hands.iter_mut() {
            if *h == Some(i) {
                *h = None;
            }
        }
    }
}

/// items.act: a core primitive mapped to an item verb; the registry change is made here and mirrored as
/// effects (the economy counters are re-synced from the registry by the world layer).
fn port_act(s: &mut Scene, a: ActorId, c: &PortCall) -> PortReply {
    let prim = match &c.primitive {
        crate::registry::Primitive::Prim(p) => p.as_str(),
        _ => c.method.as_deref().unwrap_or(""),
    };
    let Some(verb) = item_verb(prim) else {
        return PortReply::fail(PortFail::NoVerb);
    };
    let Some(i) = c.patient.item() else {
        return PortReply::fail(PortFail::NoItem);
    };
    let Some(it) = s.items.get(&i).cloned() else {
        return PortReply::fail(PortFail::NoItem);
    };
    let me = s.pos(a);
    match verb {
        "pick_up" => {
            if it.holder.is_some() && it.holder != Some(a) {
                return PortReply::fail(PortFail::NoReach);
            }
            if it.holder.is_none()
                && !me
                    .zip(it.at)
                    .is_some_and(|(p, q)| p.dist(q) <= crate::geom::FIST_REACH_M + 0.5)
            {
                return PortReply::fail(PortFail::NoReach);
            }
            if !s.take_in_hands(a, i) {
                return PortReply::fail(PortFail::NoBody);
            }
            if let Some(x) = s.items.get_mut(&i) {
                x.holder = Some(a);
                set_slot(x, Some(PersonSlot::Hand));
                x.at = None;
            }
        }
        "put" | "throw" => {
            if it.holder != Some(a) {
                return PortReply::fail(PortFail::NoItem);
            }
            unhand(s, a, i);
            let at = if verb == "throw" {
                me.map(|p| {
                    crate::geom::clamp_arena(we_core::geo::Xy::new(p.x + 5.0, p.y), s.side_m)
                })
            } else {
                me
            };
            if let Some(x) = s.items.get_mut(&i) {
                x.holder = None;
                set_slot(x, None);
                x.at = at;
            }
            s.effects.push(Effect::ItemMoved {
                item: i,
                to: ItemAt::Place {
                    slot: we_contracts::scales::PlaceSlot::Place,
                    holder: s.place,
                    pos: at,
                },
            });
        }
        "give" => {
            let Some(to) = c.recipient.actor() else {
                return PortFail::NoReach.into();
            };
            if it.holder != Some(a) {
                return PortReply::fail(PortFail::NoItem);
            }
            // The taking hands are counted before anything moves: a refused give changes nothing. A hand that
            // already holds the item counts (giving to oneself).
            let hands = s.actor(to).map_or(0, |x| {
                x.hands
                    .iter()
                    .filter(|h| h.is_none_or(|held| held == i))
                    .count()
            });
            if hands < usize::from(it.grips.max(1)) {
                return PortReply::fail(PortFail::NoBody);
            }
            if to != a {
                unhand(s, a, i);
            }
            if !s.take_in_hands(to, i) {
                return PortReply::fail(PortFail::NoBody);
            }
            if let Some(x) = s.items.get_mut(&i) {
                x.holder = Some(to);
                set_slot(x, Some(PersonSlot::Hand));
            }
            // The thing itself changes hands, so no counter moves here. Only what is his own he gives away.
            s.effects.push(Effect::ItemMoved {
                item: i,
                to: ItemAt::Person {
                    slot: PersonSlot::Hand,
                    holder: to,
                },
            });
            if it.owner == Some(a) {
                if let Some(x) = s.items.get_mut(&i) {
                    x.owner = Some(to);
                }
                s.effects.push(Effect::ItemOwner {
                    item: i,
                    to: Some(to),
                });
            }
        }
        "wear" => {
            if let Some(x) = s.items.get_mut(&i) {
                set_slot(x, Some(PersonSlot::Worn));
            }
            unhand(s, a, i);
        }
        "take_off" => {
            if !s.take_in_hands(a, i) {
                return PortReply::fail(PortFail::NoBody);
            }
            if let Some(x) = s.items.get_mut(&i) {
                set_slot(x, Some(PersonSlot::Hand));
            }
        }
        "stow" => {
            let Some(to) = crate::touch::stow_to(s, i) else {
                return PortReply::fail(PortFail::NoBody);
            };
            unhand(s, a, i);
            if let Some(x) = s.items.get_mut(&i) {
                set_slot(x, Some(to));
            }
        }
        "hide" | "search" => {}
        _ => return PortReply::fail(PortFail::NoVerb),
    }
    PortReply::done()
}

impl From<PortFail> for PortReply {
    fn from(f: PortFail) -> PortReply {
        PortReply::fail(f)
    }
}

/// items.props: kind, mass, size, state, owner, slot, capacity, lumen, burn time, length (numbers only).
fn port_props(s: &mut Scene, _a: ActorId, c: &PortCall) -> PortReply {
    let Some(i) = c.patient.item() else {
        return PortReply::fail(PortFail::NoItem);
    };
    let Some(it) = s.items.get(&i) else {
        return PortReply::fail(PortFail::NoItem);
    };
    let mut r = PortReply::done()
        .with("mass_kg", it.mass_kg)
        .with("kind", it.kind.index() as f64)
        .with("state", it.state.index() as f64)
        .with("water_units", f64::from(it.water_units))
        .with("held", if it.holder.is_some() { 1.0 } else { 0.0 });
    for (k, v) in [
        ("cap_kg", it.cap_l),
        ("lumen", it.lumen),
        ("burn_min", it.burn_min),
        ("length_m", it.length_m),
    ] {
        if let Some(v) = v {
            r = r.with(k, v);
        }
    }
    if let Some(sl) = it.slot {
        r = r.with("slot", sl.index() as f64);
    }
    r
}

/// exchange.transfer: giver = the source if present else the actor; "money" moves cash; amount default 1.
fn port_transfer(s: &mut Scene, a: ActorId, c: &PortCall) -> PortReply {
    let giver = c.source.actor().unwrap_or(a);
    let Some(taker) = c
        .recipient
        .actor()
        .or(if giver != a { Some(a) } else { None })
    else {
        return PortReply::fail(PortFail::Transfer("no recipient".into()));
    };
    if s.pos(giver).is_none() || s.pos(taker).is_none() {
        return PortReply::fail(PortFail::Transfer("not present".into()));
    }
    let amount = c.amount.unwrap_or(1.0).max(0.0);
    if c.topic.as_deref() == Some("money") || c.method.as_deref() == Some("money") {
        s.effects.push(Effect::Money {
            from: party(giver),
            to: party(taker),
            amount: Money(amount.round() as i64),
        });
        return PortReply::done();
    }
    let Some(i) = c.patient.item() else {
        return PortReply::fail(PortFail::NoItem);
    };
    if s.items.get(&i).is_none_or(|x| x.holder != Some(giver)) {
        return PortReply::fail(PortFail::Transfer("not held".into()));
    }
    let call = PortCall {
        primitive: crate::registry::Primitive::Prim("transfer_possession".into()),
        patient: Target::Item(i),
        recipient: Target::Actor(taker),
        ..PortCall::default()
    };
    port_act(s, giver, &call)
}

/// Society keys to law events (w2 3.5).
pub fn law_event(key: &str) -> Option<&'static str> {
    Some(match key {
        "insult" => "insulted",
        "trespass" => "trespassed",
        "theft" => "stole",
        "damage" => "damaged",
        "hit" | "struck" => "struck",
        "wound" | "wounded" => "wounded",
        "kill" | "killed" | "died" => "killed",
        _ => return None,
    })
}

/// law.qualify: events (explicit or from society keys) -> law cases queued with the witnesses
/// (present, alive, awake, neither actor nor victim). A theft names the things it took: those of the call
/// that belong to the victim.
fn port_law(s: &mut Scene, a: ActorId, c: &PortCall) -> PortReply {
    let victim = c.patient.actor().or(c.recipient.actor());
    let mut evs: Vec<String> = c.events.clone();
    evs.extend(
        c.society
            .iter()
            .filter_map(|k| law_event(k))
            .map(str::to_string),
    );
    if evs.is_empty() {
        return PortReply::ok();
    }
    let witnesses: Vec<ActorId> = match &c.witnesses {
        Some(w) => w.clone(),
        None => s
            .actors
            .values()
            .filter(|x| {
                x.id != a && Some(x.id) != victim && x.alive && !x.asleep && x.pos.is_some()
            })
            .map(|x| x.id)
            .collect(),
    };
    let victim_perceived = victim.and_then(|v| s.actor(v)).is_some_and(|x| x.able());
    let mut things: Vec<Taken> = Vec::new();
    for i in [&c.patient, &c.source, &c.instrument]
        .into_iter()
        .filter_map(|t| t.item())
    {
        let his = victim.is_some() && s.items.get(&i).is_some_and(|x| x.owner == victim);
        if his && !things.contains(&Taken::Item(i)) {
            things.push(Taken::Item(i));
        }
    }
    for e in evs {
        let taken = if matches!(e.as_str(), "stole" | "robbed") {
            things.clone()
        } else {
            vec![]
        };
        s.society.cases.push(LawCase {
            minute: s.minute,
            offence: e,
            actor: a,
            victim,
            witnesses: witnesses.clone(),
            self_defence: false,
            taken,
            wounds: vec![],
            victim_perceived,
        });
    }
    PortReply::done().with("cases", s.society.cases.len() as f64)
}

/// The items link.
pub struct ItemsLink;

impl Link for ItemsLink {
    fn id(&self) -> LinkId {
        LinkId::ItemsActs
    }
    fn scene_end(
        &self,
        s: &mut Scene,
        _w: &mut crate::registry::LinkWorld<'_>,
        _l: Option<&we_contracts::scene::SceneLog>,
    ) -> LinkResult<()> {
        for i in std::mem::take(&mut s.consumed) {
            s.effects.push(Effect::ItemState {
                item: i,
                from: None,
                to: ItemState::Broken,
            });
        }
        Ok(())
    }
    fn ports(&self) -> Vec<(PortId, PortFn)> {
        vec![
            (PortId::ItemsAct, port_act as PortFn),
            (PortId::ItemsProps, port_props as PortFn),
            (PortId::ExchangeTransfer, port_transfer as PortFn),
            (PortId::LawQualify, port_law as PortFn),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::{add, give, scene};
    use crate::registry::Primitive;
    use we_contracts::scales::ItemKind;

    fn hand_over(i: ItemId, to: ActorId) -> PortCall {
        PortCall {
            primitive: Primitive::Prim("transfer_possession".into()),
            patient: Target::Item(i),
            recipient: Target::Actor(to),
            ..PortCall::default()
        }
    }

    /// A coat of the actor's that is in no hand: worn or in the bag.
    fn coat(s: &mut Scene, a: ActorId, slot: PersonSlot) -> ItemId {
        let i = give(s, 1, "coat", ItemKind::Clothing, 1.5, a);
        unhand(s, a, i);
        let x = s.items.get_mut(&i).unwrap();
        x.slot = Some(slot);
        x.worn = slot == PersonSlot::Worn;
        i
    }

    #[test]
    fn a_refused_give_changes_nothing() {
        for slot in [PersonSlot::Worn, PersonSlot::Bag] {
            let mut s = scene("give-refused");
            let a = add(&mut s, 1, 5.0, 5.0);
            let b = add(&mut s, 2, 5.5, 5.0);
            let i = coat(&mut s, a, slot);
            give(&mut s, 2, "cup", ItemKind::Misc, 0.3, b);
            give(&mut s, 3, "cup", ItemKind::Misc, 0.3, b);
            let (items, theirs) = (s.items.clone(), s.actors[&b].hands.clone());
            let r = port_act(&mut s, a, &hand_over(i, b));
            assert_eq!((r.ok, r.reason), (false, Some(PortFail::NoBody)));
            assert_eq!(
                s.actors[&a].hands,
                vec![None, None],
                "{slot:?}: the item stays out of the giver's hands"
            );
            assert_eq!(s.actors[&b].hands, theirs);
            assert_eq!(s.items, items);
            assert!(s.effects.is_empty());
        }
    }

    #[test]
    fn a_refused_give_keeps_both_hands_on_a_two_handed_item() {
        let mut s = scene("give-refused-grips");
        let a = add(&mut s, 1, 5.0, 5.0);
        let b = add(&mut s, 2, 5.5, 5.0);
        let i = give(&mut s, 1, "greatsword", ItemKind::Weapon, 3.0, a);
        s.items.get_mut(&i).unwrap().grips = 2;
        s.actors.get_mut(&a).unwrap().hands = vec![Some(i), Some(i)];
        give(&mut s, 2, "cup", ItemKind::Misc, 0.3, b);
        give(&mut s, 3, "cup", ItemKind::Misc, 0.3, b);
        assert_eq!(
            port_act(&mut s, a, &hand_over(i, b)).reason,
            Some(PortFail::NoBody)
        );
        assert_eq!(s.actors[&a].hands, vec![Some(i), Some(i)]);
    }

    #[test]
    fn a_worn_item_given_away_is_in_the_takers_hand_and_no_longer_worn() {
        let mut s = scene("give-worn");
        let a = add(&mut s, 1, 5.0, 5.0);
        let b = add(&mut s, 2, 5.5, 5.0);
        let i = coat(&mut s, a, PersonSlot::Worn);
        assert!(port_act(&mut s, a, &hand_over(i, b)).ok);
        let x = &s.items[&i];
        assert_eq!(
            (x.holder, x.slot, x.worn),
            (Some(b), Some(PersonSlot::Hand), false)
        );
        assert!(s.actors[&b].holds(i) && !s.actors[&a].holds(i));
    }

    fn act(s: &mut Scene, a: ActorId, prim: &str, i: ItemId) -> PortReply {
        port_act(
            s,
            a,
            &PortCall {
                primitive: Primitive::Prim(prim.into()),
                patient: Target::Item(i),
                ..PortCall::default()
            },
        )
    }

    #[test]
    fn a_worn_item_put_down_or_thrown_is_no_longer_worn_nor_for_who_picks_it_up() {
        for prim in ["place", "throw"] {
            let mut s = scene("put-worn");
            let a = add(&mut s, 1, 5.0, 5.0);
            // a throw lands 5 m along x
            let b = add(&mut s, 2, if prim == "throw" { 10.0 } else { 5.5 }, 5.0);
            let i = coat(&mut s, a, PersonSlot::Worn);
            assert!(act(&mut s, a, prim, i).ok);
            let x = &s.items[&i];
            assert_eq!((x.holder, x.slot, x.worn), (None, None, false), "{prim}");
            assert!(act(&mut s, b, "grasp", i).ok);
            let x = &s.items[&i];
            assert_eq!(
                (x.holder, x.slot, x.worn),
                (Some(b), Some(PersonSlot::Hand), false),
                "{prim}"
            );
        }
    }

    #[test]
    fn ones_own_worn_item_taken_in_hand_or_stowed_is_no_longer_worn() {
        for (prim, slot) in [("grasp", PersonSlot::Hand), ("stow", PersonSlot::Bag)] {
            let mut s = scene("own-worn");
            let a = add(&mut s, 1, 5.0, 5.0);
            let i = coat(&mut s, a, PersonSlot::Worn);
            assert!(act(&mut s, a, prim, i).ok);
            let x = &s.items[&i];
            assert_eq!(
                (x.holder, x.slot, x.worn),
                (Some(a), Some(slot), false),
                "{prim}"
            );
        }
    }

    #[test]
    fn giving_to_oneself_with_full_hands_keeps_the_item_in_hand() {
        let mut s = scene("give-self");
        let a = add(&mut s, 1, 5.0, 5.0);
        let i = give(&mut s, 1, "cup", ItemKind::Misc, 0.3, a);
        let j = give(&mut s, 2, "cup", ItemKind::Misc, 0.3, a);
        assert!(port_act(&mut s, a, &hand_over(i, a)).ok);
        assert_eq!(s.actors[&a].hands, vec![Some(i), Some(j)]);
    }

    /// A bow needs two hands: one free hand of the receiver is not enough, and nothing moves.
    #[test]
    fn a_two_handed_thing_is_not_given_to_one_free_hand() {
        let mut s = scene("give-bow");
        let a = add(&mut s, 1, 5.0, 5.0);
        let b = add(&mut s, 2, 5.5, 5.0);
        let i = give(&mut s, 1, "bow", ItemKind::Weapon, 1.0, a);
        s.items.get_mut(&i).unwrap().grips = 2;
        s.actors.get_mut(&a).unwrap().hands = vec![Some(i), Some(i)];
        let cup = give(&mut s, 2, "cup", ItemKind::Misc, 0.3, b);
        let items = s.items.clone();
        assert_eq!(
            port_act(&mut s, a, &hand_over(i, b)).reason,
            Some(PortFail::NoBody)
        );
        assert_eq!(
            (s.actors[&a].hands.clone(), s.actors[&b].hands.clone()),
            (vec![Some(i), Some(i)], vec![Some(cup), None])
        );
        assert!(s.items == items && s.effects.is_empty());
        // with both hands free he takes it in both
        s.actors.get_mut(&b).unwrap().hands = vec![None, None];
        assert!(port_act(&mut s, a, &hand_over(i, b)).ok);
        assert_eq!(s.actors[&b].hands, vec![Some(i), Some(i)]);
    }

    /// A gift moves the thing in the registry, and its ownership only when it was the giver's own.
    #[test]
    fn a_gift_is_a_move_of_the_thing_itself() {
        for own in [true, false] {
            let mut s = scene("give-owner");
            let a = add(&mut s, 1, 5.0, 5.0);
            let b = add(&mut s, 2, 5.5, 5.0);
            let lender = add(&mut s, 3, 6.0, 5.0);
            let i = give(&mut s, 1, "cup", ItemKind::Misc, 0.3, a);
            s.items.get_mut(&i).unwrap().owner = Some(if own { a } else { lender });
            assert!(port_act(&mut s, a, &hand_over(i, b)).ok);
            let mut want = vec![Effect::ItemMoved {
                item: i,
                to: ItemAt::Person {
                    slot: PersonSlot::Hand,
                    holder: b,
                },
            }];
            if own {
                want.push(Effect::ItemOwner {
                    item: i,
                    to: Some(b),
                });
            }
            assert_eq!(s.effects, want);
            assert_eq!(s.items[&i].owner, Some(if own { b } else { lender }));
        }
    }

    /// A theft names what it took, and only what was the victim's.
    #[test]
    fn a_theft_names_the_things_of_the_victim() {
        let mut s = scene("theft");
        let a = add(&mut s, 1, 5.0, 5.0);
        let b = add(&mut s, 2, 5.5, 5.0);
        let i = give(&mut s, 1, "cup", ItemKind::Misc, 0.3, a);
        s.items.get_mut(&i).unwrap().owner = Some(b);
        let call = PortCall {
            patient: Target::Item(i),
            recipient: Target::Actor(b),
            events: vec!["stole".into(), "insulted".into()],
            ..PortCall::default()
        };
        port_law(&mut s, a, &call);
        s.actors.get_mut(&b).unwrap().asleep = true;
        s.items.get_mut(&i).unwrap().owner = Some(a);
        port_law(&mut s, a, &call);
        let rows: Vec<(Vec<Taken>, bool)> = s
            .society
            .cases
            .iter()
            .map(|c| (c.taken.clone(), c.victim_perceived))
            .collect();
        assert_eq!(
            rows,
            vec![
                (vec![Taken::Item(i)], true),
                (vec![], true),
                (vec![], false),
                (vec![], false)
            ]
        );
    }
}
