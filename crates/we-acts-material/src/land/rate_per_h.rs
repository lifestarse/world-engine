use super::*;

/// check_spec (only with a skill): hunt difficulty from the species' stalk; modifiers.
pub fn check_spec(
    c: &LaClass,
    patient: &LaRef,
    f: &LaFacts,
    store: &LandStore,
    quality: f64,
) -> Option<CheckSpec> {
    let skill = skill_of(c.skill.as_deref()?)?;
    let mut diff = difficulty_of(c.difficulty.as_deref()?)?;
    let creature = if let LaRef::Creature(id) = patient {
        f.creature(id)
    } else {
        None
    };
    if c.op == "hunt" {
        if let Some(s) = creature.and_then(|cr| data().beasts.species.get(&cr.sp)) {
            diff = difficulty_of(&s.stalk).unwrap_or(diff);
        }
    }
    let mut m = 0i32;
    if f.place.rain_mm > 0.0 && ["reap", "thresh", "gather", "trap_set"].contains(&c.op.as_str()) {
        m -= 10;
    }
    if f.place.lux < 50.0 && ["hunt", "fish"].contains(&c.op.as_str()) {
        m += 5;
    }
    if creature.is_some_and(|cr| store.rec(&cr.id).tamed)
        && ["milk", "shear", "harness", "treat", "lead", "slaughter"].contains(&c.op.as_str())
    {
        m += 10;
    }
    let mut cs = CheckSpec::new(skill, diff);
    cs.modifier = m.clamp(-60, 60) as i16;
    cs.tool = Some(ToolBonus {
        for_skills: vec![skill],
        quality: quality.clamp(-25.0, 25.0) as i8,
    });
    Some(cs)
}

/// skill_mult(level 0..100) = 0.5 + level / 100.
pub fn skill_mult(level: f64) -> f64 {
    0.5 + level.clamp(0.0, 100.0) / 100.0
}

/// body_mult(view, op), clamped to 0.1..1.6.
pub fn body_mult(a: &LaActor, op: &str) -> f64 {
    let mut m = (1.0 - 0.6 * a.pain.clamp(0.0, 1.0))
        * (0.5 + 0.5 * a.effort.clamp(0.0, 1.0))
        * (1.0 - 0.7 * a.cold.clamp(0.0, 1.0));
    if a.shivering {
        m *= 0.8;
    }
    if WALK_OPS.contains(&op) {
        m *= a.speed_mult.clamp(0.0, 1.5);
    }
    m.clamp(0.1, 1.6)
}

/// Units per hour of a ruling.
pub fn rate_per_h(c: &LaClass, r: &LaRuling, f: &LaFacts) -> f64 {
    let d = data();
    let Some(t) = &r.tool else {
        // Tool-less (animal) classes: jobs by job_min, hours by the clock.
        return match c.unit.as_str() {
            "job" => 60.0 / c.job_min.unwrap_or(1.0).max(1e-6),
            _ => 1.0,
        };
    };
    let base = if c.unit == "job" {
        60.0 / (t.alt.job_min.or(c.job_min).unwrap_or(1.0) * t.alt.job_mult.unwrap_or(1.0))
            .max(1e-6)
    } else {
        match t.alt.rate_from.as_deref() {
            Some("container") => {
                let cap = t
                    .item
                    .as_ref()
                    .and_then(|i| f.item(i))
                    .and_then(LaItem::cap_l)
                    .unwrap_or(5.0);
                let trips = if f.place.water_near || f.place.water {
                    12.0
                } else {
                    0.0
                };
                cap * trips / d.crops.water.l_per_m2
            }
            Some("forage") => match &r.patient {
                LaRef::Forage(_, k) => {
                    d.forage.kinds.get(k).map_or(0.0, |x| x.kg_h) * f.place.richness
                }
                _ => 0.0,
            },
            _ => t.alt.rate,
        }
    };
    let skill = t
        .alt
        .skill
        .as_ref()
        .or(c.skill.as_ref())
        .and_then(|s| f.actor.skills.get(s))
        .copied()
        .unwrap_or(50.0);
    let sm = if c.skill.is_some() || t.alt.skill.is_some() {
        skill_mult(skill)
    } else {
        1.0
    };
    // s12 3.6.2: rate_per_h = base * skill_mult * body_mult * (1 + q/100), jobs and hour classes
    // (hunt, fish, herd, lead) included; only tool-less beast acts run by the clock (returned above).
    let job_like = c.unit == "job";
    let mult = if job_like {
        1.0
    } else {
        sm * body_mult(&f.actor, &c.op) * (1.0 + r.quality / 100.0)
    };
    let job_mult = if c.unit == "job" {
        sm.max(0.1) * body_mult(&f.actor, &c.op) * (1.0 + r.quality / 100.0)
    } else {
        1.0
    };
    (base * mult * job_mult).max(1e-9)
}

/// job_seconds = 3600 / rate.
pub fn job_seconds(rate: f64) -> f64 {
    3600.0 / rate.max(1e-9)
}

/// units_in(s) = rate * s / 3600.
pub fn units_in(rate: f64, s: f64) -> f64 {
    rate * s / 3600.0
}

/// Land grades with their unit multipliers (s12 7.1).
pub fn grade_of(degree: Option<Degree>) -> (Grade, f64) {
    match degree.map(Degree::value) {
        None => (Grade::Good, 1.0),
        Some(3) => (Grade::Good, 1.15),
        Some(2) => (Grade::Good, 1.0),
        Some(1) | Some(0) => (Grade::Poor, 0.8),
        Some(-1) => (Grade::Fail, 0.3),
        Some(-2) => (Grade::Fail, 0.0),
        Some(-3) => (Grade::Spoil, 0.0),
        Some(_) => (Grade::Harm, 0.0),
    }
}

/// MET of a ruling and kcal for a duration.
pub fn met_kcal(c: &LaClass, r: &LaRuling, kg: f64, seconds: f64) -> (f64, f64) {
    let met = r
        .tool
        .as_ref()
        .and_then(|t| t.alt.met)
        .or(c.met)
        .unwrap_or(2.0);
    (
        met,
        met * if kg > 0.0 { kg } else { 70.0 } * seconds / 3600.0,
    )
}
