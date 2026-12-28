//! Quenching a fire, fleeing from it, the fire ports (heat, fan, dry and others) and the link that declares them.

use super::*;

/// Quench (w2 3.4, bug 7.8 fixed): people and items go out at once; a small flame always; a big
/// source, the room and cells by the cover-or-cooling criterion with the water held.
pub(super) fn apply_quench(s: &mut Scene, a: ActorId, i: &Intent) -> ActionResult {
    let offered = offer_quench(s, a);
    if !offered.contains(&i.target) {
        return ActionResult::refused(PortFail::NoReach);
    }
    let dt = s.step_s;
    let water = water_held(s, a);
    let kg: f64 = water
        .iter()
        .filter_map(|w| s.items.get(w))
        .map(|x| f64::from(x.water_units))
        .sum();
    let t_w = water
        .first()
        .and_then(|w| s.items.get(w))
        .and_then(|x| x.temp_c)
        .or(s.air_c());
    let r = reach_m(s, a);
    let cover = math::PI * r * r;
    let use_water = |s: &mut Scene| {
        for w in &water {
            if let Some(x) = s.items.get_mut(w) {
                x.water_units = 0;
            }
        }
    };
    match i.target.clone() {
        Target::Actor(v) => {
            if let Some(af) = s.fire.aflame.remove(&v) {
                s.fire.carried.remove(&af.fire);
                if let Some(PlaceFire {
                    body: FireBody::Source(src),
                    ..
                }) = s.fire.fires.get_mut(&af.fire)
                {
                    src.lit = false;
                }
            }
            ActionResult::done(Feel::Done).on(Target::Actor(v))
        }
        Target::Item(it) => {
            if let Some(x) = s.items.get_mut(&it).filter(|x| x.lit()) {
                x.state = ItemState::Whole;
                s.effects.push(Effect::ItemState {
                    item: it,
                    from: None,
                    to: ItemState::Whole,
                });
            }
            ActionResult::done(Feel::Done).on(Target::Item(it))
        }
        Target::Fire(fid) => {
            let p = power_of(s, fid);
            let is_cell = matches!(
                s.fire.fires.get(&fid).map(|f| &f.body),
                Some(FireBody::Cell(_))
            );
            let area = s.fire.fires.get(&fid).map_or(0.0, source_area_m2);
            let small = !is_cell && p <= s.config.small_flame_w;
            if small {
                return quench_fire(s, fid);
            }
            if kg <= 0.0 {
                return ActionResult {
                    done: false,
                    feel: Some(Feel::Partial),
                    reason: Some(PortFail::NoWater),
                    target: Target::Fire(fid),
                    ..Default::default()
                };
            }
            let Some(t) = t_w else {
                s.gap(LinkId::FireActs, "fire.quench_temp", "no water temperature");
                return ActionResult::refused(PortFail::NoEnv);
            };
            let Some(boil) = boil_c(s) else {
                return ActionResult::refused(PortFail::NoEnv);
            };
            // a cell: the spec criterion (the cells in reach are drowned, or the moment's cooling beats
            // the cell's power). A large source (bug 8): its bed lies within reach, so it must be
            // drowned by enough water (DROWN_KG_M2 over the bed) or the water must hold it below
            // pyrolysis for QUENCH_HOLD_S \[NEW\]
            let ok = if is_cell {
                area <= cover || water_cooling_at_w(kg, dt, t, boil) >= p
            } else {
                let drowned = area <= cover && kg >= DROWN_KG_M2 * area;
                drowned || water_cooling_at_w(kg, dt.max(QUENCH_HOLD_S), t, boil) >= p
            };
            if ok {
                use_water(s);
                quench_fire(s, fid)
            } else {
                ActionResult {
                    done: false,
                    feel: Some(Feel::Partial),
                    reason: Some(PortFail::NoWater),
                    target: Target::Fire(fid),
                    ..Default::default()
                }
            }
        }
        Target::House => {
            let Some(t) = t_w else {
                return ActionResult::refused(PortFail::NoEnv);
            };
            if kg <= 0.0 {
                return ActionResult::refused(PortFail::NoWater);
            }
            let Some(boil) = boil_c(s) else {
                return ActionResult::refused(PortFail::NoEnv);
            };
            let cooling = water_cooling_at_w(kg, dt, t, boil);
            let ok = s.fire.room.as_mut().is_some_and(|rf| {
                let here = rf.here;
                rf.building
                    .extinguish(here, cooling, cover)
                    .unwrap_or(false)
            });
            if ok {
                use_water(s);
                if let Some(PlaceFire {
                    body: FireBody::Source(src),
                    ..
                }) = s.fire.fires.get_mut(&FireId::Room)
                {
                    src.lit = false;
                }
                ActionResult {
                    done: true,
                    feel: Some(Feel::Done),
                    public: Some(SceneEventKind::FireOut {
                        fire: FireId::Room,
                        cause: FireOutCause::Quenched,
                    }),
                    target: Target::House,
                    ..Default::default()
                }
            } else {
                ActionResult {
                    done: false,
                    feel: Some(Feel::Partial),
                    target: Target::House,
                    ..Default::default()
                }
            }
        }
        _ => ActionResult::refused(PortFail::NoFire),
    }
}

