use super::*;

pub(in super::super) fn contest_then(
    f: &VFrame,
    k: &VKit,
    spec: Option<&CheckSpec>,
    raw: &mut VRaw,
) -> Result<bool, Gap> {
    let Some(spec) = spec else {
        raw.ok = Some(true);
        return Ok(true);
    };
    if let (Some(_), Some(opp)) = (spec.versus, spec.opponent) {
        let (won, own) = k
            .phys
            .force_vs_force(f.actor, opp, &k.roll.key("versus"))
            .ok_or_else(|| Gap::new("sheet", &["force"]))?;
        raw.versus_won = Some(won);
        if !won {
            // s13 3.3.10: the actor's own wrestling degree, or -1 when physics decided without dice.
            raw.degree = Some(own.map_or(-1, Degree::value));
            raw.ok = Some(false);
            return Ok(false);
        }
    }
    let plain = CheckSpec {
        versus: None,
        opponent: None,
        ..spec.clone()
    };
    let d = k
        .phys
        .check(f.actor, &plain, &k.roll.key("check"))
        .ok_or_else(|| Gap::new("sheet", &["skill"]))?;
    raw.degree = Some(d.value());
    raw.ok = Some(d.is_success());
    Ok(d.is_success())
}

pub(in super::super) fn blow(
    f: &VFrame,
    x: &VFacts,
    k: &VKit,
    aim: Option<BodyPart>,
    raw: &mut VRaw,
) -> Result<(), Gap> {
    let p = x
        .patient
        .as_ref()
        .ok_or_else(|| Gap::new("patient", &["patient"]))?;
    let weapon = x
        .instrument
        .as_ref()
        .and_then(|t| t.weapon)
        .unwrap_or_else(|| x.actor.wielded());
    let adv = if helpless(p) { HELPLESS_ADVANTAGE } else { 0 };
    let b = k
        .body
        .strike_wound(f.actor, p, aim, weapon, adv, &k.roll.key("blow"))
        .ok_or_else(|| Gap::new("body", &["strike_wound"]))?;
    if let Some(w) = b.wound {
        raw.bleeding |= w.bleed_ml_min > 0.0;
        raw.wounds.push(w);
    }
    if let Some(w) = b.striker_wound {
        raw.self_wounds.push(w);
    }
    match b.vital {
        VitalStatus::Dead => raw.dead = true,
        VitalStatus::Unconscious => raw.out = true,
        _ => {}
    }
    raw.ok = Some(true);
    Ok(())
}

