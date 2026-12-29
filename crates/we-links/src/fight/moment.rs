//! One fight moment over the scene: who notices whom, moves, options, outcome, leavers, and the fight and beast links.

use super::*;
use crate::scene::SceneItem;

/// Does `observer` notice `other` in the fight (w3 3.6.6, s10 5.5 step 4)? By sight, by touch, or by a sense
/// that feels a body at a distance (all round, no field of view); hearing alone is not enough. Sight = a current sight percept of the moment (`Scene.perception.last`) of
/// somebody inside the visual field: the perception pass looks all round and its bearing says only
/// "near" at arm's length, so the field is judged here from the facing. A beast's field is not in the
/// scene data: it sees all round, as the pass has it. Touch = `touching`. Asleep, out by the world body
/// or off the arena, one notices nothing. That the fight has him out (fainted, bled out, dead) is judged
/// by the resolver before it asks here (`we_fight::strike::noticed`), on its state within the moment.
pub fn notices(s: &Scene, observer: ActorId, other: ActorId) -> bool {
    use we_contracts::perception::PerceptSource;
    use we_perception::senses::{bearing::in_cone, observer::FIELD_DEG};
    let Some(me) = s.actor(observer).filter(|x| x.able()) else {
        return false;
    };
    let (Some(p), Some(q)) = (me.pos, s.pos(other)) else {
        return false;
    };
    let in_field =
        me.beast.is_some() || geom::rel_deg(p, me.facing, q).is_none_or(|r| in_cone(r, FIELD_DEG));
    let perceived = s.perception.last.get(&observer).is_some_and(|l| {
        l.iter()
            .filter(|x| {
                x.src == PerceptSource::Actor(other) && !x.flags.contains(&PerceptFlag::Stale)
            })
            .any(|x| match x.level {
                PerceptLevel::Sight(v) => v != SightLevel::None && in_field,
                PerceptLevel::Touch(t) => t != TouchLevel::None,
                PerceptLevel::Vibration(v) => v != VibrationLevel::None,
                _ => false,
            })
    });
    perceived || touching(s, observer, p, other, q)
}

/// Touch contact between two fighters (w3 3.6.5): within the touch distance with no wall between (s08
/// 3.12), one holding the other, or a blow or a grab of `other` that `observer` felt last moment.
pub(super) fn touching(s: &Scene, observer: ActorId, p: Xy, other: ActorId, q: Xy) -> bool {
    let near = p.dist(q) <= we_perception::senses::channels::TOUCH_M
        && !crate::perception::barrier(s, p, q).is_some_and(|b| b.sight_blocked);
    let holds = |a: ActorId, b: ActorId| {
        s.fight
            .as_ref()
            .and_then(|f| f.grabbed.get(&a))
            .is_some_and(|g| g.target == b)
    };
    let felt = |e: &SceneEvent| {
        e.moment < s.moment
            && e.actor == Some(other)
            && e.target == Target::Actor(observer)
            && matches!(&e.kind, SceneEventKind::Fight { code, .. } if CONTACT_CODES.contains(&code.as_str()))
    };
    near || holds(other, observer)
        || holds(observer, other)
        || s.events
            .iter()
            .rev()
            .take_while(|e| e.moment + 1 >= s.moment)
            .any(felt)
}

/// The fight context of the scene's current moment (dice stream, moment length, who notices whom): the one
/// builder for the resolver, the options and the outcome, so they read the same fight. `see` is `notices`
/// over the scene; it counts once the scene has percepts. In a scene that never ran a perceive point the
/// fight falls back to its passive attention.
pub fn scene_ctx<'a>(s: &Scene, see: we_fight::ctx::Percepts<'a>) -> FightCtx<'a> {
    let mut ctx = FightCtx::new(s.key_stream("fight"), s.step_s);
    ctx.percepts = (!s.perception.last.is_empty()).then_some(see);
    // Under the open sky the arena ends nowhere.
    ctx.walls_m = s.indoors.then_some(s.side_m);
    if let Some(f) = s.fight.as_ref().filter(|_| s.indoors) {
        for e in crate::formations::exits_of(s).iter().filter(|e| !e.open) {
            for a in f.sides.keys() {
                let cost = crate::space::exit_cost(s, *a, e);
                ctx.exit_s.insert((*a, ZoneId(e.id.0)), cost);
            }
        }
    }
    ctx.bonds = bonds_of(s);
    ctx.quiet = s.morale.quiet;
    ctx
}

