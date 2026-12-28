//! Speed, time and effort of a motion, then its forced degree, progress, trace, signature, law events and effects.

use super::*;

/// Cost of a frame.
pub fn cost(f: &MFrame, x: &MFacts) -> MCost {
    let c = class(f.cls);
    let a = &x.actor;
    let mut out = MCost { met: Some(c.met), ..MCost::default() };
    let away = f.manner == Some(MManner::Away) || f.source.is_some();
    let dist = if away {
        f.amount
    } else {
        [&f.destination, &f.patient, &f.place, &f.source].into_iter().filter_map(|r| x.get(r)).find_map(|e| e.dist_m).or(f.amount)
    };
    let walk = a.speeds.walk;
    let gap = |s: &str| Some(Gap::new("motion", &[s]));
    match c.pace {
        PaceKind::Delegate => {
            out.seconds = Some(x.step_s);
        }
        PaceKind::Loco => {
            let v = if f.cls == MCls::Run { a.speeds.run } else { walk };
            match v {
                Some(v) => pace_move(f, x, &c, v * load_speed_factor(a.mass_kg, a.load_kg), dist, &mut out),
                None => out.gap = gap("speed_ms"),
            }
        }
        PaceKind::Crawl => match a.speeds.crawl {
            Some(v) => pace_move(f, x, &c, v, dist, &mut out),
            None => out.gap = gap("crawl_ms"),
        },
        PaceKind::Sneak => match walk {
            Some(v) => pace_move(f, x, &c, v.min(SNEAK_KMH / 3.6), dist, &mut out),
            None => out.gap = gap("speed_ms"),
        },
        PaceKind::Climb => {
            let t = if f.cls == MCls::ClimbDown { x.get(&f.destination).or(x.get(&f.source)) } else { x.get(&f.destination).or(x.get(&f.patient)) };
            let rate = t.and_then(|t| CLIMB_TAGS.iter().find(|(k, _, _)| t.tags.contains(*k)).map(|r| r.1)).or(if f.cls == MCls::ClimbDown { Some(0.12) } else { None });
            let Some(rate) = rate else {
                out.refuse = Some(MReason::NothingToGrip);
                return out;
            };
            let h = if f.cls == MCls::ClimbDown {
                Some(a.elevated_m)
            } else {
                t.and_then(|t| t.height_m).map(|th| (th - a.elevated_m).max(0.0))
            };
            let Some(h) = h else {
                out.gap = gap("height_m");
                return out;
            };
            let v = rate * a.hand_fn.clamp(0.0, 1.0) * load_speed_factor(a.mass_kg, a.load_kg);
            out.up_m = if f.cls == MCls::Climb { h } else { 0.0 };
            pace_move(f, x, &c, v, Some(h), &mut out);
        }
        PaceKind::Jump => {
            let Some(g) = x.g else {
                out.gap = Some(Gap::new("planet", &["g"]));
                return out;
            };
            let standing = JUMP_STANDING_OF_HEIGHT * a.height_m;
            let running = if x.place.room_m >= JUMP_RUNUP_M {
                a.speeds.sprint.map_or(0.0, |s| {
                    let v = JUMP_TAKEOFF_OF_RUN * s;
                    v * v * math::sin(2.0 * JUMP_TAKEOFF_DEG.to_radians()) / g
                })
            } else {
                0.0
            };
            let reach = standing.max(running);
            let t = x.get(&f.destination).or(x.get(&f.patient));
            let gap_m = t.and_then(|t| t.gap_m.or(t.dist_m)).or(f.amount).unwrap_or(0.0);
            let th = t.and_then(|t| t.height_m).unwrap_or(0.0);
            let up = (th - a.elevated_m).max(0.0);
            let drop = if f.manner != Some(MManner::Up) { (a.elevated_m - th).max(0.0) } else { 0.0 };
            let up_max = JUMP_UP_M * G0 / g;
            let div = |n: f64, d: f64| if n <= 0.0 { 0.0 } else if d <= 0.0 { f64::INFINITY } else { n / d };
            let margin = div(gap_m, reach).max(div(up, up_max));
            let into = t.is_some_and(|t| t.kind == EntKind::Zone && t.depth_m.is_some_and(|d| d > 0.0));
            out.jump = Some(JumpCalc { margin, drop_m: drop, into_water: into, reach_m: reach });
            out.metres = Some(gap_m);
            out.up_m = up;
            out.seconds = Some(JUMP_SECONDS);
            out.speed_ms = if gap_m > 0.0 { gap_m / JUMP_SECONDS } else { 0.0 };
        }
        PaceKind::Wade => {
            let Some(z) = ford_zone(f, x) else {
                out.refuse = Some(MReason::NoFord);
                return out;
            };
            let depth = z.depth_m.unwrap_or(0.0);
            // s13 4.3.4: speed = locomotion walk with depth_m (we_body speed_ms caps the walk by the wading
            // drag speed, and switches to swimming from swim_depth_frac of height). The facts' own walk speed
            // (lameness, load, place) stays an upper bound.
            let env = MoveEnv { slope: slope_of(x), ground: body_ground(x.place.surface), depth_m: depth, lux: x.place.lux, load_kg: a.load_kg };
            let v = walk.map(|w| w.min(loco::speed_ms(&mover_view(a), Gait::Walk, &env, body_params())));
            match v {
                Some(v) => pace_move(f, x, &c, v, z.crossing_m.or(dist), &mut out),
                None => out.gap = gap("speed_ms"),
            }
        }
        PaceKind::Drag => {
            let kg = x.get(&f.patient).and_then(|p| p.mass_kg).unwrap_or(0.0);
            // s13 4.3.4: body.carry.drag_plan([view], kg, 0, env + medium land, metres or 1); impossible ->
            // cant_move; else speed and MET from the plan. Unset planet g or max force is a Gap (invariant 7).
            let Some(g) = x.g else {
                out.gap = Some(Gap::new("planet", &["g"]));
                return out;
            };
            let Some(maxf) = a.max_force_n else {
                out.gap = Some(Gap::new("body", &["max_force_n"]));
                return out;
            };
            let metres = dist.unwrap_or(1.0);
            let env = DragEnv::land(body_ground(x.place.surface), slope_of(x), g);
            // He pulls with both hands (`max_force_n` is that of one), and no harder than his feet hold on the ground.
            // What is heavier than that he takes by one end: the share he bears presses his feet down and no longer
            // drags. One end is at most half of it.
            let ground = body_ground(x.place.surface);
            let (hold, rub) = (ground.cof(), ground.drag_mu());
            let borne = if kg > 0.0 { ((rub * kg - hold * (a.mass_kg + a.load_kg)) / (kg * (rub + hold))).max(0.0) } else { 0.0 };
            let hands = f64::from(loco::HANDS) * maxf;
            let up_n = borne * kg * g;
            let pull = if borne > 0.5 || up_n >= hands { 0.0 } else { (hands * hands - up_n * up_n).sqrt() };
            let plan = loco::drag_plan(&[Carrier { view: mover_view(a), max_force_n: pull }], kg * (1.0 - borne), 0.0, &env, metres, body_params());
            if !plan.possible {
                out.refuse = Some(MReason::CantMove);
                out.seconds = Some(x.step_s);
                out.speed_ms = 0.0;
                return out;
            }
            out.met_value = Some(plan.met);
            pace_move(f, x, &c, plan.speed_ms, Some(metres), &mut out);
        }
        PaceKind::Roll | PaceKind::Push => {
            let p = x.get(&f.patient);
            let kg = p.and_then(|p| p.mass_kg).unwrap_or(0.0);
            let rolls = c.pace == PaceKind::Roll || p.is_some_and(|p| p.has_any(&["round", "wheeled", "barrel", "log", "wheel", "cart"]));
            let coef = if rolls { x.place.surface.crr() } else { x.place.surface.mu() };
            if let Some(v) = force_move(x, kg, coef, &mut out) {
                pace_move(f, x, &c, v, dist, &mut out);
            }
        }
        PaceKind::Lift => {
            let kg = x.get(&f.patient).and_then(|p| p.mass_kg).unwrap_or(0.0);
            let Some(limit) = a.carry_limit_kg else {
                out.gap = gap("carry_limit_kg");
                return out;
            };
            if kg > limit {
                out.refuse = Some(MReason::CantLift);
                out.seconds = Some(LIFT_BASE_S);
                return out;
            }
            out.seconds = Some(if f.cls == MCls::Lift { LIFT_BASE_S + LIFT_PER_KG_S * kg } else { LOAD_BASE_S + LOAD_PER_KG_S * kg });
        }
        PaceKind::Fixed => out.seconds = Some(if f.cls == MCls::Mount { MOUNT_S } else { DISMOUNT_S }),
        PaceKind::Mount => {
            let Some(b) = x.get(&a.riding) else {
                out.gap = gap("mount");
                return out;
            };
            let v = if f.manner == Some(MManner::Fast) { b.run_ms } else { b.walk_ms };
            match v {
                // [NEW] PY bug 7: the rider's carried load slows the mount too.
                Some(v) => pace_move(f, x, &c, v * load_speed_factor(b.mass_kg.unwrap_or(500.0), a.mass_kg + a.load_kg - RIDER_FRAC_OK * b.mass_kg.unwrap_or(500.0)).min(1.0), dist, &mut out),
                None => out.gap = gap("beast_view"),
            }
        }
        PaceKind::Vehicle => {
            let cart = vehicle_of(f, x, "cart");
            let beast = cart.and_then(|c| c.draft.clone()).and_then(|d| x.ents.get(&d).cloned());
            let mut missing = Vec::new();
            let g = x.g;
            if g.is_none() {
                missing.push("g");
            }
            if cart.and_then(|c| c.mass_kg).is_none_or(|m| m <= 0.0) {
                missing.push("cart.mass_kg");
            }
            match &beast {
                None => missing.push("draft"),
                Some(b) if b.mass_kg.is_none_or(|m| m <= 0.0) => missing.push("draft.mass_kg"),
                _ => {}
            }
            if !missing.is_empty() {
                out.gap = Some(Gap::new("drive", &missing));
                return out;
            }
            let (cart, beast, g) = match (cart, beast, g) {
                (Some(c), Some(b), Some(g)) => (c, b, g),
                _ => return out,
            };
            let cargo: f64 = x.ents.values().filter(|e| e.holder.as_ref() == Some(&cart.id)).filter_map(|e| e.mass_kg).sum();
            let total = cart.mass_kg.unwrap_or(0.0) + cargo + a.mass_kg + a.load_kg;
            let step = beast.walk_ms.unwrap_or(we_space::transport::STEP_MS);
            let v = we_space::transport::cart_speed_ms_g(total, beast.mass_kg.unwrap_or(0.0), x.place.surface.crr(), x.place.slope_deg.to_radians(), step, g);
            match v {
                Some(v) => pace_move(f, x, &c, v, dist, &mut out),
                None => {
                    out.refuse = Some(MReason::CantMove);
                    out.seconds = Some(x.step_s);
                    out.speed_ms = 0.0;
                }
            }
        }
        PaceKind::Row => {
            let boat = vehicle_of(f, x, "boat");
            let Some(v) = boat.and_then(|b| b.boat_ms) else {
                out.gap = gap("boat_ms");
                return out;
            };
            let oar = x.get(&f.instrument).is_some_and(|i| i.tags.contains("oar")) || a.holds_oar;
            let v = v * if oar { 1.0 } else { ROW_HANDS_FRAC } * a.hand_fn.clamp(0.0, 1.0);
            pace_move(f, x, &c, v, dist, &mut out);
        }
        PaceKind::Sail => pace_move(f, x, &c, SAIL_HULL_MS.min(SAIL_WIND_FRAC * x.place.wind_ms), dist, &mut out),
        PaceKind::Lead => {
            let led = x.get(&f.patient).and_then(|p| p.walk_ms);
            match walk {
                Some(w) => pace_move(f, x, &c, led.map_or(w, |l| w.min(l)), dist, &mut out),
                None => out.gap = gap("speed_ms"),
            }
        }
        PaceKind::Follow => {
            let d = x.get(&f.patient).and_then(|p| p.dist_m).unwrap_or(0.0);
            match walk {
                Some(w) => {
                    pace_move(f, x, &c, w, Some((d - FOLLOW_KEEP_M).max(0.0)), &mut out);
                    out.process = true;
                }
                None => out.gap = gap("speed_ms"),
            }
        }
        PaceKind::Fly => match a.fly_ms {
            Some(v) => pace_move(f, x, &c, v, dist, &mut out),
            None => out.gap = Some(Gap::new("species", &["fly_ms"])),
        },
    }
    out
}

