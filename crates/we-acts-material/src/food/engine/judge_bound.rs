use super::*;

/// judge(class, bound frame, facts) (s12 3.1.3 judge; first failing rule wins).
pub fn judge_bound(
    cls: &str,
    f: &FoodFrame,
    facts: &FoodFacts,
) -> Result<Option<String>, FamRefusal> {
    let c = class(cls).ok_or_else(|| refuse("unclear"))?;
    let a = &facts.actor;
    let tried = |code: &str| refuse(code).tried(c.work.s.min(20.0));
    // 1. body
    if !a.alive {
        return Err(refuse("species_cannot"));
    }
    if !a.awake {
        return Err(refuse("asleep"));
    }
    if c.need.hands > 0 && a.hands == 0 && !NOHANDS_OK.contains(&cls) {
        return Err(refuse("no_hands"));
    }
    if a.hands == 0 && ["eat", "drink", "taste"].contains(&cls) && !a.mouth {
        return Err(refuse("species_cannot"));
    }
    if a.hands > 0 && c.need.hands > 0 {
        // The hands that hold the things of the act are usable for it (s11 8.4), both of a two-handed one.
        let held_bound: u8 = f
            .roles
            .values()
            .filter_map(Bind::entity)
            .filter_map(|e| facts.thing(e))
            .filter(|t| t.at == Where::Hand)
            .map(|t| t.grips)
            .sum();
        if a.hands_free.saturating_add(held_bound) < c.need.hands.min(a.hands) {
            return Err(refuse("hands_busy"));
        }
    }
    if c.need.lactating && !a.lactating {
        return Err(refuse("not_lactating"));
    }
    // 2. spit / vomit
    if cls == "spit" {
        return if a.mouth_has.is_some() {
            Ok(None)
        } else {
            Err(refuse("nothing_to_spit"))
        };
    }
    if cls == "vomit" {
        return Ok(None);
    }
    // 3. patient
    let drink_place = cls == "drink"
        && f.get(Role::Patient).is_none()
        && f.roles.get(&Role::Source) == Some(&Bind::Place);
    let mut patient: Option<&FoodThing> = None;
    if c.roles.contains_key("patient") && !drink_place {
        let Some(pid) = f.get(Role::Patient) else {
            return Err(refuse("no_patient"));
        };
        let Some(t) = facts.thing(pid) else {
            return Err(refuse("unknown_thing"));
        };
        if !t.at.reach() {
            return Err(refuse("out_of_reach"));
        }
        let Some(fs) = &t.food else {
            return Err(refuse("not_food"));
        };
        let keys = fs.keys();
        if !c.need.prop.is_empty() && !intersects(&keys, &c.need.prop) {
            return Err(refuse(&not_prop(&c.need.prop[0])));
        }
        if ["eat", "taste"].contains(&cls) {
            match &a.diet {
                None => {
                    if !keys.iter().any(|k| {
                        k == "edible"
                            || (cls == "taste"
                                && (k == "drinkable" || k == "cookable" || k == "fermentable"))
                    }) {
                        return Err(refuse("not_edible"));
                    }
                }
                Some(d) => {
                    if !diet_ok(fs, Some(d.as_str())) {
                        return Err(refuse("wrong_diet"));
                    }
                }
            }
        }
        patient = Some(t);
    }
    // 4. tools
    if !c.need.tool.is_empty() {
        let role = if c.roles.get("destination").map(String::as_str) == Some("tool") {
            Role::Destination
        } else {
            Role::Instrument
        };
        let mut caps: Vec<String> = f
            .get(role)
            .and_then(|id| facts.thing(id))
            .filter(|t| t.at.reach())
            .map(FoodThing::caps)
            .unwrap_or_default();
        if facts.place.surface {
            caps.push("surface".into());
        }
        if !intersects(&caps, &c.need.tool) {
            return Err(refuse(&format!("no_{}", c.need.tool[0])));
        }
    }
    if !c.need.material.is_empty() {
        let ok = f
            .get(Role::Material)
            .and_then(|id| facts.thing(id))
            .is_some_and(|t| t.at.reach() && intersects(&keys_of(t), &c.need.material));
        if !ok {
            // s12 7.4: name the missing material instead of a blanket no_salt.
            return Err(refuse(&format!("no_material:{}", c.need.material[0])));
        }
    }
    if cls == "ferment" {
        if let Some(need) = patient
            .and_then(|t| t.food.as_ref())
            .and_then(|fs| fs.def())
            .and_then(|d| d.ferment_needs.clone())
        {
            let has = facts
                .things
                .iter()
                .any(|t| t.at.reach() && t.food.as_ref().is_some_and(|fs| fs.food == need));
            if !has {
                return Err(refuse(&format!("no_material:{need}")));
            }
        }
    }
    // 5. living roles
    if c.need.beast_milk {
        let Some(sid) = f.get(Role::Source) else {
            return Err(refuse("no_beast"));
        };
        let Some(b) = facts.being(sid) else {
            return Err(refuse("no_beast"));
        };
        if b.person {
            return Err(refuse("no_beast"));
        }
        if !b.alive {
            return Err(refuse("dead"));
        }
        if !b.lactating || milk_species(b).is_none() {
            return Err(tried("no_milk"));
        }
    }
    if c.need.recipient {
        let Some(rid) = f.get(Role::Recipient) else {
            return Err(refuse("no_recipient"));
        };
        let Some(b) = facts.being(rid) else {
            return Err(refuse("no_recipient"));
        };
        if !b.alive {
            return Err(refuse("dead"));
        }
        if !b.conscious {
            return Err(tried("cannot_swallow"));
        }
        if c.need.infant && !b.infant {
            return Err(refuse("not_infant"));
        }
        if cls == "feed" {
            if let Some(fs) = patient.and_then(|t| t.food.as_ref()) {
                if !diet_ok(fs, b.diet.as_deref()) {
                    return Err(tried("wrong_diet"));
                }
            }
        }
    }
    // 6. place
    if c.need.water && !drink_place {
        let liquid_patient = patient
            .and_then(|t| t.food.as_ref())
            .is_some_and(|fs| fs.keys().iter().any(|k| k == "liquid"));
        let has_water = facts.place.water
            || facts
                .things
                .iter()
                .any(|t| t.at.reach() && t.is_water() && Some(&t.id) != patient.map(|p| &p.id));
        if !has_water && !(cls == "boil" && liquid_patient) {
            return Err(refuse("no_water"));
        }
    }
    if c.need.surface {
        let has = facts.place.surface
            || facts
                .things
                .iter()
                .any(|t| t.at.reach() && t.caps().iter().any(|c| c == "surface"));
        if !has {
            return Err(refuse("no_surface"));
        }
    }
    if c.need.cold && !(facts.place.cold || facts.place.air_c <= data().spoil.chill.cold_c) {
        return Err(refuse("no_cold"));
    }
    if c.need.frost && !(facts.place.frost || facts.place.air_c <= data().spoil.chill.freeze_c) {
        return Err(refuse("no_frost"));
    }
    let mut heat_kind = None;
    if !c.need.heat.is_empty() {
        let modes = facts.heat_modes();
        if modes.is_empty() {
            return Err(refuse("no_heat"));
        }
        match modes.iter().find(|(m, _)| c.need.heat.contains(m)) {
            None => return Err(refuse("heat_wrong")),
            Some((_, k)) => heat_kind = Some(k.clone()),
        }
    }
    if c.passive.as_deref() == Some("cook") {
        if let (Some(fs), Some(m)) = (
            patient.and_then(|t| t.food.as_ref()),
            c.method.as_deref().and_then(CookMethod::of),
        ) {
            if cook_minutes(
                fs,
                m,
                patient.map_or(1.0, FoodThing::mass),
                heat_kind.as_deref(),
            )
            .is_none()
            {
                return Err(refuse("not_cookable"));
            }
        }
    }
    if c.passive.as_deref() == Some("ferment") {
        if let Some(fs) = patient.and_then(|t| t.food.as_ref()) {
            if ferment_hours(fs, facts.place.air_c).is_none() {
                return Err(tried("not_fermentable"));
            }
        }
    }
    Ok(heat_kind)
}

