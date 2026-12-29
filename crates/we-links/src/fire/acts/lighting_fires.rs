//! Kindling, feeding and setting fires, lighting torches, and clothes that catch fire, also on bodies in burning cells.

use super::*;

/// \[NEW\] Bodies standing in a burning cell catch their clothes through the same catches() check (w2 8).
pub(super) fn bodies_in_cells(s: &mut Scene) -> Vec<SceneEvent> {
    let mut out = Vec::new();
    let ids: Vec<ActorId> = s
        .actors
        .values()
        .filter(|a| a.alive && a.pos.is_some() && !s.fire.aflame.contains_key(&a.id))
        .map(|a| a.id)
        .collect();
    for a in ids {
        let Some(p) = s.pos(a) else { continue };
        let inside =
            s.fire.fires.values().any(|f| {
                f.lit() && matches!(f.body, FireBody::Cell(_)) && p.dist(f.at) <= f.radius_m
            });
        if inside {
            if let Some(e) = catch_clothes(s, a) {
                out.push(e);
            }
        }
    }
    out
}

// ------------------------------------------------------------------ actions

pub(super) fn dead_fires_in_reach(s: &Scene, a: ActorId) -> Vec<FireId> {
    s.fire
        .fires
        .iter()
        .filter(|(id, f)| fuelable(id) && !f.lit() && !s.fire.carried.contains_key(id) && matches!(&f.body, FireBody::Source(src) if src.kind == SourceKind::Campfire && src.fuel_kg > 0.0) && in_reach(s, a, f))
        .map(|(id, _)| *id)
        .collect()
}

pub(super) fn lit_fuelable_in_reach(s: &Scene, a: ActorId) -> Vec<FireId> {
    s.fire
        .fires
        .iter()
        .filter(|(id, f)| {
            fuelable(id)
                && f.lit()
                && !s.fire.carried.contains_key(id)
                && matches!(&f.body, FireBody::Source(src) if src.kind == SourceKind::Campfire)
                && in_reach(s, a, f)
        })
        .map(|(id, _)| *id)
        .collect()
}

pub(super) fn offer_kindle(s: &Scene, a: ActorId) -> Vec<Target> {
    if !can_fire(s, a) {
        return vec![];
    }
    let mut out: Vec<Target> = dead_fires_in_reach(s, a)
        .into_iter()
        .map(Target::Fire)
        .collect();
    // A place has one fire: who has wood where one stands feeds that.
    if !wood_held(s, a).is_empty() && !s.fire.fires.contains_key(&STACK) {
        out.push(Target::None);
    }
    out
}

/// Where somebody lays what he sets on fire: at arm's length before him, not under his own feet.
pub(super) fn before_him(s: &Scene, a: ActorId) -> Xy {
    let Some(p) = s.pos(a) else {
        return Xy::default();
    };
    let deg = s.actor(a).map_or(0.0, |x| math::to_rad(x.facing.deg()));
    let r = geom::FIST_REACH_M;
    let at = Xy::new(p.x + r * math::sin(deg), p.y + r * math::cos(deg));
    let at = geom::clamp_arena(at, s.side_m);
    if at.dist(p) >= r / 2.0 {
        return at;
    }
    // He faces a wall.
    geom::toward(p, Xy::new(s.side_m / 2.0, s.side_m / 2.0), r)
}

/// The nearest point of the walls of the room; None = he does not reach it, or there are none.
pub(super) fn wall_in_reach(s: &Scene, a: ActorId) -> Option<Xy> {
    let p = s.pos(a).filter(|_| s.indoors)?;
    let m = s.side_m;
    let walls = [
        Xy::new(0.0, p.y),
        Xy::new(m, p.y),
        Xy::new(p.x, 0.0),
        Xy::new(p.x, m),
    ];
    let near = walls
        .into_iter()
        .min_by(|x, y| p.dist(*x).total_cmp(&p.dist(*y)))?;
    (p.dist(near) <= reach_m(s, a)).then_some(near)
}