// ---------------------------------------------------------------------------------------------
// Forced degree, progress, outcome (s13 4.3.5 - 4.3.8)
// ---------------------------------------------------------------------------------------------

/// Physics overrides the roll: an impossible jump or a sweeping current fail badly.
pub fn forced_degree(f: &MFrame, x: &MFacts, cost: &MCost) -> Option<Degree> {
    if f.cls == MCls::Jump && cost.jump.as_ref().is_some_and(|j| j.margin > JUMP_MARGIN_MAX) {
        return Some(Degree::Fumble);
    }
    if f.cls == MCls::Ford {
        let z = ford_zone(f, x);
        let hv = ford_hv(z.and_then(|z| z.depth_m).unwrap_or(0.0), z.and_then(|z| z.flow_ms).unwrap_or(x.place.water.flow_ms), x.actor.mass_kg);
        if hv > FORD_HV_SWEPT {
            return Some(Degree::Fumble);
        }
    }
    None
}

/// Share of the planned progress by degree: success 1, failure 0.5, worse 0.
pub fn progress_of(d: Option<i8>) -> f64 {
    match d {
        None | Some(1..=3) => 1.0,
        Some(-1) => 0.5,
        _ => 0.0,
    }
}

/// A motion trace record.
pub fn trace_of(f: &MFrame, x: &MFacts, degree: Option<i8>, metres: f64) -> Option<Trace> {
    let c = class(f.cls);
    let kind = c.trace?;
    if metres <= 0.0 && !matches!(kind, MTrace::Landing | MTrace::Scuffs) {
        return None;
    }
    let fade_h = if kind == MTrace::Wake { 0.05 } else { x.place.surface.fade_h() } / (1.0 + x.place.rain_mm_h.max(0.0));
    if fade_h <= 0.0 {
        return None;
    }
    let mut strength = kind.strength();
    if kind == MTrace::FootprintsLight && degree.is_some_and(|d| d <= -2) {
        strength = 0.5;
    }
    Some(Trace { place: x.place.id, kind: kind.key().to_string(), on: None, by: f.actor, fade_min: fade_h * 60.0, strength, meaning: Some(if kind == MTrace::Wake { "water".to_string() } else { x.place.surface.key().to_string() }) })
}