pub(super) fn quench_fire(s: &mut Scene, fid: FireId) -> ActionResult {
    match s.fire.fires.get_mut(&fid).map(|f| &mut f.body) {
        Some(FireBody::Source(src)) => src.lit = false,
        Some(FireBody::Cell(c)) => c.state = CellState::Burnt,
        None => return ActionResult::refused(PortFail::NoFire),
    }
    ActionResult {
        done: true,
        feel: Some(Feel::Done),
        public: Some(SceneEventKind::FireOut {
            fire: fid,
            cause: FireOutCause::Quenched,
        }),
        target: Target::Fire(fid),
        ..Default::default()
    }
}

pub(super) fn danger(s: &Scene, a: ActorId) -> bool {
    s.fire.room.as_ref().is_some_and(|r| r.any_burning())
        || s.fire.fed.get(&a).is_some_and(|f| *f > 0.0)
        || s.fire
            .fires
            .values()
            .any(|f| f.lit() && matches!(f.body, FireBody::Cell(_)))
}

/// Offer of "flee the fire": able, a known run speed above 0 (a leg that carries nobody gives a known
/// speed of 0: no flight to offer) and a fire that endangers him.
pub(super) fn offer_flee(s: &Scene, a: ActorId) -> Vec<Target> {
    if s.actor(a)
        .is_some_and(|x| x.able() && x.run_ms.is_some_and(|v| v > 0.0))
        && danger(s, a)
    {
        vec![Target::None]
    } else {
        vec![]
    }
}

/// Flee the fire: run toward the door indoors, else away from the nearest lit fire.
pub(super) fn apply_flee(s: &mut Scene, a: ActorId, _i: &Intent) -> ActionResult {
    let Some(me) = s.actor(a).cloned() else {
        return ActionResult::refused(PortFail::NoBody);
    };
    let (Some(p), Some(v)) = (me.pos, me.run_ms) else {
        return ActionResult::refused(PortFail::NoBody);
    };
    let step = v * s.step_s;
    let np = match (s.indoors, s.door_xy) {
        (true, Some(d)) => geom::toward(p, d, step),
        _ => {
            let (_, nearest) = super::super::flux_at(s, a);
            let src = nearest
                .and_then(|f| s.fire.fires.get(&f).map(|x| x.at))
                .unwrap_or(Xy::new(s.side_m / 2.0, s.side_m / 2.0));
            geom::away(p, src, step)
        }
    };
    s.set_pos(a, np);
    let moved = s.pos(a).is_some_and(|q| q.dist(p) > 1e-9);
    ActionResult {
        done: moved,
        feel: Some(if moved { Feel::Done } else { Feel::Refused }),
        ..Default::default()
    }
}

// ------------------------------------------------------------------ ports

/// The fire of `ids` whose edge is nearest to the actor (ties by id).
pub(super) fn nearest_fire(
    s: &Scene,
    a: ActorId,
    ids: impl Iterator<Item = FireId>,
) -> Option<FireId> {
    let p = s.pos(a)?;
    ids.filter_map(|id| {
        s.fire
            .fires
            .get(&id)
            .map(|f| (p.dist(f.at) - f.radius_m, id))
    })
    .min_by(|x, y| x.0.total_cmp(&y.0).then(x.1.cmp(&y.1)))
    .map(|(_, id)| id)
}

