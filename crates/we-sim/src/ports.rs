//! Built-in handlers of catalogue ports that the world layer can execute on its own \[NEW\]
//! (posture, signals, doors, first aid, drinking, texts, holds and shoves, surrender, lending and
//! promises, repayment, item handling). Scene-scale ports (movement in an arena, strikes, pursuit,
//! transport, generic acts) stay with the upper crates: `local_port` returns None for them.
//!
//! `LocalExecutor` runs these alone; `WithLocal(inner)` asks the upper executor first and falls back
//! to the local handler when the upper one has no engine for the port.
use crate::action::{thing_of, ActExecutor, PortCall};
use crate::oracles::WorldOracles;
use crate::state::WorldState;
use we_contracts::actions::{CodeKey, TargetRef};
use we_contracts::effect::{Effect, ObligationOp, Party, Signature};
use we_contracts::items::ItemAt;
use we_contracts::scales::{AidKind, DoorState, ForcedCause, GestureKind, PersonSlot, PlaceSlot, Posture};
use we_contracts::simple::SimpleValue;
use we_contracts::world_acts::{HookResult, NO_ENGINE};
use we_core::id::{ActorId, PersonId};
use we_core::time::Span;
use we_core::units::Money;

/// Ethanol of one drink when the request names none \[NEW\] \[unverified\]: 14 g (a US standard drink).
pub const DRINK_ETHANOL_G: f64 = 14.0;
/// Local days to repay a loan when the request names none \[NEW\] \[unverified\].
pub const LOAN_DAYS: i64 = 30;

fn ok(effects: Vec<Effect>) -> HookResult {
    HookResult { ok: true, effects, time: None, event: SimpleValue::NULL, reason: None, money: Money::ZERO, things: Vec::new() }
}

fn fail(code: &str) -> HookResult {
    match CodeKey::new(code) {
        Ok(k) => HookResult::refused(k),
        Err(_) => HookResult::no_engine(),
    }
}

fn arg<'a>(call: &'a PortCall<'_>, key: &str) -> Option<&'a serde_json::Value> {
    call.req.args.get().get(key)
}

fn target_actor(call: &PortCall<'_>) -> Option<ActorId> {
    match call.req.target.as_ref()? {
        TargetRef::Actor(a) | TargetRef::Part(a, _) => Some(*a),
        _ => None,
    }
}

fn alive(st: &WorldState, a: ActorId) -> bool {
    match a {
        ActorId::Person(p) => st.people.get(p).is_some_and(|x| x.core.alive),
        ActorId::Creature(c) => st.creatures.get(c).is_some_and(|x| x.alive),
    }
}

/// The roll failed (no roll = success).
fn rolled_fail(call: &PortCall<'_>) -> bool {
    call.degree.is_some_and(|d| !d.is_success())
}

fn gesture_of(call: &PortCall<'_>) -> GestureKind {
    let named = |s: &str| serde_json::from_value::<GestureKind>(serde_json::Value::String(s.to_string())).ok();
    match call.fixed {
        "nod" => GestureKind::Nod,
        "point" => GestureKind::Point,
        _ => arg(call, "gesture").and_then(|v| v.as_str()).and_then(named).unwrap_or(GestureKind::Wave),
    }
}

