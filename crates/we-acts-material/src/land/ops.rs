//! run_step and the outcome rules of each operation (s12 3.6.2 ops).

use super::*;
use crate::food::{new_state, FoodState};

/// What one step needs besides the facts.
pub struct StepEnv<'a> {
    /// Seconds of this step.
    pub seconds: f64,
    /// Keyed dice for the non-skill rolls (fish fraction, gather risk).
    pub dice: &'a dyn Dice,
    /// Resolves a skill check (the caller's check pipeline); the tag is "a" or "kill".
    pub roll: &'a mut dyn FnMut(&CheckSpec, &str) -> Degree,
}

/// The result of one step.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StepResult {
    pub ruling: Option<LaRuling>,
    pub refusal: Option<FamRefusal>,
    pub grade: Option<Grade>,
    pub units: f64,
    pub used_s: f64,
    pub done: bool,
    pub effects: Vec<MatEffect>,
}

struct Ctx<'a> {
    f: &'a LaFacts,
    r: &'a LaRuling,
    grade: Grade,
    units: f64,
    kill: Option<Grade>,
    dice: &'a dyn Dice,
    e: Vec<MatEffect>,
}

impl Ctx<'_> {
    fn me(&self) -> ActorId {
        self.f.actor.id
    }
    fn made(&mut self, spec: &str, kg: f64, notes: &[(&str, f64)], tags: Vec<String>) {
        self.made_from(spec, kg, notes, tags, Vec::new());
    }
    /// A made thing with the things it comes out of: without them there is no such thing.
    fn made_from(
        &mut self,
        spec: &str,
        kg: f64,
        notes: &[(&str, f64)],
        tags: Vec<String>,
        from: Vec<EntityId>,
    ) {
        self.lay(spec, kg, notes, tags, from, None);
    }
    /// \[NEW\] A made thing that is food (None: it is none), so that it feeds who eats it.
    fn made_food(
        &mut self,
        spec: &str,
        kg: f64,
        tags: Vec<String>,
        from: Vec<EntityId>,
        food: Option<FoodState>,
    ) {
        self.lay(spec, kg, &[], tags, from, food);
    }
    fn lay(
        &mut self,
        spec: &str,
        kg: f64,
        notes: &[(&str, f64)],
        tags: Vec<String>,
        from: Vec<EntityId>,
        food: Option<FoodState>,
    ) {
        if kg <= 0.0 {
            return;
        }
        let mut m = MadeThing::new(spec, kg);
        m.owner = Some(self.me());
        m.at = Some(self.f.place.id.clone());
        m.notes = notes.iter().map(|(k, v)| (k.to_string(), *v)).collect();
        m.tags = tags;
        m.from = from;
        m.food = food;
        self.e.push(MatEffect::Made(m));
    }
    fn consume(&mut self, id: &EntityId, kg: f64) {
        self.e.push(MatEffect::Consumed {
            thing: id.clone(),
            kg: Some(kg),
            count: None,
        });
    }
    /// A change of a creature of the world. Game met for this act only is none: nothing is written for it.
    fn creature(&mut self, id: &EntityId, key: &str, value: &str) {
        if self.f.creature(id).is_some_and(|c| c.game) {
            return;
        }
        self.e.push(MatEffect::Creature {
            id: id.clone(),
            key: key.into(),
            value: value.into(),
        });
    }
    fn wound(&mut self, kind: &str, part: &str, sev: u8) {
        self.e.push(MatEffect::Wound {
            who: EntityId::Actor(self.me()),
            kind: kind.into(),
            part: part.into(),
            sev,
            cause: self.r.class.clone(),
        });
    }
    fn event(&mut self, kind: &str, other: Option<EntityId>, loud: u8) {
        self.e.push(MatEffect::Event {
            kind: kind.into(),
            actor: self.me(),
            other,
            loud,
        });
    }
    fn bad(&self) -> bool {
        matches!(self.grade, Grade::Fail | Grade::Spoil | Grade::Harm)
    }
}

/// The sheaves at hand (held before near) that a threshing uses up.
pub(super) fn sheaves_at_hand(f: &LaFacts) -> Option<&LaItem> {
    f.items().find(|i| i.spec == "sheaves" && i.kg > 0.0)
}

/// The state of a food fresh from the land; None when there is no such food.
fn fresh(food: Option<&str>) -> Option<FoodState> {
    food.map(|k| new_state(k, &[], 0.0))
}