pub(super) fn nearest_lit_in_reach(s: &Scene, a: ActorId) -> Option<FireId> {
    nearest_fire(
        s,
        a,
        s.fire
            .fires
            .iter()
            .filter(|(_, f)| f.lit() && in_reach(s, a, f))
            .map(|(id, _)| *id),
    )
}

/// The nearest fire the actor is offered to quench. Burning clothes and the burning room are fires of
/// their own, quenched as a person and as the house, so they are never picked here.
pub(super) fn nearest_quenchable(s: &Scene, a: ActorId) -> Option<FireId> {
    nearest_fire(
        s,
        a,
        offer_quench(s, a).into_iter().filter_map(|t| {
            if let Target::Fire(id) = t {
                Some(id)
            } else {
                None
            }
        }),
    )
}

/// fire.heat: query "is a lit fire in reach?" or heat an item in a pot (boil, melt, warm).
pub(super) fn port_heat(s: &mut Scene, a: ActorId, c: &PortCall) -> PortReply {
    let fire = nearest_lit_in_reach(s, a);
    if c.primitive == Primitive::Query {
        return match fire {
            Some(f) => PortReply::ok()
                .with("lit", 1.0)
                .with("power_w", power_of(s, f)),
            None => PortReply::ok().with("lit", 0.0),
        };
    }
    if c.primitive == Primitive::Stop {
        s.fire.heat_jobs.remove(&a);
        return PortReply::done();
    }
    let Some(fid) = fire else {
        return PortReply::fail(PortFail::NoFire);
    };
    if !s.fire.heat_jobs.contains_key(&a) {
        let Some(item) = c
            .patient
            .item()
            .or_else(|| s.held_items(a).first().copied())
        else {
            return PortReply::fail(PortFail::NoItem);
        };
        let Some(it) = s.items.get(&item).cloned() else {
            return PortReply::fail(PortFail::NoItem);
        };
        let Some(air) = s.air_c() else {
            s.gap(LinkId::FireActs, "fire.heat.air_c", item.0);
            return PortReply::fail(PortFail::NoEnv);
        };
        let method = c.method.as_deref().unwrap_or("warm");
        let (need, goal, melt) = match method {
            "boil" => {
                let m = f64::from(it.water_units).max(it.cap_l.unwrap_or(1.0).round());
                let Some(boil) = boil_c(s) else {
                    return PortReply::fail(PortFail::NoEnv);
                };
                let t0 = it.temp_c.unwrap_or(air);
                (m * WATER_C * (boil - t0).max(0.0), boil, 0.0)
            }
            "melt" => {
                let m = c.amount.unwrap_or(it.mass_kg).max(0.0);
                let t0 = air.min(0.0);
                (m * (ICE_C * (0.0 - t0) + L_FUSION), 0.0, m)
            }
            _ => {
                let t0 = it.temp_c.unwrap_or(air);
                // the water in the food gets no hotter than its boiling point in this air
                let Some(boil) = boil_c(s) else {
                    return PortReply::fail(PortFail::NoEnv);
                };
                let goal = REHEAT_C.min(boil);
                (it.mass_kg * WATER_C * (goal - t0).max(0.0), goal, 0.0)
            }
        };
        s.fire.heat_jobs.insert(
            a,
            super::super::HeatJob {
                item,
                need_j: need,
                j: 0.0,
                goal_c: goal,
                melt_kg: melt,
            },
        );
    }
    let p = power_of(s, fid);
    let dt = s.step_s;
    let Some(job) = s.fire.heat_jobs.get_mut(&a) else {
        return PortReply::fail(PortFail::NoItem);
    };
    // absorbed power: contact flux 50 kW/m2 over the pot area, capped by the fire's power
    let absorbed = (super::super::FLAME_CONTACT_KW_M2 * 1000.0 * POT_AREA_M2).min(p);
    job.j += absorbed * dt;
    if job.j >= job.need_j {
        let job = job.clone();
        s.fire.heat_jobs.remove(&a);
        if let Some(x) = s.items.get_mut(&job.item) {
            x.temp_c = Some(job.goal_c);
            x.water_units += job.melt_kg.round() as u32;
        }
        return PortReply::done().with("c", job.goal_c);
    }
    PortReply::ok().with("j", job.j).with("need_j", job.need_j)
}