/// Kindle (w2 3.4): relight a dead hearth or start a new fire from held wood. Wet checks come before
/// the roll; an unknown water share refuses the whole stack.
pub(super) fn apply_kindle(s: &mut Scene, a: ActorId, i: &Intent) -> ActionResult {
    if !can_fire(s, a) {
        return ActionResult::refused(no_fire_reason(s, a));
    }
    let Some(tinder) = tinder_moisture(s) else {
        s.gap(LinkId::FireActs, "fire.tinder", "no humidity");
        return ActionResult::refused(PortFail::NoEnv);
    };
    let Some(air) = s.air_c() else {
        s.gap(LinkId::FireActs, "fire.air", "no air temperature");
        return ActionResult::refused(PortFail::NoEnv);
    };
    let relight = i
        .target
        .fire()
        .filter(|f| dead_fires_in_reach(s, a).contains(f));
    let (wood, moisture) = if let Some(fid) = relight {
        let m = match s.fire.fires.get(&fid).map(|f| &f.body) {
            Some(FireBody::Source(src)) => src.moisture_pct,
            _ => 0.0,
        };
        (vec![], m)
    } else if s.fire.fires.contains_key(&STACK) {
        // The place has its fire, and he does not reach it.
        return ActionResult::refused(PortFail::NoReach);
    } else {
        let wood = wood_held(s, a);
        if wood.is_empty() {
            return ActionResult::refused(PortFail::NoItem);
        }
        let mut parts = Vec::new();
        for w in &wood {
            let Some(it) = s.items.get(w) else { continue };
            match it.water_share() {
                Some(sh) => parts.push((sh, it.mass_kg)),
                None => return ActionResult::refused(PortFail::Wet),
            }
        }
        (wood, wood_moisture_pct(&parts))
    };
    if !new_source(SourceKind::Campfire, 1.0, moisture, false).can_burn() {
        return ActionResult {
            done: false,
            feel: Some(Feel::Refused),
            reason: Some(PortFail::Wet),
            ..Default::default()
        };
    }
    let flame = flame_at_hand(s, a);
    let flint = s
        .held_items(a)
        .iter()
        .any(|i| s.items.get(i).is_some_and(|x| x.spec == "flint_steel"));
    let Some(method) = fkindle::methods(flame, flint, s.fire.fire_ok)
        .first()
        .copied()
    else {
        return ActionResult::refused(PortFail::NoAir);
    };
    let skill = s
        .actor(a)
        .and_then(|x| x.sheet.skills.get(&SkillId::CRAFT).copied())
        .map_or(KINDLE_SKILL_DEFAULT, u32::from);
    let key = ("fire_acts:kindle", a, s.seconds as i64);
    let Ok(outcome) = fkindle::kindle(method, tinder, air, skill, s.rng, key) else {
        return ActionResult::refused(PortFail::NoEnv);
    };
    if !outcome.lit {
        return ActionResult {
            done: false,
            feel: Some(Feel::Partial),
            ..Default::default()
        };
    }
    let fid = if let Some(fid) = relight {
        if let Some(PlaceFire {
            body: FireBody::Source(src),
            ..
        }) = s.fire.fires.get_mut(&fid)
        {
            src.lit = true;
        }
        if fid == STACK {
            s.fire.changes.push(FireChange::Lit { by: a });
        }
        fid
    } else {
        let kg: f64 = wood
            .iter()
            .filter_map(|w| s.items.get(w))
            .map(|x| x.mass_kg)
            .sum();
        let fid = STACK;
        let at = before_him(s, a);
        s.fire.fires.insert(
            fid,
            PlaceFire {
                body: FireBody::Source(new_source(SourceKind::Campfire, kg, moisture, true)),
                at,
                label: FireLabel::Campfire,
                radius_m: 0.0,
            },
        );
        for w in wood {
            s.fire.changes.push(FireChange::Fuel { item: w, by: a, at });
            s.consume(w);
        }
        s.fire.changes.push(FireChange::Lit { by: a });
        fid
    };
    ActionResult {
        done: true,
        feel: Some(Feel::Done),
        public: Some(SceneEventKind::FireLit { fire: fid }),
        target: Target::Fire(fid),
        ..Default::default()
    }
}

