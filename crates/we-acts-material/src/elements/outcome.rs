//! Cost, grade, traces, offences and port calls of an act with fire, water, ice or shelter, and the offer of such acts.

use super::*;

pub(super) fn mult(w: &data::WorkDef, cond: &BTreeSet<&str>) -> f64 {
    w.mult
        .iter()
        .filter(|(k, _)| cond.contains(k.as_str()))
        .map(|(_, m)| *m)
        .product()
}

/// cost(frame, facts) (s12 3.5.2). The open roles are bound first.
pub fn cost(fr: &ElFrame, f: &ElFacts) -> ElCost {
    cost_bound(&bind(fr, f), f)
}

pub(super) fn cost_bound(fr: &ElFrame, f: &ElFacts) -> ElCost {
    let d = data();
    let Some(c) = d.classes.get(&fr.class) else {
        return ElCost {
            seconds: None,
            open: false,
            port_decides: false,
            method: None,
            tool: None,
            met: "stand".into(),
            met_detail: None,
            process: false,
        };
    };
    let w = &d.world.work[&c.work];
    let cond = conditions(f);
    let hand = f.hand_factor.max(0.05);
    let held_water: f64 = f
        .held
        .iter()
        .map(|i| {
            i.fill_water_kg
                .unwrap_or(if i.tags.contains("water") { i.kg } else { 0.0 })
        })
        .sum();
    let (mut seconds, mut open, mut port_decides, mut method, mut tool) =
        (None, false, w.port_decides, None, None);
    match w.kind.as_str() {
        "seconds" => {
            let m: Option<String> = match c.work.as_str() {
                "kindle" => flame_method(f).map(String::from),
                "draw_water" => Some(
                    if f.env.water.depth_m > 0.0 {
                        "open"
                    } else {
                        match f.water_near.as_deref() {
                            Some("well") => "well",
                            Some("spring") => "spring",
                            Some(_) => "open",
                            None if cond.contains("rain_open") => "rain",
                            None => "open",
                        }
                    }
                    .to_string(),
                ),
                "build_shelter" => shelter_method(fr, f),
                _ => None,
            };
            let m = m.or_else(|| w.default.clone());
            let base = match m.as_ref().and_then(|k| w.by.get(k)) {
                Some(data::ByVal::Secs(s)) => Some(*s),
                Some(data::ByVal::Word(_)) => None,
                None => w.base,
            };
            method = m;
            match base {
                None => open = true,
                Some(b) => {
                    let per = w.per_kg.map_or(0.0, |p| {
                        p * fr
                            .amount
                            .or_else(|| f.held.iter().filter_map(|i| i.cap_kg).reduce(f64::max))
                            .unwrap_or(held_water)
                    });
                    seconds = Some(r1((b + per) * mult(w, &cond) / hand));
                }
            }
            if w.plus.is_some() {
                match f.move_s {
                    Some(walk) => seconds = seconds.map(|s| s + walk),
                    None => port_decides = true,
                }
            }
        }
        "step" => open = true,
        "energy" => {
            seconds = f.heat_s;
            port_decides = seconds.is_none();
            method = w.target.clone();
        }
        "move" => {
            seconds = f.move_s;
            port_decides = seconds.is_none();
            method = w.target.clone();
        }
        "volume" => {
            let t = dig_tool(f).unwrap_or("hands");
            let m3 = w.earth_m3(fr.amount);
            let rate = w.rate_m3_h.get(t).copied().unwrap_or(0.05);
            let mut s = m3 / rate * 3600.0 * mult(w, &cond);
            if t == "hands" {
                s /= hand;
            }
            seconds = Some(r1(s));
            tool = Some(t.to_string());
        }
        "bail" => {
            let cap = f
                .held
                .iter()
                .filter(|i| i.has("bail") || i.has("container") || i.has("water_holder"))
                .map(ElItem::dip_kg)
                .fold(0.0, f64::max);
            if cap > 0.0 {
                let kg = fr.amount.or(w.default_kg).unwrap_or(50.0);
                seconds = Some(r1(kg / cap * w.dip_s.unwrap_or(6.0) / hand));
                method = Some("bail".into());
            } else {
                let ch = w.channel.as_deref().and_then(|k| d.world.work.get(k));
                let t = dig_tool(f).unwrap_or("hands");
                if let Some(ch) = ch {
                    let m3 = ch.earth_m3(None);
                    seconds = Some(r1(m3 / ch.rate_m3_h.get(t).copied().unwrap_or(0.05)
                        * 3600.0
                        * mult(ch, &cond)));
                }
                method = Some("channel".into());
                tool = Some(t.to_string());
            }
        }
        "thickness" => {
            let t = ice_tool(f).unwrap_or("ice_tool_poor");
            let cm = f.ice_cm.unwrap_or(w.default_cm.unwrap_or(10.0));
            seconds = Some(r1(
                cm / w.rate_cm_min.get(t).copied().unwrap_or(0.3) * 60.0 / hand
            ));
            tool = Some(t.to_string());
        }
        _ => open = true,
    }
    let met_detail = (c.met.1.as_deref() == Some("load_kg")).then_some(held_water);
    let process = c.process && (open || port_decides || seconds.is_some_and(|s| s > f.step_s));
    ElCost {
        seconds,
        open,
        port_decides,
        method,
        tool,
        met: c.met.0.clone(),
        met_detail,
        process,
    }
}

