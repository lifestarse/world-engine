use super::*;

/// outcome(verdict, degree, facts, dice) (s12 3.1.5).
///
/// # Panics
/// On a class trace without a valid row, as `data()` does: `FoodData::parse` refuses such tables.
pub fn outcome(
    v: &FoodVerdict,
    degree: Option<Degree>,
    facts: &FoodFacts,
    dice: &dyn Dice,
) -> FoodOutcome {
    let cls = v.class.as_str();
    let c = class(cls);
    let kind = outcome_kind(cls, degree);
    let grade = grade_of_kind(&kind);
    let me = facts.actor.id;
    let f = &v.frame;
    let patient = f.get(Role::Patient).and_then(|id| facts.thing(id));
    let pid = patient.map(|t| t.id.clone());
    let fs = patient.and_then(|t| t.food.clone());
    let mass = patient.map_or(0.0, FoodThing::mass);
    let deferred = v.cost.passive_s > 0.0;
    let mut o = Out {
        facts,
        dice,
        now: vec![MatEffect::Time {
            who: me,
            seconds: v.cost.active_s,
        }],
        later: Vec::new(),
    };
    let full = kind == "full";
    let partial = kind == "partial";
    let spoil = kind == "spoil";
    let container = f
        .get(Role::Instrument)
        .or_else(|| f.get(Role::Destination))
        .cloned();
    let result = c.map_or("", |c| c.result.as_str());
    match (result, &pid, &fs) {
        ("slice" | "peel" | "gut" | "pluck" | "wash" | "cover", Some(p), Some(s)) => {
            if !partial {
                let mut s2 = s.clone();
                let label = match result {
                    "slice" => FoodLabel::Sliced,
                    "peel" => FoodLabel::Peeled,
                    "gut" => FoodLabel::Gutted,
                    "pluck" => FoodLabel::Plucked,
                    "wash" => FoodLabel::Washed,
                    _ => FoodLabel::Covered,
                };
                s2.labels.insert(label);
                if spoil {
                    s2.spoil += 0.5;
                }
                o.set(false, p, s2);
                if result == "gut" {
                    o.mass(false, p, mass * 0.85);
                }
                if result == "peel" && !s.keys().iter().any(|k| k == "guttable") {
                    o.mass(false, p, mass * 0.9);
                }
            }
        }
        ("butcher", Some(p), Some(s)) => {
            let share = if full {
                1.0
            } else if partial {
                0.5
            } else {
                0.8
            };
            if let Some(d) = s.def() {
                let into = d
                    .into
                    .get("butcher")
                    .cloned()
                    .unwrap_or_else(|| "meat".into());
                let y = d.yield_.get("butcher").copied().unwrap_or(0.5);
                o.made(
                    false,
                    new_state(&into, &[], s.spoil),
                    mass * y * share,
                    None,
                    vec![p.clone()],
                );
            }
            if partial {
                o.mass(false, p, mass * 0.5);
            } else {
                o.consume(false, p, None);
            }
        }
        ("mix" | "knead", Some(p), Some(s)) => {
            let d = s.def();
            let into = d.and_then(|d| d.into.get("mix").cloned());
            if !partial {
                match into {
                    Some(t) => {
                        let water = mass
                            * d.and_then(|d| d.needs_water.get("mix").copied())
                                .unwrap_or(0.6);
                        let mut st = new_state(&t, &[], if spoil { 0.5 } else { s.spoil });
                        if result == "knead" && full {
                            st.labels.insert(FoodLabel::Kneaded);
                        }
                        o.made(false, st, mass + water, container.clone(), vec![p.clone()]);
                        o.consume(false, p, None);
                        if let Some(w) = facts
                            .sorted_things()
                            .into_iter()
                            .find(|t| t.at.reach() && t.is_water() && &t.id != p)
                        {
                            o.consume(false, &w.id.clone(), Some(water));
                        }
                    }
                    None => {
                        if s.keys().iter().any(|k| k == "kneadable") {
                            let mut s2 = s.clone();
                            s2.labels.insert(FoodLabel::Kneaded);
                            if spoil {
                                s2.spoil = s2.spoil.max(0.5);
                            }
                            o.set(false, p, s2);
                        }
                    }
                }
            }
        }
        ("cook" | "smoke", Some(p), Some(s)) => {
            if let Some(m) = c.and_then(|c| c.method.as_deref()).and_then(CookMethod::of) {
                let frac = match kind.as_str() {
                    "full" => 1.0,
                    "under" | "partial" => 0.6,
                    "burnt" => 2.0,
                    _ => 1.0,
                };
                let mut done = cook_apply(s, m, frac);
                if kind == "burnt" && m == CookMethod::Boil {
                    done.state.labels.insert(FoodLabel::Burnt);
                }
                let water_k = s
                    .def()
                    .and_then(|d| d.needs_water.get("boil").copied())
                    .unwrap_or(0.0);
                if done.transformed {
                    let k = match m {
                        CookMethod::Boil => 1.0 + water_k,
                        CookMethod::Bake => 0.85,
                        _ => 1.0,
                    };
                    o.made(
                        deferred,
                        done.state,
                        mass * k,
                        container.clone(),
                        vec![p.clone()],
                    );
                    o.consume(deferred, p, None);
                    if m == CookMethod::Boil && water_k > 0.0 {
                        if let Some(w) = facts
                            .sorted_things()
                            .into_iter()
                            .find(|t| t.at.reach() && t.is_water() && &t.id != p)
                        {
                            o.consume(deferred, &w.id.clone(), Some(mass * water_k));
                        }
                    }
                } else {
                    let k = match m {
                        CookMethod::Fry | CookMethod::Roast | CookMethod::Bake => 0.75,
                        CookMethod::Smoke => 0.6,
                        _ => 1.0,
                    };
                    o.set(deferred, p, done.state);
                    if k < 1.0 {
                        o.mass(deferred, p, mass * k);
                    }
                }
                if m == CookMethod::Fry {
                    if let Some(fat) = f.get(Role::Material) {
                        o.consume(deferred, fat, Some(0.02));
                    }
                }
            }
        }
        ("salt", Some(p), Some(s)) => {
            if let Some(m) = f.get(Role::Material) {
                o.consume(false, m, Some(salt_needed_kg(mass)));
            }
            if !partial {
                let mut s2 = s.clone();
                s2.labels.insert(FoodLabel::Salted);
                o.set(false, p, s2);
            }
        }
        ("dry", Some(p), Some(s)) => {
            let mut s2 = s.clone();
            if partial {
                s2.dry = 0.5;
            } else {
                s2.labels.insert(FoodLabel::Dried);
                s2.dry = 1.0;
                if spoil {
                    s2.spoil += 0.6;
                }
                let w = s.def().map_or(0.0, |d| d.water_pct);
                o.mass(true, p, mass * (1.0 - 0.8 * w / 100.0));
            }
            o.set(true, p, s2);
        }
        ("ferment", Some(p), Some(s)) => {
            let mut now = s.clone();
            now.labels.insert(FoodLabel::Fermenting);
            o.set(false, p, now.clone());
            if !partial {
                let d = s.def();
                let into = d.and_then(|d| d.into.get("ferment").cloned());
                let base_spoil = if spoil { s.spoil.max(1.6) } else { s.spoil };
                match into {
                    Some(t) => {
                        let w = d
                            .and_then(|d| d.needs_water.get("ferment").copied())
                            .unwrap_or(0.0);
                        let mut st = new_state(&t, &[], base_spoil);
                        st.labels.insert(FoodLabel::Fermented);
                        o.made(
                            true,
                            st,
                            mass * (1.0 + w),
                            container.clone(),
                            vec![p.clone()],
                        );
                        o.consume(true, p, None);
                        if let Some(need) = d.and_then(|d| d.ferment_needs.clone()) {
                            if let Some(salt) = facts.sorted_things().into_iter().find(|t| {
                                t.at.reach() && t.food.as_ref().is_some_and(|x| x.food == need)
                            }) {
                                o.consume(true, &salt.id.clone(), Some(salt_needed_kg(mass)));
                            }
                        }
                    }
                    None => {
                        let mut st = now;
                        st.labels.remove(&FoodLabel::Fermenting);
                        st.labels.insert(FoodLabel::Fermented);
                        st.ferm = 1.0;
                        st.spoil = base_spoil;
                        o.set(true, p, st);
                    }
                }
            }
        }
        ("grind" | "churn", Some(p), Some(s)) => {
            let share = match kind.as_str() {
                "full" => 1.0,
                "partial" => 0.5,
                "spoil" => 0.7,
                _ => 0.5,
            };
            let d = s.def();
            let rate = if result == "grind" {
                0.95
            } else {
                d.and_then(|d| d.yield_.get("churn").copied())
                    .unwrap_or(0.04)
            };
            match d.and_then(|d| d.into.get(result).cloned()) {
                Some(t) => {
                    o.made(
                        false,
                        new_state(&t, &[], s.spoil),
                        mass * share * rate,
                        container.clone(),
                        vec![p.clone()],
                    );
                    if share < 1.0 {
                        o.mass(false, p, mass * (1.0 - share));
                    } else {
                        o.consume(false, p, None);
                    }
                }
                None => {
                    let mut s2 = s.clone();
                    s2.labels.insert(FoodLabel::Peeled);
                    o.set(false, p, s2);
                }
            }
        }
        ("crack", Some(p), Some(s)) => {
            let mut s2 = s.clone();
            s2.labels.insert(FoodLabel::Peeled);
            o.set(false, p, s2);
            o.mass(false, p, mass * 0.45);
        }
        ("melt" | "chill" | "freeze" | "thaw", Some(p), Some(s)) => {
            let mut s2 = s.clone();
            match result {
                "melt" => {
                    s2.labels.insert(FoodLabel::Melted);
                }
                "chill" => {
                    s2.labels.insert(FoodLabel::Chilled);
                }
                "freeze" => {
                    s2.labels.insert(FoodLabel::Frozen);
                }
                _ => {
                    s2.labels.remove(&FoodLabel::Frozen);
                    s2.labels.remove(&FoodLabel::Chilled);
                }
            }
            o.set(true, p, s2);
        }
        ("steep", Some(p), Some(s)) => {
            let vessel = container
                .as_ref()
                .and_then(|id| facts.thing(id))
                .and_then(FoodThing::tool_def)
                .and_then(|d| d.vessel_l)
                .unwrap_or(0.5);
            if let Some(t) = s.def().and_then(|d| d.into.get("steep").cloned()) {
                o.made(
                    true,
                    new_state(&t, &[FoodLabel::Boiled, FoodLabel::Cooked], 0.0),
                    vessel,
                    container.clone(),
                    vec![p.clone()],
                );
            }
            o.consume(true, p, None);
            if let Some(w) = facts
                .sorted_things()
                .into_iter()
                .find(|t| t.at.reach() && t.is_water() && &t.id != p)
            {
                o.consume(true, &w.id.clone(), Some(vessel));
            }
        }
        ("strain", Some(p), _) => {
            if kind == "spill" {
                o.mass(false, p, mass * 0.5);
            }
        }
        ("pour", Some(p), Some(s)) => {
            let dest = f.get(Role::Destination).and_then(|id| facts.thing(id));
            let cap = dest
                .and_then(FoodThing::tool_def)
                .and_then(|d| d.vessel_l)
                .unwrap_or(mass);
            let moved = mass.min(cap);
            o.made(
                false,
                s.clone(),
                moved,
                dest.map(|d| d.id.clone()),
                vec![p.clone()],
            );
            o.consume(false, p, Some(moved));
        }
        ("set_table", Some(p), _) => {
            if let Some(place) = facts.place.id.clone() {
                o.now.push(MatEffect::State {
                    entity: p.clone(),
                    key: "at".into(),
                    value: format!("{place:?}"),
                });
            }
        }
        ("store", Some(p), Some(s)) => {
            let mut s2 = s.clone();
            s2.labels.insert(FoodLabel::Stored);
            if facts.place.cold {
                s2.labels.insert(FoodLabel::Chilled);
            }
            if f.get(Role::Destination)
                .and_then(|id| facts.thing(id))
                .is_some_and(|t| t.caps().iter().any(|c| c == "lid"))
            {
                s2.labels.insert(FoodLabel::Covered);
            }
            o.set(false, p, s2);
        }
        ("eat", Some(p), Some(s)) => {
            let m = eat_mass(f, patient);
            let share = if mass > 0.0 { (m / mass).min(1.0) } else { 1.0 };
            o.ingest(EntityId::Actor(me), "", s, m, share);
            o.consume(false, p, Some(m));
            if s.has(FoodLabel::Burnt) {
                o.now.push(MatEffect::Mood {
                    who: EntityId::Actor(me),
                    axis: MoodAxis::Pleasure,
                    delta: -5,
                });
            }
        }
        ("drink", Some(p), Some(s)) => {
            let m = match f.amount {
                Some(a) => mass * a.share(),
                None => mass.min(0.25),
            };
            o.ingest(
                EntityId::Actor(me),
                "",
                s,
                m,
                if mass > 0.0 { (m / mass).min(1.0) } else { 1.0 },
            );
            o.consume(false, p, Some(m));
        }
        ("feed" | "give_drink", Some(p), Some(s)) => {
            if let Some(r) = f.get(Role::Recipient).cloned() {
                let m = if result == "feed" {
                    eat_mass(f, patient)
                } else {
                    mass.min(0.25)
                };
                o.ingest(
                    r.clone(),
                    &format!(":{r:?}"),
                    s,
                    m,
                    if mass > 0.0 { (m / mass).min(1.0) } else { 1.0 },
                );
                o.consume(false, p, Some(m));
            }
        }
        ("taste", Some(p), Some(s)) => {
            let unit = s.def().map_or(0.1, |d| d.unit_kg);
            let m = mass.min(unit * 0.1);
            o.ingest(EntityId::Actor(me), "", s, m, data().spoil.taste_share);
            o.now.push(MatEffect::State {
                entity: EntityId::Actor(me),
                key: "mouth_has".into(),
                value: format!("{p:?}"),
            });
            if full {
                o.now.push(MatEffect::Perceived {
                    who: me,
                    channel: Sense::Touch,
                    tag: taste_tag(s),
                });
            }
        }
        ("sniff", Some(_), Some(s)) if full => {
            o.now.push(MatEffect::Perceived {
                who: me,
                channel: Sense::Smell,
                tag: food_level(s).key().to_string(),
            });
        }
        _ => {}
    }
    // Classes without a patient food.
    match result {
        "drink" if pid.is_none() => {
            // From the place: 0.25 L of water; risk when the water is not clean; sea water.
            o.now.push(MatEffect::Need {
                who: EntityId::Actor(me),
                need: if facts.place.salt_water {
                    NeedKind::SeaMl
                } else {
                    NeedKind::Ml
                },
                delta: 250.0,
            });
            if !facts.place.water_clean {
                let risk = data().tools.dirty_water_risk as u16;
                let ill = dice.die(":ill", 1000).unwrap_or(1000);
                let sev = dice.die(":sev", 100).unwrap_or(100);
                let on = dice.die(":onset", 100).unwrap_or(100);
                if let Some(pz) = poison(
                    risk,
                    ill,
                    sev,
                    on,
                    &new_state("water", &[], 0.0),
                    facts.now_min,
                ) {
                    o.now.push(MatEffect::Poison {
                        who: EntityId::Actor(me),
                        poison: pz,
                    });
                }
            }
        }
        "milk" => {
            if let Some(b) = f.get(Role::Source).and_then(|id| facts.being(id)) {
                let share = match kind.as_str() {
                    "full" => 1.0,
                    "partial" => 0.5,
                    "spoil" => 0.3,
                    _ => 0.2,
                };
                if let Some(sp) = milk_species(b) {
                    let mdef = data().tools.milk.get(&sp);
                    let minutes = mdef.map_or(1.0, |m| m.l_per_milking / m.l_per_min.max(1e-6));
                    let cap = container
                        .as_ref()
                        .and_then(|id| facts.thing(id))
                        .and_then(FoodThing::tool_def)
                        .and_then(|d| d.vessel_l)
                        .unwrap_or(f64::INFINITY);
                    let litres = milk_yield_l(&sp, minutes, share).min(cap);
                    let st = new_state("milk", &[], if spoil { 0.5 } else { 0.0 });
                    o.made(false, st, litres, container.clone(), vec![b.id.clone()]);
                    o.now.push(MatEffect::Num {
                        entity: b.id.clone(),
                        key: "milked_at".into(),
                        value: facts.now_min as f64,
                    });
                }
            }
        }
        "breastfeed" => {
            if let Some(r) = f.get(Role::Recipient).cloned() {
                let bf = &data().tools.breastfeed;
                let kcal = (bf.ml * bf.kcal_100ml / 100.0).round();
                o.now.push(MatEffect::Need {
                    who: r.clone(),
                    need: NeedKind::Kcal,
                    delta: kcal,
                });
                o.now.push(MatEffect::Need {
                    who: r,
                    need: NeedKind::Ml,
                    delta: bf.ml,
                });
                o.now.push(MatEffect::Need {
                    who: EntityId::Actor(me),
                    need: NeedKind::Kcal,
                    delta: -kcal,
                });
                o.now.push(MatEffect::Need {
                    who: EntityId::Actor(me),
                    need: NeedKind::Ml,
                    delta: -bf.ml,
                });
            }
        }
        "spit" => {
            o.now.push(MatEffect::State {
                entity: EntityId::Actor(me),
                key: "mouth_has".into(),
                value: String::new(),
            });
            o.now.push(MatEffect::PoisonCut {
                who: EntityId::Actor(me),
                share: data().spoil.spit_cut,
            });
        }
        "vomit" => {
            o.now.push(MatEffect::Mood {
                who: EntityId::Actor(me),
                axis: MoodAxis::Pleasure,
                delta: -10,
            });
            if let Some(p) = &facts.actor.poison {
                if (facts.now_min - p.from_min) as f64 <= data().spoil.vomit_window_min {
                    let r = dice.die(":vomit", 100).unwrap_or(100);
                    if f64::from(r) <= data().spoil.vomit_cut * 100.0 {
                        o.now.push(MatEffect::PoisonCut {
                            who: EntityId::Actor(me),
                            share: 1.0,
                        });
                    }
                }
            }
        }
        _ => {}
    }
    // Injuries.
    if let Some(inj) = kind.strip_prefix("injury_") {
        let (wk, part) = match inj {
            "cut" => ("cut", "hand"),
            "burn" => ("burn", "hand"),
            "crush" => ("crush", "hand"),
            _ => ("blunt", "leg"),
        };
        o.now.push(MatEffect::Wound {
            who: EntityId::Actor(me),
            kind: wk.into(),
            part: part.into(),
            sev: 1,
            cause: cls.into(),
        });
    }
    // Traces (none on partial, except cut and butcher).
    if kind != "partial" || ["cut", "butcher"].contains(&cls) {
        for t in c.map(|c| c.traces.as_slice()).unwrap_or(&[]) {
            let (sense, fade_h) = match trace_row(&data().traces, t) {
                Ok(row) => row,
                Err(e) => panic!("embedded food tables are invalid: class {cls}: {e}"),
            };
            o.now.push(MatEffect::Trace {
                place: facts.place.id.clone(),
                kind: t.clone(),
                sense,
                fade_h,
                by: me,
            });
        }
    }
    for q in &v.quals {
        o.now.push(MatEffect::Qual(q.clone()));
    }
    if !o.later.is_empty() || v.cost.passive_s > 0.0 {
        let then = std::mem::take(&mut o.later);
        o.now.push(MatEffect::Process {
            left_s: v.cost.passive_s,
            attend: v.cost.attend,
            then,
        });
    }
    let sign = c.map_or_else(
        || Sign::of_class(cls),
        |c| Sign {
            sight: c
                .sign
                .get("sight")
                .cloned()
                .or_else(|| Some(cls.to_string())),
            sound: c.sign.get("sound").cloned(),
            smell: c.sign.get("smell").cloned(),
            loud: 0,
        },
    );
    FoodOutcome {
        kind,
        grade,
        effects: o.now,
        sign,
    }
}