pub(super) fn offer_feed(s: &Scene, a: ActorId) -> Vec<Target> {
    if !can_fire(s, a) || wood_held(s, a).is_empty() {
        return vec![];
    }
    lit_fuelable_in_reach(s, a)
        .into_iter()
        .map(Target::Fire)
        .collect()
}

/// Feed: the first wood item into a lit fire in reach; moisture mixed by mass; M0 grows.
pub(super) fn apply_feed(s: &mut Scene, a: ActorId, i: &Intent) -> ActionResult {
    if !can_fire(s, a) {
        return ActionResult::refused(no_fire_reason(s, a));
    }
    let fires = lit_fuelable_in_reach(s, a);
    let Some(fid) = i
        .target
        .fire()
        .filter(|f| fires.contains(f))
        .or(fires.first().copied())
    else {
        return ActionResult::refused(PortFail::NoFire);
    };
    let Some(w) = wood_held(s, a).first().copied() else {
        return ActionResult::refused(PortFail::NoItem);
    };
    let Some(it) = s.items.get(&w).cloned() else {
        return ActionResult::refused(PortFail::NoItem);
    };
    let Some(share) = it.water_share() else {
        return ActionResult::refused(PortFail::Wet);
    };
    if let Some(PlaceFire {
        body: FireBody::Source(src),
        at,
        ..
    }) = s.fire.fires.get_mut(&fid)
    {
        if fid == STACK {
            let (item, at) = (w, *at);
            s.fire.changes.push(FireChange::Fuel { item, by: a, at });
        }
        src.moisture_pct =
            wood_moisture_pct(&[(src.moisture_pct / 100.0, src.fuel_kg), (share, it.mass_kg)]);
        src.fuel_kg += it.mass_kg;
        src.fuel0_kg += it.mass_kg;
    }
    s.consume(w);
    ActionResult::done(Feel::Done).on(Target::Fire(fid))
}

/// Oxygen in the air of the place, % by volume; None while the oxygen or the pressure is unknown.
pub(super) fn o2_pct(s: &Scene) -> Option<f64> {
    ffuel::o2_pct(s.o2_bar?, s.air_bar?)
}

pub(super) fn burnable(s: &Scene, mat: &Option<String>) -> Option<ffuel::BurnModel> {
    let m = ffuel::burn_model(we_environ::materials::table(), mat.as_deref()?)?;
    ffuel::sustains(&m, o2_pct(s)).then_some(m)
}

pub(super) fn worn_burnable(s: &Scene, a: ActorId) -> Vec<ItemId> {
    s.items
        .values()
        .filter(|i| i.holder == Some(a) && i.worn && burnable(s, &i.material).is_some())
        .map(|i| i.id)
        .collect()
}

pub(super) fn offer_set(s: &Scene, a: ActorId) -> Vec<Target> {
    if !can_fire(s, a) || !flame_at_hand(s, a) {
        return vec![];
    }
    let mut out = Vec::new();
    for it in s.items.values() {
        if it.holder == Some(a) && !it.worn && !it.lit() && burnable(s, &it.material).is_some() {
            out.push(Target::Item(it.id));
        }
    }
    let me = s.pos(a);
    for o in s.actors.values() {
        if o.id != a
            && o.alive
            && me
                .zip(o.pos)
                .is_some_and(|(p, q)| p.dist(q) <= reach_m(s, a))
            && !worn_burnable(s, o.id).is_empty()
            && !s.fire.aflame.contains_key(&o.id)
        {
            out.push(Target::Actor(o.id));
        }
    }
    if s.fire
        .room
        .as_ref()
        .and_then(|r| r.building.rooms.get(&r.here))
        .is_some_and(|r| !r.phase.burning() && r.has_fuel())
        && wall_in_reach(s, a).is_some()
    {
        out.push(Target::House);
    }
    if s.place_kind == Some(PlaceKind::Field)
        && !s.fire.fires.keys().any(|k| matches!(k, FireId::Grass(..)))
    {
        out.push(Target::Grass);
    }
    out
}