/// \[NEW\] fire.fan (w2 7.9): fanning a campfire in reach multiplies its power by (1 + fan_k) this moment.
/// Fanning embers or tinder in the hands also raises the next kindle's success: a failed tinder roll
/// of a kindle by the fanner in this or the next moment gets one more roll (the fanned air)
/// \[NEW\] (w2 7.9 "and raises kindle success": p becomes 1 - (1 - p)^2).
pub(super) fn port_fan(s: &mut Scene, a: ActorId, _c: &PortCall) -> PortReply {
    let target = lit_fuelable_in_reach(s, a)
        .into_iter()
        .next()
        .or_else(|| dead_fires_in_reach(s, a).into_iter().next());
    match target {
        Some(f) => {
            s.fire.fanned.insert(f);
            s.fire.fanners.insert(a, s.moment);
            PortReply::ok().with("k", s.config.fan_k)
        }
        None if !wood_held(s, a).is_empty() => {
            s.fire.fanners.insert(a, s.moment);
            PortReply::ok().with("k", s.config.fan_k)
        }
        None => PortReply::fail(PortFail::NoFire),
    }
}

/// The actor fanned in this or the last moment.
pub fn fanned_by(s: &Scene, a: ActorId) -> bool {
    s.fire.fanners.get(&a).is_some_and(|m| m + 1 >= s.moment)
}

/// fire.dry: flux at the actor x 1000 W/m2 evaporates water held in the clothes.
pub(super) fn port_dry(s: &mut Scene, a: ActorId, _c: &PortCall) -> PortReply {
    let q = super::super::flux_at(s, a).0;
    if q <= 0.0 {
        return PortReply::fail(PortFail::NoFire);
    }
    let dt = s.step_s;
    let Some(x) = s.actor_mut(a) else {
        return PortReply::fail(PortFail::NoBody);
    };
    let area = x.clothing.area_m2.unwrap_or(0.9);
    let kg =
        (q.min(CONTINUOUS_SAFE_KW_M2 * 2.0) * 1000.0 * area * dt / L_VAP).min(x.clothing.water_kg);
    x.clothing.water_kg -= kg;
    let done = x.clothing.water_kg <= 1e-3;
    PortReply {
        ok: true,
        finished: done,
        ..Default::default()
    }
    .with("dried_kg", kg)
}

pub(super) fn via(
    f: fn(&mut Scene, ActorId, &Intent) -> ActionResult,
    action: ActionId,
    s: &mut Scene,
    a: ActorId,
    c: &PortCall,
) -> PortReply {
    let target = if c.patient != Target::None {
        c.patient.clone()
    } else {
        c.destination.clone()
    };
    let r = f(s, a, &Intent::new(action, target));
    PortReply {
        ok: r.done,
        reason: r.reason,
        finished: true,
        ..Default::default()
    }
}

pub(super) fn port_kindle(s: &mut Scene, a: ActorId, c: &PortCall) -> PortReply {
    via(apply_kindle, ActionId::FireKindle, s, a, c)
}

pub(super) fn port_feed(s: &mut Scene, a: ActorId, c: &PortCall) -> PortReply {
    via(apply_feed, ActionId::FireFeed, s, a, c)
}

pub(super) fn port_set(s: &mut Scene, a: ActorId, c: &PortCall) -> PortReply {
    via(apply_set, ActionId::FireSet, s, a, c)
}

/// fire.quench: the fire, person, thing or house named as patient or destination; with neither, the
/// nearest fire the actor can quench (none: refused, nothing in reach).
pub(super) fn port_quench(s: &mut Scene, a: ActorId, c: &PortCall) -> PortReply {
    let mut c2 = c.clone();
    if c2.patient == Target::None && c2.destination == Target::None {
        if let Some(f) = nearest_quenchable(s, a) {
            c2.patient = Target::Fire(f);
        }
    }
    via(apply_quench, ActionId::FireQuench, s, a, &c2)
}

pub(super) fn port_ignite(s: &mut Scene, a: ActorId, c: &PortCall) -> PortReply {
    if c.patient
        .item()
        .is_some_and(|i| s.items.get(&i).is_some_and(|x| x.torch))
    {
        return via(apply_torch, ActionId::FireTorch, s, a, c);
    }
    via(apply_set, ActionId::FireSet, s, a, c)
}