/// \[NEW\] What the fighters of the scene are to each other: closeness from their ties, the attacks from the scene's
/// ledger of who began (`society`), and who stepped in to help.
pub fn bonds_of(s: &Scene) -> we_fight::ctx::Bonds {
    let Some(f) = s.fight.as_ref() else {
        return we_fight::ctx::Bonds::default();
    };
    let mut close = BTreeMap::new();
    for a in f.sides.keys() {
        let Some(x) = s.actor(*a) else { continue };
        for (b, t) in x
            .ties
            .iter()
            .filter(|(b, t)| t.0 > 0 && f.sides.contains_key(*b))
        {
            close.insert((*a, *b), f64::from(t.0) / 100.0);
        }
    }
    we_fight::ctx::Bonds {
        close,
        helpers: s.morale.helpers.clone(),
        begun: s.society.begun.keys().copied().collect(),
        wrongs: crate::society::aggressions(s)
            .into_iter()
            .map(|(by, on, _)| (by, on))
            .collect(),
    }
}

/// \[NEW\] He can do nothing with his bare hands to one of this mass: his hardest blow would not bruise him
/// (`we_fight::predicates::harmless`). An armed one is never too weak. None = no fight, or a body the checks refuse.
pub fn too_weak(s: &Scene, a: ActorId, against: ActorId) -> Option<bool> {
    let (me, him) = (s.actor(a)?, s.actor(against)?);
    if crate::society::armed(s, a) {
        return Some(false);
    }
    with_cx(s, |cx, _| {
        let fist = cx.p.weapon(&we_fight::predicates::fist_key()).value()?;
        let x = we_fight::predicates::harm_by(cx, &me.sheet, &fist, him.sheet.mass_kg).value()?;
        Some(x < we_checks::combat::SEVERITY_LIMITS[0])
    })
    .flatten()
}

/// \[NEW\] Nobody in the fight goes for anybody any more (`we_fight::outcome::at_rest`): it is over though both sides
/// stand. False without a fight.
pub fn at_rest(s: &Scene) -> bool {
    with_cx(s, we_fight::outcome::at_rest).unwrap_or(false)
}

/// Runs `f` with the fight rule context of the scene (ports, context, current moment) over the scene's
/// fight state; None without a fight.
pub fn with_cx<R>(s: &Scene, f: impl FnOnce(&we_fight::ctx::Cx, &FightState) -> R) -> Option<R> {
    let st = s.fight.as_ref()?;
    let ports = ScenePorts::of(s);
    let see = |a: ActorId, b: ActorId| notices(s, a, b);
    let ctx = scene_ctx(s, &see);
    let cx = we_fight::ctx::Cx {
        p: &ports,
        ctx: &ctx,
        m: s.moment,
    };
    Some(f(&cx, st))
}

/// The moves the default fight rules (s10 10 `DefaultController`, ARCHITECTURE 9.5 "fighters use the
/// default FightController rules") choose for every fighter of the scene's fight, over the scene's own
/// ports and context, so they pick from the same options the resolver gates. The fight's body copies
/// are refreshed from the scene sheets first (as `run_moment` does), so a body the scene changed since
/// the last fight moment (fainted, wounded) is chosen for as it is now. Empty without a fight.
pub fn default_moves(s: &mut Scene) -> BTreeMap<ActorId, Move> {
    refresh_bodies(s);
    with_cx(s, |cx, st| {
        we_fight::controller::choose_moves(cx, st, &BTreeMap::new())
    })
    .unwrap_or_default()
}

/// Is he busy with a thing in his hands (a draw or a stow that takes longer than the moment)?
pub fn hands_busy(s: &Scene, a: ActorId) -> bool {
    s.touch.hand.values().any(|h| h.actor == a)
}

/// \[NEW\] What a fighter without a controller takes in hand before his default move `chosen`. Only instead
/// of strike, approach and hold: flight, water, first aid and surrender come before arms. Without a
/// weapon in hand he draws the best he carries by mass x speed^2 (as `best_natural` ranks), a melee
/// weapon before a missile one and a thing made for the fight before a tool, ties by key then id. With one in hand and nobody in reach (no strike) he
/// takes his shield, if a hand is free.
pub fn to_draw(s: &Scene, a: ActorId, chosen: &str) -> Option<ItemId> {
    if !matches!(chosen, "strike" | "approach" | "hold") {
        return None;
    }
    a.person()?;
    let me = s.actor(a).filter(|x| x.able() && !x.bound)?;
    // Against those he would not strike he takes no weapon.
    let earnest = with_cx(s, |cx, st| {
        use we_fight::predicates::{able, enemies, out_of_it, spares};
        enemies(st, a).into_iter().any(|e| {
            cx.ctx.bonds.foe(st, a, e)
                && able(cx, st, e)
                && !out_of_it(st, e)
                && !spares(cx, st, a, e)
        })
    });
    if earnest != Some(true) {
        return None;
    }
    let free = me.free_hands();
    let held = |f: &dyn Fn(&SceneItem) -> bool| {
        s.held_items(a).iter().filter_map(|i| s.items.get(i)).any(f)
    };
    let ready: Vec<&SceneItem> = crate::touch::offer_draw(s, a)
        .into_iter()
        .filter_map(|t| s.items.get(&t.item()?))
        .filter(|i| i.state != ItemState::Broken && usize::from(i.grips.max(1)) <= free)
        .collect();
    if !held(&|i: &SceneItem| strike_key(i).is_some()) {
        let blow = |w: &WeaponRecord| w.mass_kg * w.speed_m_s * w.speed_m_s;
        return with_cx(s, |cx, _| {
            ready
                .iter()
                .filter_map(|i| {
                    let w = cx.p.weapon(&ready_key(s, i)?).value()?;
                    Some((w, i.weapon.is_some(), i.id))
                })
                .max_by(|(x, made, i), (y, made_y, j)| {
                    x.range_m
                        .is_none()
                        .cmp(&y.range_m.is_none())
                        .then(made.cmp(made_y))
                        .then(blow(x).total_cmp(&blow(y)))
                        .then_with(|| y.key.cmp(&x.key))
                        .then_with(|| j.cmp(i))
                })
                .map(|(_, _, i)| i)
        })
        .flatten();
    }
    if chosen == "strike" || held(&|i: &SceneItem| i.kind == ItemKind::Shield) {
        return None;
    }
    ready
        .iter()
        .filter(|i| i.kind == ItemKind::Shield)
        .map(|i| i.id)
        .min()
}

