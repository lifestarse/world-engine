use super::*;

/// judge(frame, facts) (s12 3.3.2): pure; the first refusal wins.
pub fn judge(frame: &CraftFrame, facts: &CraftFacts) -> Result<CraftRuling, FamRefusal> {
    let d = data();
    let tempo = &d.actions.tempo;
    // 0. class and product
    let mut cls = frame.class.clone();
    if let Some(p) = &frame.product {
        if !d.recipes.contains_key(p) {
            return Err(refuse("frame.unknown_product"));
        }
        cls = Some(resolve_class(cls.as_deref(), p).ok_or_else(|| refuse("frame.unclear"))?);
    }
    let cls = cls.ok_or_else(|| refuse("frame.unclear"))?;
    let c = d
        .actions
        .classes
        .get(&cls)
        .ok_or_else(|| refuse("frame.unclear"))?;
    let a = &facts.actor;
    // 1. body
    if !a.able {
        return Err(refuse("body.unable"));
    }
    if !a.awake {
        return Err(refuse("body.asleep"));
    }
    let Some(organ) = c.body.manip.iter().find(|o| a.manip.contains(o)).cloned() else {
        return Err(refuse("body.no_manip"));
    };
    if a.in_water && cls != "knot" {
        return Err(refuse("body.in_water"));
    }
    let mut recipe_key = frame.product.clone();
    let fine_cls = c.body.fine
        || recipe_key
            .as_ref()
            .and_then(|p| d.recipes.get(p))
            .is_some_and(|r| r.fine);
    if fine_cls && organ == "hands" && !a.fine_ok {
        return Err(refuse("body.no_fine"));
    }
    if a.exhausted >= 4 {
        return Err(refuse("body.too_tired"));
    }
    // 2. effect and recipe choice
    let mut effect = c.effect;
    if let Some(r) = recipe_key.as_ref().and_then(|p| d.recipes.get(p)) {
        effect = if r.from.is_some() {
            EffectKind::Transform
        } else {
            EffectKind::Make
        };
    }
    if recipe_key.is_none() && matches!(effect, EffectKind::Make | EffectKind::Transform) {
        let found = d
            .recipes
            .iter()
            .filter(|(_, r)| r.cls == cls)
            .find(|(_, r)| match &r.from {
                Some(f) => facts.things.iter().any(|t| {
                    (&t.word == f || &t.mat == f)
                        && frame.patient.as_ref().is_none_or(|p| *p == t.id)
                }),
                None => allocate(r, frame, facts).is_some(),
            });
        match found {
            Some((k, _)) => recipe_key = Some(k.clone()),
            None => {
                return Err(refuse(if cls == "fire_clay" {
                    "things.not_raw"
                } else {
                    "things.no_material"
                }))
            }
        }
    }
    let recipe = recipe_key.as_ref().and_then(|k| d.recipes.get(k));
    // 3. patient and inputs
    let mut inputs: Vec<(EntityId, f64)> = Vec::new();
    let patient: &CraftThing = match effect {
        EffectKind::Transform => {
            let from = recipe.and_then(|r| r.from.clone()).unwrap_or_default();
            let fits = |t: &&CraftThing| t.word == from || t.mat == from;
            match &frame.patient {
                Some(p) => {
                    let t = facts.thing(p).ok_or_else(|| refuse("frame.no_patient"))?;
                    if !fits(&t) {
                        return Err(refuse(if cls == "fire_clay" {
                            "things.not_raw"
                        } else {
                            "things.patient_wrong"
                        }));
                    }
                    t
                }
                None => facts
                    .ordered()
                    .into_iter()
                    .find(fits)
                    .ok_or_else(|| refuse("frame.no_patient"))?,
            }
        }
        EffectKind::Make => {
            let r = recipe.ok_or_else(|| refuse("things.no_material"))?;
            inputs = allocate(r, frame, facts).ok_or_else(|| refuse("things.no_material"))?;
            facts
                .thing(&inputs[0].0)
                .ok_or_else(|| refuse("things.no_material"))?
        }
        _ => {
            let spec = &c.patient;
            let check = |t: &CraftThing| -> Result<(), &'static str> {
                if !spec.state_any.is_empty()
                    && !(spec.state_any.iter().any(|s| s == "broken") && t.broken)
                {
                    return Err("things.not_broken");
                }
                if spec.parts && t.parts.is_empty() {
                    return Err("things.no_parts");
                }
                if !spec.form_any.is_empty() && !spec.form_any.contains(&t.form) {
                    return Err("things.not_raw");
                }
                if !spec.caps_any.is_empty()
                    && !spec.caps_any.iter().any(|c| t.caps.contains_key(c))
                {
                    return Err("things.no_edge");
                }
                if !spec.props_any.is_empty() && !spec.props_any.iter().any(|p| t.props.contains(p))
                {
                    return Err("things.patient_wrong");
                }
                Ok(())
            };
            match &frame.patient {
                Some(p) => {
                    let t = facts.thing(p).ok_or_else(|| refuse("frame.no_patient"))?;
                    check(t).map_err(refuse)?;
                    t
                }
                None => facts
                    .ordered()
                    .into_iter()
                    .find(|t| check(t).is_ok() && Some(&t.id) != frame.instrument.as_ref())
                    .ok_or_else(|| refuse("frame.no_patient"))?,
            }
        }
    };
    let mut r = Resolved {
        tool: None,
        tools_more: c.tools_more.clone(),
        needs: c.needs.clone(),
        heat: c.place.heat.clone(),
        scale: c.work.scale.clone(),
        s: c.work.s,
        ref_kg: c.work.ref_kg,
    };
    if let Some(ToolField::Spec(t)) = &c.tool {
        r.tool = Some(t.clone());
    }
    if effect == EffectKind::Repair {
        let g = c.by_group.get(&patient.group).or_else(|| {
            if ["iron", "copper", "bronze", "tin", "lead"].contains(&patient.mat.as_str()) {
                c.by_group.get("metal")
            } else {
                None
            }
        });
        let g = g.ok_or_else(|| refuse("things.patient_wrong"))?;
        r.tool = g.tool.clone();
        r.tools_more = g.tools_more.clone();
        r.needs = g.needs.clone();
        r.heat = g.heat.clone();
        r.scale = g.scale.clone();
        r.s = g.s;
        r.ref_kg = g.ref_kg;
    }
    if recipe.is_some_and(|x| x.tool_none_ok) {
        if let Some(t) = &mut r.tool {
            t.none = Some(t.none.unwrap_or(TOOL_NONE_OK));
        }
    }
    let mut used: BTreeSet<EntityId> = inputs.iter().map(|(i, _)| i.clone()).collect();
    used.insert(patient.id.clone());
    // 4. lift
    let heaviest = used
        .iter()
        .filter_map(|i| facts.thing(i))
        .map(|t| t.mass_kg)
        .fold(0.0, f64::max);
    if a.lift_kg > 0.0
        && heaviest > a.lift_kg
        && !["fire_clay", "tan", "dye"].contains(&cls.as_str())
    {
        return Err(refuse("body.too_heavy"));
    }
    // 5. tools
    let ph = inputs
        .iter()
        .filter_map(|(i, _)| facts.thing(i))
        .map(CraftThing::hard)
        .chain(std::iter::once(patient.hard()))
        .max()
        .unwrap_or(0);
    let mut steps = 0;
    let (mut tool, mut q, mut substitute) = (None, 1.0, false);
    if let Some(spec) = &r.tool {
        // A broken thing named as the tool is no tool, and teeth or bare hands do not take its place.
        if frame
            .instrument
            .as_ref()
            .and_then(|i| facts.thing(i))
            .is_some_and(|t| t.broken)
        {
            return Err(refuse("things.no_tool"));
        }
        let pool: Vec<&CraftThing> = match &frame.instrument {
            Some(i) => facts
                .thing(i)
                .into_iter()
                .filter(|t| !used.contains(&t.id))
                .collect(),
            None => facts
                .ordered()
                .into_iter()
                .filter(|t| !used.contains(&t.id))
                .collect(),
        };
        // [NEW] body caps of any organ the actor has for this class (teeth cut a rope even when
        // the hands are the first manipulator).
        let organ_caps = c.body.body_caps.get(&organ).or_else(|| {
            c.body
                .manip
                .iter()
                .filter(|o| a.manip.contains(o))
                .find_map(|o| c.body.body_caps.get(o))
        });
        let (t, qq, alt) = pick_tool(spec, &pool, ph, organ_caps, frame.instrument.is_some())?;
        tool = t;
        q = qq;
        substitute = alt;
        if let Some(t) = &tool {
            used.insert(t.clone());
        }
    }
    for m in &r.tools_more {
        let found = facts
            .ordered()
            .into_iter()
            .filter(|t| !used.contains(&t.id))
            .find_map(|t| t.cap(&m.cap).map(|qq| (t.id.clone(), qq)));
        match (found, m.none) {
            (Some((id, qq)), _) => {
                q *= qq.min(1.0);
                used.insert(id);
            }
            (None, None) => return Err(refuse(&format!("things.no_{}", m.cap))),
            (None, Some(n)) => {
                q *= n;
                steps += 1;
            }
        }
    }
    let mut thread = None;
    if r.needs.thread {
        let t = facts
            .ordered()
            .into_iter()
            .find(|t| !used.contains(&t.id) && t.props.contains("thread"))
            .ok_or_else(|| refuse("things.no_thread"))?;
        thread = Some(t.id.clone());
        used.insert(t.id.clone());
    }
    let mut substance: Option<&CraftThing> = None;
    if !r.needs.substance_any.is_empty() {
        let pool: Vec<&CraftThing> = {
            let mut v = facts.ordered();
            v.sort_by_key(|t| !frame.material.contains(&t.id));
            v
        };
        substance = pool.into_iter().find(|t| {
            !used.contains(&t.id)
                && r.needs.substance_any.iter().any(|p| {
                    t.props.contains(p)
                        || (p == "fastener" && t.form == "fastener")
                        || (p == "rope" && t.mat == "rope")
                })
        });
        match substance {
            Some(t) => {
                used.insert(t.id.clone());
            }
            None if !r.needs.substance_optional => return Err(refuse("things.no_substance")),
            None => {}
        }
    }
    let mut second = None;
    if r.needs.second || frame.second.is_some() {
        let s = match &frame.second {
            Some(s) => facts.thing(s),
            None => facts.ordered().into_iter().find(|t| {
                !used.contains(&t.id) && c.patient.props_any.iter().any(|p| t.props.contains(p))
            }),
        };
        match s {
            Some(t) => {
                second = Some(t.id.clone());
                used.insert(t.id.clone());
            }
            None if r.needs.second => return Err(refuse("things.no_second")),
            None => {}
        }
    }
    if organ == "hands" {
        let busy: u8 = facts
            .things
            .iter()
            .filter(|t| t.in_hand && !used.contains(&t.id))
            .map(|t| t.grips)
            .sum();
        if a.hands_total.saturating_sub(busy) < c.body.hands {
            return Err(refuse("body.hands_busy"));
        }
    }
    // 6. place
    let p = &facts.place;
    if c.place.surface && p.surface == Some(false) {
        return Err(refuse("place.no_surface"));
    }
    if c.place.ground && p.ground == Some(false) {
        return Err(refuse("place.no_ground"));
    }
    if let (Some(need), Some(have)) = (recipe.and_then(|r| r.room_m2), p.room_m2) {
        if need > have {
            return Err(refuse("place.no_room"));
        }
    }
    let water = p.water || facts.things.iter().any(CraftThing::water);
    match c.place.water.as_deref() {
        Some("need") if !water => return Err(refuse("place.no_water")),
        Some("material")
            if !patient.wet
                && !water
                && d.materials.get(&patient.mat).is_some_and(|m| m.needs_water) =>
        {
            return Err(refuse("things.not_plastic"))
        }
        _ => {}
    }
    if c.place.vessel && !p.water && !facts.things.iter().any(|t| t.cap("vessel").is_some()) {
        return Err(refuse("place.no_vessel"));
    }
    let heat_key = match r.heat.as_deref() {
        Some("forge") => Some("forge_c"),
        Some("melt") => Some("melt_c"),
        Some("fire") => Some("fire_c"),
        Some("glue") => Some("glue_c"),
        _ => None,
    };
    let have_c = p.heat_c.map(|h| {
        if p.bellows {
            h.max(d.things.bellows_heat_c)
        } else {
            h
        }
    });
    if let Some(key) = heat_key {
        let mats: Vec<String> = if key == "glue_c" {
            substance.map(|s| vec![s.mat.clone()]).unwrap_or_default()
        } else {
            let from_inputs: Vec<String> = inputs
                .iter()
                .filter_map(|(i, _)| facts.thing(i))
                .map(|t| t.mat.clone())
                .filter(|m| d.materials.get(m).and_then(|x| x.temp(key)).is_some())
                .collect();
            if from_inputs.is_empty() {
                vec![patient.mat.clone()]
            } else {
                from_inputs
            }
        };
        let need_c = mats
            .iter()
            .filter_map(|m| d.materials.get(m).and_then(|x| x.temp(key)))
            .fold(0.0, f64::max);
        if need_c > 0.0 {
            match have_c {
                None => return Err(refuse("place.no_heat")),
                Some(h) if h < need_c => return Err(refuse("place.heat_low")),
                _ => {}
            }
        }
    }
    // 7. difficulty steps
    if substitute {
        steps += 1;
    }
    if ph >= 2 {
        steps += 1;
    }
    if let Some(lux) = p.lux {
        if lux < tempo.dark_lux {
            steps += if fine_cls { 2 } else { 1 };
        } else if lux < tempo.dim_lux && fine_cls {
            steps += 1;
        }
    }
    if fine_cls && a.fine < 0.5 {
        steps += 1;
    }
    if a.exhausted >= tempo.tired_level {
        steps += 1;
    }
    if cls == "fire_clay" && patient.wet {
        steps += 1;
    }
    if ["sharpen", "bend"].contains(&cls.as_str())
        && c.place.water.as_deref() == Some("opt")
        && !water
    {
        steps += 1;
    }
    if c.place.heat.as_deref() == Some("opt_bend") && have_c.is_none() && patient.hard() >= 1 {
        steps += 1;
    }
    if q >= 1.1 && tool.is_some() {
        steps -= 1;
    }
    let check = CheckSpec::new(
        we_core::scale::SkillId::CRAFT,
        shift_difficulty(
            difficulty_of(&c.difficulty).unwrap_or(we_core::scale::Difficulty::Average),
            steps,
        ),
    );
    // 8. seconds
    let mass = if inputs.is_empty() {
        patient.mass_kg
    } else {
        inputs.iter().map(|(_, k)| k).sum()
    };
    let seconds = r1(work_seconds(
        &r.scale,
        r.s,
        r.ref_kg,
        mass,
        q,
        a.skill,
        a.fine,
        fine_cls,
        recipe.and_then(|x| x.work_s),
        frame.amount,
    ));
    let passive_s = if c.passive_by.is_empty() {
        c.work.passive_s
    } else {
        substance.map_or(0.0, |s| {
            s.props
                .iter()
                .filter_map(|p| c.passive_by.get(p))
                .copied()
                .fold(f64::INFINITY, f64::min)
        })
    };
    let passive_s = if passive_s.is_finite() {
        passive_s
    } else {
        0.0
    };
    // 9. society
    let mut consumed: Vec<EntityId> = inputs
        .iter()
        .map(|(i, _)| i.clone())
        .chain(thread.clone())
        .chain(substance.map(|s| s.id.clone()))
        .collect();
    let altered: Vec<EntityId> = std::iter::once(patient.id.clone())
        .chain(second.clone())
        .collect();
    if matches!(effect, EffectKind::Transform) {
        consumed.push(patient.id.clone());
    }
    if !matches!(effect, EffectKind::Make | EffectKind::Transform) {
        consumed.retain(|x| !altered.contains(x));
    }
    let mut quals = Vec::new();
    for (ids, key) in [(&consumed, "stole"), (&altered, "damaged")] {
        for id in ids.iter() {
            if key == "damaged" && consumed.contains(id) {
                continue;
            }
            if let Some(o) = facts.thing(id).and_then(|t| t.owner).filter(|o| *o != a.id) {
                quals.push(
                    SocialQual::new(QualKind::Law, key, a.id)
                        .victim(Some(EntityId::Actor(o)))
                        .thing(Some(id.clone())),
                );
            }
        }
    }
    Ok(CraftRuling {
        class: cls,
        effect,
        recipe: recipe_key,
        amount: frame.amount.max(1),
        patient: Some(patient.id.clone()),
        inputs,
        tool,
        tool_q: q,
        substitute,
        thread,
        substance: substance.map(|s| s.id.clone()),
        second,
        organ,
        check,
        seconds,
        passive_s,
        quals,
    })
}
