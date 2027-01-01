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
use we_contracts::effect::{Effect, FoodAt, ObligationOp, Party, Signature};
use we_contracts::items::ItemAt;
use we_contracts::keys::DoorId;
use we_contracts::lump::Rot;
use we_contracts::makeup;
use we_contracts::scales::{
    AidKind, DoorState, ForcedCause, GestureKind, ItemSize, PersonSlot, PlaceSlot, Posture,
};
use we_contracts::simple::SimpleValue;
use we_contracts::world_acts::{HookResult, NO_ENGINE};
use we_core::id::{ActorId, PersonId};
use we_core::time::{Instant, Span};
use we_core::units::Money;

/// Ethanol of one drink when the request names none \[NEW\] \[unverified\]: 14 g (a US standard drink).
pub const DRINK_ETHANOL_G: f64 = 14.0;
/// Local days to repay a loan when the request names none \[NEW\] \[unverified\].
pub const LOAN_DAYS: i64 = 30;

fn ok(effects: Vec<Effect>) -> HookResult {
    HookResult {
        ok: true,
        effects,
        time: None,
        event: SimpleValue::NULL,
        reason: None,
        money: Money::ZERO,
        things: Vec::new(),
    }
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
    let named = |s: &str| {
        serde_json::from_value::<GestureKind>(serde_json::Value::String(s.to_string())).ok()
    };
    match call.fixed {
        "nod" => GestureKind::Nod,
        "point" => GestureKind::Point,
        _ => arg(call, "gesture")
            .and_then(|v| v.as_str())
            .and_then(named)
            .unwrap_or(GestureKind::Wave),
    }
}

/// \[NEW\] Has `me` a key of `d`: the thing on him, or as who lives or works there, by the place graph or since it was
/// drawn.
pub fn holds_key(st: &WorldState, or: &WorldOracles, me: ActorId, d: DoorId) -> bool {
    let holder = || {
        let p = st.people.get(me.person()?)?;
        let job = p.econ.job.as_ref().and_then(|j| j.place);
        let his = [p.ext.home, job].into_iter().flatten();
        let by_graph = |g: &we_contracts::space::PlaceGraph| {
            g.door(d).is_ok_and(|d| d.key_holders.contains(&me))
        };
        Some(
            his.into_iter().any(|x| crate::marks::door_of(x) == d)
                || or.place_graph(p.core.site).is_some_and(by_graph),
        )
    };
    st.items.keys_of(me).contains(&d) || holder().unwrap_or(false)
}

/// \[NEW\] Can `me` work the lock of `d`: with a key, or from inside, where a bolt needs none.
pub fn has_key(st: &WorldState, or: &WorldOracles, me: ActorId, d: DoorId, at: Instant) -> bool {
    crate::agents::actor_at(st, me, at).is_some_and(|h| crate::marks::door_of(h) == d)
        || holds_key(st, or, me, d)
}

/// \[NEW\] The state a door gets when `me` does `verb` to it (open, close, lock, unlock, break); Err = the code
/// of the refusal. The one door rule, for daily life and for scenes. Whether a door gives way to force is
/// rolled before: "break" here is a door that gave way.
pub fn door_result(
    st: &WorldState,
    or: &WorldOracles,
    me: ActorId,
    d: DoorId,
    verb: &str,
    at: Instant,
) -> Result<DoorState, &'static str> {
    let now = st.marks.door_now(d);
    let to = match verb {
        "open" if now == DoorState::Locked => return Err("door.locked"),
        "open" | "break" => DoorState::Open,
        // Bolted it is shut already.
        "close" if now == DoorState::Locked => return Err("door.already"),
        "close" => DoorState::Closed,
        "lock" | "unlock" if !has_key(st, or, me, d, at) => return Err("door.no_key"),
        "lock" if now == DoorState::Open => return Err("door.open"),
        "lock" => DoorState::Locked,
        "unlock" if now != DoorState::Locked => return Err("door.not_locked"),
        "unlock" => DoorState::Closed,
        _ => return Err(NO_ENGINE),
    };
    if to == now {
        return Err("door.already");
    }
    Ok(to)
}

/// \[NEW\] Can `a` take `item` into his hands now, by his strength, his free hands and all he carries?
fn can_take(
    st: &WorldState,
    or: &WorldOracles,
    a: ActorId,
    item: we_core::id::ItemId,
    at: we_core::time::Instant,
) -> Result<(), &'static str> {
    let Some((p, body)) = a
        .person()
        .and_then(|p| Some((p, st.people.get(p)?.body.as_ref()?)))
    else {
        return Err("body.impossible");
    };
    let Some(it) = st.items.get(item) else {
        return Err("item.no_such");
    };
    let limits = body.hold_limits(or.gravity_ms2(), &st.step_ctx(p, at), &or.body);
    match st.items.hold_fail(a, item, &limits) {
        None => {}
        Some(we_space::items::ItemFail::TooHeavy) => return Err("item.too_heavy"),
        Some(_) => return Err("item.cannot_hold"),
    }
    let on_him = st.items.holder_of(item) == Some(a);
    let more = if on_him {
        0.0
    } else {
        we_space::items::load_kg(it) + st.items.contents_kg(item)
    };
    if limits.load_ok(crate::gear::gear_kg(st, p) + more) {
        Ok(())
    } else {
        Err("item.too_heavy")
    }
}