/// Catches the worn burnable clothes of a person: a cloth fire carried by the victim.
pub(super) fn catch_clothes(s: &mut Scene, v: ActorId) -> Option<SceneEvent> {
    let Some(air) = s.air_c() else {
        s.gap(LinkId::FireActs, "fire.clothes.air_c", v);
        return None;
    };
    let worn = worn_burnable(s, v);
    if worn.is_empty() {
        return None;
    }
    let boil = boil_c(s)?;
    let hold = s.step_s;
    let stature = s.actor(v)?.height_m();
    let mut caught = Vec::new();
    for i in worn {
        let it = s.items.get(&i)?;
        let model = burnable(s, &it.material)?;
        let Some(share) = it.water_share() else {
            continue;
        };
        if ffuel::catches(&model, hold, o2_pct(s), air, share, boil) {
            caught.push((i, it.mass_kg, model));
        }
    }
    if caught.is_empty() {
        return None;
    }
    let mass: f64 = caught.iter().map(|c| c.1).sum();
    let power: f64 = caught
        .iter()
        .map(|c| ffuel::garment_power_w(c.1, &c.2, stature))
        .sum();
    let burn_s = ffuel::garment_burn_s(stature);
    let mut src = new_source(SourceKind::Campfire, mass, 0.0, true);
    src.stack = None;
    src.power_w = Some(power);
    src.burn_kg_h = Some(mass / burn_s.max(1.0) * 3600.0);
    let n = s.fire.next_n();
    let fid = FireId::Cloth(n);
    let at = s.pos(v)?;
    s.fire.fires.insert(
        fid,
        PlaceFire {
            body: FireBody::Source(src),
            at,
            label: FireLabel::BurningCloth,
            radius_m: 0.0,
        },
    );
    s.fire.carried.insert(fid, v);
    s.fire.aflame.insert(
        v,
        super::super::Aflame {
            fire: fid,
            left_s: burn_s,
        },
    );
    for (i, _, _) in caught {
        s.consume(i);
    }
    Some(
        SceneEvent::new(SceneEventKind::FireLit { fire: fid }, Some(v), s.moment)
            .on(Target::Actor(v)),
    )
}