/// Social qualification (s12 3.1.3 qualify): labels, never forbids.
pub fn qualify(cls: &str, f: &FoodFrame, facts: &FoodFacts) -> Vec<SocialQual> {
    let me = facts.actor.id;
    let mut out = Vec::new();
    for r in [Role::Patient, Role::Material] {
        let Some(id) = f.get(r) else { continue };
        let Some(t) = facts.thing(id) else { continue };
        if let Some(owner) = t.owner.filter(|o| *o != me) {
            let key = if CONSUMING.contains(&cls) {
                "consume"
            } else {
                "use"
            };
            out.push(
                SocialQual::new(QualKind::Property, key, me)
                    .victim(Some(EntityId::Actor(owner)))
                    .thing(Some(id.clone())),
            );
        }
    }
    if cls == "milk" {
        if let Some(b) = f.get(Role::Source).and_then(|id| facts.being(id)) {
            if let Some(owner) = b.owner.filter(|o| *o != me) {
                out.push(
                    SocialQual::new(QualKind::Property, "take_produce", me)
                        .victim(Some(EntityId::Actor(owner)))
                        .thing(Some(b.id.clone())),
                );
            }
        }
    }
    if ["feed", "give_drink"].contains(&cls) {
        if let Some(b) = f.get(Role::Recipient).and_then(|id| facts.being(id)) {
            if b.person && b.consent == Some(false) {
                out.push(
                    SocialQual::new(QualKind::Person, "force_feed", me).victim(Some(b.id.clone())),
                );
            }
        }
    }
    if cls == "set_table" {
        if let Some(r) = f.get(Role::Recipient) {
            out.push(SocialQual::new(QualKind::Custom, "hospitality", me).victim(Some(r.clone())));
        }
    }
    out
}