/// The built-in handler of a port, or None when the port belongs to an upper crate.
pub fn local_port(st: &mut WorldState, or: &WorldOracles, call: &PortCall<'_>) -> Option<HookResult> {
    let me = call.req.actor;
    let pid: Option<PersonId> = me.person();
    let r = match call.port {
        "arena.posture" => {
            let to = match call.fixed {
                "kneel" => Posture::Kneel,
                "sit" => Posture::Sit,
                "stand" => Posture::Stand,
                "lie" => Posture::LieDown,
                // Facing is not a state of this layer (no Posture for it): "turn" has no local
                // consequence, so it is not done here (never success without consequences;
                // integration v2, stubs:S13). An arena executor above may implement it.
                _ => return Some(HookResult::no_engine()),
            };
            ok(vec![Effect::Posture { who: me, to }])
        }
        "signal" => ok(vec![Effect::Signal { from: me, signature: Signature { gesture: gesture_of(call), to: target_actor(call) } }]),
        "door_act" => {
            let Some(TargetRef::Door(d)) = call.req.target.as_ref() else { return Some(fail("door.no_such")) };
            let d = *d;
            // [NEW] A door no effect has touched counts as closed and unlocked.
            let now = st.marks.door(d).unwrap_or(DoorState::Closed);
            let has_key = st.items.keys_of(me).contains(&d);
            let to = match call.fixed {
                "open" if now == DoorState::Locked => return Some(fail("door.locked")),
                "open" => DoorState::Open,
                "close" => DoorState::Closed,
                "lock" | "unlock" if !has_key => return Some(fail("door.no_key")),
                "lock" if now == DoorState::Open => return Some(fail("door.open")),
                "lock" => DoorState::Locked,
                "unlock" if now != DoorState::Locked => return Some(fail("door.not_locked")),
                "unlock" => DoorState::Closed,
                "break" if rolled_fail(call) => return Some(fail("door.holds")),
                "break" => DoorState::Open,
                // knock, ring (a sound at the other side) and look_out (a percept of it) need the
                // scene's sound and perception engines: not done here (integration v2, stubs:S13).
                _ => return Some(HookResult::no_engine()),
            };
            if to == now {
                return Some(fail("door.already"));
            }
            ok(vec![Effect::Door { door: d, to }])
        }
        "aid" => {
            let kind = match call.fixed {
                "tourniquet" => AidKind::Tourniquet,
                "release_tourniquet" => AidKind::ReleaseTourniquet,
                "press" => AidKind::Press,
                "legs_up" => AidKind::LegsUp,
                "clean" => AidKind::Clean,
                "debride" => AidKind::Debride,
                _ => AidKind::Bandage,
            };
            let who = target_actor(call).unwrap_or(me);
            let Some(patient) = who.person() else { return Some(fail("aid.no_patient")) };
            if !alive(st, who) {
                return Some(fail("aid.no_patient"));
            }
            if !same_place_or_self(st, me, who) {
                return Some(fail("aid.no_reach"));
            }
            let Some(b) = st.people.get(patient).and_then(|p| p.body.as_ref()) else { return Some(fail("aid.no_patient")) };
            let named = arg(call, "wound").and_then(|v| v.as_u64());
            if let Some(w) = named {
                if !b.wounds.iter().any(|bw| bw.id.0 == w) && kind != AidKind::LegsUp {
                    return Some(fail("aid.no_wound"));
                }
            }
            let wound = named
                .map(we_contracts::keys::WoundId)
                .or_else(|| b.aid_target(kind))
                .or_else(|| if kind == AidKind::LegsUp { b.wounds.first().map(|bw| bw.id) } else { None });
            let Some(w) = wound else { return Some(fail("aid.no_wound")) };
            // The degree of the rolled check (`SkillSpec::Fixed(SURGERY)` on the bandage verb); a direct call
            // without a check keeps the plain-success degree, the factor table still scales by it.
            let degree = call.degree.unwrap_or(we_core::scale::Degree::Success);
            let mut fx = vec![Effect::Aid { who, wound: w, kind, degree }];
            match kind {
                AidKind::Bandage => {
                    let Some(bid) = bandage_item_in_reach(st, me, who) else { return Some(fail("thing.none")) };
                    fx.push(Effect::ConsumeItem { item: bid, kg: None });
                }
                AidKind::Tourniquet => {
                    let Some(tid) = tourniquet_item_in_reach(st, me) else { return Some(fail("thing.none")) };
                    fx.push(Effect::ConsumeItem { item: tid, kg: None });
                }
                _ => {}
            }
            let mut r = ok(fx);
            if kind == AidKind::Debride {
                r.time = Span::from_seconds_f64(we_body::care::DEBRIDE_S).ok();
            }
            r
        }
        "intox.drink" => {
            let Some(did) = alcoholic_drink_item(st, or, me) else { return Some(fail("thing.none")) };
            let Some(it) = st.items.get(did) else { return Some(fail("thing.none")) };
            let spec = it.spec.as_str().to_string();
            let mass = it.mass_kg;
            let mut fx = Vec::new();
            if we_acts_material::food::data().foods.get(&spec).is_some_and(|d| d.ethanol_g_per_kg > 0.0) {
                let Some(pid) = pid else { return Some(fail("thing.none")) };
                let fs = we_acts_material::food::new_state(&spec, &[], 0.0);
                let m = mass.min(ALCOHOL_PORTION_KG);
                if m <= 0.0 {
                    return Some(fail("thing.none"));
                }
                let (kcal, ml) = we_acts_material::food::nutrition(&fs, m);
                let eth = we_acts_material::food::ethanol_g(&fs, m);
                if eth <= 0.0 {
                    return Some(fail("thing.none"));
                }
                if (kcal.round() as i32) != 0 {
                    fx.push(Effect::Need { who: pid, need: we_contracts::scales::NeedKey::Hunger, delta: kcal.round() as i32 });
                }
                if (ml.round() as i32) != 0 {
                    fx.push(Effect::Need { who: pid, need: we_contracts::scales::NeedKey::Thirst, delta: ml.round() as i32 });
                }
                fx.push(Effect::Intox { who: me, ethanol_g: eth });
                fx.push(Effect::ConsumeItem { item: did, kg: if m >= mass - 1e-6 { None } else { Some(m) } });
            } else {
                let g = table_drink_ethanol(st, or, &spec);
                let Some(g) = g.filter(|g| *g > 0.0) else { return Some(fail("thing.none")) };
                fx.push(Effect::Intox { who: me, ethanol_g: g });
                fx.push(Effect::ConsumeItem { item: did, kg: None });
            }
            ok(fx)
        }
        "text.read" | "text.write" => {
            let Some(item) = thing_of(call.req) else { return Some(fail("text.no_item")) };
            if st.items.get(item).is_none() {
                return Some(fail("text.no_item"));
            }
            let literate = pid.and_then(|p| st.people.get(p)).and_then(|p| p.literacy).is_some_and(|l| l > 0);
            if !literate {
                return Some(fail("text.illiterate"));
            }
            let op = if call.port == "text.read" { we_contracts::effect::TextOp::Read } else { we_contracts::effect::TextOp::Write };
            ok(vec![Effect::Text { who: me, item, op }])
        }
        "fight.resolve" => {
            if call.fixed == "surrender" {
                let Some(to) = target_actor(call) else { return Some(fail("no_such")) };
                return Some(ok(vec![Effect::Surrender { who: me, to }]));
            }
            let Some(t) = target_actor(call).filter(|t| *t != me && alive(st, *t)) else { return Some(fail("no_such")) };
            if rolled_fail(call) {
                return Some(fail("fight.failed"));
            }
            match call.fixed {
                "grab" | "hold" | "drag" => ok(vec![Effect::Grab { who: me, target: t, on: true }, Effect::Forced { who: t, cause: ForcedCause::Grabbed }]),
                "push" => ok(vec![Effect::Forced { who: t, cause: ForcedCause::Pushed }]),
                "release" => ok(vec![Effect::Grab { who: me, target: t, on: false }]),
                _ => return None,
            }
        }
        "obligations.add" => {
            let (Some(me_p), Some(t)) = (pid, target_actor(call).and_then(|a| a.person())) else { return Some(fail("no_such")) };
            let amount = arg(call, "amount").and_then(|v| v.as_i64()).unwrap_or(0);
            if amount <= 0 {
                return Some(fail("args.amount"));
            }
            let days = arg(call, "due_days").and_then(|v| v.as_i64()).unwrap_or(LOAN_DAYS).max(0);
            // The term is counted in the days of the place where the loan is made.
            let day = i64::from(st.clock_of(me_p).day_minutes());
            let due = Some(call.start.saturating_add(Span::minutes(days.saturating_mul(day))));
            let id = we_contracts::keys::ObligationId(st.obligations.next.max(1));
            match call.fixed {
                "debt" => ok(vec![
                    Effect::Money { from: Party::Person(me_p), to: Party::Person(t), amount: Money(amount) },
                    Effect::Obligation { op: ObligationOp::Create { id, debtor: Party::Person(t), creditor: Party::Person(me_p), amount: Money(amount), due } },
                ]),
                _ => ok(vec![Effect::Obligation { op: ObligationOp::Create { id, debtor: Party::Person(me_p), creditor: Party::Person(t), amount: Money(amount), due } }]),
            }
        }
        "obligations.pay" => {
            let Some(me_p) = pid else { return Some(fail("no_such")) };
            let t = target_actor(call).and_then(|a| a.person());
            // The named obligation, else the oldest open debt of the payer to the target.
            let named = arg(call, "obligation").and_then(|v| v.as_u64()).map(we_contracts::keys::ObligationId);
            let ob = match named {
                Some(id) => st.obligations.get(id),
                None => st.obligations.open_of(me_p).into_iter().filter(|o| o.debtor == me_p && Some(o.creditor) == t).min_by_key(|o| (o.made, o.id)),
            };
            let Some(ob) = ob.filter(|o| o.debtor == me_p) else { return Some(fail("obligation.none")) };
            let left = i64::from(ob.amount.saturating_sub(ob.paid));
            if left <= 0 {
                return Some(fail("obligation.none"));
            }
            ok(vec![Effect::Money { from: Party::Person(me_p), to: Party::Person(ob.creditor), amount: Money(left) }, Effect::Obligation { op: ObligationOp::Close { id: ob.id } }])
        }
        "item_act" => {
            let Some(item) = thing_of(call.req) else { return Some(fail("item.no_such")) };
            let Some(it) = st.items.get(item) else { return Some(fail("item.no_such")) };
            let held = it.at.holder_actor() == Some(me);
            let lying = matches!(it.at, ItemAt::Place { .. });
            let here = st.whereabouts.place_of(me);
            let on_me = |slot| ItemAt::Person { slot, holder: me };
            let to = match call.fixed {
                "take" | "pick_up" if !lying => return Some(fail("item.not_here")),
                "take" | "pick_up" => match (&it.at, here) {
                    (ItemAt::Place { holder, .. }, Some(h)) if *holder != h => return Some(fail("item.not_here")),
                    _ => on_me(PersonSlot::Hand),
                },
                "search" => return Some(ok(Vec::new())),
                _ if !held => return Some(fail("item.not_held")),
                "put" | "throw" | "hide" => match here {
                    Some(h) => ItemAt::Place { slot: PlaceSlot::Place, holder: h, pos: None },
                    None => return Some(fail("place.unknown")),
                },
                "give" => match target_actor(call).filter(|t| *t != me && alive(st, *t)) {
                    Some(t) => ItemAt::Person { slot: PersonSlot::Hand, holder: t },
                    None => return Some(fail("no_such")),
                },
                "wear" => on_me(PersonSlot::Worn),
                "take_off" | "draw" => on_me(PersonSlot::Hand),
                "stow" => on_me(PersonSlot::Bag),
                _ => return None,
            };
            // "hide" lays the item down and hides it (Effect::ItemHidden, requests/we-sim.md 24); any
            // other move of a hidden item brings it back into view.
            let hidden = call.fixed == "hide";
            // s09 3.18 'give': ownership passes only when the giver owned the thing.
            let heir = match &to {
                ItemAt::Person { holder, .. } if call.fixed == "give" && it.owner == Some(me) => Some(*holder),
                _ => None,
            };
            let mut fx = vec![Effect::ItemMoved { item, to }];
            if heir.is_some() {
                fx.push(Effect::ItemOwner { item, to: heir });
            }
            if hidden || it.hidden {
                fx.push(Effect::ItemHidden { item, hidden });
            }
            ok(fx)
        }
        _ => return None,
    };
    Some(r)
}