/// grade_of(degree, cap): 3/2/1 Full, -1 Partial, -2 Spoil, -3 Injury; -4 is a refusal (error).
pub fn grade_of(degree: Degree, cap: Option<ElGrade>) -> Result<ElGrade, String> {
    let g = match degree.value() {
        v if v >= 1 => ElGrade::Full,
        0 | -1 => ElGrade::Partial,
        -2 => ElGrade::Spoil,
        -3 => ElGrade::Injury,
        _ => return Err("degree -4 is a refusal, not an outcome".into()),
    };
    Ok(cap.map_or(g, |c| g.max(c)))
}

/// trace_fade_h(kind, env), the kind given as its table row: rain, wind and snow shorten traces;
/// rain_mult 0 = rain never removes it.
pub fn trace_fade_h(tr: &data::TraceDef, env: &ElEnv) -> f64 {
    let t = &data().world.thresholds;
    let mut h = tr.fade_h;
    if !env.indoors && env.rain_mm >= t.rain_mm_h {
        if tr.rain_mult == 0.0 {
            h = f64::INFINITY;
        } else {
            h /= tr.rain_mult;
        }
    }
    if !env.indoors && env.wind_ms >= t.wind_ms {
        h /= tr.wind_mult.max(1e-6);
    }
    if !env.indoors && env.snow_mm > 0.0 && tr.snow_covers {
        h = h.min(6.0);
    }
    h
}

/// [NEW] Route port calls to the first port that serves them; an unserved call fails "no_port".
pub fn dispatch(ports: &mut [&mut dyn ElementPort], calls: &[PortCall]) -> Vec<PortReply> {
    calls
        .iter()
        .map(|c| match ports.iter_mut().find(|p| p.serves(&c.port)) {
            Some(p) => p.call(c),
            None => PortReply {
                ok: false,
                reason: Some("no_port".into()),
                ..PortReply::default()
            },
        })
        .collect()
}

/// The traces a class leaves at a grade; a key without a row in 'table', or a row whose sense is
/// none, is an error: the sense is the channel the trace is perceived by.
pub(super) fn traces_left(
    table: &BTreeMap<String, data::TraceDef>,
    c: &ElClass,
    grade: ElGrade,
    f: &ElFacts,
) -> Result<Vec<MatEffect>, String> {
    c.traces
        .get(grade.key())
        .into_iter()
        .flatten()
        .map(|t| {
            let tr = table
                .get(t)
                .ok_or_else(|| format!("{}: unknown trace {t}", c.key))?;
            Ok(MatEffect::Trace {
                place: f.at.clone(),
                kind: t.clone(),
                sense: Sense::of(&tr.sense)
                    .ok_or_else(|| format!("trace {t}: unknown sense {:?}", tr.sense))?,
                fade_h: trace_fade_h(tr, &f.env),
                by: f.actor,
            })
        })
        .collect()
}