/// check_spec (s12 3.1.3).
pub fn check_spec(cls: &str, f: &FoodFrame, facts: &FoodFacts) -> Option<CheckSpec> {
    let c = class(cls)?;
    let skill = skill_of(c.skill.as_deref()?)?;
    let base = difficulty_of(c.difficulty.as_deref()?)?;
    let mut steps = 0;
    if f.get(Role::Instrument)
        .and_then(|id| facts.thing(id))
        .and_then(FoodThing::tool_def)
        .is_some_and(|d| d.improvised)
    {
        steps += 1;
    }
    if c.skill.as_deref() == Some("craft") {
        if facts.place.lux < 1.0 {
            steps += 1;
        }
        if facts.actor.cold_hands {
            steps += 1;
        }
    }
    if cls == "cut"
        && f.get(Role::Patient)
            .and_then(|id| facts.thing(id))
            .and_then(|t| t.food.as_ref())
            .is_some_and(|fs| fs.has(FoodLabel::Frozen))
    {
        steps += 1;
    }
    if cls == "milk" {
        if let Some(b) = f.get(Role::Source).and_then(|id| facts.being(id)) {
            if !b.tame {
                steps += 2;
            }
            if b.tied {
                steps -= 1;
            }
        }
    }
    if cls == "fry" && f.get(Role::Material).is_none() {
        steps += 1;
    }
    Some(CheckSpec::new(skill, shift_difficulty(base, steps)))
}

/// eat_mass(frame, thing).
pub fn eat_mass(f: &FoodFrame, t: Option<&FoodThing>) -> f64 {
    let Some(t) = t else { return 0.3 };
    let m = t.mass();
    match f.amount {
        Some(a) => m * a.share(),
        None => {
            let unit = t
                .food
                .as_ref()
                .and_then(|fs| fs.def())
                .map_or(m, |d| d.unit_kg);
            if m <= 1.5 * unit {
                m
            } else {
                unit
            }
        }
    }
}