/// The scene target of a fight move's target, the exact inverse of the mapping in `fight_moves`:
/// None for none; Err for a target the scene's moves cannot carry into the fight (door, exit, place,
/// body part, good), so the caller reports it instead of the move being dropped silently.
pub fn scene_target(t: Option<&TargetRef>) -> Result<Target, TargetRef> {
    match t {
        None => Ok(Target::None),
        Some(TargetRef::Actor(a)) => Ok(Target::Actor(*a)),
        Some(TargetRef::Item(i)) => Ok(Target::Item(*i)),
        Some(TargetRef::Zone(z)) => Ok(Target::Zone(*z)),
        Some(other) => Err(other.clone()),
    }
}

/// The fight options of an actor in the scene (s10 options over the scene's own ports and context);
/// empty without a fight or for someone outside it.
pub fn options_of(s: &Scene, a: ActorId) -> Vec<we_fight::options::MoveOption> {
    with_cx(s, |cx, st| {
        if st.bodies.contains_key(&a) {
            we_fight::options::options(cx, st, a)
        } else {
            Vec::new()
        }
    })
    .unwrap_or_default()
}

/// The fight's outcome now (s10 outcome over the scene's ports and context, with the blows that landed);
/// None without a fight.
pub fn outcome_of(s: &Scene, hits: Option<u32>) -> Option<FightOutcome> {
    with_cx(s, |cx, st| we_fight::outcome::outcome(cx, st, hits)).flatten()
}

/// Resolves the moment over the scene as it is now. With the result comes who is dead by the fight's
/// own rule: a Dead or Drowned status, or a sheet no body lives with.
pub(super) fn resolve_in(
    s: &Scene,
    state: &FightState,
    moves: &BTreeMap<ActorId, Move>,
    ports: &ScenePorts,
) -> Result<(MomentResult, BTreeSet<ActorId>), FightError> {
    let see = |a: ActorId, b: ActorId| notices(s, a, b);
    let mut ctx = scene_ctx(s, &see);
    // a person without a move of the fight stands still
    let idle = |a: &&ActorId| a.person().is_some() && !moves.contains_key(*a);
    ctx.still = state.bodies.keys().filter(idle).copied().collect();
    let r = we_fight::resolve::resolve_moment(state, moves, &ctx, ports)?;
    let cx = we_fight::ctx::Cx {
        p: ports,
        ctx: &ctx,
        m: r.state.moment,
    };
    let dead: BTreeSet<ActorId> = r
        .state
        .bodies
        .keys()
        .copied()
        .filter(|a| !we_fight::predicates::alive(&cx, &r.state, *a))
        .collect();
    Ok((r, dead))
}

/// A dead scene actor is out of the fight. The sheet may show no cause (killed by a hazard or in the
/// world body), so the status tells the fight; a drowned fighter already counts as drowned.
pub(super) fn mark_dead(f: &mut FightState, a: ActorId) {
    let st = f.status.entry(a).or_default();
    st.insert(FightStatus::Out);
    if !st.contains(&FightStatus::Drowned) {
        st.insert(FightStatus::Dead);
    }
}

/// Takes a fighter who is not in the scene any more out of the fight: off the arena and fled, until he
/// comes back (`FightLink::before_inputs`).
pub(super) fn mark_left(f: &mut FightState, a: ActorId) {
    f.arena.pos.remove(&a);
    f.status.entry(a).or_default().insert(FightStatus::Fled);
}