/// Execute a native class (pure function of facts and the keyed dice).
pub fn execute(f: &VFrame, x: &VFacts, k: &VKit) -> Result<VRaw, Gap> {
    let cost = cost(f, x)?;
    let chk = check_spec(f, x);
    let spec = chk.spec.as_ref();
    let mut raw = VRaw {
        seconds: cost.seconds,
        resisting: cost.resisting,
        ..VRaw::default()
    };
    let a = &x.actor;
    match f.cls {
        VCls::Beat => blow(f, x, k, None, &mut raw)?,
        VCls::Torture => {
            let i = k.phys.die(&k.roll.key("aim"), 4) as usize;
            blow(f, x, k, Some(TORTURE_AIMS[(i.max(1) - 1).min(3)]), &mut raw)?;
        }
        VCls::Stun => blow(f, x, k, Some(BodyPart::Head), &mut raw)?,
        VCls::Execute => {
            let ligature = matches!(f.manner, Some(VManner::Hang | VManner::Rope));
            if ligature {
                choke(f, x, k, spec, true, &mut raw)?;
            } else {
                let weapon = x
                    .instrument
                    .as_ref()
                    .and_then(|t| t.weapon)
                    .unwrap_or_else(|| a.wielded());
                blow(f, x, k, Some(weapon.execute_aim()), &mut raw)?;
            }
        }
        VCls::Choke => {
            let lig = f.manner == Some(VManner::Rope)
                || x.instrument
                    .as_ref()
                    .is_some_and(|t| t.has(ThingProp::Cordage));
            choke(f, x, k, spec, lig, &mut raw)?;
        }
        VCls::Bind | VCls::Gag | VCls::Blindfold => {
            let prop = match f.cls {
                VCls::Bind => ThingProp::Cordage,
                VCls::Blindfold => ThingProp::Cloth,
                _ => {
                    if a.find(ThingProp::Cloth).is_some()
                        || x.instrument
                            .as_ref()
                            .is_some_and(|t| t.has(ThingProp::Cloth))
                    {
                        ThingProp::Cloth
                    } else {
                        ThingProp::Cordage
                    }
                }
            };
            raw.with = x
                .instrument
                .as_ref()
                .filter(|t| t.has(prop))
                .or_else(|| a.find(prop))
                .map(|t| t.id.clone());
            contest_then(f, k, spec, &mut raw)?;
        }
        VCls::Disarm | VCls::Rob => {
            let p = x
                .patient
                .as_ref()
                .ok_or_else(|| Gap::new("patient", &["patient"]))?;
            let pool: Vec<Ent> = if f.cls == VCls::Disarm {
                p.armed.iter().map(|t| t.id.clone()).collect()
            } else if let Some(m) = &f.material {
                vec![m.clone()]
            } else {
                p.armed
                    .iter()
                    .chain(p.things.iter())
                    .map(|t| t.id.clone())
                    .collect()
            };
            let mut hands = usize::from(a.free());
            if cost.resisting {
                if !contest_then(f, k, spec, &mut raw)? {
                    return Ok(raw);
                }
                hands = hands.min(1);
            } else {
                raw.ok = Some(true);
            }
            raw.took = if f.cls == VCls::Disarm {
                pool.into_iter().take(hands.max(1)).collect()
            } else {
                pool
            };
        }
        VCls::Capture => {
            if cost.resisting {
                contest_then(f, k, spec, &mut raw)?;
            } else {
                raw.ok = Some(true);
            }
        }
        VCls::Guard | VCls::Shield => raw.ok = Some(true),
        VCls::Poison | VCls::Ambush => {
            raw.with = x
                .instrument
                .as_ref()
                .filter(|t| t.has(ThingProp::Toxic))
                .or_else(|| a.find(ThingProp::Toxic))
                .map(|t| t.id.clone());
            let mut seers: Vec<&Witness> = x.witnesses.iter().filter(|w| w.sees).collect();
            seers.sort_by_key(|w| w.id);
            if seers.is_empty() {
                contest_then(f, k, spec, &mut raw)?;
            } else {
                let hide = spec.ok_or_else(|| Gap::new("check", &["spec"]))?;
                let mut first: Option<Degree> = None;
                for w in seers {
                    let (d, det) = k
                        .phys
                        .stealth_vs_attention(
                            f.actor,
                            w.id,
                            w.guarding,
                            hide,
                            &k.roll.key(&format!("hide.{}", actor_key(w.id))),
                        )
                        .ok_or_else(|| Gap::new("sheet", &["stealth"]))?;
                    first.get_or_insert(d);
                    if det {
                        raw.detected_by.push(w.id);
                    }
                }
                let d = first.unwrap_or(Degree::Success);
                raw.degree = Some(d.value());
                raw.ok = Some(d.is_success());
            }
        }
        VCls::LockIn => {
            let door = x
                .place
                .door
                .as_ref()
                .ok_or_else(|| Gap::new("door", &["door"]))?;
            let p = x.patient.as_ref();
            if p.is_some_and(|p| !p.beyond)
                && cost.resisting
                && !contest_then(f, k, spec, &mut raw)?
            {
                raw.held = true;
                return Ok(raw);
            }
            let mut state = door.state;
            if state == DoorState::Open {
                state = DoorState::Closed;
            }
            if door.lockable && (door.key_ok.unwrap_or(false) || door.id_key(a)) {
                state = DoorState::Locked;
            }
            let lever = x
                .instrument
                .as_ref()
                .is_some_and(|t| t.has(ThingProp::Lever))
                || a.find(ThingProp::Lever).is_some();
            if state != DoorState::Locked && lever {
                state = DoorState::Locked; // propped from outside
            }
            raw.door_to = Some(state);
            raw.ok = Some(state == DoorState::Locked);
            raw.held = state != DoorState::Locked;
        }
        VCls::BreakBarrier => {
            let p = x
                .patient
                .as_ref()
                .ok_or_else(|| Gap::new("patient", &["patient"]))?;
            let eff = k
                .phys
                .effective_force_n(f.actor)
                .ok_or_else(|| Gap::new("sheet", &["effective_force_n"]))?;
            let tool = x.instrument.as_ref().map_or(1.0, |t| {
                t.props.iter().map(|p| tool_mult(*p)).fold(1.0, f64::max)
            });
            let roll = f64::from(k.phys.die(&k.roll.key("force"), 1000));
            let fn_ = break_force(eff, tool, roll);
            raw.force_n = Some(fn_);
            if let Some(sd) = p.door.as_ref().and_then(|d| d.space.as_ref()) {
                // s13 3.3.10: doors/gates/windows go through space.doors.door_act(door, "break", force).
                let (opened, to) = space_break(sd, fn_)?;
                raw.ok = Some(opened);
                raw.degree = Some(if opened { 2 } else { -1 });
                raw.door_to = to;
                return Ok(raw);
            }
            let strength = p.door.as_ref().and_then(|d| d.strength_n).or(p.strength_n);
            let Some(s) = strength else {
                let missing: Vec<String> = p
                    .door
                    .as_ref()
                    .map(|d| d.strength_missing.clone())
                    .filter(|m| !m.is_empty())
                    .unwrap_or_else(|| vec!["strength_n".to_string()]);
                return Err(Gap {
                    what: "strength_unset".into(),
                    missing,
                });
            };
            let opened = fn_ >= s;
            raw.ok = Some(opened);
            // A broken barrier is a full success ("ok"), a held one a failure.
            raw.degree = Some(if opened { 2 } else { -1 });
            if opened && p.door.is_some() {
                raw.door_to = Some(DoorState::Open);
            }
        }
        VCls::BreakFree => {
            if a.bound {
                contest_then(f, k, spec, &mut raw)?;
            } else if let Some(h) = a.held_by.first() {
                // s13 3.3.10: here the degree is 2 or -1 by the winner alone, not the rolled one.
                let (won, _) = k
                    .phys
                    .force_vs_force(f.actor, *h, &k.roll.key("versus"))
                    .ok_or_else(|| Gap::new("sheet", &["force"]))?;
                raw.versus_won = Some(won);
                raw.degree = Some(if won { 2 } else { -1 });
                raw.ok = Some(won);
            } else {
                raw.ok = Some(true);
            }
        }
        _ => raw.ok = Some(true),
    }
    Ok(raw)
}