/// Whom an act with a society label wrongs: the owner of the thing burnt, of the water, of the place or of the
/// place entered, the person poured on. None: the thing or place is the actor's own or nobody's, as rain is.
pub(super) fn wronged(label: &str, fr: &ElFrame, f: &ElFacts) -> Option<ActorId> {
    let owner = |role: &str| fr.roles.get(role).and_then(|id| f.owner_of(id));
    let who = match label {
        "arson" | "property_damage" => owner("patient"),
        "insult" => owner("destination"),
        "water_take" => match fr.roles.get("source") {
            Some(EntityId::Item(_)) => owner("source"),
            _ if f.env.water.depth_m > 0.0 || f.water_near.is_some() => f.place_owner,
            _ => None,
        },
        "trespass" => f.entered_owner(fr),
        "land_use" | "water_rights" | "wood_take" => f.place_owner,
        _ => None,
    };
    who.filter(|o| *o != f.actor)
}

/// The offences of the steps of the class: another's thing taken is stolen, another's thing ignited is arson. A tool only
/// taken in the hand for the work is not taken from its owner.
pub(super) fn step_offences(c: &ElClass, fr: &ElFrame, f: &ElFacts) -> Vec<SocialQual> {
    c.plan
        .iter()
        .filter_map(|s| {
            let kind = match s.p.as_str() {
                "grasp" if s.roles.get("patient").is_some_and(|r| r == "instrument") => {
                    return None
                }
                "grasp" | "carry" | "harvest" | "cut" | "break" => OffenceKind::Stole,
                "ignite" => OffenceKind::Arson,
                _ => return None,
            };
            let id = fr
                .roles
                .get(s.roles.get("patient")?)
                .filter(|id| matches!(id, EntityId::Item(_)))?;
            let owner = f.owner_of(id).filter(|o| *o != f.actor)?;
            let key = if kind == OffenceKind::Arson {
                "arson"
            } else {
                "stole"
            };
            Some((
                kind,
                SocialQual::new(QualKind::Law, key, f.actor)
                    .victim(Some(EntityId::Actor(owner)))
                    .thing(Some(id.clone())),
            ))
        })
        .fold(
            Vec::new(),
            |mut rows: Vec<(OffenceKind, SocialQual)>, (kind, q)| {
                if !rows.iter().any(|(k, r)| *k == kind && r.victim == q.victim) {
                    rows.push((kind, q));
                }
                rows
            },
        )
        .into_iter()
        .map(|(_, q)| q)
        .collect()
}

/// What becomes of the vessel he carries: it stands where the act sets it down, else it stays in his hands.
fn carried(c: &ElClass, fr: &ElFrame, me: ActorId) -> Option<MatEffect> {
    let does = |p: &str| {
        c.plan
            .iter()
            .any(|s| s.p == p && s.roles.get("patient").is_some_and(|r| r == "instrument"))
    };
    let thing = fr
        .roles
        .get("instrument")
        .filter(|id| does("carry") && matches!(id, EntityId::Item(_)))?;
    let set_down = fr.roles.get("destination").filter(|_| does("place"));
    Some(MatEffect::Put {
        thing: thing.clone(),
        to: set_down.cloned().unwrap_or(EntityId::Actor(me)),
    })
}

/// The offences of an act as rows: those of its steps, then its society labels. A label is an offence only against somebody
/// ('wronged'), and once per kind and victim; else the row is a label without an offence.
pub(super) fn society_rows(
    labels: &[String],
    c: &ElClass,
    fr: &ElFrame,
    f: &ElFacts,
) -> Vec<SocialQual> {
    let mut rows = step_offences(c, fr, f);
    for s in labels {
        let victim = wronged(s, fr, f).map(EntityId::Actor);
        let mut q = SocialQual::new(QualKind::Law, s, f.actor)
            .victim(victim)
            .thing(fr.roles.get("patient").cloned());
        let told = |r: &SocialQual| r.offence == q.offence && r.victim == q.victim;
        if q.victim.is_none() || rows.iter().any(told) {
            q.offence = None;
        }
        rows.push(q);
    }
    rows
}