/// \[NEW\] These actors leave the scene while it goes on. The host calls this in the moment they go,
/// with all of them at once and while they are still among the actors, so that the end rules of that
/// moment see the fight without them. Who goes while the fight is live flees it; who goes after it is
/// over is no loss of his side, unless he had fled before. The engagement tally reads it
/// (`SocietyScene.left_fled`).
pub fn leave(s: &mut Scene, who: &[ActorId]) {
    let live = s.fight_live();
    let Some(f) = s.fight.as_mut() else { return };
    for a in who {
        if !f.sides.contains_key(a) {
            continue;
        }
        if live || f.has_status(*a, FightStatus::Fled) {
            s.society.left_fled.insert(*a);
        }
        mark_left(f, *a);
    }
}

/// The speed of the current in a fight row's data, m/s: `flow_ms` where the row tells it (a current of unknown
/// direction has no vector), else the length of `flow` (its east and north parts).
pub(super) fn flow_speed(data: &serde_json::Value) -> Option<f64> {
    if let Some(ms) = data.get("flow_ms").and_then(|v| v.as_f64()) {
        return Some(ms);
    }
    match data.get("flow")?.as_array()?.as_slice() {
        [x, y] => Some(we_core::math::hypot(x.as_f64()?, y.as_f64()?)),
        _ => None,
    }
}

/// The gaps of a fight moment (events of code `gap`: what is missing, about whom) as rows of
/// `Scene.diag`, which the world logs. The subject is what the gap is about, else the actor of the
/// event, else the scene.
pub(super) fn note_fight_gaps(s: &mut Scene, events: &[FightEvent]) {
    for e in events
        .iter()
        .filter(|e| e.code.as_str() == we_fight::codes::Code::Gap.key())
    {
        let text = |k: &str| e.data.get().get(k).and_then(|v| v.as_str());
        let subject = text("about")
            .map(str::to_string)
            .or_else(|| e.actor.map(|a| a.to_string()))
            .unwrap_or_else(|| s.key.clone());
        s.gap(
            LinkId::Fight,
            text("what").unwrap_or("fight.gap_without_code"),
            subject,
        );
    }
}

/// A whetted edge that met armour or another weapon is whetted no more.
pub(super) fn dull_edges(
    s: &mut Scene,
    before: &FightState,
    events: &[FightEvent],
    cat: &we_checks::combat::Catalog,
) {
    let mut dull: BTreeSet<ItemId> = BTreeSet::new();
    for e in events {
        let item = |k: &str| e.data.get().get(k).and_then(|v| v.as_u64()).map(ItemId);
        match e.code.as_str() {
            "parried" => dull.extend([item("item"), item("defense_item")].into_iter().flatten()),
            "hit" | "free_strike" => {
                let (Some(t), Some(part)) = (e.target.as_ref().and_then(|t| t.actor()), e.part)
                else {
                    continue;
                };
                // the hide of a beast is no armour that blunts a blade
                let person = before
                    .info
                    .get(&t)
                    .is_some_and(|i| i.kind == CombatantKind::Person);
                let covered = before.gear.get(&t).is_some_and(|g| {
                    g.worn
                        .iter()
                        .any(|k| cat.armor_layer(k.as_str()).is_ok_and(|l| l.covers(part)))
                });
                if person && covered {
                    dull.extend(item("item"));
                }
            }
            _ => {}
        }
    }
    for i in dull {
        let Some(it) = s.items.get_mut(&i).filter(|it| it.sharp) else {
            continue;
        };
        it.sharp = false;
        match StateKey::new("dull") {
            Ok(to) => s.effects.push(Effect::EntityState {
                entity: TargetRef::Item(i),
                from: None,
                to,
            }),
            Err(e) => s.gap(LinkId::Fight, "fight.edge_state", e),
        }
    }
}

/// \[NEW\] An arrow that was shot is gone from the sheaf of who shot it, hit or miss: one of a moment.
fn spend_arrows(s: &mut Scene, events: &[FightEvent]) {
    let mut shot: BTreeMap<ActorId, f64> = BTreeMap::new();
    for e in events {
        let data = e.data.get();
        if data.get("weapon").and_then(|w| w.as_str()) == Some(ARROW) {
            if let (Some(a), Some(kg)) = (e.actor, data.get("mass_kg").and_then(|m| m.as_f64())) {
                shot.insert(a, kg);
            }
        }
    }
    for (a, kg) in shot {
        let sheaf = |x: &&mut SceneItem| x.spec == SHEAF && x.holder == Some(a);
        let Some(it) = s.items.values_mut().find(sheaf) else {
            continue;
        };
        it.mass_kg -= kg;
        // Less than one arrow is none.
        if it.mass_kg < 0.5 * kg {
            let id = it.id;
            s.consume(id);
        }
    }
}

