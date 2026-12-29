//! Outcome kinds, grades and effects of a food act, its traces, taste and interruption, and the ranked offer of food acts.

use super::*;
use we_contracts::lump::Rot;
use we_contracts::makeup;

/// Freezing point of water on the Kelvin scale: the food table writes the heat of the core in degrees Celsius.
const ZERO_C_K: f64 = 273.15;
/// Shares that a knife or a hammer takes off, by kind where the part differs from the whole \[unverified\].
const PEELINGS: f64 = 0.10;
const PEELINGS_KINDS: &[(&str, f64)] = &[];
const GUTS: f64 = 0.15;
/// Only what is shut in the gut goes with the guts; what lives in the flesh stays in the flesh.
const GUTS_KINDS: &[(&str, f64)] = &[("gut_germs", 0.9999)];
const SHELLS: f64 = 0.55;
const SHELLS_KINDS: &[(&str, f64)] = &[("dry_wood", 1.0), ("water", 0.5)];
/// Butter out of milk: nearly all the fat, hardly any water \[unverified\].
const BUTTER: f64 = 0.045;
const BUTTER_KINDS: &[(&str, f64)] = &[("fat", 0.85), ("water", 0.007)];
/// Fat that a pan takes for one meal, kg \[unverified\].
const PAN_FAT_KG: f64 = 0.02;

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
    let result = c.map_or("", |c| c.result.as_str());
    // A beast half cut up is work not done yet: nothing is parted.
    let unfinished = result == "butcher" && kind == "partial";
    let grade = if unfinished {
        Grade::Fail
    } else {
        grade_of_kind(&kind)
    };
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
    let owner = patient.and_then(|t| t.owner);
    match (result, &pid, &fs) {
        ("slice" | "pluck" | "wash" | "cover", Some(p), Some(_)) => {
            if !partial {
                let mark = match result {
                    "slice" => "sliced",
                    "pluck" => "plucked",
                    "wash" => "washed",
                    _ => "covered",
                };
                o.mark(false, p, &with_torn(mark, spoil), &[]);
            }
        }
        ("peel" | "gut", Some(p), Some(s)) => {
            // Peeling a thing with guts is gutting it. What is off already does not come off twice.
            let gut = result == "gut" || s.def().is_some_and(|d| d.has("guttable"));
            let (mark, spec, share, kinds) = if gut {
                ("gutted", "offal", GUTS, GUTS_KINDS)
            } else {
                ("peeled", "peelings", PEELINGS, PEELINGS_KINDS)
            };
            if !partial && !s.has(mark) {
                let part = piece(spec, share, kinds, None, owner);
                o.cut(false, p, vec![part], None);
                o.mark(false, p, &with_torn(mark, spoil), &[]);
            }
        }
        ("butcher", Some(p), Some(s)) => {
            if !unfinished {
                let table = makeup::data();
                let torn: Vec<String> = if spoil {
                    vec!["torn".into()]
                } else {
                    Vec::new()
                };
                let pieces = table
                    .parts
                    .iter()
                    .map(|(spec, part)| Piece {
                        spec: spec.clone(),
                        share: part.share,
                        kinds: part.kinds.clone(),
                        marks: torn.clone(),
                        at: None,
                        owner,
                    })
                    .collect();
                let flesh = s
                    .def()
                    .and_then(|d| d.into.get("butcher"))
                    .unwrap_or(&table.flesh);
                o.cut(false, p, pieces, Some(flesh.clone()));
                if spoil {
                    o.mark(false, p, &["torn"], &[]);
                }
            }
        }
        ("mix" | "knead", Some(p), Some(s)) => {
            if !partial {
                let kneaded = result == "knead" && full;
                match s.def().and_then(|d| d.into.get("mix")) {
                    Some(t) => {
                        o.water(false, p, f, water_needed(cls, f, facts));
                        o.turn(false, p, t, if kneaded { &["kneaded"] } else { &[] });
                    }
                    None => {
                        if s.keys().iter().any(|k| k == "kneadable") {
                            o.mark(false, p, &["kneaded"], &[]);
                        }
                    }
                }
            }
        }
        ("cook" | "smoke", Some(p), Some(s)) => {
            if let Some(m) = c.and_then(|c| c.method.as_deref()).and_then(CookMethod::of) {
                let times = match kind.as_str() {
                    "under" | "partial" => 0.6,
                    "burnt" => 2.0,
                    _ => 1.0,
                };
                o.water(deferred, p, f, water_needed(cls, f, facts));
                // The fat of the pan goes into the food.
                if m == CookMethod::Fry {
                    if let Some(fat) = f.get(Role::Material).and_then(|id| facts.thing(id)) {
                        o.pour(
                            deferred,
                            p,
                            Some(fat.id.clone()),
                            fat.mass().min(PAN_FAT_KG),
                        );
                    }
                }
                let heat = heat_op(s, m, v.cost.passive_s * times, kind == "burnt");
                o.matter(deferred, p, heat);
            }
        }
        ("salt", Some(p), Some(_)) => {
            if let Some(salt) = f.get(Role::Material).and_then(|id| facts.thing(id)) {
                let kg = salt_needed_kg(mass).min(salt.mass());
                o.pour(false, p, Some(salt.id.clone()), kg);
            }
            if !partial {
                o.mark(false, p, &["salted"], &[]);
            }
        }
        ("dry", Some(p), Some(_)) => {
            let env = dry_env(facts);
            if env.sun || env.fire {
                // Taken down too early when the work went wrong.
                let times = if partial || spoil { 0.5 } else { 1.0 };
                o.matter(true, p, warm_op(v.cost.passive_s * times));
            } else {
                // The air of the place dries it, as fast as it can.
                o.mark(false, p, &["hung"], &[]);
            }
        }
        ("ferment", Some(p), Some(s)) => {
            o.mark(false, p, &["fermenting"], &[]);
            if !partial {
                let d = s.def();
                o.water(true, p, f, water_needed(cls, f, facts));
                if let Some(need) = d.and_then(|d| d.ferment_needs.as_ref()) {
                    if let Some(t) = facts
                        .sorted_things()
                        .into_iter()
                        .find(|t| t.at.reach() && t.food.as_ref().is_some_and(|x| &x.food == need))
                    {
                        let kg = salt_needed_kg(mass).min(t.mass());
                        o.pour(true, p, Some(t.id.clone()), kg);
                    }
                }
                if spoil {
                    // It did not turn into what was wanted; what the germs make of it is theirs.
                    o.mark(true, p, &[], &["fermenting"]);
                } else {
                    if let Some(t) = d.and_then(|d| d.into.get("ferment")) {
                        o.turn(true, p, t, &[]);
                    }
                    o.mark(true, p, &["fermented"], &["fermenting"]);
                }
            }
        }
        ("grind", Some(p), Some(s)) => {
            if let Some(t) = s.def().and_then(|d| d.into.get("grind")) {
                let share = match kind.as_str() {
                    "full" => 1.0,
                    "spoil" => 0.7,
                    _ => 0.5,
                };
                if share < 1.0 {
                    // The rest is still whole grain.
                    let part = piece(t, share, &[], container.clone(), owner);
                    o.cut(false, p, vec![part], None);
                } else {
                    o.turn(false, p, t, &[]);
                }
            }
        }
        ("churn", Some(p), Some(s)) => {
            if let Some(t) = s.def().and_then(|d| d.into.get("churn")) {
                let share = match kind.as_str() {
                    "full" => 1.0,
                    "spoil" => 0.7,
                    _ => 0.5,
                };
                let mut part = piece(t, BUTTER * share, BUTTER_KINDS, container.clone(), owner);
                for k in part.kinds.values_mut() {
                    *k *= share;
                }
                // Milk churned by half still is milk.
                let left = full.then(|| "soured_milk".to_string());
                o.cut(false, p, vec![part], left);
            }
        }
        ("crack", Some(p), Some(s)) => {
            if !s.has("cracked") {
                let part = piece("shells", SHELLS, SHELLS_KINDS, None, owner);
                o.cut(false, p, vec![part], None);
                o.mark(false, p, &["cracked"], &[]);
            }
        }
        // Cold needs no row: the thing lies in the cold place for the time of the act.
        ("melt" | "thaw", Some(p), Some(_)) => {
            o.matter(true, p, warm_op(v.cost.passive_s));
        }
        ("steep", Some(p), Some(s)) => {
            o.water(true, p, f, water_needed(cls, f, facts));
            o.matter(
                true,
                p,
                MatterOp::Heat {
                    medium: CookMethod::Boil.key().into(),
                    seconds: v.cost.passive_s,
                    done_k: None,
                    into: None,
                    marks: Vec::new(),
                },
            );
            if let Some(t) = s.def().and_then(|d| d.into.get("steep")) {
                o.turn(true, p, t, &["boiled", "cooked"]);
            }
        }
        ("strain", Some(p), Some(_)) => {
            if kind == "spill" {
                let part = piece("puddle", 0.5, &[], facts.place.id.clone(), owner);
                o.cut(false, p, vec![part], None);
            }
        }
        ("pour", Some(p), Some(s)) => {
            let dest = f.get(Role::Destination).and_then(|id| facts.thing(id));
            let cap = dest
                .and_then(FoodThing::tool_def)
                .and_then(|d| d.vessel_l)
                .unwrap_or(mass);
            let moved = f.amount.map_or(mass, |a| a.of(mass)).min(cap);
            if moved > 0.0 {
                let to = dest.map(|d| d.id.clone());
                let part = piece(&s.food, (moved / mass).min(1.0), &[], to, owner);
                o.cut(false, p, vec![part], None);
            }
        }
        ("set_table", Some(p), _) => {
            let table = f.get(Role::Destination).or(facts.place.id.as_ref());
            if let Some(to) = table.cloned() {
                o.now.push(MatEffect::Put {
                    thing: p.clone(),
                    to,
                });
            }
        }
        ("store", Some(p), Some(_)) => {
            let lid = f
                .get(Role::Destination)
                .and_then(|id| facts.thing(id))
                .is_some_and(|t| t.caps().iter().any(|c| c == "lid"));
            let marks: &[&str] = if lid {
                &["stored", "covered"]
            } else {
                &["stored"]
            };
            o.mark(false, p, marks, &[]);
            if let Some(to) = f.get(Role::Destination).cloned() {
                o.now.push(MatEffect::Put {
                    thing: p.clone(),
                    to,
                });
            }
        }
        ("eat", Some(p), Some(s)) => {
            let m = eat_mass(f, patient, facts.actor.room_kcal);
            o.ingest(EntityId::Actor(me), "", p, s, m);
            if s.has("burnt") {
                o.now.push(MatEffect::Mood {
                    who: EntityId::Actor(me),
                    axis: MoodAxis::Pleasure,
                    delta: -5,
                });
            }
        }
        ("drink", Some(p), Some(s)) => {
            o.ingest(EntityId::Actor(me), "", p, s, drink_mass(f, patient));
        }
        ("feed" | "give_drink", Some(p), Some(s)) => {
            if let Some(r) = f.get(Role::Recipient).cloned() {
                let m = if result == "feed" {
                    eat_mass(f, patient, None)
                } else {
                    drink_mass(f, patient)
                };
                let suffix = format!(":{r:?}");
                o.ingest(r, &suffix, p, s, m);
            }
        }
        ("taste", Some(p), Some(s)) => {
            let m = mass.min(data().spoil.taste_kg);
            o.ingest(EntityId::Actor(me), "", p, s, m);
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
                tag: s.lump.rot().key().to_string(),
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
                    let mut milk = MadeThing::new("milk", litres);
                    milk.at = container.clone();
                    milk.from = vec![b.id.clone()];
                    o.now.push(MatEffect::Made(milk));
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
    // Traces (none on partial, except cut).
    if !partial || cls == "cut" {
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
    if v.cost.attend {
        // He stood by until it was done: the act has the whole time (`TypedVerdict::seconds`), and here it is over.
        o.now.append(&mut o.later);
    } else if !o.later.is_empty() || v.cost.passive_s > 0.0 {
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

/// One piece that is cut off: its share of every kind, and other shares for the named ones.
fn piece(
    spec: &str,
    share: f64,
    kinds: &[(&str, f64)],
    at: Option<EntityId>,
    owner: Option<ActorId>,
) -> Piece {
    Piece {
        spec: spec.to_string(),
        share,
        kinds: kinds.iter().map(|(k, x)| (k.to_string(), *x)).collect(),
        marks: Vec::new(),
        at,
        owner,
    }
}

fn with_torn(mark: &'static str, torn: bool) -> Vec<&'static str> {
    if torn {
        vec![mark, "torn"]
    } else {
        vec![mark]
    }
}

/// The food lies in the medium of the method for so long. It is done when its core reached the heat of its row.
fn heat_op(fs: &Foodstuff, m: CookMethod, seconds: f64, burnt: bool) -> MatterOp {
    let def = fs.def();
    let mut marks: Vec<String> = Vec::new();
    match m {
        CookMethod::Boil => marks.push("boiled".into()),
        CookMethod::Smoke => marks.push("smoked".into()),
        _ => {}
    }
    // Water does not burn.
    let water = fs.lump.of("water") >= 0.99 * fs.lump.kg();
    if burnt && !water {
        marks.push("burnt".into());
    }
    MatterOp::Heat {
        medium: m.key().into(),
        seconds,
        done_k: def
            .and_then(|d| d.cook.as_ref())
            .map(|c| c.core_c + ZERO_C_K),
        into: def
            .and_then(|d| d.into.get(m.key()).or_else(|| d.into.get("cook")))
            .filter(|t| **t != fs.food)
            .cloned(),
        marks,
    }
}

/// Warmth of the sun or beside a fire, that cooks nothing.
fn warm_op(seconds: f64) -> MatterOp {
    MatterOp::Heat {
        medium: "warm".into(),
        seconds,
        done_k: None,
        into: None,
        marks: Vec::new(),
    }
}

/// Perceived taste tag: how far it rotted, or when fresh the first of burnt / raw / sour / salty.
pub fn taste_tag(s: &Foodstuff) -> String {
    let rot = s.lump.rot();
    if rot != Rot::Fresh {
        return rot.key().to_string();
    }
    let keys = s.keys();
    [
        ("burnt", "burnt"),
        ("raw", "raw"),
        ("fermented", "sour"),
        ("salted", "salty"),
    ]
    .iter()
    .find(|(k, _)| keys.iter().any(|x| x == k))
    .map_or("fresh", |(_, tag)| *tag)
    .to_string()
}

/// interrupt(done_share): what a passive process did up to now.
pub fn interrupt(v: &FoodVerdict, done_share: f64, facts: &FoodFacts) -> Vec<MatEffect> {
    let share = done_share.clamp(0.0, 1.0);
    let Some(p) = v.frame.get(Role::Patient).and_then(|id| facts.thing(id)) else {
        return Vec::new();
    };
    let Some(fs) = &p.food else { return Vec::new() };
    let c = class(&v.class);
    let mark = |m: &str| MatterOp::Mark {
        add: vec![m.to_string()],
        remove: Vec::new(),
    };
    let op = match c.and_then(|c| c.passive.as_deref()) {
        Some("cook") => {
            let Some(m) = c.and_then(|c| c.method.as_deref()).and_then(CookMethod::of) else {
                return Vec::new();
            };
            heat_op(fs, m, share * v.cost.passive_s, false)
        }
        Some("dry") => mark("hung"),
        Some("ferment") => mark("fermenting"),
        _ => return Vec::new(),
    };
    vec![MatEffect::Matter {
        thing: p.id.clone(),
        op,
    }]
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
    pub(super) fn matter(&mut self, later: bool, thing: &EntityId, op: MatterOp) {
        let e = MatEffect::Matter {
            thing: thing.clone(),
            op,
        };
        if later {
            self.later.push(e)
        } else {
            self.now.push(e)
        }
    }

    fn mark(&mut self, later: bool, thing: &EntityId, add: &[&str], remove: &[&str]) {
        let words = |v: &[&str]| -> Vec<String> { v.iter().map(|m| m.to_string()).collect() };
        self.matter(
            later,
            thing,
            MatterOp::Mark {
                add: words(add),
                remove: words(remove),
            },
        );
    }

    fn cut(&mut self, later: bool, thing: &EntityId, pieces: Vec<Piece>, left: Option<String>) {
        self.matter(later, thing, MatterOp::Cut { pieces, left });
    }

    /// The same matter under another name.
    fn turn(&mut self, later: bool, thing: &EntityId, spec: &str, marks: &[&str]) {
        self.matter(
            later,
            thing,
            MatterOp::Become {
                spec: spec.to_string(),
                marks: marks.iter().map(|m| m.to_string()).collect(),
            },
        );
    }

    fn pour(&mut self, later: bool, into: &EntityId, from: Option<EntityId>, kg: f64) {
        if kg > 0.0 {
            self.matter(later, into, MatterOp::Pour { from, kg });
        }
    }

    /// Water of a thing that holds enough, else of the place.
    fn water(&mut self, later: bool, into: &EntityId, f: &FoodFrame, kg: f64) {
        let from = water_thing(f, self.facts, kg);
        self.pour(later, into, from, kg);
    }

    /// 'm' kg of a thing go down: what they do to the eater, then the matter itself.
    pub(super) fn ingest(
        &mut self,
        eater: EntityId,
        suffix: &str,
        thing: &EntityId,
        fs: &Foodstuff,
        m: f64,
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
        if fs.food == "water" && !fs.has("boiled") && !self.facts.place.water_clean && !salt {
            self.now.push(MatEffect::FoulWater { who: eater.clone() });
        }
        let eth = ethanol_g(fs, m);
        if eth > 0.0 {
            self.now.push(MatEffect::Intox {
                who: eater.clone(),
                ethanol_g: eth,
            });
        }
        if let Some(p) = roll_poison(self.dice, suffix, fs, m, self.facts.now_min) {
            self.now.push(MatEffect::Poison {
                who: eater,
                poison: p,
            });
        }
        if m > 0.0 {
            self.matter(false, thing, MatterOp::Swallow { kg: m });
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