/// Cost (s12 3.1.4).
pub fn cost(cls: &str, f: &FoodFrame, facts: &FoodFacts, heat_kind: Option<&str>) -> FoodCost {
    let Some(c) = class(cls) else {
        return FoodCost {
            active_s: 0.0,
            passive_s: 0.0,
            attend: false,
            met: "stand".into(),
            process: false,
        };
    };
    let patient = f.get(Role::Patient).and_then(|id| facts.thing(id));
    let mass = patient.map_or(0.0, FoodThing::mass);
    let units = match c.work.unit.as_str() {
        "kg" => {
            if ["eat", "feed"].contains(&cls) {
                eat_mass(f, patient)
            } else {
                mass.max(0.05)
            }
        }
        "item" => f64::from(patient.map_or(1, |t| t.count.max(1))),
        "l" => match patient {
            None => 0.25,
            Some(_) if ["drink", "give_drink"].contains(&cls) => mass.min(0.5),
            Some(_) => mass,
        },
        "milk" => {
            let sp = f
                .get(Role::Source)
                .and_then(|id| facts.being(id))
                .and_then(milk_species);
            sp.and_then(|s| data().tools.milk.get(&s))
                .map_or(1.0, |m| m.l_per_milking / m.l_per_min.max(1e-6))
        }
        _ => 1.0,
    };
    let instrument_pace = f
        .get(Role::Instrument)
        .and_then(|id| facts.thing(id))
        .and_then(FoodThing::tool_def)
        .map_or(1.0, |d| d.pace);
    let sp = if c.skill.as_deref() == Some("craft") {
        skill_pace(facts.actor.craft)
    } else {
        1.0
    };
    let pace = (facts.actor.pace * instrument_pace * sp).max(0.05);
    let active = if c.work.unit == "milk" {
        60.0 * units / pace
    } else {
        c.work.s * units / pace
    };
    let k = we_core::math::powf(mass.max(0.05), 2.0 / 3.0);
    let hp = heat_pace(heat_kind);
    let fs = patient.and_then(|t| t.food.as_ref());
    let passive = match (c.passive.as_deref(), fs) {
        (Some("cook"), Some(fs)) => c
            .method
            .as_deref()
            .and_then(CookMethod::of)
            .and_then(|m| cook_minutes(fs, m, mass, heat_kind))
            .map_or(0.0, |mins| 60.0 * mins * (1.0 - fs.cook).max(0.0)),
        (Some("dry"), Some(fs)) => {
            let env = DryEnv {
                sun: facts.place.sun,
                fire: facts
                    .heat_modes()
                    .iter()
                    .any(|(m, k)| m == "dry" && k != "sun"),
                rh_pct: facts.place.rh_pct,
                air_c: facts.place.air_c,
            };
            3600.0 * (1.0 - fs.dry) / dry_per_h(env).max(1e-6)
        }
        (Some("ferment"), Some(fs)) => {
            ferment_hours(fs, facts.place.air_c).map_or(0.0, |h| 3600.0 * h * (1.0 - fs.ferm))
        }
        (Some("melt"), _) => 300.0 * k / hp.max(0.05),
        (Some("chill"), _) => {
            if cls == "freeze" {
                14400.0 * k
            } else {
                3600.0 * k
            }
        }
        (Some("thaw"), fs) => {
            if fs.is_some_and(|s| s.has(FoodLabel::Frozen)) {
                3600.0 * k / hp.max(0.2)
            } else {
                600.0 * k / hp.max(0.2)
            }
        }
        (Some("steep"), _) => 600.0,
        _ => 0.0,
    };
    let (active, passive) = (r1(active), r1(passive));
    let process = facts.step_s.is_some_and(|s| active + passive > s);
    FoodCost {
        active_s: active,
        passive_s: passive,
        attend: c.attend.unwrap_or(false),
        met: c.met.clone(),
        process,
    }
}

/// resolve(frame, facts) (s12 3.1.3): try [c] ++ resolve ++ ALT[c]; abstract classes are skipped; the
/// first allowed wins, else the first failure.
pub fn judge(frame: &FoodFrame, facts: &FoodFacts) -> Result<FoodVerdict, FamRefusal> {
    let Some(c0) = class(&frame.class) else {
        return Err(refuse("unclear"));
    };
    let mut tries: Vec<String> = vec![frame.class.clone()];
    tries.extend(c0.resolve.iter().cloned());
    tries.extend(alt_of(&frame.class).iter().map(|s| s.to_string()));
    let mut first_err: Option<FamRefusal> = None;
    let mut seen: Vec<String> = Vec::new();
    for cls in tries {
        if seen.contains(&cls) {
            continue;
        }
        seen.push(cls.clone());
        let Some(c) = class(&cls) else { continue };
        if !c.resolve.is_empty() {
            continue;
        }
        let f = bind(&cls, frame, facts);
        match judge_bound(&cls, &f, facts) {
            Ok(heat) => {
                let cost = cost(&cls, &f, facts, heat.as_deref());
                return Ok(FoodVerdict {
                    class: cls.clone(),
                    check: check_spec(&cls, &f, facts),
                    quals: qualify(&cls, &f, facts),
                    heat_kind: heat,
                    frame: f,
                    cost,
                });
            }
            Err(e) => {
                if first_err.is_none() {
                    first_err = Some(e);
                }
            }
        }
    }
    Err(first_err.unwrap_or_else(|| refuse("unclear")))
}

