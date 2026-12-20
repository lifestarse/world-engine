//! Items and exchange ports (w2 3.5, link_items_acts): items.act, items.props, exchange.transfer,
//! law.qualify.

use crate::error::LinkResult;
use crate::ids::{LinkId, PortFail, PortId, Target};
use crate::registry::{LawCase, Link, PortCall, PortFn, PortReply};
use crate::scene::Scene;
use we_contracts::effect::{Effect, Party};
use we_contracts::keys::{GoodId, ItemId};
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

fn free_hand(s: &mut Scene, a: ActorId, i: ItemId) -> bool {
    let Some(x) = s.actor_mut(a) else { return false };
    if let Some(h) = x.hands.iter_mut().find(|h| h.is_none()) {
        *h = Some(i);
        true
    } else {
        false
    }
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
    let Some(verb) = item_verb(prim) else { return PortReply::fail(PortFail::NoVerb) };
    let Some(i) = c.patient.item() else { return PortReply::fail(PortFail::NoItem) };
    let Some(it) = s.items.get(&i).cloned() else { return PortReply::fail(PortFail::NoItem) };
    let me = s.pos(a);
    match verb {
        "pick_up" => {
            if it.holder.is_some() && it.holder != Some(a) {
                return PortReply::fail(PortFail::NoReach);
            }
            if it.holder.is_none() && !me.zip(it.at).is_some_and(|(p, q)| p.dist(q) <= crate::geom::FIST_REACH_M + 0.5) {
                return PortReply::fail(PortFail::NoReach);
            }
            if !free_hand(s, a, i) {
                return PortReply::fail(PortFail::NoBody);
            }
            if let Some(x) = s.items.get_mut(&i) {
                x.holder = Some(a);
                x.slot = Some(PersonSlot::Hand);
                x.at = None;
            }
        }
        "put" | "throw" => {
            if it.holder != Some(a) {
                return PortReply::fail(PortFail::NoItem);
            }
            unhand(s, a, i);
            let at = if verb == "throw" { me.map(|p| crate::geom::clamp_arena(we_core::geo::Xy::new(p.x + 5.0, p.y), s.side_m)) } else { me };
            if let Some(x) = s.items.get_mut(&i) {
                x.holder = None;
                x.slot = None;
                x.at = at;
            }
            s.effects.push(Effect::ItemMoved { item: i, to: we_contracts::items::ItemAt::Place { slot: we_contracts::scales::PlaceSlot::Place, holder: s.place, pos: at } });
        }
        "give" => {
            let Some(to) = c.recipient.actor() else { return PortFail::NoReach.into() };
            if it.holder != Some(a) {
                return PortReply::fail(PortFail::NoItem);
            }
            unhand(s, a, i);
            if !free_hand(s, to, i) {
                let _ = free_hand(s, a, i);
                return PortReply::fail(PortFail::NoBody);
            }
            if let Some(x) = s.items.get_mut(&i) {
                x.holder = Some(to);
                x.slot = Some(PersonSlot::Hand);
            }
            if let Ok(g) = GoodId::new(it.spec.clone()) {
                s.effects.push(Effect::Thing { from: party(a), to: party(to), good: g, count: 1 });
            }
        }
        "wear" => {
            if let Some(x) = s.items.get_mut(&i) {
                x.worn = true;
                x.slot = Some(PersonSlot::Worn);
            }
            unhand(s, a, i);
        }
        "take_off" => {
            if !free_hand(s, a, i) {
                return PortReply::fail(PortFail::NoBody);
            }
            if let Some(x) = s.items.get_mut(&i) {
                x.worn = false;
                x.slot = Some(PersonSlot::Hand);
            }
        }
        "stow" => {
            unhand(s, a, i);
            if let Some(x) = s.items.get_mut(&i) {
                x.slot = Some(PersonSlot::Bag);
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
    let Some(i) = c.patient.item() else { return PortReply::fail(PortFail::NoItem) };
    let Some(it) = s.items.get(&i) else { return PortReply::fail(PortFail::NoItem) };
    let mut r = PortReply::done().with("mass_kg", it.mass_kg).with("kind", it.kind.index() as f64).with("state", it.state.index() as f64).with("water_units", f64::from(it.water_units)).with("held", if it.holder.is_some() { 1.0 } else { 0.0 });
    for (k, v) in [("cap_kg", it.cap_l), ("lumen", it.lumen), ("burn_min", it.burn_min), ("length_m", it.length_m)] {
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
    let Some(taker) = c.recipient.actor().or(if giver != a { Some(a) } else { None }) else { return PortReply::fail(PortFail::Transfer("no recipient".into())) };
    if s.pos(giver).is_none() || s.pos(taker).is_none() {
        return PortReply::fail(PortFail::Transfer("not present".into()));
    }
    let amount = c.amount.unwrap_or(1.0).max(0.0);
    if c.topic.as_deref() == Some("money") || c.method.as_deref() == Some("money") {
        s.effects.push(Effect::Money { from: party(giver), to: party(taker), amount: Money(amount.round() as i64) });
        return PortReply::done();
    }
    let Some(i) = c.patient.item() else { return PortReply::fail(PortFail::NoItem) };
    if s.items.get(&i).is_none_or(|x| x.holder != Some(giver)) {
        return PortReply::fail(PortFail::Transfer("not held".into()));
    }
    let call = PortCall { primitive: crate::registry::Primitive::Prim("transfer_possession".into()), patient: Target::Item(i), recipient: Target::Actor(taker), ..PortCall::default() };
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
/// (present, alive, awake, neither actor nor victim).
fn port_law(s: &mut Scene, a: ActorId, c: &PortCall) -> PortReply {
    let victim = c.patient.actor().or(c.recipient.actor());
    let mut evs: Vec<String> = c.events.clone();
    evs.extend(c.society.iter().filter_map(|k| law_event(k)).map(str::to_string));
    if evs.is_empty() {
        return PortReply::ok();
    }
    let witnesses: Vec<ActorId> = match &c.witnesses {
        Some(w) => w.clone(),
        None => s.actors.values().filter(|x| x.id != a && Some(x.id) != victim && x.alive && !x.asleep && x.pos.is_some()).map(|x| x.id).collect(),
    };
    for e in evs {
        s.society.cases.push(LawCase { minute: s.minute, offence: e, actor: a, victim, witnesses: witnesses.clone(), self_defence: false });
    }
    PortReply::done().with("cases", s.society.cases.len() as f64)
}

/// The items link.
pub struct ItemsLink;

impl Link for ItemsLink {
    fn id(&self) -> LinkId {
        LinkId::ItemsActs
    }
    fn scene_end(&self, s: &mut Scene, _w: &mut crate::registry::LinkWorld<'_>, _l: Option<&we_contracts::scene::SceneLog>) -> LinkResult<()> {
        for i in std::mem::take(&mut s.consumed) {
            s.effects.push(Effect::ItemState { item: i, from: None, to: ItemState::Broken });
        }
        Ok(())
    }
    fn ports(&self) -> Vec<(PortId, PortFn)> {
        vec![(PortId::ItemsAct, port_act as PortFn), (PortId::ItemsProps, port_props as PortFn), (PortId::ExchangeTransfer, port_transfer as PortFn), (PortId::LawQualify, port_law as PortFn)]
    }
}