/// Runs one fight moment in place: the new state replaces the scene's, positions are mirrored back,
/// events become scene events and raw facts for the body link, gaps become rows of `Scene.diag`,
/// effects leave the scene.
///
/// The body of a fighter who left the scene takes no part: what it does now happens elsewhere, so here it
/// neither bleeds, faints, dies nor fears. The fight keeps it as it is, for the outcome counts it.
pub fn run_moment(s: &mut Scene, moves: &Moves) -> Vec<SceneEvent> {
    sync_gear(s);
    refresh_bodies(s);
    let Some(mut state) = s.fight.clone() else {
        return vec![];
    };
    let (here, gone): (BTreeMap<ActorId, ActorSheet>, BTreeMap<ActorId, ActorSheet>) =
        std::mem::take(&mut state.bodies)
            .into_iter()
            .partition(|(a, _)| s.actors.contains_key(a));
    state.bodies = here;
    let fm = fight_moves(s, moves);
    let ports = ScenePorts::of(s);
    let resolved = resolve_in(s, &state, &fm, &ports);
    // the attacks of the moment go to the scene's ledger (p6 8.1), for the world to keep
    for rec in ports.kernel.take_attacks().iter() {
        if let Err(e) = s.attacks.insert(rec.clone()) {
            // one row per refused record: the diagnostics keep each subject once
            let about = format!(
                "{}: {} {} -> {} {}: {e}",
                s.key,
                rec.id(),
                rec.attacker(),
                rec.defender(),
                rec.digest()
            );
            s.gap(LinkId::Fight, "fight.attack_ledger", about);
        }
    }
    for g in ports.gaps.take() {
        let subject = g.subject.unwrap_or_else(|| s.key.clone());
        s.gap(LinkId::Fight, g.code.as_str(), subject);
    }
    // the fear of the scene goes down with that of the fight
    for (a, n) in ports.nerve_after.take() {
        if let Some(x) = s.actors.get_mut(&a) {
            x.fear = x.fear.min(n.fear);
        }
        s.morale.nerve.insert(a, n);
    }
    let (r, dead) = match resolved {
        Ok(x) => x,
        Err(e) => {
            s.gap(LinkId::Fight, "fight.resolve", e.to_string());
            return vec![];
        }
    };
    note_fight_gaps(s, &r.events);
    dull_edges(s, &state, &r.events, &ports.kernel.catalog);
    spend_arrows(s, &r.events);
    let mut out = Vec::new();
    for (a, f) in &r.state.arena.facing {
        if let Some(x) = s.actors.get_mut(a) {
            x.facing = *f;
        }
    }
    for e in &r.events {
        let target = e.target.as_ref().and_then(|t| t.actor());
        let p_hit = e.data.get().get("p_hit").and_then(|v| v.as_f64());
        // a water row names the body in the water as its actor, and its target is a zone or nothing: he is
        // the one the water threatens
        let threatened = if crate::body::WATER_CODES.contains(&e.code.as_str()) {
            e.actor
        } else {
            target
        };
        // only a strike says whether its target was aware; the other facts are felt by whoever they happen to
        s.fight_facts.push(RawFightFact {
            code: e.code.as_str().to_string(),
            actor: e.actor,
            target: threatened,
            weapon: e
                .data
                .get()
                .get("weapon")
                .and_then(|v| v.as_str())
                .and_then(|w| WeaponKey::new(w).ok()),
            p_hit,
            depth_m: e.data.get().get("depth_m").and_then(|v| v.as_f64()),
            flow_ms: flow_speed(e.data.get()),
            aware: e
                .data
                .get()
                .get("aware")
                .and_then(|v| v.as_bool())
                .unwrap_or(true),
        });
        let weapon = e
            .data
            .get()
            .get("weapon")
            .and_then(|v| v.as_str())
            .and_then(|w| WeaponKey::new(w).ok());
        // What took a chosen move from him, or ended his leaving, is the cause of its `no_option` row.
        let data = e.data.get();
        let word = |k: &str| data.get(k).and_then(|v| v.as_str());
        let lost = e.code.as_str() == we_fight::Code::NoOption.key()
            && (data.get("replaced").and_then(|v| v.as_bool()) == Some(true)
                || word("key") == Some("leave"));
        let cause = word("cause")
            .or_else(|| word("why").filter(|_| lost))
            .map(str::to_string);
        let mut ev = SceneEvent::new(
            SceneEventKind::Fight {
                code: e.code.as_str().to_string(),
                forced: e.forced,
                weapon,
                part: e.part,
                cause,
            },
            e.actor,
            s.moment,
        );
        if let Some(t) = target {
            ev = ev.on(Target::Actor(t));
        }
        out.push(ev);
        // A death the fight can explain (shock, a choke, cold, heat) says of what. A `died` row without
        // a cause makes no `Death` event: the world then asks the body, and notes a gap if it is silent.
        if e.code.as_str() == we_fight::codes::Code::Died.key() {
            if let Some(cause) = e.data.get().get("cause").and_then(|v| v.as_str()) {
                out.push(SceneEvent::new(
                    SceneEventKind::Death {
                        cause: DeathCause::Other(cause.to_string()),
                    },
                    e.actor,
                    s.moment,
                ));
            }
        }
    }
    // who got through an exit in this moment is off the arena, and the door he opened stands open
    let outs: Vec<(ActorId, Xy)> = r
        .state
        .arena
        .pos
        .iter()
        .filter(|(a, _)| {
            // a dead or drowned one has the status Out too, and lies where he is
            r.state.has_status(**a, FightStatus::Out)
                && !r.state.has_status(**a, FightStatus::Dead)
                && !r.state.has_status(**a, FightStatus::Drowned)
        })
        .map(|(a, p)| (*a, *p))
        .collect();
    let exits = crate::formations::exits_of(s);
    for (a, p) in &outs {
        let far = |e: &we_contracts::arena::Exit| p.dist(Xy::new(e.x, e.y));
        let by = exits
            .iter()
            .min_by(|x, y| far(x).total_cmp(&far(y)).then(x.id.cmp(&y.id)));
        if let Some(e) = by {
            s.space.exited_to.insert(*a, (e.id, e.to_place));
            if e.id == crate::formations::DOOR_EXIT {
                s.door_open = true;
            }
        }
        crate::space::go_out(s, *a);
    }
    // between walls positions out of the arena are clamped back onto it
    let side = s.side_m;
    for (a, p) in &r.state.arena.pos {
        if outs.iter().any(|(o, _)| o == a) {
            continue;
        }
        if let Some(x) = s.actors.get_mut(a) {
            x.pos = if s.indoors {
                Some(geom::clamp_arena(*p, side))
            } else {
                Some(*p)
            };
        }
    }
    // the scene's body copies follow the fight's sheets (new wounds, conditions)
    for (a, sheet) in &r.state.bodies {
        if let Some(x) = s.actors.get_mut(a) {
            x.sheet = sheet.clone();
            // everybody sees who lies on the ground
            let down = we_fight::predicates::has_cond(sheet, cond::PRONE);
            if down && !x.lying() && x.posture != Posture::Swim {
                x.posture = Posture::LieDown;
            } else if x.lying()
                && !down
                && state
                    .bodies
                    .get(a)
                    .is_some_and(|was| we_fight::predicates::has_cond(was, cond::PRONE))
            {
                x.posture = Posture::Stand;
            }
            if dead.contains(a) {
                x.alive = false;
            }
        }
    }
    crate::society::note_fight_deeds(s, &r.events);
    // a holder's dropped flight is a failure row of his own; last, because the forced phase (w3 3.12.1)
    // is read from the head of the rows
    out.extend(crate::society::refused_flights(s, moves, &r.events));
    // \[NEW\] A blow or a missile that strikes a sleeper wakes him, from whatever distance it came.
    let struck: BTreeSet<ActorId> = out
        .iter()
        .filter(|e| {
            matches!(&e.kind, SceneEventKind::Fight { code, .. } if CONTACT_CODES.contains(&code.as_str()))
        })
        .filter_map(|e| match e.target {
            Target::Actor(a) => Some(a),
            _ => None,
        })
        .collect();
    for a in struck {
        if let Some(x) = s
            .actors
            .get_mut(&a)
            .filter(|x| x.asleep && x.alive && !x.unconscious)
        {
            x.asleep = false;
            out.push(SceneEvent::new(SceneEventKind::Woke, Some(a), s.moment).private());
        }
    }
    s.effects.extend(r.effects);
    mirror_gear(s, &r.state);
    // what the fight used up (a bandage on a wound) is gone from the scene too, else `sync_gear` brings it back
    for i in state
        .items
        .keys()
        .filter(|i| !r.state.items.contains_key(*i))
    {
        s.consume(*i);
    }
    let mut st = r.state;
    st.bodies.extend(gone);
    for (a, _) in &outs {
        st.arena.pos.remove(a);
    }
    // the dead stop counting for their side now, not from the next moment on
    for a in &dead {
        mark_dead(&mut st, *a);
    }
    for (a, p) in st.arena.pos.iter_mut() {
        if let Some(q) = s.actors.get(a).and_then(|x| x.pos) {
            *p = q;
        }
    }
    s.fight = Some(st);
    let down = down_now(s);
    // a faint of blood loss alone comes after the shock phase and has no row
    let told = we_fight::kernel::fallen(&r.events);
    let untold = new_falls(&s.morale.down, &down)
        .into_iter()
        .filter(|a| !told.contains(a) && !ports.fell.contains(a));
    s.morale.fell_late = r.fell_late.into_iter().chain(untold).collect();
    s.morale.down = down;
    s.morale.quiet = r.quiet;
    out
}