fn plot_ops(cx: &mut Ctx, store: &mut LandStore, place: &EntityId) -> bool {
    let d = data();
    let units = cx.units;
    let op = cx.r.op.clone();
    let grade = cx.grade;
    let seed = cx.r.material.clone();
    let seed_item = seed.as_ref().and_then(|s| cx.f.item(s)).cloned();
    // Ground first worked under snow has that snow on it.
    if !store.plots.contains_key(place) {
        store.plot(place).snow = SnowPack {
            swe_mm: cx.f.place.snow_we_mm,
            melted: false,
        };
    }
    let plot = store.plot(place);
    let area = plot.area_m2.max(1.0);
    match op.as_str() {
        "till" => {
            plot.tilled = (plot.tilled + units / area).min(1.0);
            plot.weeds = (plot.weeds - units / area).max(0.0);
            plot.tilled >= 0.999
        }
        "sow" => {
            let Some(item) = seed_item else { return true };
            let Some(cid) = item.crop_id() else {
                return true;
            };
            let Some(crop) = d.crops.crops.get(&cid) else {
                return true;
            };
            if plot.crop.as_ref().is_some_and(|c| *c != cid) {
                return true;
            }
            if grade == Grade::Spoil {
                let lost = item.kg.min(crop.seed_kg_m2 * units.max(1.0) * 2.0);
                cx.consume(&item.id, lost);
                return true;
            }
            let unsown = (1.0 - plot.sown) * area;
            let m2 = units
                .min(unsown)
                .min(item.kg / crop.seed_kg_m2.max(1e-9))
                .max(0.0);
            if m2 <= 0.0 {
                return true;
            }
            let first = plot.sown <= 0.0;
            let dens = if grade == Grade::Good { 1.0 } else { 0.8 };
            let new_share = m2 / area;
            plot.density = if plot.sown + new_share > 0.0 {
                (plot.density * plot.sown + dens * new_share) / (plot.sown + new_share)
            } else {
                dens
            };
            plot.sown = (plot.sown + new_share).min(1.0);
            plot.crop = Some(cid);
            if first {
                plot.gdd = 0.0;
                plot.ripe = false;
                plot.loss = 0.0;
                plot.cut = 0.0;
                plot.sown_day = Some(cx.f.day);
            }
            let done = plot.sown >= 0.999;
            cx.consume(&item.id, m2 * crop.seed_kg_m2);
            done
        }
        "weed" => {
            plot.weeds = (plot.weeds - units / area).max(0.0);
            if grade == Grade::Spoil {
                plot.loss = (plot.loss + 0.05).min(1.0);
            }
            plot.weeds <= 0.0
        }
        "water" => {
            if !matches!(grade, Grade::Spoil | Grade::Harm) {
                plot.moisture = (plot.moisture + units / area).min(1.0);
                plot.watered = true;
            }
            plot.moisture >= 1.0
        }
        "reap" => {
            let Some(cid) = plot.crop.clone() else {
                return true;
            };
            let Some(crop) = d.crops.crops.get(&cid) else {
                return true;
            };
            let left = (plot.sown * area - plot.cut).max(0.0);
            let mut m2 = units.min(left);
            let mut mult =
                plot.density * (1.0 - plot.loss) * (1.0 - d.crops.weeds.loss_full * plot.weeds);
            if grade == Grade::Spoil {
                mult *= 0.7;
                m2 = m2.max(1.0_f64.min(left));
            }
            plot.cut += m2;
            let grain = m2 * crop.yield_kg_m2 * mult;
            let finished = plot.cut >= plot.sown * area - 1e-9;
            if finished {
                plot.clear_crop();
                plot.tilled *= 0.3;
            }
            let owner = plot.owner;
            if crop.kind == "root" {
                cx.made_food(
                    &cid,
                    grain,
                    vec![format!("crop:{cid}")],
                    Vec::new(),
                    fresh(crop.food.as_deref()),
                );
            } else if grain > 0.0 {
                let id = store.next_id();
                store.lots.insert(
                    id,
                    Lot {
                        crop: cid.clone(),
                        grain_kg: grain,
                        place: place.clone(),
                        owner: owner.or(Some(cx.me())),
                    },
                );
                cx.made(
                    "sheaves",
                    grain * (1.0 + crop.straw),
                    &[("grain_kg", grain), ("lot", id as f64)],
                    vec![format!("crop:{cid}")],
                );
            }
            finished
        }
        _ => true,
    }
}