/// Signature: stealth classes betray themselves on failure; mishaps are loud.
pub fn signature(f: &MFrame, degree: Option<i8>) -> Signature {
    let c = class(f.cls);
    let mut s = Signature { sight: Some(if c.low { SightKind::Motion } else { SightKind::Figure }), sound: Some("footsteps".into()), volume: None, victim_volume: None, loud: c.loud, stealth: c.stealth, low: c.low, threat: false };
    if c.stealth && degree.is_some_and(|d| d <= -1) {
        s.loud = s.loud.max(1);
        s.sound = Some("crack_underfoot".into());
        s.stealth = false;
    }
    if degree.is_some_and(|d| d <= -3) {
        s.loud = s.loud.max(2);
        s.sound = Some(if matches!(f.cls, MCls::Row | MCls::Sail | MCls::Ford) { "splash".into() } else { "fall".into() });
    }
    s
}

pub fn society_flags(f: &MFrame, x: &MFacts) -> Vec<SocietyFlag> {
    let mut out = Vec::new();
    for (role, r) in [(Role::Patient, &f.patient), (Role::Instrument, &f.instrument), (Role::Destination, &f.destination)] {
        if let Some(e) = x.get(r) {
            if matches!(e.kind, EntKind::Thing | EntKind::Beast) {
                if let Some(o) = e.owner.filter(|o| *o != f.actor) {
                    out.push(SocietyFlag::UseOfOthers { role, what: e.id.clone(), owner: o, kind: e.kind, cls: f.cls });
                }
            }
        }
    }
    if matches!(f.cls, MCls::Lead | MCls::Drag | MCls::Push) {
        if let Some(p) = x.get(&f.patient).filter(|p| p.kind == EntKind::Person) {
            out.push(SocietyFlag::ForceOnPerson { who: p.id.clone(), cls: f.cls });
        }
    }
    out
}