/// The fight's body copies follow the scene sheets before every fight moment: wounds and
/// conditions laid on by other links since the last moment (fire burns, hazard harm, aid of the
/// touch link) are seen by the resolver and never overwritten by the stale copy. The fighters'
/// hunger and diet follow the scene's beasts the same way (a beast fed or killed since is not hungry).
pub fn refresh_bodies(s: &mut Scene) {
    let minute = s.minute;
    let rows: Vec<(ActorId, ActorSheet, (bool, BTreeSet<DietItem>))> = s
        .actors
        .values()
        .map(|a| (a.id, a.sheet.clone(), beast_drive(a, minute)))
        .collect();
    if let Some(f) = s.fight.as_mut() {
        for (a, sh, (hungry, eats)) in rows {
            if let Some(b) = f.bodies.get_mut(&a) {
                *b = sh;
            }
            if let Some(i) = f.info.get_mut(&a) {
                i.hungry = hungry;
                i.eats = eats;
            }
        }
    }
}

/// \[NEW\] Grapples end when the two are farther apart than a hold spans (`we_fight::strike::pulled_apart`, the measure of
/// the resolver) or one of them has left the arena. They end by the fight's own rule
/// (`Op::Release`): the last body hold on a captive takes his Grabbed status and condition with it, in
/// the fight and on the scene sheet, and the world hears that the hold is over.
pub fn release_out_of_reach(s: &mut Scene) {
    if s.fight.as_ref().is_none_or(|f| f.grabbed.is_empty()) {
        return;
    }
    let on = |a: ActorId| s.actors.get(&a).is_some_and(|x| x.pos.is_some());
    let ended: Vec<(ActorId, Grab)> = with_cx(s, |cx, st| {
        let apart = |h: ActorId, t: ActorId| {
            !on(h) || !on(t) || we_fight::strike::pulled_apart(cx, st, h, t).is_some()
        };
        st.grabbed
            .iter()
            .filter(|(h, g)| apart(**h, g.target))
            .map(|(h, g)| (*h, g.clone()))
            .collect()
    })
    .unwrap_or_default();
    end_holds(s, ended);
}