/// Outcome kind of a degree (s12 3.1.5): full when no roll or degree >= 1, else the class fail map.
pub fn outcome_kind(cls: &str, degree: Option<Degree>) -> String {
    let Some(c) = class(cls) else {
        return "full".into();
    };
    match degree {
        None => "full".into(),
        Some(_) if c.skill.is_none() => "full".into(),
        Some(d) if d.value() >= 1 => "full".into(),
        Some(d) => {
            let k = d.value().max(-3).to_string();
            c.fail.get(&k).cloned().unwrap_or_else(|| "partial".into())
        }
    }
}

pub(in super::super) fn grade_of_kind(kind: &str) -> Grade {
    match kind {
        "full" => Grade::Good,
        "partial" | "under" | "miss" => Grade::Poor,
        "spoil" | "burnt" | "spill" => Grade::Spoil,
        k if k.starts_with("injury") => Grade::Harm,
        _ => Grade::Fail,
    }
}

impl Out<'_> {
    pub(in super::super) fn set(&mut self, later: bool, thing: &EntityId, state: FoodState) {
        let e = MatEffect::FoodSet {
            thing: thing.clone(),
            state,
        };
        if later {
            self.later.push(e)
        } else {
            self.now.push(e)
        }
    }

    pub(in super::super) fn mass(&mut self, later: bool, thing: &EntityId, kg: f64) {
        let e = MatEffect::Num {
            entity: thing.clone(),
            key: "mass_kg".into(),
            value: kg.max(0.0),
        };
        if later {
            self.later.push(e)
        } else {
            self.now.push(e)
        }
    }

    pub(in super::super) fn consume(&mut self, later: bool, thing: &EntityId, kg: Option<f64>) {
        let e = MatEffect::Consumed {
            thing: thing.clone(),
            kg,
            count: None,
        };
        if later {
            self.later.push(e)
        } else {
            self.now.push(e)
        }
    }

    pub(in super::super) fn made(
        &mut self,
        later: bool,
        food: FoodState,
        kg: f64,
        at: Option<EntityId>,
        from: Vec<EntityId>,
    ) {
        let mut m = MadeThing::new(&food.food, kg);
        m.at = at;
        m.from = from;
        m.food = Some(food);
        if later {
            self.later.push(MatEffect::Made(m))
        } else {
            self.now.push(MatEffect::Made(m))
        }
    }

    pub(in super::super) fn ingest(
        &mut self,
        eater: EntityId,
        suffix: &str,
        fs: &FoodState,
        m: f64,
        share: f64,
    ) {
        let (kcal, ml) = nutrition(fs, m);
        let salt = self.facts.place.salt_water && fs.food == "water";
        if kcal != 0.0 {
            self.now.push(MatEffect::Need {
                who: eater.clone(),
                need: NeedKind::Kcal,
                delta: kcal,
            });
        }
        if ml != 0.0 {
            self.now.push(MatEffect::Need {
                who: eater.clone(),
                need: if salt { NeedKind::SeaMl } else { NeedKind::Ml },
                delta: ml,
            });
        }
        let eth = ethanol_g(fs, m);
        if eth > 0.0 {
            self.now.push(MatEffect::Intox {
                who: eater.clone(),
                ethanol_g: eth,
            });
        }
        if let Some(p) = roll_poison(self.dice, suffix, fs, share, self.facts.now_min) {
            self.now.push(MatEffect::Poison {
                who: eater,
                poison: p,
            });
        }
    }
}

/// Sense and lifetime (h) of a trace key; a key without a row, or a sense that is none, is an error.
pub(in super::super) fn trace_row(
    table: &BTreeMap<String, TraceDef>,
    key: &str,
) -> Result<(Sense, f64), String> {
    let d = table
        .get(key)
        .ok_or_else(|| format!("unknown trace {key}"))?;
    let sense =
        Sense::of(&d.sense).ok_or_else(|| format!("trace {key}: unknown sense {:?}", d.sense))?;
    Ok((sense, d.fade_h))
}