/// Run one step of a land act (s12 3.6.2 run_step).
pub fn run_step(fr: &LaFrame, f: &LaFacts, store: &mut LandStore, env: StepEnv) -> StepResult {
    let d = data();
    let me = f.actor.id;
    let r = match judge(fr, f, store) {
        Ok(r) => r,
        Err(e) => {
            let s = if e.attempted {
                e.seconds.min(env.seconds)
            } else {
                0.0
            };
            let effects = if s > 0.0 {
                vec![MatEffect::Time {
                    who: me,
                    seconds: s,
                }]
            } else {
                Vec::new()
            };
            return StepResult {
                ruling: None,
                refusal: Some(e),
                grade: None,
                units: 0.0,
                used_s: s,
                done: true,
                effects,
            };
        }
    };
    let Some(c) = d.classes.get(&r.class) else {
        return StepResult {
            ruling: None,
            refusal: Some(FamRefusal::new(LAND, "not_understood")),
            grade: None,
            units: 0.0,
            used_s: 0.0,
            done: true,
            effects: Vec::new(),
        };
    };
    // Fresh roll unless continuing the same class on the same patient.
    let mut proc = match store.procs.get(&me) {
        Some(p) if p.cls == r.class && p.patient == r.patient => p.clone(),
        _ => {
            let degree = r.check.as_ref().map(|cs| (env.roll)(cs, "a").value());
            LaProc {
                cls: r.class.clone(),
                patient: r.patient.clone(),
                degree,
                progress: 0.0,
                kill: None,
            }
        }
    };
    let (grade, gm) = grade_of(proc.degree.and_then(Degree::from_value));
    let rate = rate_per_h(c, &r, f);
    let (units, used, job_done) = if c.unit == "job" {
        let js = job_seconds(rate);
        let used = env.seconds.min((1.0 - proc.progress) * js).max(0.0);
        proc.progress += used / js;
        let done = proc.progress >= 1.0 - 1e-9;
        (if done { 1.0 } else { 0.0 }, used, done)
    } else {
        (units_in(rate, env.seconds) * gm, env.seconds, false)
    };
    // Hunt: a second roll to kill once the stalk succeeded.
    let mut kill = proc
        .kill
        .and_then(Degree::from_value)
        .map(|x| grade_of(Some(x)).0);
    if r.op == "hunt"
        && matches!(r.patient, LaRef::Creature(_))
        && matches!(grade, Grade::Good | Grade::Poor)
        && proc.kill.is_none()
    {
        if let Some(sk) = r
            .tool
            .as_ref()
            .and_then(|t| t.alt.skill.as_deref())
            .and_then(skill_of)
        {
            let mut cs = CheckSpec::new(sk, Difficulty::Average);
            cs.modifier = if proc.degree.is_some_and(|x| x >= 2) {
                20
            } else {
                0
            };
            cs.tool = Some(ToolBonus {
                for_skills: vec![sk],
                quality: r.quality.clamp(-25.0, 25.0) as i8,
            });
            let k = (env.roll)(&cs, "kill");
            proc.kill = Some(k.value());
            kill = Some(grade_of(Some(k)).0);
        }
    }
    let mut cx = Ctx {
        f,
        r: &r,
        grade,
        units,
        kill,
        dice: env.dice,
        e: Vec::new(),
    };
    let finished = if c.unit == "job" && !job_done {
        false
    } else {
        op(&mut cx, store, env.seconds)
    };
    let ends = finished
        || (matches!(grade, Grade::Fail | Grade::Spoil | Grade::Harm) && c.unit != "job")
        || (c.unit == "job" && job_done);
    // Game whose hunt is over is not met again under this id.
    if ends && r.op == "hunt" {
        if let LaRef::Creature(id) = &r.patient {
            if f.creature(id).is_some_and(|x| x.game) {
                store.herd.remove(id);
            }
        }
    }
    let mut effects = vec![MatEffect::Time {
        who: me,
        seconds: used,
    }];
    if used > 0.0 {
        store.mark_seen(me, &f.place.id, f.day);
    }
    let (_, kcal) = met_kcal(c, &r, f.actor.kg, used);
    effects.push(MatEffect::Need {
        who: EntityId::Actor(me),
        need: NeedKind::Kcal,
        delta: -kcal,
    });
    effects.append(&mut cx.e);
    if grade == Grade::Harm {
        if let Some(h) = &c.harm {
            effects.push(MatEffect::Wound {
                who: EntityId::Actor(me),
                kind: h.key.clone(),
                part: h.part.clone(),
                sev: h.sev,
                cause: r.class.clone(),
            });
        }
    }
    if used > 0.0 {
        for t in &c.traces {
            let by = f
                .actor
                .sp
                .clone()
                .unwrap_or_else(|| ent_key(&EntityId::Actor(me)));
            let (life, sense) =
                tick::add_trace(store, &f.place, t, &by, f.now_min as f64 / 60.0, 1.0);
            effects.push(MatEffect::Trace {
                place: Some(f.place.id.clone()),
                kind: t.clone(),
                sense,
                fade_h: life,
                by: me,
            });
        }
    }
    if let Some(q) = &r.offence {
        effects.push(MatEffect::Qual(q.clone()));
    }
    if ends {
        store.procs.remove(&me);
    } else {
        effects.push(MatEffect::Process {
            left_s: if c.unit == "job" {
                (1.0 - proc.progress).max(0.0) * job_seconds(rate)
            } else {
                0.0
            },
            attend: true,
            then: Vec::new(),
        });
        store.procs.insert(me, proc);
    }
    StepResult {
        ruling: Some(r),
        refusal: None,
        grade: Some(grade),
        units,
        used_s: used,
        done: ends,
        effects,
    }
}