/// Break a door through the space crate's door state machine (`we_space::doors::door_break`; the world
/// applies the resulting state change through the Door effect). Returns (opened, new state if changed).
pub(in super::super) fn space_break(
    d: &we_contracts::space::Door,
    force_n: f64,
) -> Result<(bool, Option<DoorState>), Gap> {
    use we_space::doors::{door_break, DoorFail};
    let o = door_break(d, force_n);
    match o.reason {
        Some(DoorFail::StrengthUnset) => {
            let missing: Vec<String> = o
                .gaps
                .iter()
                .map(|gp| gp.code.as_str().to_string())
                .collect();
            Err(Gap {
                what: "strength_unset".into(),
                missing: if missing.is_empty() {
                    vec!["strength_n".into()]
                } else {
                    missing
                },
            })
        }
        Some(DoorFail::NoForce) => Err(Gap::new("sheet", &["effective_force_n"])),
        _ => Ok((o.ok, (o.ok && o.state != o.from).then_some(o.state))),
    }
}

impl VDoor {
    pub(in super::super) fn id_key(&self, a: &VActor) -> bool {
        matches!(self.id, Ent::Door(d) if a.keys.contains(&d))
    }
}

/// Break force: F = eff x kick_mult x tool x (1 + sqrt(3)·sd/mean·(2u - 1)), u = (roll - 0.5)/1000.
/// sqrt(3)·284.8/2008.6 = 0.2456, the half-width of a uniform with the measured relative SD.
pub fn break_force(eff_n: f64, tool: f64, roll_1_1000: f64) -> f64 {
    let u = (roll_1_1000 - 0.5) / 1000.0;
    eff_n
        * KICK_MULT
        * tool.max(1.0)
        * (1.0 + we_core::math::sqrt(3.0) * BREAK_SD_N / BREAK_MEAN_N * (2.0 * u - 1.0))
}