/// \[NEW\] The verbs of `item_act` that would do something with this thing now, by the law of that port: what a menu may offer
/// of it.
pub fn thing_verbs(
    st: &WorldState,
    or: &WorldOracles,
    me: ActorId,
    item: we_core::id::ItemId,
    at: we_core::time::Instant,
) -> Vec<&'static str> {
    let Some(it) = st.items.get(item) else {
        return Vec::new();
    };
    let root = st.items.root(&it.at);
    let held = matches!(root, Some(ItemAt::Person { holder, .. }) if *holder == me);
    let here = crate::agents::actor_at(st, me, at);
    let lies_here =
        matches!(root, Some(ItemAt::Place { holder, .. }) if here.is_none_or(|h| h == *holder));
    let grips = || can_take(st, or, me, item, at).is_ok();
    let inside = matches!(it.at, ItemAt::In { .. });
    if lies_here || held && inside {
        let dry = it.spec.as_str() != crate::vessel::WATER;
        return if dry && grips() {
            vec!["take"]
        } else {
            Vec::new()
        };
    }
    let ItemAt::Person { slot, holder } = &it.at else {
        return Vec::new();
    };
    if *holder != me {
        return Vec::new();
    }
    let own = crate::gear::spec(it.spec.as_str()).map(|s| crate::gear::item_slot(s).0);
    let mut out = Vec::new();
    match slot {
        PersonSlot::Worn if grips() => out.push("take_off"),
        PersonSlot::Worn => {}
        PersonSlot::Hand => {
            if own == Some(PersonSlot::Worn) {
                out.push("put_on");
            }
            let bag = matches!(
                own,
                None | Some(PersonSlot::Worn | PersonSlot::Hand | PersonSlot::Bag)
            );
            if !(bag && matches!(it.size, ItemSize::Large | ItemSize::Huge)) {
                out.push("stow");
            }
        }
        _ if grips() => out.push("draw"),
        _ => {}
    }
    if here.is_some() && *slot != PersonSlot::Worn {
        out.push("put");
    }
    out
}

/// The built-in handler of a port, or None when the port belongs to an upper crate. What it says is `port_plan`; a search
/// looks besides, and who finds nothing has looked all the same.
pub fn local_port(
    st: &mut WorldState,
    or: &WorldOracles,
    call: &PortCall<'_>,
) -> Option<HookResult> {
    let plan = port_plan(st, or, call)?;
    if !plan.ok || call.port != "item_act" || call.fixed != "search" {
        return Some(plan);
    }
    let me = call.req.actor;
    let here = crate::agents::actor_at(st, me, call.start)?;
    let site = (me.person().and_then(|p| st.people.get(p))).map(|p| p.core.site);
    let lux = site
        .and_then(|s| crate::sky::light_in(st, or, s, Some(here), call.start))
        .unwrap_or(0.0);
    let found = crate::search::search_place(st, or, me, here, lux, call.start);
    Some(if found.items.is_empty() {
        fail("search.nothing")
    } else {
        plan
    })
}