/// Item specs that serve as a bandage in world verbs and in fight gear (same list as `ports_and_opening`).
pub const BANDAGE_SPECS: &[&str] = &["bandage", "rag", "cloth"];
/// Item specs that serve as a tourniquet in world verbs and in fight gear.
pub const TOURNIQUET_SPECS: &[&str] = &["tourniquet"];
/// Portion of an alcoholic drink item drunk at once, kg (the food engine's default drink mass). [unverified: food rule]
pub const ALCOHOL_PORTION_KG: f64 = 0.25;

fn item_near(st: &WorldState, a: ActorId) -> Vec<we_core::id::ItemId> {
    let mut ids: Vec<we_core::id::ItemId> = st.items.on(a).iter().map(|it| it.id).collect();
    if let Some(p) = st.whereabouts.place_of(a) {
        for it in st.items.at_place(p) {
            if !ids.contains(&it.id) {
                ids.push(it.id);
            }
        }
    }
    ids.sort();
    ids
}

fn same_place_or_self(st: &WorldState, me: ActorId, who: ActorId) -> bool {
    if me == who {
        return true;
    }
    match (st.whereabouts.place_of(me), st.whereabouts.place_of(who)) {
        (Some(a), Some(b)) => a == b,
        _ => false,
    }
}

/// A bandage item (spec in `BANDAGE_SPECS`, not broken) of the helper or lying at his place.
pub fn bandage_item_in_reach(st: &WorldState, helper: ActorId, _patient: ActorId) -> Option<we_core::id::ItemId> {
    item_near(st, helper).into_iter().find(|id| {
        st.items.get(*id).is_some_and(|it| it.state != we_contracts::scales::ItemState::Broken && BANDAGE_SPECS.contains(&it.spec.as_str()))
    })
}