/// Perceived taste tag: the spoil level, or when fresh the first of burnt / raw / sour / salty.
pub fn taste_tag(s: &FoodState) -> String {
    let lvl = food_level(s);
    if lvl != SpoilLevel::Fresh {
        return lvl.key().into();
    }
    if s.has(FoodLabel::Burnt) {
        "burnt".into()
    } else if s.has(FoodLabel::Raw) {
        "raw".into()
    } else if s.has(FoodLabel::Fermented) {
        "sour".into()
    } else if s.has(FoodLabel::Salted) {
        "salty".into()
    } else {
        "fresh".into()
    }
}

/// interrupt(done_share): the half-done product of a passive process.
pub fn interrupt(v: &FoodVerdict, done_share: f64, facts: &FoodFacts) -> Vec<MatEffect> {
    let share = done_share.clamp(0.0, 1.0);
    let Some(p) = v.frame.get(Role::Patient).and_then(|id| facts.thing(id)) else {
        return Vec::new();
    };
    let Some(fs) = &p.food else { return Vec::new() };
    let c = class(&v.class);
    match c.and_then(|c| c.passive.as_deref()) {
        Some("cook") => {
            let Some(m) = c.and_then(|c| c.method.as_deref()).and_then(CookMethod::of) else {
                return Vec::new();
            };
            vec![MatEffect::FoodSet {
                thing: p.id.clone(),
                state: cook_apply(fs, m, share).state,
            }]
        }
        Some("dry") => {
            let mut s = fs.clone();
            s.dry = (s.dry + share).min(1.0);
            vec![MatEffect::FoodSet {
                thing: p.id.clone(),
                state: s,
            }]
        }
        Some("ferment") => {
            let mut s = fs.clone();
            s.labels.insert(FoodLabel::Fermenting);
            s.ferm = (s.ferm + share).min(1.0);
            vec![MatEffect::FoodSet {
                thing: p.id.clone(),
                state: s,
            }]
        }
        _ => Vec::new(),
    }
}