/// \[NEW\] What the built-in handler of a port will do, or why not, with nothing changed: who wants to know whether a verb can
/// be done asks it as well as who does it. `degree` None = as if it came off. What a search finds nobody knows before.
pub fn port_plan(st: &WorldState, or: &WorldOracles, call: &PortCall<'_>) -> Option<HookResult> {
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
        "signal" => ok(vec![Effect::Signal {
            from: me,
            signature: Signature {
                gesture: gesture_of(call),
                to: target_actor(call),
            },
        }]),
        "door_act" => {
            let Some(TargetRef::Door(d)) = call.req.target.as_ref() else {
                return Some(fail("door.no_such"));
            };
            let d = *d;
            match call.fixed {
                "open" | "close" | "lock" | "unlock" | "break" => {}
                // knock, ring (a sound at the other side) and look_out (a percept of it) need the
                // scene's sound and perception engines: not done here (integration v2, stubs:S13).
                _ => return Some(HookResult::no_engine()),
            }
            if call.fixed == "break" && rolled_fail(call) {
                return Some(fail("door.holds"));
            }
            let to = match door_result(st, or, me, d, call.fixed, call.start) {
                Ok(to) => to,
                Err(code) => return Some(fail(code)),
            };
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
            let Some(patient) = who.person() else {
                return Some(fail("aid.no_patient"));
            };
            if !alive(st, who) {
                return Some(fail("aid.no_patient"));
            }
            if !same_place_or_self(st, me, who, call.start) {
                return Some(fail("aid.no_reach"));
            }
            // He lays the legs of the unconscious up and stays with him: no wound is needed for that.
            if kind == AidKind::LegsUp {
                let laid = Effect::Aid {
                    who,
                    wound: we_contracts::keys::WoundId(0),
                    kind,
                    degree: we_core::scale::Degree::Success,
                };
                return Some(HookResult {
                    time: Some(Span::minutes(30)),
                    ..ok(vec![laid])
                });
            }
            let Some(b) = st.people.get(patient).and_then(|p| p.body.as_ref()) else {
                return Some(fail("aid.no_patient"));
            };
            let named = arg(call, "wound").and_then(|v| v.as_u64());
            if let Some(w) = named {
                if !b.wounds.iter().any(|bw| bw.id.0 == w) {
                    return Some(fail("aid.no_wound"));
                }
            }
            let wound = named
                .map(we_contracts::keys::WoundId)
                .or_else(|| b.aid_target(kind, None));
            let Some(w) = wound else {
                return Some(fail("aid.no_wound"));
            };
            // The degree of the rolled check (`SkillSpec::Fixed(SURGERY)` on the bandage verb); a direct call
            // without a check keeps the plain-success degree, the factor table still scales by it.
            let degree = call.degree.unwrap_or(we_core::scale::Degree::Success);
            let mut fx = vec![Effect::Aid {
                who,
                wound: w,
                kind,
                degree,
            }];
            match kind {
                AidKind::Bandage => {
                    let Some(bid) = bandage_item_in_reach(st, me, who, call.start) else {
                        return Some(fail("thing.none"));
                    };
                    fx.push(Effect::ConsumeItem {
                        item: bid,
                        kg: None,
                    });
                }
                AidKind::Tourniquet => {
                    let Some(tid) = tourniquet_item_in_reach(st, me, call.start) else {
                        return Some(fail("thing.none"));
                    };
                    fx.push(Effect::ConsumeItem {
                        item: tid,
                        kg: None,
                    });
                }
                _ => {}
            }
            let mut r = ok(fx);
            if kind == AidKind::Debride {
                r.time = Span::from_seconds_f64(we_body::care::DEBRIDE_S).ok();
            }
            if kind == AidKind::Press {
                r.time = Some(Span::minutes(i64::from(or.mind.agency.press_minutes)));
            }
            r
        }
        "intox.drink" => {
            let Some(did) = alcoholic_drink_item(st, or, me, call.start) else {
                return Some(fail("thing.none"));
            };
            let Some(it) = st.items.get(did) else {
                return Some(fail("thing.none"));
            };
            let spec = it.spec.as_str().to_string();
            let mass = it.mass_kg;
            let mut fx = Vec::new();
            if makeup::ethanol_g(&spec, mass) > 0.0 {
                let Some(pid) = pid else {
                    return Some(fail("thing.none"));
                };
                let m = mass.min(ALCOHOL_PORTION_KG);
                if m <= 0.0 {
                    return Some(fail("thing.none"));
                }
                // What the drink holds now; without matter of its own that of its kind. A litre of water is a kilogram.
                let (kcal, ml) = match &it.lump {
                    Some(l) => (l.kcal() * m / mass, l.water_kg() * m / mass * 1000.0),
                    None => (
                        makeup::kcal_per_kg(&spec) * m,
                        makeup::water_share(&spec) * m * 1000.0,
                    ),
                };
                let eth = makeup::ethanol_g(&spec, m);
                if eth <= 0.0 {
                    return Some(fail("thing.none"));
                }
                if (kcal.round() as i32) != 0 {
                    fx.push(Effect::Need {
                        who: pid,
                        need: we_contracts::scales::NeedKey::Hunger,
                        delta: kcal.round() as i32,
                    });
                }
                if (ml.round() as i32) != 0 {
                    fx.push(Effect::Need {
                        who: pid,
                        need: we_contracts::scales::NeedKey::Thirst,
                        delta: ml.round() as i32,
                    });
                }
                fx.push(Effect::Intox {
                    who: me,
                    ethanol_g: eth,
                });
                fx.push(Effect::ConsumeItem {
                    item: did,
                    kg: if m >= mass - 1e-6 { None } else { Some(m) },
                });
            } else {
                let g = table_drink_ethanol(st, or, &spec);
                let Some(g) = g.filter(|g| *g > 0.0) else {
                    return Some(fail("thing.none"));
                };
                fx.push(Effect::Intox {
                    who: me,
                    ethanol_g: g,
                });
                fx.push(Effect::ConsumeItem {
                    item: did,
                    kg: None,
                });
            }
            ok(fx)
        }
        "text.read" | "text.write" => {
            let Some(item) = thing_of(call.req) else {
                return Some(fail("text.no_item"));
            };
            if st.items.get(item).is_none() {
                return Some(fail("text.no_item"));
            }
            let literate = pid
                .and_then(|p| st.people.get(p))
                .and_then(|p| p.literacy)
                .is_some_and(|l| l > 0);
            if !literate {
                return Some(fail("text.illiterate"));
            }
            let op = if call.port == "text.read" {
                we_contracts::effect::TextOp::Read
            } else {
                we_contracts::effect::TextOp::Write
            };
            ok(vec![Effect::Text { who: me, item, op }])
        }
        "fight.resolve" => {
            if call.fixed == "surrender" {
                let Some(to) = target_actor(call) else {
                    return Some(fail("no_such"));
                };
                return Some(ok(vec![Effect::Surrender { who: me, to }]));
            }
            let Some(t) = target_actor(call).filter(|t| *t != me && alive(st, *t)) else {
                return Some(fail("no_such"));
            };
            if rolled_fail(call) {
                return Some(fail("fight.failed"));
            }
            match call.fixed {
                "grab" | "hold" | "drag" => ok(vec![
                    Effect::Grab {
                        who: me,
                        target: t,
                        on: true,
                    },
                    Effect::Forced {
                        who: t,
                        cause: ForcedCause::Grabbed,
                    },
                ]),
                "push" => ok(vec![Effect::Forced {
                    who: t,
                    cause: ForcedCause::Pushed,
                }]),
                "release" => ok(vec![Effect::Grab {
                    who: me,
                    target: t,
                    on: false,
                }]),
                _ => return None,
            }
        }
        "obligations.add" => {
            let (Some(me_p), Some(t)) = (pid, target_actor(call).and_then(|a| a.person())) else {
                return Some(fail("no_such"));
            };
            let amount = arg(call, "amount").and_then(|v| v.as_i64()).unwrap_or(0);
            if amount <= 0 {
                return Some(fail("args.amount"));
            }
            let days = arg(call, "due_days")
                .and_then(|v| v.as_i64())
                .unwrap_or(LOAN_DAYS)
                .max(0);
            // The term is counted in the days of the place where the loan is made.
            let day = st.clock_of(me_p).solar_day;
            let due = Some(call.start.saturating_add(day * days));
            let id = we_contracts::keys::ObligationId(st.obligations.next.max(1));
            match call.fixed {
                "debt" => ok(vec![
                    Effect::Money {
                        from: Party::Person(me_p),
                        to: Party::Person(t),
                        amount: Money(amount),
                    },
                    Effect::Obligation {
                        op: ObligationOp::Create {
                            id,
                            debtor: Party::Person(t),
                            creditor: Party::Person(me_p),
                            amount: Money(amount),
                            due,
                        },
                    },
                ]),
                _ => ok(vec![Effect::Obligation {
                    op: ObligationOp::Create {
                        id,
                        debtor: Party::Person(me_p),
                        creditor: Party::Person(t),
                        amount: Money(amount),
                        due,
                    },
                }]),
            }
        }
        "obligations.pay" => {
            let Some(me_p) = pid else {
                return Some(fail("no_such"));
            };
            let t = target_actor(call).and_then(|a| a.person());
            // The named obligation, else the oldest debt in money of the payer to the target. Being late does
            // not end a debt; a promised deed is not paid with coin.
            let named = arg(call, "obligation")
                .and_then(|v| v.as_u64())
                .map(we_contracts::keys::ObligationId);
            use we_mind::person::obligations::Owed;
            let ob = match named {
                Some(id) => st.obligations.get(id),
                None => st
                    .obligations
                    .debts_of(me_p)
                    .into_iter()
                    .find(|o| Some(o.creditor) == t && o.what == Owed::Cash),
            };
            let Some(ob) = ob.filter(|o| o.debtor == me_p && o.payable()) else {
                return Some(fail("obligation.none"));
            };
            let (from, to, left) = (Party::Person(me_p), Party::Person(ob.creditor), ob.owed());
            let mut fx = match &ob.what {
                Owed::Cash => vec![Effect::Money {
                    from,
                    to,
                    amount: Money(i64::from(left)),
                }],
                Owed::Good(g) => {
                    crate::estate::goods_fx(st, me_p, to, g, left, &mut Default::default())
                }
                // Out of his own larder first, the rest out of that of the head of his household.
                Owed::Food { spec, grams } => crate::household::pay_from_purse(
                    st,
                    me_p,
                    vec![Effect::Food {
                        from: FoodAt::Of(from),
                        to: FoodAt::Of(to),
                        spec: spec.clone(),
                        grams: grams.saturating_mul(left),
                    }],
                ),
                Owed::Deed(_) => return Some(fail("obligation.deed")),
            };
            fx.push(Effect::Obligation {
                op: ObligationOp::Close { id: ob.id },
            });
            ok(fx)
        }
        // He goes through the place he stands at.
        "item_act" if call.fixed == "search" => {
            if crate::agents::actor_at(st, me, call.start).is_none() {
                return Some(fail("place.unknown"));
            }
            ok(Vec::new())
        }
        "item_act" => {
            let Some(item) = thing_of(call.req) else {
                return Some(fail("item.no_such"));
            };
            let Some(it) = st.items.get(item) else {
                return Some(fail("item.no_such"));
            };
            // Where it is in the end: what lies in a bag he carries is on him.
            let root = st.items.root(&it.at).cloned();
            let held = matches!(&root, Some(ItemAt::Person { holder, .. }) if *holder == me);
            let here = crate::agents::actor_at(st, me, call.start);
            let on_me = |slot| ItemAt::Person { slot, holder: me };
            let to = match call.fixed {
                "take" | "pick_up" => {
                    let reached = match (&root, here) {
                        (Some(ItemAt::Place { holder, .. }), Some(h)) => *holder == h,
                        (Some(ItemAt::Place { .. }), None) => true,
                        _ => held && matches!(it.at, ItemAt::In { .. }),
                    };
                    if !reached {
                        return Some(fail("item.not_here"));
                    }
                    // Water is carried in a vessel.
                    if it.spec.as_str() == crate::vessel::WATER {
                        return Some(fail("item.cannot_hold"));
                    }
                    on_me(PersonSlot::Hand)
                }
                _ if !held => return Some(fail("item.not_held")),
                "put" | "throw" | "hide" => match here {
                    Some(h) => ItemAt::Place {
                        slot: PlaceSlot::Place,
                        holder: h,
                        pos: None,
                    },
                    None => return Some(fail("place.unknown")),
                },
                "give" => match target_actor(call).filter(|t| *t != me && alive(st, *t)) {
                    Some(t) => ItemAt::Person {
                        slot: PersonSlot::Hand,
                        holder: t,
                    },
                    None => return Some(fail("no_such")),
                },
                "wear" => on_me(PersonSlot::Worn),
                "take_off" | "draw" => on_me(PersonSlot::Hand),
                "stow" => {
                    // Back where the catalogue carries it: a sword goes into its sheath.
                    let slot = match crate::gear::spec(it.spec.as_str())
                        .map(|s| crate::gear::item_slot(s).0)
                    {
                        None | Some(PersonSlot::Worn | PersonSlot::Hand) => PersonSlot::Bag,
                        Some(s) => s,
                    };
                    if slot == PersonSlot::Bag
                        && matches!(it.size, ItemSize::Large | ItemSize::Huge)
                    {
                        return Some(fail("item.too_big"));
                    }
                    on_me(slot)
                }
                _ => return None,
            };
            // Whoever gets it into his hand has to be able to hold it and to carry it with all the rest.
            if let (
                "take" | "pick_up" | "take_off" | "draw" | "give",
                ItemAt::Person { holder, .. },
            ) = (call.fixed, &to)
            {
                if let Err(code) = can_take(st, or, *holder, item, call.start) {
                    return Some(fail(code));
                }
            }
            // "hide" lays the item down and hides it (Effect::ItemHidden, requests/we-sim.md 24); any
            // other move of a hidden item brings it back into view.
            let hidden = call.fixed == "hide";
            // s09 3.18 'give': ownership passes only when the giver owned the thing.
            let heir = match &to {
                ItemAt::Person { holder, .. } if call.fixed == "give" && it.owner == Some(me) => {
                    Some(*holder)
                }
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

/// The first thing that serves, by its number, among those somebody has on him and those that lie where he is.
fn first_near(
    st: &WorldState,
    a: ActorId,
    at: Instant,
    serves: impl Fn(&we_contracts::items::Item) -> bool,
) -> Option<we_core::id::ItemId> {
    use we_contracts::items::ItemAt;
    let here = crate::agents::actor_at(st, a, at);
    let near = |to: &ItemAt| match to {
        ItemAt::Place { holder, .. } => Some(*holder) == here,
        to => to.holder_actor() == Some(a),
    };
    let found = st.items.iter().find(|it| near(&it.at) && serves(it));
    found.map(|it| it.id)
}

fn same_place_or_self(st: &WorldState, me: ActorId, who: ActorId, at: Instant) -> bool {
    if me == who {
        return true;
    }
    let here = |a: ActorId| crate::agents::actor_at(st, a, at);
    match (here(me), here(who)) {
        (Some(a), Some(b)) => a == b,
        _ => false,
    }
}

/// A bandage item (spec in `BANDAGE_SPECS`, not broken) of the helper or lying at his place, else one of the patient.
pub fn bandage_item_in_reach(
    st: &WorldState,
    helper: ActorId,
    patient: ActorId,
    at: Instant,
) -> Option<we_core::id::ItemId> {
    let serves = |it: &we_contracts::items::Item| {
        it.state != we_contracts::scales::ItemState::Broken
            && BANDAGE_SPECS.contains(&it.spec.as_str())
    };
    first_near(st, helper, at, serves).or_else(|| {
        let of_patient = |it: &&we_contracts::items::Item| it.at.holder_actor() == Some(patient);
        let found = (st.items.iter()).find(|it| of_patient(it) && serves(it));
        found.map(|it| it.id)
    })
}

/// \[NEW\] Is there cloth for a dressing `helper` puts on `patient`?
pub fn bandage_for(st: &WorldState, helper: ActorId, patient: ActorId, at: Instant) -> bool {
    bandage_item_in_reach(st, helper, patient, at).is_some()
}

/// Whether `me` has a bandage in reach (menu filter of the bandage verb).
pub fn has_bandage_in_reach(st: &WorldState, me: ActorId, at: Instant) -> bool {
    bandage_item_in_reach(st, me, me, at).is_some()
}

fn tourniquet_item_in_reach(
    st: &WorldState,
    me: ActorId,
    at: Instant,
) -> Option<we_core::id::ItemId> {
    first_near(st, me, at, |it| {
        it.state != we_contracts::scales::ItemState::Broken
            && TOURNIQUET_SPECS.contains(&it.spec.as_str())
    })
}

fn table_drink_ethanol(_st: &WorldState, or: &WorldOracles, spec: &str) -> Option<f64> {
    match or.body.cfg.substances.as_ref().and_then(|t| t.get(spec)) {
        Some(we_contracts::substances::SubstanceUse::Drink { ethanol_g, .. }) => Some(*ethanol_g),
        _ => None,
    }
}

/// An alcoholic item held by `me` or lying at his place, not spoiled: a thing whose make-up has ethanol or a `Drink` row
/// of the world's substance table.
pub fn alcoholic_drink_item(
    st: &WorldState,
    or: &WorldOracles,
    me: ActorId,
    at: Instant,
) -> Option<we_core::id::ItemId> {
    first_near(st, me, at, |it| {
        if it.state == we_contracts::scales::ItemState::Broken || !(it.mass_kg > 0.0) {
            return false;
        }
        if it.lump.as_ref().is_some_and(|l| l.rot() >= Rot::Spoiled) {
            return false;
        }
        let spec = it.spec.as_str();
        makeup::ethanol_g(spec, it.mass_kg) > 0.0
            || table_drink_ethanol(st, or, spec).is_some_and(|g| g > 0.0)
    })
}

/// Whether `me` has an alcoholic item in reach (menu filter of `drink_alcohol`).
pub fn has_alcoholic_drink(st: &WorldState, or: &WorldOracles, me: ActorId, at: Instant) -> bool {
    alcoholic_drink_item(st, or, me, at).is_some()
}

/// Executes the ports `local_port` knows; everything else has no engine.
#[derive(Copy, Clone, Debug, Default)]
pub struct LocalExecutor;

impl ActExecutor for LocalExecutor {
    fn plan(&self, st: &WorldState, or: &WorldOracles, call: &PortCall<'_>) -> Option<HookResult> {
        Some(port_plan(st, or, call).unwrap_or_else(HookResult::no_engine))
    }
    fn execute(
        &mut self,
        st: &mut WorldState,
        or: &WorldOracles,
        call: &PortCall<'_>,
    ) -> HookResult {
        local_port(st, or, call).unwrap_or_else(HookResult::no_engine)
    }
}

/// An upper executor with the local handlers as fallback for the ports it has no engine for.
pub struct WithLocal<E: ActExecutor>(pub E);

impl<E: ActExecutor> ActExecutor for WithLocal<E> {
    fn plan(&self, st: &WorldState, or: &WorldOracles, call: &PortCall<'_>) -> Option<HookResult> {
        let r = self.0.plan(st, or, call)?;
        if !r.ok && r.reason.as_ref().is_some_and(|c| c.as_str() == NO_ENGINE) {
            if let Some(local) = port_plan(st, or, call) {
                return Some(local);
            }
        }
        Some(r)
    }
    fn execute(
        &mut self,
        st: &mut WorldState,
        or: &WorldOracles,
        call: &PortCall<'_>,
    ) -> HookResult {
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
    use we_contracts::actions::{ActionRequest, Verdict};
    use we_contracts::keys::{SpecKey, VerbKey, WoundId};
    use we_contracts::scales::ItemKind;
    use we_core::id::{CellId, SiteId, WorldSeed};
    use we_core::scale::Degree;
    use we_core::time::Instant;

    /// Cloth for a dressing: that of the helper or at his feet before that of the hurt, of his own the one that is longest in the
    /// world, and a torn one or one elsewhere not at all.
    #[test]
    fn the_cloth_of_the_helper_comes_before_that_of_the_hurt() {
        let or = WorldOracles::bare();
        let now = Instant::at_minute(10_000);
        let site = SiteId {
            cell: CellId(7),
            nth: 0,
        };
        let mut st = WorldState::new(WorldSeed(8), now);
        st.add_site(SiteState::new(site, 45.0, 10.0, now, 1440));
        let [me, you] = ["a", "b"].map(|name| {
            let init = PersonInit::new(name, site);
            ActorId::Person(st.add_person(&or, init).expect("person").0)
        });
        let old: Vec<_> = st.items.iter().map(|it| it.id).collect();
        for id in old {
            st.items.remove(id);
        }
        let [here, elsewhere] = [1, 2].map(we_core::id::PlaceId);
        st.whereabouts.relocate(me, here, None, now);
        st.whereabouts.relocate(you, here, None, now);
        let of = |holder| ItemAt::Person {
            slot: PersonSlot::Bag,
            holder,
        };
        let lies = |holder| ItemAt::Place {
            slot: we_contracts::scales::PlaceSlot::Place,
            holder,
            pos: None,
        };
        let mut make = |spec: &str, at: ItemAt| {
            let (kind, spec) = (ItemKind::Misc, SpecKey::new(spec).expect("spec"));
            (st.items).create(&mut st.ids, kind, spec, 0.1, ItemSize::Small, at, None)
        };
        let ids = [
            make("cloth", of(you)),
            make("cloth", lies(elsewhere)),
            make("bread", of(me)),
            make("rag", of(me)),
            make("bandage", lies(here)),
            make("cloth", of(me)),
        ];
        let broken = we_contracts::scales::ItemState::Broken;
        st.items.get_mut(ids[3]).expect("the rag").state = broken;
        let found = |st: &WorldState| bandage_item_in_reach(st, me, you, now);
        for n in [4, 5, 0] {
            assert_eq!(found(&st), Some(ids[n]), "{n}");
            st.items.remove(ids[n]);
        }
        assert_eq!(found(&st), None);
    }

    /// What the menus take for doable is what is done: no verb of the catalogue comes back without an engine.
    #[test]
    fn a_port_is_carried_out_or_not_shown() {
        let or = WorldOracles::bare();
        let now = Instant::at_minute(10_000);
        let site = SiteId {
            cell: CellId(7),
            nth: 0,
        };
        let mut st = WorldState::new(WorldSeed(8), now);
        st.add_site(SiteState::new(site, 45.0, 10.0, now, 1440));
        let [me, you] = ["a", "b"].map(|name| {
            let mut init = PersonInit::new(name, site);
            init.age = Some(30.0);
            ActorId::Person(st.add_person(&or, init).expect("person").0)
        });
        let mut none = Vec::new();
        for entry in action::CATALOG {
            let action::Handler::Port(port, fixed) = entry.handler else {
                continue;
            };
            let mut req = ActionRequest::new(me, VerbKey::new(entry.verb).expect("verb"));
            req.target = Some(match port {
                "door_act" => TargetRef::Door(we_contracts::keys::DoorId(1)),
                _ => TargetRef::Actor(you),
            });
            let call = PortCall {
                req: &req,
                entry,
                port,
                fixed,
                degree: None,
                start: now,
            };
            // The door of the menu (`action::with_port`) says what the handler then does.
            let open = action::with_port(&st, &or, &req, Verdict::accept(None, None));
            let done = local_port(&mut st.clone(), &or, &call);
            let engine = (done.as_ref())
                .is_some_and(|r| r.reason.as_ref().is_none_or(|c| c.as_str() != NO_ENGINE));
            assert!(engine || !open.ok, "{} has no engine", entry.verb);
            none.extend((!engine).then_some(entry.verb));
            let looked = fixed == "search";
            assert!(
                looked || open.ok == done.is_some_and(|r| r.ok),
                "{}",
                entry.verb
            );
        }
        assert_eq!(
            none,
            [
                "go",
                "approach",
                "step_away",
                "sidestep",
                "turn",
                "strike",
                "carry",
                "run",
                "swim",
                "dive",
                "take_cover",
                "pursue",
                "climb_over",
                "knock",
                "ring",
                "look_out",
                "board",
                "leave_transport",
                "wait_transport",
                "buy_ticket",
                "act",
                "act_skilled"
            ]
        );
    }

    /// s09 3.18 'give': the thing goes into the other's hand; it becomes his only when it was the giver's.
    #[test]
    fn hand_over_passes_the_owner_only_of_an_own_thing() {
        let or = WorldOracles::bare();
        let now = Instant::at_minute(10_000);
        let site = SiteId {
            cell: CellId(7),
            nth: 0,
        };
        let mut st = WorldState::new(WorldSeed(8), now);
        st.add_site(SiteState::new(site, 45.0, 10.0, now, 1440));
        let [me, you, third] = ["a", "b", "c"].map(|name| {
            let mut init = PersonInit::new(name, site);
            init.age = Some(30.0);
            ActorId::Person(st.add_person(&or, init).expect("person").0)
        });
        for (owner, after) in [
            (Some(me), Some(you)),
            (Some(third), Some(third)),
            (None, None),
        ] {
            let in_hand = |holder| ItemAt::Person {
                slot: PersonSlot::Hand,
                holder,
            };
            let item = st.items.create(
                &mut st.ids,
                ItemKind::Misc,
                SpecKey::new("bread").expect("key"),
                0.4,
                ItemSize::Small,
                in_hand(me),
                owner,
            );
            let mut req = ActionRequest::new(me, VerbKey::new("hand_over").expect("verb"));
            req.target = Some(TargetRef::Actor(you));
            req.args = SimpleValue::of(&serde_json::json!({ "item": item })).expect("args");
            let (out, _) = action::run(&mut st, &or, &mut LocalExecutor, &req, None);
            assert!(out.done, "owner {owner:?}: {:?}", out.verdict);
            let it = st.items.get(item).expect("item");
            assert_eq!(
                (&it.at, it.owner),
                (&in_hand(you), after),
                "owner before: {owner:?}"
            );
            // His hands are free again for the next loaf.
            st.items.get_mut(item).expect("item").at = ItemAt::Person {
                slot: PersonSlot::Bag,
                holder: you,
            };
        }
    }

    /// A loan of ten days is due after ten sunrises of the place, however long its day is.
    #[test]
    fn a_loan_runs_in_local_days() {
        let or = WorldOracles::bare();
        let now = Instant::at_minute(10_000);
        let site = SiteId {
            cell: CellId(7),
            nth: 0,
        };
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
            req.args =
                SimpleValue::of(&serde_json::json!({ "amount": 5, "due_days": 10 })).expect("args");
            let entry = crate::action::entry("bandage").expect("a verb of the catalogue");
            let call = PortCall {
                req: &req,
                entry,
                port: "obligations.add",
                fixed: "debt",
                degree: None,
                start: now,
            };
            let done = local_port(&mut st, &or, &call).expect("a local port");
            let due = done.effects.iter().find_map(|e| match e {
                Effect::Obligation {
                    op: ObligationOp::Create { due, .. },
                } => Some(*due),
                _ => None,
            });
            assert_eq!(
                due,
                Some(Some(
                    now.saturating_add(Span::minutes(10 * i64::from(day_min)))
                )),
                "{day_min}"
            );
        }
    }

    /// REQ-BODY-10: the aid hook sends the degree that was rolled; an act without a check is a plain success.
    #[test]
    fn the_aid_hook_passes_on_the_rolled_degree() {
        let or = WorldOracles::bare();
        let start = Instant::at_minute(10_000);
        let site = SiteId {
            cell: CellId(9),
            nth: 0,
        };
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
        st.whereabouts
            .relocate(me_a, we_core::id::PlaceId(1), None, start);
        st.whereabouts
            .relocate(patient, we_core::id::PlaceId(1), None, start);
        let w = we_body::types::Wound::new(
            we_checks::ids::WoundId(7),
            we_core::scale::BodyPart::LeftArm,
            we_contracts::scales::WoundKind::Cut,
            3,
            40.0,
            start,
        );
        st.people
            .get_mut(patient_pid)
            .unwrap()
            .body
            .as_mut()
            .unwrap()
            .add_wound(w, &mut Vec::new());
        crate::tests::empty_handed(&mut st, me_a.person().expect("a person"));
        let bid = st.items.create(
            &mut st.ids,
            ItemKind::Misc,
            SpecKey::new("bandage").expect("spec"),
            0.1,
            ItemSize::Small,
            ItemAt::Person {
                slot: PersonSlot::Bag,
                holder: me_a,
            },
            Some(me_a),
        );
        let mut req = ActionRequest::new(me_a, VerbKey::new("bandage").expect("verb"));
        req.target = Some(TargetRef::Actor(patient));
        req.args = SimpleValue::of(&serde_json::json!({"wound": 7})).expect("args");
        let entry = crate::action::entry("bandage").expect("a verb of the catalogue");
        for (rolled, degree) in [
            (Some(Degree::Great), Degree::Great),
            (Some(Degree::Failure), Degree::Failure),
            (Some(Degree::BadFailure), Degree::BadFailure),
            (None, Degree::Success),
        ] {
            let call = PortCall {
                req: &req,
                entry,
                port: "aid",
                fixed: "bandage",
                degree: rolled,
                start,
            };
            let done = local_port(&mut st, &or, &call).expect("a local port");
            assert!(done.ok);
            assert_eq!(
                done.effects,
                vec![
                    Effect::Aid {
                        who: patient,
                        wound: WoundId(7),
                        kind: AidKind::Bandage,
                        degree
                    },
                    Effect::ConsumeItem {
                        item: bid,
                        kg: None
                    }
                ]
            );
        }
    }

    /// A bare world with people of the given ages at one site, each standing in the same place.
    fn people(
        ages: &[f64],
    ) -> (
        WorldOracles,
        WorldState,
        Vec<PersonId>,
        we_core::id::PlaceId,
    ) {
        let or = WorldOracles::bare();
        let now = Instant::at_minute(10_000);
        let site = SiteId {
            cell: CellId(7),
            nth: 0,
        };
        let mut st = WorldState::new(WorldSeed(8), now);
        st.add_site(SiteState::new(site, 45.0, 10.0, now, 1440));
        let place = crate::hazards::place_id(st.seed, site, "square");
        let mut who = Vec::new();
        for (i, age) in ages.iter().enumerate() {
            let mut init = PersonInit::new(format!("p{i}"), site);
            init.age = Some(*age);
            let p = st.add_person(&or, init).expect("person").0;
            st.whereabouts
                .relocate(ActorId::Person(p), place, None, now);
            who.push(p);
        }
        (or, st, who, place)
    }

    fn act(
        st: &mut WorldState,
        or: &WorldOracles,
        me: PersonId,
        verb: &str,
        target: Option<TargetRef>,
        args: serde_json::Value,
    ) -> we_contracts::actions::Outcome {
        let mut req = ActionRequest::new(ActorId::Person(me), VerbKey::new(verb).expect("verb"));
        req.target = target;
        req.args = SimpleValue::of(&args).expect("args");
        let at = st.now;
        action::run(st, or, &mut LocalExecutor, &req, Some(at)).0
    }

    fn reason(o: &we_contracts::actions::Outcome) -> Option<&str> {
        o.verdict.reason.as_ref().map(|c| c.as_str())
    }

    /// Strength decides what is picked up, and what is picked up weighs.
    #[test]
    fn a_child_leaves_the_heavy_thing_and_a_sack_weighs() {
        let (or, mut st, who, place) = people(&[8.0, 30.0]);
        let lying = ItemAt::Place {
            slot: PlaceSlot::Place,
            holder: place,
            pos: None,
        };
        let chest = st.items.create(
            &mut st.ids,
            ItemKind::Misc,
            SpecKey::new("chest").expect("key"),
            60.0,
            ItemSize::Large,
            lying.clone(),
            None,
        );
        let out = act(
            &mut st,
            &or,
            who[0],
            "pick_up",
            None,
            serde_json::json!({ "item": chest }),
        );
        assert!(!out.done);
        assert!(
            matches!(reason(&out), Some("item.too_heavy" | "item.cannot_hold")),
            "{:?}",
            out.verdict
        );
        assert_eq!(st.items.get(chest).expect("chest").at, lying);

        let sack = st.items.create(
            &mut st.ids,
            ItemKind::Misc,
            SpecKey::new("sack").expect("key"),
            30.0,
            ItemSize::Large,
            lying,
            None,
        );
        let (kg, at) = (crate::gear::gear_kg(&st, who[1]), st.now);
        let walks = |st: &WorldState| {
            crate::oracles::WalkPace::of(st, &or, who[1], at)
                .expect("a body")
                .outdoors_ms
        };
        let pace = walks(&st);
        let out = act(
            &mut st,
            &or,
            who[1],
            "pick_up",
            None,
            serde_json::json!({ "item": sack }),
        );
        assert!(out.done, "{:?}", out.verdict);
        assert!((crate::gear::gear_kg(&st, who[1]) - kg - 30.0).abs() < 1e-9);
        assert!(walks(&st) < pace, "a load slows him");
    }

    /// The item is the truth: mail laid down is off his back at once, without a sync.
    #[test]
    fn mail_laid_down_weighs_no_more() {
        let (or, mut st, who, _) = people(&[30.0]);
        let me = ActorId::Person(who[0]);
        st.people
            .get_mut(who[0])
            .expect("me")
            .econ
            .stock
            .0
            .insert(we_contracts::keys::GoodId::new("mail").expect("good"), 1);
        crate::gear::materialize_items(&mut st, who[0]);
        let mail = st
            .items
            .on(me)
            .into_iter()
            .find(|i| i.spec.as_str() == "mail")
            .expect("mail")
            .id;
        let kg = crate::gear::gear_kg(&st, who[0]);
        let out = act(
            &mut st,
            &or,
            who[0],
            "put",
            None,
            serde_json::json!({ "item": mail }),
        );
        assert!(out.done, "{:?}", out.verdict);
        assert!((kg - crate::gear::gear_kg(&st, who[0]) - 9.0).abs() < 1e-9);
    }

    /// A door nobody has touched stands open; from inside a bolt needs no key, from outside a lock does.
    #[test]
    fn one_door_rule() {
        let (or, mut st, who, place) = people(&[30.0, 30.0]);
        let other = crate::hazards::place_id(
            st.seed,
            SiteId {
                cell: CellId(7),
                nth: 0,
            },
            "other",
        );
        let now = st.now;
        st.whereabouts
            .relocate(ActorId::Person(who[1]), other, None, now);
        let (inside, outside, d) = (
            ActorId::Person(who[0]),
            ActorId::Person(who[1]),
            crate::marks::door_of(place),
        );
        assert_eq!(
            door_result(&st, &or, inside, d, "open", now),
            Err("door.already")
        );
        assert_eq!(
            door_result(&st, &or, inside, d, "lock", now),
            Err("door.open")
        );
        assert_eq!(
            door_result(&st, &or, outside, d, "lock", now),
            Err("door.no_key")
        );
        let door = Some(TargetRef::Door(d));
        for verb in ["close", "lock"] {
            let req = ActionRequest {
                target: door.clone(),
                ..ActionRequest::new(inside, VerbKey::new("wait").expect("verb"))
            };
            let entry = action::entry("bandage").expect("a verb of the catalogue");
            let call = PortCall {
                req: &req,
                entry,
                port: "door_act",
                fixed: verb,
                degree: None,
                start: now,
            };
            let done = local_port(&mut st, &or, &call).expect("a local port");
            assert!(done.ok, "{verb}: {:?}", done.reason);
            crate::effects::apply_effects(&mut st, &or, &done.effects, None, now)
                .expect("the door moves");
        }
        assert_eq!(st.marks.door_now(d), DoorState::Locked);
        assert_eq!(
            door_result(&st, &or, outside, d, "open", now),
            Err("door.locked")
        );
        assert_eq!(
            door_result(&st, &or, outside, d, "unlock", now),
            Err("door.no_key")
        );
        assert_eq!(
            door_result(&st, &or, inside, d, "unlock", now),
            Ok(DoorState::Closed)
        );
        assert_eq!(
            door_result(&st, &or, outside, d, "break", now),
            Ok(DoorState::Open)
        );
    }

    /// Coin pays a debt in money, never a promised deed.
    #[test]
    fn repay_takes_money_only_for_money() {
        use we_mind::person::obligations::Owed;
        let (or, mut st, who, _) = people(&[30.0, 30.0]);
        st.people
            .get_mut(who[1])
            .expect("creditor")
            .econ
            .wallet
            .cash = Money(100);
        let lent = act(
            &mut st,
            &or,
            who[1],
            "lend",
            Some(TargetRef::Actor(ActorId::Person(who[0]))),
            serde_json::json!({ "amount": 40 }),
        );
        assert!(lent.done, "{:?}", lent.verdict);
        let id = st.obligations.debts_of(who[0]).first().expect("a debt").id;
        let entry = action::entry("bandage").expect("a verb of the catalogue");
        let mut req =
            ActionRequest::new(ActorId::Person(who[0]), VerbKey::new("wait").expect("verb"));
        req.target = Some(TargetRef::Actor(ActorId::Person(who[1])));
        let start = st.now;
        let pay = |st: &mut WorldState| {
            local_port(
                st,
                &or,
                &PortCall {
                    req: &req,
                    entry,
                    port: "obligations.pay",
                    fixed: "",
                    degree: None,
                    start,
                },
            )
            .expect("a local port")
        };
        let done = pay(&mut st);
        assert_eq!(
            done.effects,
            vec![
                Effect::Money {
                    from: Party::Person(who[0]),
                    to: Party::Person(who[1]),
                    amount: Money(40)
                },
                Effect::Obligation {
                    op: ObligationOp::Close { id }
                }
            ]
        );
        // The same debt as a promise to help: nothing in money is owed any more, and named it is a deed.
        st.obligations.items.get_mut(&id).expect("the debt").what =
            Owed::Deed("help_harvest".to_string());
        assert_eq!(
            pay(&mut st)
                .reason
                .map(|c| c.as_str().to_string())
                .as_deref(),
            Some("obligation.none")
        );
        req.args = SimpleValue::of(&serde_json::json!({ "obligation": id.0 })).expect("args");
        let named = local_port(
            &mut st,
            &or,
            &PortCall {
                req: &req,
                entry,
                port: "obligations.pay",
                fixed: "",
                degree: None,
                start,
            },
        )
        .expect("a local port");
        assert_eq!(
            named.reason.map(|c| c.as_str().to_string()).as_deref(),
            Some("obligation.deed")
        );
    }
}