/// Set fire to an own item, a person in reach, the house or the grass of a field.
pub(super) fn apply_set(s: &mut Scene, a: ActorId, i: &Intent) -> ActionResult {
    if s.actor(a).is_some_and(|x| !x.makes_fire()) {
        return ActionResult::refused(PortFail::Species);
    }
    if !offer_set(s, a).contains(&i.target) {
        return ActionResult::refused(PortFail::NoReach);
    }
    match &i.target {
        Target::House => {
            let at = wall_in_reach(s, a);
            if ignite_room(s, at) {
                if let Some(rf) = s.fire.room.as_mut() {
                    rf.lit_told = true;
                }
                ActionResult {
                    done: true,
                    feel: Some(Feel::Done),
                    public: Some(SceneEventKind::FireLit { fire: FireId::Room }),
                    target: Target::House,
                    ..Default::default()
                }
            } else {
                ActionResult::refused(PortFail::NoFire)
            }
        }
        Target::Grass => {
            let Some(e) = s.env.as_ref() else {
                return ActionResult::refused(PortFail::NoEnv);
            };
            let Some(m) = ffuel::fine_moisture_pct(e.air_c, e.humidity, e.rain_mm > 0.0, s.indoors)
            else {
                s.gap(LinkId::FireActs, "fire.grass_moisture", "no humidity");
                return ActionResult::refused(PortFail::NoEnv);
            };
            let area = s.side_m * s.side_m;
            let at = s.pos(a);
            add_cells(s, Fuel::Grass, m, area, at);
            let lit = s
                .fire
                .fires
                .values()
                .any(|f| f.label == FireLabel::BurningGrass && f.lit());
            ActionResult {
                done: lit,
                feel: Some(if lit { Feel::Done } else { Feel::Partial }),
                target: Target::Grass,
                ..Default::default()
            }
        }
        Target::Actor(v) => match catch_clothes(s, *v) {
            Some(e) => ActionResult {
                done: true,
                feel: Some(Feel::Done),
                public: Some(e.kind),
                target: Target::Actor(*v),
                ..Default::default()
            },
            None => ActionResult {
                done: false,
                feel: Some(Feel::Partial),
                target: Target::Actor(*v),
                ..Default::default()
            },
        },
        Target::Item(it) => {
            let Some(item) = s.items.get(it).cloned() else {
                return ActionResult::refused(PortFail::NoItem);
            };
            let Some(model) = burnable(s, &item.material) else {
                return ActionResult::refused(PortFail::NoItem);
            };
            let share = item.water_share().unwrap_or(1.0);
            let Some(air) = s.air_c() else {
                s.gap(LinkId::FireActs, "fire.set.air_c", it.0);
                return ActionResult::refused(PortFail::NoEnv);
            };
            let Some(boil) = boil_c(s) else {
                return ActionResult::refused(PortFail::NoEnv);
            };
            if !ffuel::catches(&model, s.step_s, o2_pct(s), air, share, boil) {
                return ActionResult {
                    done: false,
                    feel: Some(Feel::Partial),
                    target: Target::Item(*it),
                    ..Default::default()
                };
            }
            let src = new_source(SourceKind::Campfire, item.mass_kg, 100.0 * share, true);
            if !src.can_burn() {
                return ActionResult {
                    done: false,
                    feel: Some(Feel::Partial),
                    target: Target::Item(*it),
                    ..Default::default()
                };
            }
            let n = s.fire.next_n();
            let fid = FireId::Thing(n);
            let at = before_him(s, a);
            s.fire.fires.insert(
                fid,
                PlaceFire {
                    body: FireBody::Source(src),
                    at,
                    label: FireLabel::BurningThing,
                    radius_m: 0.0,
                },
            );
            s.consume(*it);
            ActionResult {
                done: true,
                feel: Some(Feel::Done),
                public: Some(SceneEventKind::FireLit { fire: fid }),
                target: Target::Fire(fid),
                ..Default::default()
            }
        }
        _ => ActionResult::refused(PortFail::NoItem),
    }
}

pub(super) fn offer_torch(s: &Scene, a: ActorId) -> Vec<Target> {
    if !can_fire(s, a) || !flame_at_hand(s, a) {
        return vec![];
    }
    s.held_items(a)
        .into_iter()
        .filter(|i| {
            s.items
                .get(i)
                .is_some_and(|x| x.torch && !x.lit() && !x.burnt_out())
        })
        .map(Target::Item)
        .collect()
}

/// Light a torch in hand from a flame at hand (the flame is then a held flame). The world's record is lit in
/// the same moment and burns on from there. A wet torch that is lit is dry.
pub(super) fn apply_torch(s: &mut Scene, a: ActorId, i: &Intent) -> ActionResult {
    if s.actor(a).is_some_and(|x| !x.makes_fire()) {
        return ActionResult::refused(PortFail::Species);
    }
    let ok = offer_torch(s, a);
    let Some(item) = i
        .target
        .item()
        .filter(|x| ok.contains(&Target::Item(*x)))
        .or_else(|| ok.first().and_then(|t| t.item()))
    else {
        return ActionResult::refused(PortFail::NoItem);
    };
    if let Some(x) = s.items.get_mut(&item) {
        x.state = ItemState::Lit;
        x.wet = false;
        x.soak_kg = None;
    }
    s.effects.push(Effect::ItemState {
        item,
        from: None,
        to: ItemState::Lit,
    });
    super::super::collect_held(s);
    ActionResult::done(Feel::Done).on(Target::Item(item))
}