/// Law events of the society flags (force on a person is struck; use of others' things qualifies
/// as nothing by itself, the society crate decides from the flag).
pub fn law_of(f: &MFrame, flags: &[SocietyFlag]) -> Vec<LawEvent> {
    flags
        .iter()
        .filter_map(|fl| match fl {
            SocietyFlag::ForceOnPerson { who, .. } => Some(LawEvent::new(Offence::Struck, f.actor, Some(who.clone()))),
            SocietyFlag::UseOfOthers { .. } => None,
        })
        .collect()
}

/// Height at standard gravity (the reference of the fall numbers here) with the energy m g h of a drop of 'height'
/// metres under gravity 'g'.
fn reference_drop_m(height: f64, g: f64) -> f64 {
    height * (g / G0)
}

/// The wound of a fall of 'height' metres at standard gravity (`reference_drop_m`).
pub(super) fn fall_wound(height: f64, surface: &str) -> WoundFx {
    // [NEW] severity grows with the fall height: 1 per 1.5 m (soft ground one step less) [unverified].
    let soft = matches!(surface, "snow" | "sand" | "soil");
    let sev = ((height / 1.5).ceil() as i64 - i64::from(soft)).clamp(1, 5) as u8;
    WoundFx { part: None, kind: WoundKind::Blunt, severity: sev, bleed_ml_min: 0.0, cause: format!("fall:{surface}") }
}