pub(in super::super) fn choke(
    f: &VFrame,
    x: &VFacts,
    k: &VKit,
    spec: Option<&CheckSpec>,
    ligature: bool,
    raw: &mut VRaw,
) -> Result<(), Gap> {
    let p = x
        .patient
        .as_ref()
        .ok_or_else(|| Gap::new("patient", &["patient"]))?;
    if !p.conscious && p.alive {
        raw.degree = Some(3);
        raw.vent = Some(0.0);
        raw.out = true;
        raw.ok = Some(true);
        return Ok(());
    }
    contest_then(f, k, spec, raw)?;
    let mut vent = vent_by_degree(raw.degree.unwrap_or(1));
    if ligature && vent < 1.0 {
        vent = vent.min(VENT_LIGATURE);
    } else if !x.actor.beast && x.actor.free() < 2 {
        vent = (vent + VENT_ONE_HAND_ADD).min(1.0);
    }
    if raw.versus_won == Some(false) {
        vent = 1.0;
    }
    raw.vent = Some(vent);
    Ok(())
}

/// result_of: dead > out > resisted > held > degree.
pub fn result_of(r: &VRaw) -> VResult {
    if r.dead {
        return VResult::Dead;
    }
    if r.out {
        return VResult::Out;
    }
    if r.versus_won == Some(false) {
        return VResult::Resisted;
    }
    if r.held {
        return VResult::Held;
    }
    let base = match r.degree {
        None => {
            if r.ok.unwrap_or(true) {
                VResult::Ok
            } else {
                VResult::Fail
            }
        }
        Some(d) if d >= 2 => VResult::Ok,
        Some(1) => VResult::Partial,
        Some(d) if d <= -3 => VResult::Fumble,
        Some(_) => VResult::Fail,
    };
    if matches!(base, VResult::Ok | VResult::Partial) && !r.detected_by.is_empty() {
        VResult::Seen
    } else {
        base
    }
}

/// Fade minutes of a trace kind in an environment.
pub fn fade_min(kind: VTrace, env: Option<VEnv>) -> f64 {
    let row: Option<[f64; 5]> = match kind {
        VTrace::Blood => Some([20160.0, 4320.0, 60.0, 1440.0, 1.0]),
        VTrace::Scuffle => Some([240.0, 720.0, 120.0, 2880.0, 1.0]),
        VTrace::Splinters => Some([43200.0, 20160.0, 10080.0, 2880.0, 60.0]),
        VTrace::PoisonSmell => Some([120.0, 60.0, 20.0, 60.0, 1.0]),
        VTrace::Lair => Some([120.0, 1440.0, 360.0, 2880.0, 1.0]),
        _ => None,
    };
    let body = match kind {
        VTrace::NeckMarks => Some(4320.0),
        VTrace::RopeMarks => Some(1440.0),
        VTrace::Bruises => Some(10080.0),
        _ => None,
    };
    let idx = |e: VEnv| match e {
        VEnv::Indoor => 0,
        VEnv::Dry => 1,
        VEnv::Rain => 2,
        VEnv::Snow => 3,
        VEnv::Water => 4,
    };
    match (row, env) {
        (Some(r), Some(e)) => r[idx(e)],
        (Some(r), None) => body.unwrap_or(r[1]),
        (None, _) => body.unwrap_or(60.0),
    }
}