pub(super) fn port_carry(s: &mut Scene, a: ActorId, _c: &PortCall) -> PortReply {
    if s.held_items(a)
        .iter()
        .any(|i| s.items.get(i).is_some_and(|x| x.lit()))
    {
        PortReply::ok()
    } else {
        PortReply::fail(PortFail::NoFire)
    }
}

impl Link for FireActsLink {
    fn id(&self) -> LinkId {
        LinkId::FireActs
    }
    fn scene_start(&self, s: &mut Scene, w: &mut LinkWorld<'_>) -> LinkResult<()> {
        place_fires_from_world(s);
        build_room_fire(s);
        hazard_fires(s, w);
        Ok(())
    }
    fn resolve(&self, s: &mut Scene, _moves: &Moves) -> LinkResult<Vec<SceneEvent>> {
        let mut out = follow_and_aflame(s);
        out.extend(burn_down(s));
        out.extend(room_step(s));
        out.extend(ground_items_catch(s));
        out.extend(bodies_in_cells(s));
        Ok(out)
    }
    fn actions(&self) -> Vec<ActionDecl> {
        vec![
            ActionDecl {
                id: ActionId::FireKindle,
                offer: Some(offer_kindle),
                apply: apply_kindle,
                hidden: false,
            },
            ActionDecl {
                id: ActionId::FireFeed,
                offer: Some(offer_feed),
                apply: apply_feed,
                hidden: false,
            },
            ActionDecl {
                id: ActionId::FireSet,
                offer: Some(offer_set),
                apply: apply_set,
                hidden: false,
            },
            ActionDecl {
                id: ActionId::FireTorch,
                offer: Some(offer_torch),
                apply: apply_torch,
                hidden: false,
            },
            ActionDecl {
                id: ActionId::FireQuench,
                offer: Some(offer_quench),
                apply: apply_quench,
                hidden: false,
            },
            ActionDecl {
                id: ActionId::FireFlee,
                offer: Some(offer_flee),
                apply: apply_flee,
                hidden: false,
            },
        ]
    }
    fn ports(&self) -> Vec<(PortId, PortFn)> {
        vec![
            (PortId::FireHeat, port_heat as PortFn),
            (PortId::FireFan, port_fan as PortFn),
            (PortId::FireDry, port_dry as PortFn),
            (PortId::FireKindle, port_kindle as PortFn),
            (PortId::FireFeed, port_feed as PortFn),
            (PortId::FireSet, port_set as PortFn),
            (PortId::FireQuench, port_quench as PortFn),
            (PortId::FireExtinguish, port_quench as PortFn),
            (PortId::FireIgnite, port_ignite as PortFn),
            (PortId::FireCarry, port_carry as PortFn),
        ]
    }
}

pub(super) fn water_held(s: &Scene, a: ActorId) -> Vec<ItemId> {
    s.held_items(a)
        .into_iter()
        .filter(|i| s.items.get(i).is_some_and(|x| x.water_units > 0))
        .collect()
}

/// What the actor can quench now (the quench offer rows).
pub(super) fn offer_quench(s: &Scene, a: ActorId) -> Vec<Target> {
    if !s.actor(a).is_some_and(|x| x.able()) {
        return vec![];
    }
    let mut out = Vec::new();
    let me = s.pos(a);
    let r = reach_m(s, a);
    for v in s.fire.aflame.keys() {
        if *v == a || me.zip(s.pos(*v)).is_some_and(|(p, q)| p.dist(q) <= r) {
            out.push(Target::Actor(*v));
        }
    }
    for it in s.items.values() {
        if it.holder == Some(a) && it.lit() && !it.in_bag() {
            out.push(Target::Item(it.id));
        }
    }
    for (id, f) in &s.fire.fires {
        if !f.lit() || s.fire.carried.contains_key(id) {
            continue;
        }
        match id {
            FireId::Room => {}
            FireId::Cloth(_) => {}
            _ if in_reach(s, a, f) => out.push(Target::Fire(*id)),
            _ => {}
        }
    }
    if s.fire
        .room
        .as_ref()
        .is_some_and(|r| r.here_phase().burning())
    {
        out.push(Target::House);
    }
    out
}