/// The outcome of one tick of a motion with a degree and a progress share.
pub fn outcome(f: &MFrame, x: &MFacts, degree: Option<i8>, cost: &MCost) -> Outcome {
    let a = &x.actor;
    let me = f.actor;
    let share = progress_of(degree);
    let mut eff = Vec::new();
    let mut gaps: Vec<Gap> = cost.gap.clone().into_iter().collect();
    let mut seconds = cost.seconds.unwrap_or(x.step_s);
    let mut metres = 0.0;
    let mut finished = share > 0.0;
    let mut process = None;
    if let Some(total) = cost.metres {
        let done = x.process.as_ref().map_or(0.0, |p| p.done_m);
        let left = (total - done).max(0.0);
        metres = left.min(cost.speed_ms * x.step_s * share);
        finished = left - metres <= 1e-6 && share > 0.0;
        seconds = if finished && cost.speed_ms > 0.0 { x.step_s.min(metres / cost.speed_ms) } else { x.step_s };
        if f.cls == MCls::Jump {
            seconds = JUMP_SECONDS;
        }
        if cost.process {
            process = Some(ProcessState { cls: format!("{FAMILY}.{}", f.cls.key()), actor: me, target: f.destination.clone().or_else(|| f.patient.clone()), seconds, done_m: done + metres, total_m: total, finished, passive: false });
        }
    }
    eff.push(SocEffect::Time { who: me, seconds });
    let mishap = degree.is_some_and(|d| d <= -3);
    let posture = |p: Posture| SocEffect::Posture { who: me, to: p };
    match f.cls {
        MCls::Crawl => eff.push(posture(Posture::LieDown)),
        MCls::Mount if finished && !mishap => eff.push(posture(Posture::Sit)),
        MCls::Dismount | MCls::Lift | MCls::Jump | MCls::ClimbDown if finished && !mishap => eff.push(posture(Posture::Stand)),
        MCls::Ford if mishap => eff.push(posture(Posture::Swim)),
        _ => {}
    }
    if metres > 0.0 {
        eff.push(SocEffect::Move { who: me, cls: f.cls.key().to_string(), metres, target: f.destination.clone().or_else(|| f.patient.clone()), up_m: cost.up_m * if cost.metres.unwrap_or(0.0) > 0.0 { metres / cost.metres.unwrap_or(1.0) } else { 0.0 }, finished });
    }
    let st = |who: Ent, key: &str, on: bool, vs: Vals| SocEffect::State { who, key: key.to_string(), on, vals: vs };
    let surf = x.place.surface.fall_key(x.place.indoors);
    // Without the gravity of the planet nobody knows how hard he fell: a gap, no wound (s13 invariant 7).
    let mut fell = |eff: &mut Vec<SocEffect>, height: f64| match x.g {
        Some(g) => eff.push(SocEffect::Wound { who: Ent::Actor(me), wound: fall_wound(reference_drop_m(height, g), surf) }),
        None => {
            let gap = Gap::new("planet", &["g"]);
            if !gaps.contains(&gap) {
                gaps.push(gap);
            }
        }
    };
    if mishap {
        match f.cls {
            MCls::Climb | MCls::ClimbDown => {
                eff.push(st(Ent::Actor(me), "elevated_m", true, vals(vec![("m", Val::Num(0.0))])));
                eff.push(posture(Posture::LieDown));
                fell(&mut eff, a.elevated_m + 0.5 * cost.up_m.max(0.0));
            }
            MCls::Jump => {
                eff.push(posture(Posture::LieDown));
                let j = cost.jump.as_ref();
                if j.is_some_and(|j| j.into_water) {
                    eff.push(st(Ent::Actor(me), "in_water", true, Vals::new()));
                } else if j.is_some_and(|j| j.drop_m > 0.0) {
                    fell(&mut eff, j.map_or(0.0, |j| j.drop_m));
                }
            }
            MCls::Mount | MCls::Ride => {
                eff.push(st(Ent::Actor(me), "riding", false, Vals::new()));
                eff.push(posture(Posture::LieDown));
                fell(&mut eff, MOUNT_HEIGHT_M);
            }
            MCls::Ford => {
                eff.push(st(Ent::Actor(me), "in_water", true, Vals::new()));
                eff.push(st(Ent::Actor(me), "swept", true, Vals::new()));
            }
            MCls::Lift | MCls::Load | MCls::Unload | MCls::Drag | MCls::Roll | MCls::Push => {
                if let Some(p) = &f.patient {
                    eff.push(st(p.clone(), "dropped", true, Vals::new()));
                }
                if matches!(f.cls, MCls::Lift | MCls::Load) {
                    eff.push(SocEffect::Wound { who: Ent::Actor(me), wound: WoundFx { part: None, kind: WoundKind::Crush, severity: 1, bleed_ml_min: 0.0, cause: "back_strain".into() } });
                }
            }
            MCls::Row | MCls::Sail => eff.push(st(Ent::Actor(me), "drift", true, Vals::new())),
            MCls::Lead => {
                if let Some(p) = &f.patient {
                    eff.push(st(p.clone(), "broke_free", true, vals(vec![("from", Val::Ent(Ent::Actor(me)))])));
                }
            }
            MCls::Drive => {
                if let Some(v) = vehicle_of(f, x, "cart") {
                    eff.push(st(v.id.clone(), "stuck", true, Vals::new()));
                }
            }
            _ => eff.push(posture(Posture::LieDown)),
        }
    } else if finished || degree.is_none_or(|d| d >= 1) {
        match f.cls {
            MCls::Mount => {
                if let Some(b) = &f.instrument {
                    eff.push(st(Ent::Actor(me), "riding", true, vals(vec![("on", Val::Ent(b.clone()))])));
                }
            }
            MCls::Dismount => {
                eff.push(st(Ent::Actor(me), "riding", false, Vals::new()));
                // [NEW] PY bug 7: a dismount always passes the drop to the injury model, no wound unless degree <= -1.
            }
            MCls::Lift => {
                if let Some(p) = &f.patient {
                    eff.push(SocEffect::Item { item: p.clone(), from: x.get(&f.patient).and_then(|e| e.holder.clone()), to: Ent::Actor(me), slot: Some("hand".into()) });
                }
            }
            MCls::Load => {
                if let (Some(p), Some(d)) = (&f.patient, &f.destination) {
                    let slot = if x.get(&f.destination).is_some_and(|e| e.kind == EntKind::Beast) { "pack" } else { "transport" };
                    eff.push(SocEffect::Item { item: p.clone(), from: Some(Ent::Actor(me)), to: d.clone(), slot: Some(slot.into()) });
                }
            }
            MCls::Unload => {
                if let Some(p) = &f.patient {
                    let to = x.place.id.map_or(Ent::Actor(me), Ent::Place);
                    eff.push(SocEffect::Item { item: p.clone(), from: f.source.clone(), to, slot: Some("place".into()) });
                }
            }
            MCls::Climb if finished => {
                let h = x.get(&f.destination).or(x.get(&f.patient)).and_then(|t| t.height_m).unwrap_or(a.elevated_m + cost.up_m);
                eff.push(st(Ent::Actor(me), "elevated_m", true, vals(vec![("m", Val::Num(h))])));
            }
            MCls::ClimbDown if finished => eff.push(st(Ent::Actor(me), "elevated_m", true, vals(vec![("m", Val::Num(0.0))]))),
            MCls::Follow => {
                if let Some(p) = &f.patient {
                    eff.push(st(Ent::Actor(me), "following", true, vals(vec![("target", Val::Ent(p.clone()))])));
                }
            }
            MCls::Lead => {
                if let Some(p) = &f.patient {
                    eff.push(st(Ent::Actor(me), "leading", true, vals(vec![("target", Val::Ent(p.clone()))])));
                }
            }
            MCls::Row | MCls::Sail | MCls::Drive => {
                if let Some(v) = vehicle_of(f, x, if f.cls == MCls::Drive { "cart" } else { "boat" }) {
                    eff.push(st(Ent::Actor(me), "aboard", true, vals(vec![("on", Val::Ent(v.id.clone()))])));
                }
            }
            MCls::Ford => {
                let d = ford_zone(f, x).and_then(|z| z.depth_m).unwrap_or(0.0);
                eff.push(st(Ent::Actor(me), "wet_to", true, vals(vec![("depth_m", Val::Num(d))])));
            }
            MCls::Jump => {
                // [NEW] PY bug 7: a successful jump down from height still lands: a landing wound when the drop
                // exceeds 2 m at standard gravity (degree 1 adds one severity step). A jump without a gravity has no cost.
                if let (Some(j), Some(g)) = (&cost.jump, x.g) {
                    let drop_m = reference_drop_m(j.drop_m, g);
                    if drop_m > 2.0 && !j.into_water {
                        let mut w = fall_wound(drop_m - 1.5, surf);
                        if degree == Some(1) {
                            w.severity = (w.severity + 1).min(5);
                        }
                        eff.push(SocEffect::Wound { who: Ent::Actor(me), wound: w });
                    }
                }
            }
            _ => {}
        }
    }
    let traces = trace_of(f, x, degree, metres).into_iter().collect();
    let flags = society_flags(f, x);
    let result = if mishap {
        "fumble"
    } else if finished {
        "ok"
    } else if share > 0.0 {
        "going"
    } else {
        "fail"
    };
    Outcome { result: result.to_string(), effects: eff, traces, law: law_of(f, &flags), signature: signature(f, degree), process, gaps, seconds }
}