/// Outcome of a raw result: effects, traces, law, signature, process.
pub fn outcome(f: &VFrame, x: &VFacts, raw: &VRaw) -> Outcome {
    let c = class(f.cls);
    let res = result_of(raw);
    let good = matches!(
        res,
        VResult::Ok | VResult::Partial | VResult::Seen | VResult::Out | VResult::Dead
    );
    let mut eff = Vec::new();
    let pid = x
        .patient
        .as_ref()
        .map(|p| p.id.clone())
        .or_else(|| f.patient.clone());
    if let Some(p) = &pid {
        for w in &raw.wounds {
            eff.push(SocEffect::Wound {
                who: p.clone(),
                wound: w.clone(),
            });
        }
    }
    for w in &raw.self_wounds {
        eff.push(SocEffect::Wound {
            who: Ent::Actor(f.actor),
            wound: w.clone(),
        });
    }
    let st = |who: Ent, key: &str, vs: Vals| SocEffect::State {
        who,
        key: key.to_string(),
        on: true,
        vals: vs,
    };
    if good {
        if let Some(p) = pid.clone() {
            match f.cls {
                VCls::Bind => {
                    let mut v = vals(vec![
                        ("by", Val::Ent(Ent::Actor(f.actor))),
                        ("firm", Val::Bool(res == VResult::Ok)),
                        ("legs", Val::Bool(f.manner == Some(VManner::Legs))),
                    ]);
                    if let Some(w) = &raw.with {
                        v.insert("with".into(), Val::Ent(w.clone()));
                    }
                    eff.push(st(p, "bound", v));
                }
                VCls::Gag => eff.push(st(
                    p,
                    "gagged",
                    vals(vec![("by", Val::Ent(Ent::Actor(f.actor)))]),
                )),
                VCls::Blindfold => eff.push(st(
                    p,
                    "blind",
                    vals(vec![("by", Val::Ent(Ent::Actor(f.actor)))]),
                )),
                VCls::Choke => {
                    if raw.vent.is_some_and(|v| v < 1.0) {
                        eff.push(st(
                            p.clone(),
                            "airway",
                            vals(vec![
                                ("by", Val::Ent(Ent::Actor(f.actor))),
                                ("vent", Val::Num(raw.vent.unwrap_or(1.0))),
                                ("seconds", Val::Num(raw.seconds)),
                            ]),
                        ));
                        eff.push(SocEffect::Grab {
                            who: f.actor,
                            target: p,
                        });
                    }
                }
                VCls::Execute if raw.vent.is_some_and(|v| v < 1.0) => {
                    eff.push(st(
                        p,
                        "airway",
                        vals(vec![
                            ("by", Val::Ent(Ent::Actor(f.actor))),
                            ("vent", Val::Num(raw.vent.unwrap_or(1.0))),
                            ("seconds", Val::Num(raw.seconds)),
                            ("ligature", Val::Bool(true)),
                        ]),
                    ));
                }
                VCls::Capture => {
                    eff.push(st(
                        p.clone(),
                        "captive",
                        vals(vec![
                            ("captor", Val::Ent(Ent::Actor(f.actor))),
                            ("held", Val::Bool(true)),
                        ]),
                    ));
                    eff.push(SocEffect::Grab {
                        who: f.actor,
                        target: p,
                    });
                }
                VCls::Guard => eff.push(st(
                    Ent::Actor(f.actor),
                    "guarding",
                    vals(vec![("target", Val::Ent(p))]),
                )),
                VCls::Shield => eff.push(st(
                    Ent::Actor(f.actor),
                    "covering",
                    vals(vec![("ward", Val::Ent(p))]),
                )),
                VCls::Ambush => {
                    let mut v = vals(vec![
                        ("target", Val::Ent(p)),
                        (
                            "hidden",
                            Val::Bool(matches!(res, VResult::Ok | VResult::Partial)),
                        ),
                    ]);
                    if let Some(pl) = x.place.id {
                        v.insert("place".into(), Val::Ent(Ent::Place(pl)));
                    }
                    v.insert(
                        "seen_by".into(),
                        Val::Ents(raw.detected_by.iter().map(|a| Ent::Actor(*a)).collect()),
                    );
                    eff.push(st(Ent::Actor(f.actor), "ambush", v));
                }
                _ => {}
            }
        }
        if f.cls == VCls::Ambush && pid.is_none() {
            eff.push(st(
                Ent::Actor(f.actor),
                "ambush",
                vals(vec![(
                    "hidden",
                    Val::Bool(matches!(res, VResult::Ok | VResult::Partial)),
                )]),
            ));
        }
        if f.cls == VCls::Poison {
            let thing = f
                .material
                .clone()
                .or_else(|| x.material.as_ref().map(|m| m.id.clone()));
            let owner = x.material.as_ref().and_then(|m| m.owner).unwrap_or(f.actor);
            let mut v = vals(vec![("by", Val::Ent(Ent::Actor(f.actor)))]);
            if let Some(t) = thing {
                v.insert("thing".into(), Val::Ent(t));
            }
            if let Some(s) = x
                .instrument
                .as_ref()
                .and_then(|t| t.substance.clone())
                .or_else(|| {
                    x.actor
                        .find(ThingProp::Toxic)
                        .and_then(|t| t.substance.clone())
                })
            {
                v.insert("substance".into(), Val::Text(s));
            }
            eff.push(st(Ent::Actor(owner), "tainted", v));
        }
        if f.cls == VCls::BreakFree && matches!(res, VResult::Ok | VResult::Partial) {
            let mut v = vals(vec![
                ("bonds", Val::Bool(x.actor.bound)),
                ("blind", Val::Bool(x.actor.blind)),
            ]);
            if let Some(h) = x.actor.held_by.first() {
                v.insert("from".into(), Val::Ent(Ent::Actor(*h)));
            }
            eff.push(st(Ent::Actor(f.actor), "freed", v));
        }
    }
    if let Some(p) = &pid {
        for t in &raw.took {
            eff.push(SocEffect::Item {
                item: t.clone(),
                from: Some(p.clone()),
                to: Ent::Actor(f.actor),
                slot: Some("hand".into()),
            });
        }
    }
    if let Some(to) = raw.door_to {
        let door = if f.cls == VCls::LockIn {
            x.place.door.as_ref().map(|d| d.id.clone())
        } else {
            x.patient
                .as_ref()
                .and_then(|p| p.door.as_ref().map(|d| d.id.clone()))
                .or_else(|| pid.clone())
        };
        let from = if f.cls == VCls::LockIn {
            x.place.door.as_ref().map(|d| d.state)
        } else {
            x.patient
                .as_ref()
                .and_then(|p| p.door.as_ref().map(|d| d.state))
        };
        if let Some(d) = door {
            eff.push(SocEffect::Door { door: d, from, to });
        }
    }
    for w in &raw.detected_by {
        eff.push(SocEffect::Known {
            who: *w,
            key: format!("saw.{}.{}", f.cls.key(), f.actor),
            vals: Vals::new(),
        });
    }
    // Traces.
    let mut traces = Vec::new();
    for rule in c.trace {
        let fire = match rule.when {
            TraceWhen::Always => true,
            TraceWhen::Success => good,
            TraceWhen::Resisted => raw.resisting || res == VResult::Resisted,
            TraceWhen::Wound => !raw.wounds.is_empty(),
            TraceWhen::Bleeding => raw.bleeding,
        };
        if !fire {
            continue;
        }
        let (on, env) = match rule.on {
            TraceOn::Patient => (pid.clone(), None),
            TraceOn::Material => (
                f.material
                    .clone()
                    .or_else(|| x.material.as_ref().map(|m| m.id.clone())),
                Some(x.place.env),
            ),
            TraceOn::Place => (None, Some(x.place.env)),
        };
        traces.push(Trace {
            place: x.place.id,
            kind: rule.kind.key().to_string(),
            on,
            by: f.actor,
            fade_min: fade_min(rule.kind, env),
            strength: 1.0,
            meaning: None,
        });
    }
    eff.push(SocEffect::Time {
        who: f.actor,
        seconds: raw.seconds,
    });
    let process = cost(f, x)
        .ok()
        .filter(|k| {
            k.process
                && !matches!(res, VResult::Dead | VResult::Fumble)
                && !(matches!(f.cls, VCls::Choke | VCls::Stun) && res == VResult::Out)
        })
        .map(|k| ProcessState {
            cls: format!("{FAMILY}.{}", f.cls.key()),
            actor: f.actor,
            target: pid.clone(),
            seconds: k.seconds,
            done_m: 0.0,
            total_m: 0.0,
            finished: false,
            passive: false,
        });
    let mut law = Vec::new();
    let attempted = matches!(
        f.cls,
        VCls::Beat | VCls::Torture | VCls::Execute | VCls::Choke | VCls::Stun
    );
    if !matches!(res, VResult::Fail | VResult::Fumble) || attempted {
        if let Some(ev) = law_event(f, x, !raw.wounds.is_empty(), raw.dead) {
            if !matches!(res, VResult::Fail | VResult::Fumble) || !raw.wounds.is_empty() {
                law.push(ev);
            }
        }
    }
    Outcome {
        result: res.key().to_string(),
        effects: eff,
        traces,
        law,
        signature: signature(f, x),
        process,
        gaps: Vec::new(),
        seconds: raw.seconds,
    }
}

/// The whole pipeline: judge -> (delegate | execute -> outcome). A gap does nothing and is reported.
pub fn run(f: &VFrame, x: &VFacts, k: &VKit) -> (VVerdict, Option<Outcome>) {
    let v = judge(f, x);
    if !v.ok || v.delegate.is_some() {
        return (v, None);
    }
    match execute(f, x, k) {
        Ok(raw) => {
            let o = outcome(f, x, &raw);
            (v, Some(o))
        }
        Err(g) => (
            v,
            Some(Outcome {
                result: "gap".into(),
                gaps: vec![g],
                ..Outcome::default()
            }),
        ),
    }
}