/// Whether `me` has a bandage in reach (menu filter of the bandage verb).
pub fn has_bandage_in_reach(st: &WorldState, me: ActorId) -> bool {
    bandage_item_in_reach(st, me, me).is_some()
}

fn tourniquet_item_in_reach(st: &WorldState, me: ActorId) -> Option<we_core::id::ItemId> {
    item_near(st, me).into_iter().find(|id| {
        st.items.get(*id).is_some_and(|it| it.state != we_contracts::scales::ItemState::Broken && TOURNIQUET_SPECS.contains(&it.spec.as_str()))
    })
}

fn table_drink_ethanol(_st: &WorldState, or: &WorldOracles, spec: &str) -> Option<f64> {
    match or.body.cfg.substances.as_ref().and_then(|t| t.get(spec)) {
        Some(we_contracts::substances::SubstanceUse::Drink { ethanol_g, .. }) => Some(*ethanol_g),
        _ => None,
    }
}

/// An alcoholic item held by `me` or lying at his place: a food-table drink with ethanol or a `Drink` row
/// of the world's substance table.
pub fn alcoholic_drink_item(st: &WorldState, or: &WorldOracles, me: ActorId) -> Option<we_core::id::ItemId> {
    item_near(st, me).into_iter().find(|id| {
        let Some(it) = st.items.get(*id) else { return false };
        if it.state == we_contracts::scales::ItemState::Broken || !(it.mass_kg > 0.0) {
            return false;
        }
        let spec = it.spec.as_str();
        we_acts_material::food::data().foods.get(spec).is_some_and(|d| d.ethanol_g_per_kg > 0.0) || table_drink_ethanol(st, or, spec).is_some_and(|g| g > 0.0)
    })
}