/// outcome(frame, ruling, degree, facts): traces, signature, tags and the port calls. The open roles
/// are bound first, so the calls name the things the act was judged with.
pub fn outcome(
    fr: &ElFrame,
    r: &ElRuling,
    degree: Option<Degree>,
    f: &ElFacts,
) -> Result<ElOutcome, String> {
    let d = data();
    let fr = &bind(fr, f);
    let c = d.classes.get(&fr.class).ok_or("unknown class")?;
    let grade = match degree {
        None => r.cap.unwrap_or(ElGrade::Full),
        Some(dg) => grade_of(dg, r.cap)?,
    };
    let cst = cost_bound(fr, f);
    let mut effects = Vec::new();
    if let Some(s) = cst.seconds {
        effects.push(MatEffect::Time {
            who: f.actor,
            seconds: s,
        });
    }
    effects.extend(traces_left(&d.world.traces, c, grade, f)?);
    let injury = (grade == ElGrade::Injury)
        .then(|| c.injury.clone())
        .flatten();
    if let Some(i) = &injury {
        effects.push(MatEffect::Wound {
            who: EntityId::Actor(f.actor),
            kind: i.clone(),
            part: if i.contains("hand") {
                "hand".into()
            } else {
                "body".into()
            },
            sev: 1,
            cause: c.key.clone(),
        });
    }
    effects.extend(
        society_rows(&r.society, c, fr, f)
            .into_iter()
            .map(MatEffect::Qual),
    );
    if matches!(grade, ElGrade::Full | ElGrade::Partial) {
        effects.extend(carried(c, fr, f.actor));
    }
    let mut port_calls = Vec::new();
    if let Some(port) = &r.port {
        for st in plan_bound(fr, f, Some(port)) {
            let roles = st
                .roles
                .iter()
                .filter_map(|(pr, frole)| fr.roles.get(frole).map(|id| (pr.clone(), id.clone())))
                .collect();
            port_calls.push(PortCall {
                family: ELEMENTS.into(),
                port: port.clone(),
                cls: c.key.clone(),
                actor: f.actor,
                place: f.at.clone(),
                n: st.n,
                primitive: st.prim,
                roles,
                manner: st.manner,
                amount: fr.amount,
                topic: fr.topic.clone(),
                check: r.check.clone(),
                degree: deg(degree),
                grade: Some(grade),
                seconds: cst.seconds,
                open: cst.open,
                method: cst.method.clone(),
                tool: cst.tool.clone(),
                met: cst.met.clone(),
                met_detail: cst.met_detail,
                physics: d.world.physics.clone(),
            });
        }
        for p in &port_calls {
            effects.push(MatEffect::Port(Box::new(p.clone())));
        }
    }
    let sig = &c.signature;
    Ok(ElOutcome {
        grade,
        effects,
        signature: Sign {
            sight: sig.sight.clone(),
            sound: sig.sound.clone(),
            smell: sig.smell.clone(),
            loud: u8::from(sig.sound.is_some()),
        },
        spoil: (grade == ElGrade::Spoil).then(|| c.spoil.clone()).flatten(),
        injury,
        society: r.society.clone(),
        port_calls,
    })
}

/// [NEW] Offer: classes whose offer cue is present and which the judge allows, sorted by id.
pub fn offer(f: &ElFacts) -> Vec<String> {
    let mut out = Vec::new();
    for (k, c) in &data().classes {
        let Some(cue) = &c.offer else { continue };
        let present = match cue.as_str() {
            "fires_to_fan" => f.fires.iter().any(|x| x.lit || x.smoulder),
            "fire_carry" => f.fires.iter().any(|x| x.lit) && f.any_tag("coal_carrier"),
            "fires_lit_near" => {
                f.fires.iter().any(|x| x.lit) && f.env.air_c < data().world.thresholds.cold_air_c
            }
            "held_heatable" => f.held_tag("heatable"),
            "wet_things" => f.all().any(|i| i.wet),
            "boilable" => f.any_tag("fireproof"),
            "lit_lights" => f.lit_light_held(),
            "containers_to_fill" => f.any_tag("water_holder") && !f.water_held(),
            "filled_containers" => f.water_held(),
            "pour_targets" => f.water_held(),
            "flowing_here" => f.env.water.flow_ms > 0.0,
            "dig_here" => ["earth", "sand", "mud"]
                .iter()
                .any(|m| f.materials.contains(*m)),
            "standing_here" => f.standing_water,
            "ice_here" => f.ice,
            "snow_here" => f.env.snow_we_mm > 0.0,
            "shelter_topics" => {
                conditions(f).contains("rain_open") || conditions(f).contains("strong_wind_open")
            }
            "shelter_kinds" => {
                !shelter_kinds(f).is_empty() && f.env.air_c < data().world.thresholds.cold_air_c
            }
            "wallow_here" => f.env.surface.as_deref() == Some("mud"),
            _ => false,
        };
        if present && judge(&ElFrame::new(k), f).is_ok() {
            out.push(k.clone());
        }
    }
    out
}