/// \[NEW\] His hands let go of whom he holds: they are numb, or his strength is spent.
pub fn let_go(s: &mut Scene, holder: ActorId) {
    let hold = s.fight.as_ref().and_then(|f| f.grabbed.get(&holder));
    let ended = hold.map(|g| (holder, g.clone())).into_iter().collect();
    end_holds(s, ended);
}

/// These holds end by the rule of the fight (`Op::Release`), on the scene sheets too.
fn end_holds(s: &mut Scene, ended: Vec<(ActorId, Grab)>) {
    if ended.is_empty() {
        return;
    }
    refresh_bodies(s);
    let ports = ScenePorts::of(s);
    let Some(f) = s.fight.as_mut() else { return };
    for (h, g) in ended {
        apply_op(f, &Op::Release(h, g.target), &ports);
        if let (Some(b), Some(x)) = (f.bodies.get(&g.target), s.actors.get_mut(&g.target)) {
            x.sheet = b.clone();
        }
        if g.what == GrabWhat::Body {
            s.effects.push(Effect::Grab {
                who: h,
                target: g.target,
                on: false,
            });
        }
    }
}

impl Link for FightLink {
    fn id(&self) -> LinkId {
        LinkId::Fight
    }
    /// Loads the morale inputs (stress, morale config) of the scene's persons from the world.
    fn scene_start(&self, s: &mut Scene, w: &mut crate::registry::LinkWorld<'_>) -> LinkResult<()> {
        load_morale(s, w);
        Ok(())
    }
    /// Keeps the fight arena in step with the scene before the inputs are taken: positions, the
    /// sheets, the light, footing and ground of the moment, grapples out of reach released. A fighter who
    /// is no longer in the scene has fled the fight.
    fn before_inputs(&self, s: &mut Scene) -> LinkResult<()> {
        let pos: Vec<(ActorId, Option<Xy>, bool)> =
            s.actors.values().map(|a| (a.id, a.pos, a.alive)).collect();
        let lux = s.lux();
        let footing = s.env.as_ref().map(|e| e.ground.footing);
        let seen = fight_body_env(s);
        if s.fight.is_some() {
            note_no_env(s);
        }
        refresh_bodies(s);
        let exits = super::exit_places(s);
        if let Some(f) = s.fight.as_mut() {
            f.arena.places.extend(exits);
            if let Some(l) = lux {
                f.env.lux = l;
            }
            if let Some(ft) = footing {
                f.env.footing = ft;
            }
            // what the fighters move on (`fight_ground`); without an env unknown, as `note_no_env` tells
            f.env.body.lux = seen.lux;
            f.env.body.slope_deg = seen.slope_deg;
            f.env.body.surface = seen.surface;
            for (a, p, alive) in pos {
                if !f.sides.contains_key(&a) {
                    continue;
                }
                match p {
                    Some(p) => {
                        // who had left the scene (below) and came back is in the fight again
                        if f.arena.pos.insert(a, p).is_none() {
                            if let Some(st) = f.status.get_mut(&a) {
                                st.remove(&FightStatus::Fled);
                                st.remove(&FightStatus::Out);
                            }
                        }
                    }
                    None => {
                        f.status.entry(a).or_default().insert(FightStatus::Fled);
                    }
                }
                if !alive {
                    mark_dead(f, a);
                }
            }
            let left: Vec<ActorId> = f
                .sides
                .keys()
                .copied()
                .filter(|a| !s.actors.contains_key(a))
                .collect();
            for a in left {
                mark_left(f, a);
            }
        }
        release_out_of_reach(s);
        Ok(())
    }
    fn resolve(&self, s: &mut Scene, moves: &Moves) -> LinkResult<Vec<SceneEvent>> {
        if !s.fight_live() {
            return Ok(vec![]);
        }
        Ok(run_moment(s, moves))
    }
}