/// [NEW] Load speed factor: unloaded 1.0, falling linearly to 0.5 at a load equal to body mass [unverified].
pub fn load_speed_factor(mass: f64, load: f64) -> f64 {
    if mass <= 0.0 {
        return 1.0;
    }
    (1.0 - 0.5 * (load / mass)).clamp(0.2, 1.0)
}

/// Mechanical power for pushing, W: MET x VO2_PER_MET x mass/1000 x O2_KJ_PER_L x 1000/60 x GROSS_EFF.
pub fn push_power_w(mass_kg: f64) -> f64 {
    PUSH_MET * VO2_PER_MET * mass_kg / 1000.0 * O2_KJ_PER_L * 1000.0 / 60.0 * GROSS_EFF
}

pub(super) fn pace_move(f: &MFrame, x: &MFacts, c: &MClass, speed: f64, metres: Option<f64>, out: &mut MCost) {
    if speed <= 0.0 || !speed.is_finite() {
        out.refuse = Some(MReason::NoLegs);
        out.seconds = Some(x.step_s);
        return;
    }
    out.speed_ms = speed;
    match metres {
        None => {
            if f.manner == Some(MManner::Away) || f.source.is_some() || STEP_ON.contains(&f.cls) {
                out.metres = Some(speed * x.step_s);
                out.seconds = Some(x.step_s);
            } else {
                out.gap = Some(Gap::new("motion", &["dist_m"]));
            }
        }
        Some(m) => {
            out.metres = Some(m);
            let s = m / speed;
            out.seconds = Some(s);
            out.process = c.process && s > x.step_s;
        }
    }
}