fn op(cx: &mut Ctx, store: &mut LandStore, seconds: f64) -> bool {
    let d = data();
    let f = cx.f;
    let r = cx.r;
    let now = f.now_min;
    let patient = r.patient.clone();
    match (r.op.as_str(), &patient) {
        ("till" | "sow" | "weed" | "water" | "reap", LaRef::Plot(p)) => plot_ops(cx, store, p),
        ("thresh", LaRef::Lot(k)) => {
            let Some(lot) = store.lots.get(k).cloned() else {
                return true;
            };
            // The lot says what grain is in the sheaves; the grain itself comes out of the sheaves at hand, and
            // no more of it than they hold.
            let Some(sheaves) = sheaves_at_hand(f) else {
                return true;
            };
            let straw = d.crops.crops.get(&lot.crop).map_or(1.0, |c| c.straw);
            let kg = cx.units.min(lot.grain_kg).min(sheaves.kg / (1.0 + straw));
            let used = kg * (1.0 + straw);
            let out = if cx.grade == Grade::Spoil {
                kg * 0.7
            } else {
                kg
            };
            let grain = d.crops.crops.get(&lot.crop).and_then(|c| c.food.as_deref());
            cx.made_food(
                &lot.crop,
                out,
                vec![format!("crop:{}", lot.crop)],
                vec![sheaves.id.clone()],
                fresh(grain),
            );
            cx.made_from(
                "straw",
                kg * straw,
                &[],
                Vec::new(),
                vec![sheaves.id.clone()],
            );
            cx.consume(&sheaves.id, used);
            let left = lot.grain_kg - kg;
            if left <= 1e-9 {
                store.lots.remove(k);
            } else if let Some(l) = store.lots.get_mut(k) {
                l.grain_kg = left;
            }
            left <= 1e-9 || sheaves.kg - used <= 1e-9
        }
        ("fell", LaRef::Tree(p, i)) => {
            let t = &d.forage.trees;
            let dm = f
                .place
                .biome
                .as_ref()
                .and_then(|b| t.biomes.get(b))
                .copied()
                .unwrap_or(0.3);
            let need = std::f64::consts::PI * (dm * 50.0) * (dm * 50.0);
            let stand = store.trees.entry(p.clone()).or_default();
            let cut = stand.cuts.entry(*i).or_insert(0.0);
            *cut += cx.units;
            if *cut < need {
                return false;
            }
            stand.cuts.remove(i);
            stand.felled += 1;
            let h = (t.height_m_per_d * dm).min(35.0);
            let kg = t.wood_kg_m3 * std::f64::consts::PI * (dm / 2.0) * (dm / 2.0) * h * 0.5;
            cx.made(
                "log",
                kg * (1.0 - t.branch_share),
                &[("d_m", dm)],
                Vec::new(),
            );
            cx.made("brushwood", kg * t.branch_share, &[], Vec::new());
            cx.event("land_fell", Some(p.clone()), 3);
            true
        }
        ("gather", LaRef::Forage(p, kind)) => {
            let Some(k) = d.forage.kinds.get(kind) else {
                return true;
            };
            let cap = k.kg_h * 10.0 * f.place.richness;
            let key = (p.clone(), kind.clone());
            let taken = store
                .forage
                .get(&key)
                .filter(|(day, _)| *day == f.day)
                .map_or(0.0, |x| x.1);
            let mut kg = cx.units.min((cap - taken).max(0.0));
            if cx.grade == Grade::Spoil {
                kg = kg.max((cx.units * 0.5 + 0.1).min(cap));
            }
            store.forage.insert(key, (f.day, taken + kg));
            let poisonous = k.risk > 0.0
                && (cx.grade == Grade::Spoil
                    || cx
                        .dice
                        .unit("gather:risk")
                        .is_some_and(|u| u < k.risk * 0.2));
            let food = fresh(k.food.as_deref()).map(|s| FoodState { poisonous, ..s });
            cx.made_food(kind, kg, Vec::new(), Vec::new(), food);
            taken + kg >= cap - 1e-9
        }
        ("hunt", LaRef::Tracks(_)) => {
            let found: Vec<String> = store
                .traces
                .get(&f.place.id)
                .map(|v| {
                    v.iter()
                        .filter(|t| t.kind.starts_with("prints") || t.kind == "hooves")
                        .map(|t| t.by.clone())
                        .collect()
                })
                .unwrap_or_default();
            if !cx.bad() {
                for by in found {
                    cx.e.push(MatEffect::Perceived {
                        who: cx.me(),
                        channel: Sense::Sight,
                        tag: format!("tracks:{by}"),
                        thing: None,
                    });
                }
            }
            true
        }
        ("hunt", LaRef::Creature(id)) => {
            let rec = store.herd.entry(id.clone()).or_default();
            match cx.grade {
                Grade::Fail | Grade::Spoil => {
                    rec.fled = true;
                    rec.aware = true;
                    cx.creature(id, "fled", "aware");
                    return true;
                }
                Grade::Harm => {
                    rec.fled = true;
                    let sp = f.creature(id).and_then(|c| d.beasts.species.get(&c.sp));
                    if sp.is_some_and(|s| s.bite) {
                        cx.wound("bite", "arm", 2);
                    } else {
                        cx.wound("gore", "leg", 2);
                    }
                    return true;
                }
                _ => {}
            }
            match cx.kill {
                None => {
                    rec.stalked_by = Some(cx.me());
                    cx.creature(id, "stalked_by", &ent_key(&EntityId::Actor(cx.me())));
                    false
                }
                Some(Grade::Good) => {
                    rec.dead = true;
                    let cr = f.creature(id);
                    let kg = cr.map_or(30.0, |c| c.kg);
                    let sp = cr.map_or_else(|| "ungulate".to_string(), |c| c.sp.clone());
                    if cr.is_some_and(|c| c.game) {
                        store.take_game(&f.place.id, &sp, 1.0);
                    }
                    let cid = store.next_id();
                    store.carcass.insert(
                        cid,
                        Carcass {
                            sp,
                            kg,
                            place: f.place.id.clone(),
                            owner: Some(cx.me()),
                            done_kg: 0.0,
                            butchered: false,
                            day: f.day,
                            from: Some(id.clone()),
                        },
                    );
                    cx.creature(id, "dead", "hunt");
                    let (life, sense) = tick::add_trace(
                        store,
                        &f.place,
                        "blood",
                        &ent_key(id),
                        now as f64 / 60.0,
                        1.0,
                    );
                    cx.e.push(MatEffect::Trace {
                        place: Some(f.place.id.clone()),
                        kind: "blood".into(),
                        sense,
                        fade_h: life,
                        by: cx.me(),
                    });
                    cx.event("land_kill", Some(id.clone()), 2);
                    true
                }
                Some(Grade::Poor) => {
                    rec.hurt = true;
                    rec.fled = true;
                    cx.creature(id, "hurt", "fled");
                    true
                }
                Some(_) => {
                    rec.fled = true;
                    cx.creature(id, "fled", "");
                    true
                }
            }
        }
        ("trap_set", _) => {
            if cx.bad() && cx.grade != Grade::Harm {
                return true;
            }
            let q = match cx.grade {
                Grade::Good => 1.0,
                Grade::Poor => 0.6,
                _ => 0.5,
            };
            let kind = r
                .tool
                .as_ref()
                .and_then(|t| t.alt.trap.clone())
                .unwrap_or_else(|| "snare".into());
            let item = r
                .tool
                .as_ref()
                .and_then(|t| t.item.clone())
                .filter(|_| kind != "pit");
            let id = store.next_id();
            store.traps.insert(
                id,
                Trap {
                    kind: kind.clone(),
                    place: f.place.id.clone(),
                    owner: Some(cx.me()),
                    quality: q,
                    day: f.day,
                    caught: None,
                    item: item.clone(),
                },
            );
            if let Some(i) = item {
                cx.e.push(MatEffect::Consumed {
                    thing: i,
                    kg: None,
                    count: Some(1),
                });
            }
            cx.e.push(MatEffect::State {
                entity: f.place.id.clone(),
                key: format!("trap:{id}"),
                value: kind,
            });
            true
        }
        ("trap_check", LaRef::Trap(k)) => {
            if cx.grade == Grade::Harm {
                cx.wound("bite", "hand", 1);
            }
            let Some(t) = store.traps.get_mut(k) else {
                return true;
            };
            let Some((sp, days)) = t.caught.take() else {
                return true;
            };
            let owner = t.owner;
            let ref_kg = d.beasts.species[&sp].kg;
            let eaten = days >= d.beasts.trap.eaten_days;
            let id = store.next_id();
            // A fresh carcass entity: the caught game never existed as a perceived creature (s12 7).
            store.carcass.insert(
                id,
                Carcass {
                    sp: sp.clone(),
                    kg: if eaten { ref_kg * 0.2 } else { ref_kg },
                    place: f.place.id.clone(),
                    owner: owner.or(Some(cx.me())),
                    done_kg: 0.0,
                    butchered: eaten,
                    day: f.day,
                    from: None,
                },
            );
            cx.e.push(MatEffect::State {
                entity: f.place.id.clone(),
                key: format!("carcass:{id}"),
                value: sp,
            });
            true
        }
        ("fish", LaRef::Water(_)) => {
            let fr = &d.beasts.fish;
            let gear = r
                .tool
                .as_ref()
                .and_then(|t| t.alt.gear.clone())
                .unwrap_or_else(|| "hands".into());
            let hours = seconds / 3600.0;
            let dens = store.density_now(&f.place.id, "fish", f.place.fish_density);
            let mut exp =
                fr.per_h.get(&gear).copied().unwrap_or(0.05) * hours * (dens / fr.ref_density);
            if f.place.t_c < fr.cold_c {
                exp *= 0.5;
            }
            if (5.0..=2000.0).contains(&f.place.lux) {
                exp *= 1.5;
            }
            exp *= match cx.grade {
                Grade::Good => 1.0,
                Grade::Poor => 0.8,
                Grade::Fail => 0.3,
                _ => 0.0,
            };
            // s12 7: the fractional fish is always rolled.
            let whole = exp.floor();
            let frac = exp - whole;
            let extra = f64::from(u8::from(
                cx.dice.unit("fish:frac").is_some_and(|u| u < frac),
            ));
            // No more than swim here.
            let n = (whole + extra).min((dens * GAME_AREA_KM2).floor());
            if n > 0.0 {
                cx.lay(
                    "fish",
                    n * fr.fish_kg,
                    &[("count", n)],
                    Vec::new(),
                    Vec::new(),
                    fresh(Some("fish")),
                );
                store.take_game(&f.place.id, "fish", n);
            }
            false
        }
        ("herd" | "graze", _) => {
            let members: Vec<EntityId> = match &patient {
                LaRef::Herd(v) => v.clone(),
                _ => match f.actor.id {
                    ActorId::Creature(_) => vec![EntityId::Actor(f.actor.id)],
                    ActorId::Person(_) => Vec::new(),
                },
            };
            let hours = seconds / 3600.0;
            for m in &members {
                store.herd.entry(m.clone()).or_default().full_min =
                    Some(now + (hours * 120.0) as i64);
            }
            if cx.grade == Grade::Spoil {
                if let Some(last) = members.last() {
                    store.herd.entry(last.clone()).or_default().fled = true;
                    cx.creature(last, "fled", "");
                }
            }
            false
        }
        ("milk", LaRef::Creature(id)) => {
            let Some(cr) = f.creature(id) else {
                return true;
            };
            let sp = d.beasts.species.get(&cr.sp);
            let rec = store.herd.entry(id.clone()).or_default();
            let hrs = rec.last_milk_min.map_or(12.0, |m| (now - m) as f64 / 60.0);
            // The yield is that of 24 h of the animal's body, whatever the day of the planet.
            let mut kg = sp.map_or(0.0, |s| s.milk_kg_per_kg_day) * cr.kg * (hrs / 24.0).min(1.0);
            if let Some(cap) = r
                .tool
                .as_ref()
                .and_then(|t| t.item.as_ref())
                .and_then(|i| f.item(i))
                .and_then(LaItem::cap_l)
            {
                kg = kg.min(cap);
            }
            kg *= match cx.grade {
                Grade::Good | Grade::Poor => 1.0,
                Grade::Fail => 0.2,
                _ => 0.0,
            };
            rec.last_milk_min = Some(now);
            if kg > 0.05 {
                let mut m = MadeThing::new("milk", kg);
                m.food = Some(crate::food::new_state("milk", &[], 0.0));
                m.at = r.tool.as_ref().and_then(|t| t.item.clone());
                m.owner = rec.owner.or(Some(cx.me()));
                m.from = vec![id.clone()];
                cx.e.push(MatEffect::Made(m));
            }
            cx.e.push(MatEffect::Num {
                entity: id.clone(),
                key: "last_milk_min".into(),
                value: now as f64,
            });
            true
        }
        ("shear", LaRef::Creature(id)) => {
            if cx.grade == Grade::Fail {
                return true;
            }
            let Some(cr) = f.creature(id) else {
                return true;
            };
            let wool = d
                .beasts
                .species
                .get(&cr.sp)
                .map_or(0.0, |s| s.wool_kg_per_kg)
                * cr.kg;
            let got = wool
                * if matches!(cx.grade, Grade::Poor | Grade::Spoil) {
                    0.6
                } else {
                    1.0
                };
            let rec = store.herd.entry(id.clone()).or_default();
            if cx.grade == Grade::Spoil {
                rec.hurt = true;
                cx.creature(id, "hurt", "shear");
            }
            rec.wool_day = Some(f.day);
            cx.made("wool", got, &[], Vec::new());
            true
        }
        ("slaughter", LaRef::Creature(id)) => {
            let Some(cr) = f.creature(id) else {
                return true;
            };
            match cx.grade {
                Grade::Good | Grade::Poor => {
                    let owner = store.rec(id).owner.or(cr.owner).or(Some(cx.me()));
                    store.herd.remove(id);
                    store.herd.insert(
                        id.clone(),
                        HerdRec {
                            dead: true,
                            owner,
                            ..HerdRec::default()
                        },
                    );
                    let cid = store.next_id();
                    store.carcass.insert(
                        cid,
                        Carcass {
                            sp: cr.sp.clone(),
                            kg: cr.kg,
                            place: f.place.id.clone(),
                            owner,
                            done_kg: 0.0,
                            butchered: false,
                            day: f.day,
                            from: Some(id.clone()),
                        },
                    );
                    cx.creature(id, "dead", "slaughter");
                    cx.event("land_kill", Some(id.clone()), 2);
                }
                Grade::Fail => {}
                _ => {
                    let rec = store.herd.entry(id.clone()).or_default();
                    rec.hurt = true;
                    rec.restrained = false;
                    if !rec.tamed {
                        rec.fled = true;
                    }
                    cx.creature(id, "hurt", "slaughter");
                }
            }
            true
        }
        ("butcher", LaRef::Carcass(k)) => {
            let Some(cc) = store.carcass.get_mut(k) else {
                return true;
            };
            cc.done_kg += cx.units;
            if cc.done_kg < cc.kg {
                return false;
            }
            cc.butchered = true;
            let kg = cc.kg;
            let sh = &d.beasts.carcass;
            let spoil = cx.grade == Grade::Spoil;
            let meat = kg * sh.meat * if spoil { 0.8 } else { 1.0 };
            let hide = kg * sh.hide * if spoil { 0.5 } else { 1.0 };
            let offal = kg * sh.offal;
            for (spec, x, tags) in [
                ("meat", meat, Vec::new()),
                (
                    "hide",
                    hide,
                    if spoil {
                        vec!["torn".to_string()]
                    } else {
                        Vec::new()
                    },
                ),
                ("offal", offal, Vec::new()),
            ] {
                if x > 0.01 {
                    let mut m = MadeThing::new(spec, x);
                    if spec != "hide" {
                        m.food = Some(crate::food::new_state("meat", &[], 0.0));
                    }
                    m.tags = tags;
                    m.owner = cc.owner.or(Some(f.actor.id));
                    m.at = Some(f.place.id.clone());
                    cx.e.push(MatEffect::Made(m));
                }
            }
            true
        }
        ("tame", LaRef::Creature(id)) => {
            let Some(cr) = f.creature(id) else {
                return true;
            };
            let sessions = f64::from(
                d.beasts
                    .species
                    .get(&cr.sp)
                    .map_or(10, |s| s.tame_sessions)
                    .max(1),
            );
            let mut step = match cx.grade {
                Grade::Good => 1.0,
                Grade::Poor => 0.5,
                Grade::Fail => 0.0,
                _ => -0.5,
            } / sessions;
            if step > 0.0 && r.material.is_some() {
                step *= 1.5;
            }
            let rec = store.herd.entry(id.clone()).or_default();
            rec.tame = (rec.tame + step).clamp(0.0, 1.0);
            if rec.tame >= 1.0 - 1e-9 {
                rec.tame = 1.0;
                rec.tamed = true;
                rec.owner = rec.owner.or(cr.owner).or(Some(f.actor.id));
                cx.creature(id, "tamed", &ent_key(&EntityId::Actor(f.actor.id)));
            }
            if cx.grade == Grade::Spoil {
                rec.fled = true;
                cx.creature(id, "fled", "");
            }
            let tame = rec.tame;
            if let Some(m) = r.material.as_ref().and_then(|m| f.item(m)) {
                let id2 = m.id.clone();
                cx.consume(&id2, m.kg.min(0.3));
            }
            cx.e.push(MatEffect::Num {
                entity: id.clone(),
                key: "tame".into(),
                value: tame,
            });
            true
        }
        ("harness" | "unharness", LaRef::Creature(id)) => {
            let on = r.op == "harness";
            if matches!(cx.grade, Grade::Good | Grade::Poor) || (!on && cx.grade == Grade::Spoil) {
                store.herd.entry(id.clone()).or_default().harnessed = on;
                cx.creature(id, "harnessed", if on { "true" } else { "false" });
            }
            true
        }
        ("treat", LaRef::Creature(id)) => {
            let rec = store.herd.entry(id.clone()).or_default();
            match cx.grade {
                Grade::Good => rec.hurt = false,
                Grade::Poor => rec.healing = true,
                Grade::Spoil => rec.hurt = true,
                _ => {}
            }
            if matches!(cx.grade, Grade::Good | Grade::Poor | Grade::Spoil) {
                if let Some(i) = r.tool.as_ref().and_then(|t| t.item.clone()) {
                    cx.e.push(MatEffect::Consumed {
                        thing: i,
                        kg: None,
                        count: Some(1),
                    });
                }
            }
            true
        }
        ("feed", LaRef::Creature(id)) => {
            let Some(cr) = f.creature(id) else {
                return true;
            };
            let feed = r.material.as_ref().and_then(|m| f.item(m));
            let portion = feed
                .map_or(0.0, |m| m.kg)
                .min(0.02 * if cr.kg > 0.0 { cr.kg } else { 50.0 });
            let sessions = f64::from(
                d.beasts
                    .species
                    .get(&cr.sp)
                    .map_or(10, |s| s.tame_sessions)
                    .max(1),
            );
            let rec = store.herd.entry(id.clone()).or_default();
            rec.full_min = Some(now + 720);
            if !rec.tamed {
                rec.tame = (rec.tame + 0.25 / sessions).min(1.0);
            }
            if let Some(m) = feed {
                let mid = m.id.clone();
                cx.consume(&mid, portion);
            }
            true
        }
        ("lead", LaRef::Creature(id)) => {
            let rec = store.herd.entry(id.clone()).or_default();
            match cx.grade {
                Grade::Good | Grade::Poor => {
                    rec.follow = Some(EntityId::Actor(f.actor.id));
                    cx.creature(id, "follow", &ent_key(&EntityId::Actor(f.actor.id)));
                    false
                }
                Grade::Spoil => {
                    rec.fled = true;
                    rec.follow = None;
                    cx.creature(id, "fled", "");
                    true
                }
                _ => {
                    rec.follow = None;
                    true
                }
            }
        }
        ("guard", _) => {
            let persons: Vec<EntityId> = f
                .persons
                .iter()
                .filter(|(_, dist)| *dist <= 30.0)
                .map(|(p, _)| p.clone())
                .collect();
            for p in persons {
                cx.event("land_guard", Some(p), 2);
            }
            let creatures: Vec<EntityId> = f
                .creatures
                .iter()
                .filter(|c| c.dist_m <= 30.0 && c.alive)
                .map(|c| c.id.clone())
                .collect();
            for c in creatures {
                cx.event("land_guard", Some(c), 2);
            }
            false
        }
        ("dig" | "mark" | "groom_beast" | "nest" | "display", _) => true,
        _ => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use we_core::id::{ItemId, PersonId, PlaceId};

    const LOT: u64 = 1;

    /// One hour with a flail on a lot of 100 kg of wheat (more than an hour can thresh), with these sheaves
    /// lying near.
    fn thresh(sheaves: Option<LaItem>) -> (StepResult, LandStore) {
        let me = ActorId::Person(PersonId(1));
        let field = EntityId::Place(PlaceId(7));
        let mut store = LandStore::default();
        store.lots.insert(
            LOT,
            Lot {
                crop: "wheat".into(),
                grain_kg: 100.0,
                place: field.clone(),
                owner: Some(me),
            },
        );
        let mut f = LaFacts::new(LaActor::human(me), LaPlace::field(field));
        f.held
            .push(LaItem::new(EntityId::Item(ItemId(1)), "flail", 1.8));
        f.near.extend(sheaves);
        let mut roll = |_: &CheckSpec, _: &str| Degree::Great;
        let r = run_step(
            &LaFrame::new("thresh").on(LaRef::Lot(LOT)),
            &f,
            &mut store,
            StepEnv {
                seconds: 3600.0,
                dice: &NoDice,
                roll: &mut roll,
            },
        );
        (r, store)
    }

    fn sheaves(kg: f64) -> LaItem {
        let mut i = LaItem::new(EntityId::Item(ItemId(2)), "sheaves", kg);
        i.in_hand = false;
        i
    }

    fn made(r: &StepResult) -> Vec<&MadeThing> {
        r.effects
            .iter()
            .filter_map(|e| {
                if let MatEffect::Made(m) = e {
                    Some(m)
                } else {
                    None
                }
            })
            .collect()
    }

    fn consumed(r: &StepResult) -> Vec<(&EntityId, f64)> {
        r.effects
            .iter()
            .filter_map(|e| {
                if let MatEffect::Consumed {
                    thing,
                    kg: Some(kg),
                    ..
                } = e
                {
                    Some((thing, *kg))
                } else {
                    None
                }
            })
            .collect()
    }

    /// s12 3.6.2: threshing uses the sheaves up. The record of the lot alone is nothing to thresh.
    #[test]
    fn a_lot_without_its_sheaves_gives_no_grain() {
        for none in [None, Some(sheaves(0.0))] {
            let (r, store) = thresh(none);
            assert_eq!(
                r.refusal.as_ref().map(|e| e.code.as_str()),
                Some("no_patient")
            );
            assert!(made(&r).is_empty() && consumed(&r).is_empty(), "{r:?}");
            assert!(r.done);
            assert_eq!(store.lots[&LOT].grain_kg, 100.0);
        }
    }

    /// What is made weighs what the sheaves lose, and names them, so that it is not made when they are gone by
    /// the end of the work. Sheaves with less grain than the hour could thresh give what they have and end it.
    #[test]
    fn grain_and_straw_come_out_of_the_sheaves_at_hand() {
        let id = EntityId::Item(ItemId(2));
        for (kg, all) in [(230.0, false), (4.6, true)] {
            let (r, store) = thresh(Some(sheaves(kg)));
            let things = made(&r);
            assert_eq!(
                things.iter().map(|m| m.spec.as_str()).collect::<Vec<_>>(),
                ["wheat", "straw"]
            );
            assert!(things.iter().all(|m| m.from == [id.clone()]), "{things:?}");
            let [(thing, used)] = consumed(&r)[..] else {
                panic!("{r:?}")
            };
            assert_eq!(thing, &id);
            assert!(
                (things.iter().map(|m| m.kg).sum::<f64>() - used).abs() < 1e-9,
                "{r:?}"
            );
            assert!((100.0 - store.lots[&LOT].grain_kg - things[0].kg).abs() < 1e-9);
            assert_eq!((r.done, (used - kg).abs() < 1e-9), (all, all), "{r:?}");
        }
    }
}