impl BeastLink {
    /// \[NEW\] Moves of the beasts that are not fighting: a wild beast flees when a person is inside its
    /// flight distance unless it is hungry for that prey; a hungry man-eater closes on the nearest person.
    pub fn step(s: &mut Scene) -> Vec<SceneEvent> {
        let mut out = Vec::new();
        let ids: Vec<ActorId> = s
            .actors
            .values()
            .filter(|a| a.beast.is_some() && a.alive && a.pos.is_some())
            .map(|a| a.id)
            .collect();
        let in_fight =
            |s: &Scene, a: ActorId| s.fight.as_ref().is_some_and(|f| f.active().contains(&a));
        for b in ids {
            if in_fight(s, b) {
                continue;
            }
            let Some(me) = s.actor(b).cloned() else {
                continue;
            };
            let Some(info) = me.beast.clone() else {
                continue;
            };
            if info.tame || info.restrained || info.trapped || info.fled {
                continue;
            }
            let Some(p) = me.pos else { continue };
            let Some((near, d)) = s.nearest_where(b, |x| x.beast.is_none() && x.alive) else {
                continue;
            };
            let Some(q) = s.pos(near) else { continue };
            let step = info.speed_m_min / 60.0 * s.step_s;
            let (hungry, eats) = beast_drive(&me, s.minute);
            if hungry && eats.contains(&DietItem::Sapient) {
                let np = geom::toward(p, q, step.min((d - geom::FIST_REACH_M).max(0.0)));
                s.set_pos(b, np);
            } else if d < info.flee_m {
                let np = geom::away(p, q, step);
                s.set_pos(b, np);
                let edge = np.x <= 0.0 || np.y <= 0.0 || np.x >= s.side_m || np.y >= s.side_m;
                if edge {
                    if let Some(x) = s.actor_mut(b) {
                        x.pos = None;
                        if let Some(bi) = x.beast.as_mut() {
                            bi.fled = true;
                        }
                    }
                    out.push(SceneEvent::new(SceneEventKind::GotAway, Some(b), s.moment));
                }
            }
        }
        out
    }
}

impl Link for BeastLink {
    fn id(&self) -> LinkId {
        LinkId::Beast
    }
    fn before_inputs(&self, s: &mut Scene) -> LinkResult<()> {
        let ev = BeastLink::step(s);
        s.events.extend(ev);
        Ok(())
    }
}

/// Moves of the moment for the fight: actors in the fight with a fight key.
pub fn fight_moves(s: &Scene, moves: &Moves) -> BTreeMap<ActorId, Move> {
    let mut out = BTreeMap::new();
    let Some(f) = s.fight.as_ref() else {
        return out;
    };
    for (a, m) in moves {
        if !f.sides.contains_key(a) {
            continue;
        }
        let Some(k) = m.fight.as_ref().and_then(|k| MoveKey::new(k.clone()).ok()) else {
            continue;
        };
        // a holder on a hold order does not flee (w2 3.9): the move is dropped, he stands, and
        // `run_moment` reports it (`society::refused_flights`)
        if k.as_str() == "flee" && crate::society::holds_ground(s, *a) {
            continue;
        }
        let (target, kind) = match &m.target {
            Target::Actor(t) => {
                let same = f.sides.contains_key(t) && f.sides.get(t) == f.sides.get(a);
                (
                    Some(TargetRef::Actor(*t)),
                    if same {
                        TargetKind::AllyUp
                    } else {
                        TargetKind::Enemy
                    },
                )
            }
            Target::Item(i) => (Some(TargetRef::Item(*i)), TargetKind::Item),
            Target::Zone(z) => (Some(TargetRef::Zone(*z)), TargetKind::Place),
            _ => (None, TargetKind::None),
        };
        out.insert(
            *a,
            Move {
                actor: *a,
                key: k,
                target,
                target_kind: kind,
            },
        );
    }
    out
}