pub(super) fn body_params() -> &'static BodyParams {
    static P: std::sync::OnceLock<BodyParams> = std::sync::OnceLock::new();
    P.get_or_init(BodyParams::default)
}

/// The body crate's ground of a rates-table surface.
pub fn body_ground(s: MSurface) -> Ground {
    match s {
        MSurface::Floor => Ground::Floor,
        MSurface::Asphalt => Ground::Paved,
        MSurface::Road => Ground::Road,
        MSurface::Soil => Ground::Dirt,
        MSurface::Grass => Ground::Grass,
        MSurface::Mud => Ground::Mud,
        MSurface::Snow => Ground::Snow,
        MSurface::Ice => Ground::Ice,
        MSurface::Sand => Ground::Sand,
        MSurface::Bottom => Ground::Riverbed,
        MSurface::Stones => Ground::Rocks,
    }
}

/// The body crate's light mover view of the actor: a reference-age adult of the actor's height and mass;
/// a swimmer gets the towing swimmer's skill (body tow_swim_skill), else 0.
pub fn mover_view(a: &MActor) -> MoverView {
    let mut v = MoverView::light(VIEW_AGE, a.height_m, a.mass_kg);
    if a.abilities.contains(&Ability::Swim) {
        v.swim_skill = f64::from(body_params().cfg.tow_swim_skill);
    }
    v
}

/// Rise over run of the place slope (signed, uphill positive).
pub(super) fn slope_of(x: &MFacts) -> f64 {
    math::tan(x.place.slope_deg.to_radians())
}

pub(super) fn force_move(x: &MFacts, kg: f64, coef: f64, out: &mut MCost) -> Option<f64> {
    // s13 invariant 7: unset planet gravity is a Gap, as for jump and vehicles.
    let Some(g) = x.g else {
        out.gap = Some(Gap::new("planet", &["g"]));
        return None;
    };
    let th = x.place.slope_deg.abs().to_radians();
    let need = kg * g * (coef * math::cos(th) + math::sin(th).abs());
    let Some(maxf) = x.actor.max_force_n else {
        out.gap = Some(Gap::new("body", &["max_force_n"]));
        return None;
    };
    let can = PUSH_OF_MAX_FORCE * maxf;
    if need > can {
        out.refuse = Some(MReason::CantMove);
        out.seconds = Some(x.step_s);
        out.speed_ms = 0.0;
        return None;
    }
    let walk = x.actor.speeds.walk.unwrap_or(1.4);
    let p = push_power_w(x.actor.mass_kg);
    Some(if need > 0.0 { walk.min(p / need) } else { walk })
}
