//! Outcome kinds, grades and effects of a food act, its traces, taste and interruption, and the ranked offer of food acts.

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
                    new_state(&into, &[], s.spoil).yielded(s, mass, mass * y),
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
                        let water = water_needed(cls, f, facts);
                        let mut st = new_state(&t, &[], if spoil { 0.5 } else { s.spoil })
                            .with_matter(s)
                            .at_mass(mass, mass + water);
                        if result == "knead" && full {
                            st.labels.insert(FoodLabel::Kneaded);
                        }
                        o.made(false, st, mass + water, container.clone(), vec![p.clone()]);
                        o.consume(false, p, None);
                        // Without a water thing that holds it, the place gave the water.
                        if let Some(w) = water_thing(f, facts, water) {
                            o.consume(false, &w, Some(water));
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
                let water = water_needed(cls, f, facts);
                let mut m1 = if done.transformed {
                    // What is left of the mass when the row says it (groceries lose water); else by the method.
                    let k = s
                        .def()
                        .and_then(|d| d.yield_.get("cook").copied())
                        .unwrap_or(match m {
                            CookMethod::Boil => {
                                1.0 + s
                                    .def()
                                    .and_then(|d| d.needs_water.get("boil").copied())
                                    .unwrap_or(0.0)
                            }
                            CookMethod::Bake => 0.85,
                            _ => 1.0,
                        });
                    mass * k
                } else {
                    let k: f64 = match m {
                        CookMethod::Fry | CookMethod::Roast | CookMethod::Bake => 0.75,
                        CookMethod::Smoke => 0.6,
                        _ => 1.0,
                    };
                    // Fat drips off raw meat on dry heat: 9000 kcal per kg of fat.
                    if matches!(m, CookMethod::Fry | CookMethod::Roast | CookMethod::Bake)
                        && s.def().is_some_and(|d| d.has("raw_meat"))
                    {
                        let drip = data().spoil.drip_kcal_share * done.state.kcal_kg;
                        done.state.kcal_kg -= drip;
                        done.state.dry_share = (done.state.dry_share - drip / 9000.0).max(0.0);
                    }
                    // No more leaves than the water there is.
                    mass * k.max(s.dry_share)
                };
                done.state = done.state.at_mass(mass, m1);
                // The fat of the pan is used up and goes into the food.
                if m == CookMethod::Fry {
                    if let Some(fat) = f.get(Role::Material).and_then(|id| facts.thing(id)) {
                        let fat_kg = fat.mass().min(0.02);
                        if let Some(ff) = fat.food.as_ref().filter(|_| fat_kg > 0.0 && m1 > 0.0) {
                            done.state.kcal_kg =
                                (done.state.kcal_kg * m1 + ff.kcal_kg * fat_kg) / (m1 + fat_kg);
                            done.state.dry_share =
                                (done.state.dry_share * m1 + ff.dry_share * fat_kg) / (m1 + fat_kg);
                            done.state.poisonous |= ff.poisonous;
                            m1 += fat_kg;
                        }
                        o.consume(deferred, &fat.id, Some(fat_kg));
                    }
                }
                if done.transformed {
                    o.made(deferred, done.state, m1, container.clone(), vec![p.clone()]);
                    o.consume(deferred, p, None);
                    if water > 0.0 {
                        if let Some(w) = water_thing(f, facts, water) {
                            o.consume(deferred, &w, Some(water));
                        }
                    }
                } else {
                    o.set(deferred, p, done.state);
                    if m1 != mass {
                        o.mass(deferred, p, m1);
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
                // Four fifths of the water this very thing holds leave it; what is dried already loses none.
                let m1 = if s.has(FoodLabel::Dried) {
                    mass
                } else {
                    mass * (1.0 - 0.8 * (1.0 - s.dry_share))
                };
                s2 = s2.at_mass(mass, m1);
                o.mass(true, p, m1);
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
                        let water = water_needed(cls, f, facts);
                        let mut st =
                            new_state(&t, &[], base_spoil).yielded(s, mass, mass * (1.0 + w));
                        st.labels.insert(FoodLabel::Fermented);
                        if let Some(from) = water_thing(f, facts, water).filter(|_| water > 0.0) {
                            o.consume(true, &from, Some(water));
                        }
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
                    // What the mill loses is lost matter; the butter holds what the milk held of fat.
                    let kept = if result == "grind" { 1.0 } else { rate };
                    o.made(
                        false,
                        new_state(&t, &[], s.spoil).yielded(s, 1.0, kept),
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
            let vessel = water_needed(cls, f, facts);
            if let Some(t) = s.def().and_then(|d| d.into.get("steep").cloned()) {
                o.made(
                    true,
                    new_state(&t, &[FoodLabel::Boiled, FoodLabel::Cooked], 0.0)
                        .yielded(s, mass, vessel),
                    vessel,
                    container.clone(),
                    vec![p.clone()],
                );
            }
            o.consume(true, p, None);
            if let Some(w) = water_thing(f, facts, vessel) {
                o.consume(true, &w, Some(vessel));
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
            let moved = f.amount.map_or(mass, |a| a.of(mass)).min(cap);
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
            let m = eat_mass(f, patient, facts.actor.room_kcal);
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
            let m = drink_mass(f, patient);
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
                    eat_mass(f, patient, None)
                } else {
                    drink_mass(f, patient)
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
            o.consume(false, p, Some(m));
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
                    thing: Some(p.clone()),
                });
            }
        }
        ("sniff", Some(p), Some(s)) if full => {
            o.now.push(MatEffect::Perceived {
                who: me,
                channel: Sense::Smell,
                tag: food_level(s).key().to_string(),
                thing: Some(p.clone()),
            });
        }
        _ => {}
    }
    // Classes without a patient food.
    match result {
        "drink" if pid.is_none() => {
            // From the place, fresh or sea water. Foul water is told: the body rolls what it does, not this engine.
            o.now.push(MatEffect::Need {
                who: EntityId::Actor(me),
                need: if facts.place.salt_water {
                    NeedKind::SeaMl
                } else {
                    NeedKind::Ml
                },
                delta: 1000.0 * drink_mass(f, None),
            });
            if !facts.place.water_clean && !facts.place.salt_water {
                o.now.push(MatEffect::FoulWater {
                    who: EntityId::Actor(me),
                });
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
                    need: NeedKind::ItemMl,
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
            // What is spat out is the mouthful of this minute, not the dinner of yesterday.
            if facts
                .actor
                .poison
                .as_ref()
                .is_some_and(|p| facts.now_min - p.from_min <= 1)
            {
                o.now.push(MatEffect::PoisonCut {
                    who: EntityId::Actor(me),
                    share: data().spoil.spit_cut,
                });
            }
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

pub(super) fn push_row(
    rows: &mut Vec<ActionOption>,
    cls: &str,
    fr: &FoodFrame,
    facts: &FoodFacts,
    heat: bool,
) {
    let Ok(v) = judge(fr, facts) else { return };
    if v.class != cls {
        return;
    }
    let rank = match cls {
        "eat" => 10.0 - facts.actor.hunger.min(9.0),
        "drink" | "give_drink" => 10.0 - facts.actor.thirst.min(9.0),
        "boil" | "fry" | "roast" | "bake" if heat => 30.0,
        "sniff" | "taste" | "pour" | "cover" | "chill" | "store" | "thaw" => 70.0,
        _ => 50.0,
    };
    let row = ActionOption {
        family: FOOD.into(),
        class: cls.into(),
        bindings: v.frame.roles.clone(),
        rank,
    };
    if !rows
        .iter()
        .any(|r| r.class == row.class && r.bindings == row.bindings)
    {
        rows.push(row);
    }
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

pub(super) fn grade_of_kind(kind: &str) -> Grade {
    match kind {
        "full" => Grade::Good,
        "partial" | "under" | "miss" => Grade::Poor,
        "spoil" | "burnt" | "spill" => Grade::Spoil,
        k if k.starts_with("injury") => Grade::Harm,
        _ => Grade::Fail,
    }
}

impl Out<'_> {
    pub(super) fn set(&mut self, later: bool, thing: &EntityId, state: FoodState) {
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

    pub(super) fn mass(&mut self, later: bool, thing: &EntityId, kg: f64) {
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

    pub(super) fn consume(&mut self, later: bool, thing: &EntityId, kg: Option<f64>) {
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

    pub(super) fn made(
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

    pub(super) fn ingest(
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
                need: if salt {
                    NeedKind::SeaMl
                } else if fs.def().is_some_and(|d| d.has("drinkable")) {
                    NeedKind::ItemMl
                } else {
                    NeedKind::FoodMl
                },
                delta: ml,
            });
        }
        if fs.food == "water"
            && !fs.has(FoodLabel::Boiled)
            && !self.facts.place.water_clean
            && !salt
        {
            self.now.push(MatEffect::FoulWater { who: eater.clone() });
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
pub(super) fn trace_row(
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
