//! Quenching a fire, fleeing from it, and the link of the fire acts.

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
        Some(FireBody::Cell(c)) => {
            c.state = CellFireState::Burnt;
            c.progress.clear();
        }
        None => return ActionResult::refused(PortFail::NoFire),
    }
    if fid == STACK {
        s.fire.changes.push(FireChange::Out);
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

impl Link for FireActsLink {
    fn id(&self) -> LinkId {
        LinkId::FireActs
    }
    fn scene_start(&self, s: &mut Scene, w: &mut LinkWorld<'_>) -> LinkResult<()> {
        if let Some(or) = w.oracles {
            we_sim::fires::hearth_out(w.state, or, s.place, s.start);
        }
        super::super::refresh(s, w.state);
        place_fires_from_world(s);
        build_room_fire(s);
        rooms_as_they_are(s, w);
        hazard_fires(s, w);
        Ok(())
    }
    /// The world learns what became of the rooms that burnt here.
    fn scene_end(
        &self,
        s: &mut Scene,
        _w: &mut LinkWorld<'_>,
        _l: Option<&we_contracts::scene::SceneLog>,
    ) -> LinkResult<()> {
        tell_burnt(s, true);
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