/// offer (s12 3.1.3): every class the judge allows on a perceived target, ranked.
pub fn offer(facts: &FoodFacts, limit: usize) -> Vec<ActionOption> {
    let mut rows: Vec<ActionOption> = Vec::new();
    let heat = !facts.heat_modes().is_empty();
    for (cls, c) in &data().classes {
        if ["spit", "cook"].contains(&cls.as_str())
            || (cls == "vomit" && facts.actor.poison.is_none())
        {
            continue;
        }
        let mut frames: Vec<FoodFrame> = Vec::new();
        if c.roles.contains_key("patient") {
            for t in facts
                .sorted_things()
                .into_iter()
                .filter(|t| t.food.is_some() && t.at.reach())
            {
                frames.push(FoodFrame::new(cls).with(Role::Patient, t.id.clone()));
            }
        } else if c.need.beast_milk {
            for b in facts.beings.iter().filter(|b| !b.person) {
                frames.push(FoodFrame::new(cls).with(Role::Source, b.id.clone()));
            }
        } else if c.need.recipient {
            for b in &facts.beings {
                frames.push(FoodFrame::new(cls).with(Role::Recipient, b.id.clone()));
            }
        } else {
            frames.push(FoodFrame::new(cls));
        }
        for fr in frames {
            if c.need.recipient && c.roles.contains_key("patient") {
                // feed / give drink: pair the food with each being.
                for b in &facts.beings {
                    let mut f2 = fr.clone();
                    f2.roles.insert(Role::Recipient, Bind::Entity(b.id.clone()));
                    push_row(&mut rows, cls, &f2, facts, heat);
                }
            } else {
                push_row(&mut rows, cls, &fr, facts, heat);
            }
        }
    }
    rows.sort_by(|a, b| {
        a.rank
            .total_cmp(&b.rank)
            .then_with(|| a.class.cmp(&b.class))
            .then_with(|| a.bindings.cmp(&b.bindings))
    });
    rows.truncate(limit);
    rows
}