/// Whether `me` has an alcoholic item in reach (menu filter of `drink_alcohol`).
pub fn has_alcoholic_drink(st: &WorldState, or: &WorldOracles, me: ActorId) -> bool {
    alcoholic_drink_item(st, or, me).is_some()
}

/// Executes the ports `local_port` knows; everything else has no engine.
#[derive(Copy, Clone, Debug, Default)]
pub struct LocalExecutor;

impl ActExecutor for LocalExecutor {
    fn execute(&mut self, st: &mut WorldState, or: &WorldOracles, call: &PortCall<'_>) -> HookResult {
        local_port(st, or, call).unwrap_or_else(HookResult::no_engine)
    }
}

/// An upper executor with the local handlers as fallback for the ports it has no engine for.
pub struct WithLocal<E: ActExecutor>(pub E);

impl<E: ActExecutor> ActExecutor for WithLocal<E> {
    fn execute(&mut self, st: &mut WorldState, or: &WorldOracles, call: &PortCall<'_>) -> HookResult {
        let r = self.0.execute(st, or, call);
        if !r.ok && r.reason.as_ref().is_some_and(|c| c.as_str() == NO_ENGINE) {
            if let Some(local) = local_port(st, or, call) {
                return local;
            }
        }
        r
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::action;
    use crate::state::{PersonInit, SiteState};
    use we_contracts::actions::ActionRequest;
    use we_contracts::keys::{SpecKey, VerbKey, WoundId};
    use we_contracts::scales::{ItemKind, ItemSize};
    use we_core::id::{CellId, SiteId, WorldSeed};
    use we_core::scale::Degree;
    use we_core::time::Instant;

    /// s09 3.18 'give': the thing goes into the other's hand; it becomes his only when it was the giver's.
    #[test]
    fn hand_over_passes_the_owner_only_of_an_own_thing() {
        let or = WorldOracles::bare();
        let now = Instant::at_minute(10_000);
        let site = SiteId { cell: CellId(7), nth: 0 };
        let mut st = WorldState::new(WorldSeed(8), now);
        st.add_site(SiteState::new(site, 45.0, 10.0, now, 1440));
        let [me, you, third] = ["a", "b", "c"].map(|name| {
            let mut init = PersonInit::new(name, site);
            init.age = Some(30.0);
            ActorId::Person(st.add_person(&or, init).expect("person").0)
        });
        for (owner, after) in [(Some(me), Some(you)), (Some(third), Some(third)), (None, None)] {
            let in_hand = |holder| ItemAt::Person { slot: PersonSlot::Hand, holder };
            let item = st.items.create(&mut st.ids, ItemKind::Misc, SpecKey::new("bread").expect("key"), 0.4, ItemSize::Small, in_hand(me), owner);
            let mut req = ActionRequest::new(me, VerbKey::new("hand_over").expect("verb"));
            req.target = Some(TargetRef::Actor(you));
            req.args = SimpleValue::of(&serde_json::json!({ "item": item })).expect("args");
            let (out, _) = action::run(&mut st, &or, &mut LocalExecutor, &req, None);
            assert!(out.done, "owner {owner:?}: {:?}", out.verdict);
            let it = st.items.get(item).expect("item");
            assert_eq!((&it.at, it.owner), (&in_hand(you), after), "owner before: {owner:?}");
        }
    }

    /// A loan of ten days is due after ten sunrises of the place, however long its day is.
    #[test]
    fn a_loan_runs_in_local_days() {
        let or = WorldOracles::bare();
        let now = Instant::at_minute(10_000);
        let site = SiteId { cell: CellId(7), nth: 0 };
        for day_min in [1440, 2160] {
            let mut st = WorldState::new(WorldSeed(8), now);
            st.add_site(SiteState::new(site, 45.0, 10.0, now, day_min));
            let [me, you] = ["a", "b"].map(|name| {
                let mut init = PersonInit::new(name, site);
                init.age = Some(30.0);
                ActorId::Person(st.add_person(&or, init).expect("person").0)
            });
            let mut req = ActionRequest::new(me, VerbKey::new("lend").expect("verb"));
            req.target = Some(TargetRef::Actor(you));
            req.args = SimpleValue::of(&serde_json::json!({ "amount": 5, "due_days": 10 })).expect("args");
            let entry = crate::action::entry("bandage").expect("a verb of the catalogue");
            let call = PortCall { req: &req, entry, port: "obligations.add", fixed: "debt", degree: None, start: now };
            let done = local_port(&mut st, &or, &call).expect("a local port");
            let due = done.effects.iter().find_map(|e| match e {
                Effect::Obligation { op: ObligationOp::Create { due, .. } } => Some(*due),
                _ => None,
            });
            assert_eq!(due, Some(Some(now.saturating_add(Span::minutes(10 * i64::from(day_min))))), "{day_min}");
        }
    }

    /// REQ-BODY-10: the aid hook sends the degree that was rolled; an act without a check is a plain success.
    #[test]
    fn the_aid_hook_passes_on_the_rolled_degree() {
        let or = WorldOracles::bare();
        let start = Instant::at_minute(10_000);
        let site = SiteId { cell: CellId(9), nth: 0 };
        let mut st = WorldState::new(WorldSeed(22), start);
        st.add_site(SiteState::new(site, 45.0, 10.0, start, 1440));
        let me_pid = {
            let mut init = PersonInit::new("helper", site);
            init.age = Some(30.0);
            st.add_person(&or, init).expect("helper").0
        };
        let patient_pid = {
            let mut init = PersonInit::new("patient", site);
            init.age = Some(30.0);
            st.add_person(&or, init).expect("patient").0
        };
        let me_a = ActorId::Person(me_pid);
        let patient = ActorId::Person(patient_pid);
        st.whereabouts.relocate(me_a, we_core::id::PlaceId(1), None, start);
        st.whereabouts.relocate(patient, we_core::id::PlaceId(1), None, start);
        let w = we_body::types::Wound::new(we_checks::ids::WoundId(7), we_core::scale::BodyPart::LeftArm, we_contracts::scales::WoundKind::Cut, 3, 40.0, start);
        st.people.get_mut(patient_pid).unwrap().body.as_mut().unwrap().add_wound(w, &mut Vec::new());
        let bid = st.items.create(&mut st.ids, ItemKind::Misc, SpecKey::new("bandage").expect("spec"), 0.1, ItemSize::Small, ItemAt::Person { slot: PersonSlot::Bag, holder: me_a }, Some(me_a));
        let mut req = ActionRequest::new(me_a, VerbKey::new("bandage").expect("verb"));
        req.target = Some(TargetRef::Actor(patient));
        req.args = SimpleValue::of(&serde_json::json!({"wound": 7})).expect("args");
        let entry = crate::action::entry("bandage").expect("a verb of the catalogue");
        for (rolled, degree) in [(Some(Degree::Great), Degree::Great), (Some(Degree::Failure), Degree::Failure), (Some(Degree::BadFailure), Degree::BadFailure), (None, Degree::Success)] {
            let call = PortCall { req: &req, entry, port: "aid", fixed: "bandage", degree: rolled, start };
            let done = local_port(&mut st, &or, &call).expect("a local port");
            assert!(done.ok);
            assert_eq!(done.effects, vec![Effect::Aid { who: patient, wound: WoundId(7), kind: AidKind::Bandage, degree }, Effect::ConsumeItem { item: bid, kg: None }]);
        }
    }
}
