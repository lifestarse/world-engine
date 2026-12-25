//! Daily tick, traces, the beast chooser and the offer (s12 3.6.2).

use super::*;
use we_core::rng::Stream;

/// Weather of one place for one day.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DayWeather {
    pub t_c: f64,
    pub rain_mm: f64,
    /// Species class -> animals per km2.
    pub density: BTreeMap<String, f64>,
}

/// Life of a trace kind under the place's weather (hours) and the sense that finds it.
///
/// # Panics
/// On a kind without a valid row, as 'data()' does: 'LaData::parse' refuses such tables.
#[allow(clippy::panic)]
pub fn trace_life(kind: &str, place: &LaPlace) -> (f64, Sense) {
    let d = data();
    let (k, sense) = match d.trace_row(kind) {
        Ok(row) => row,
        Err(e) => panic!("embedded land tables are invalid: {e}"),
    };
    let w = &d.traces.weather;
    let mut h = k.hours;
    if place.rain_mm > w.rain_mm_h {
        h *= k.rain;
    }
    if place.snow_mm > w.snow_mm_h {
        h *= k.snow;
    }
    if place.surface.as_deref() == Some("mud") {
        h *= k.mud;
    }
    (h, sense)
}

/// add_trace: refresh the same kind and maker (t = now, strength = min(1, s + 0.5 * new)). Returns the life
/// (h) and the sense of the kind.
pub fn add_trace(store: &mut LandStore, place: &LaPlace, kind: &str, by: &str, now_h: f64, s: f64) -> (f64, Sense) {
    let (life, sense) = trace_life(kind, place);
    let v = store.traces.entry(place.id.clone()).or_default();
    match v.iter_mut().find(|t| t.kind == kind && t.by == by) {
        Some(t) => {
            let cur = strength(t, now_h);
            t.t_h = now_h;
            t.strength = (cur + 0.5 * s).min(1.0);
            t.life_h = life;
        }
        None => v.push(LaTrace { kind: kind.into(), t_h: now_h, by: by.into(), strength: s.min(1.0), life_h: life }),
    }
    (life, sense)
}

/// strength(now) = s * (1 - age / life).
pub fn strength(t: &LaTrace, now_h: f64) -> f64 {
    let age = (now_h - t.t_h).max(0.0);
    (t.strength * (1.0 - age / t.life_h.max(1e-9))).max(0.0)
}

/// Traces still perceptible at a place (strength >= 0.02 at 'now_h'), oldest first.
pub fn traces_at<'a>(store: &'a LandStore, place: &EntityId, now_h: f64) -> Vec<&'a LaTrace> {
    store.traces.get(place).map(|v| v.iter().filter(|t| strength(t, now_h) >= 0.02).collect()).unwrap_or_default()
}

/// Drop traces below 0.02.
pub fn decay(store: &mut LandStore, now_h: f64) {
    for v in store.traces.values_mut() {
        v.retain(|t| strength(t, now_h) >= 0.02);
    }
    store.traces.retain(|_, v| !v.is_empty());
}

/// grow_plot for one day.
pub fn grow_plot(p: &mut Plot, w: &DayWeather) {
    let d = data();
    let wr = &d.crops.water;
    p.moisture = (p.moisture + w.rain_mm * wr.rain_per_mm - (w.t_c - wr.base_c).max(0.0) * wr.loss_per_c_day).clamp(0.0, 1.0);
    let Some(crop) = p.crop.as_ref().and_then(|c| d.crops.crops.get(c)) else {
        p.tilled = (p.tilled - d.crops.soil.revert_per_day).max(0.0);
        return;
    };
    if w.t_c > d.crops.weeds.base_c {
        p.weeds = (p.weeds + d.crops.weeds.per_day).min(1.0);
    }
    if w.t_c < crop.frost_c && p.sown > 0.0 && !p.ripe {
        p.loss = (p.loss + 0.5).min(1.0);
    }
    let dry = p.moisture < wr.dry;
    p.gdd += (w.t_c - crop.base_c).max(0.0) * if dry { 0.4 } else { 1.0 };
    if dry {
        p.loss = (p.loss + 0.01).min(1.0);
    }
    if p.gdd >= crop.gdd && p.sown > 0.0 {
        p.ripe = true;
    }
    p.watered = false;
}

/// trap_day: one day of a trap. Returns the species caught, if any.
pub fn trap_day(id: u64, t: &mut Trap, w: &DayWeather, tracks: &BTreeSet<String>, day_stream: Stream) -> Option<String> {
    if let Some((_, days)) = &mut t.caught {
        *days += 1;
        return None;
    }
    let tr = &data().beasts.trap;
    let mut best: Option<(f64, String)> = None;
    for (sp, s) in &data().beasts.species {
        if !s.trap.contains(&t.kind) {
            continue;
        }
        let dens = w.density.get(sp).copied().unwrap_or(0.0);
        let refd = tr.ref_density.get(sp).copied().unwrap_or(1.0).max(1e-9);
        let p = (tr.per_day.get(&t.kind).copied().unwrap_or(0.0) * t.quality * (dens / refd).min(3.0) * if tracks.contains(sp) { tr.tracks_mult } else { 1.0 }).min(0.9);
        if day_stream.unit(format!("trap:{id}:{sp}")) < p && best.as_ref().is_none_or(|(bp, _)| p > *bp) {
            best = Some((p, sp.clone()));
        }
    }
    let sp = best.map(|(_, s)| s)?;
    t.caught = Some((sp.clone(), 0));
    Some(sp)
}

/// daily(store, day, weather, seed): once per world day, places in sorted order. 'weather' is
/// asked once for every place the day reads (each plot, the place of each trap) before anything
/// changes; when one of them is unknown (None) the day does not run (the store, its last day
/// included, is left as it was) and the place is returned as Err.
pub fn daily(store: &mut LandStore, day: i64, weather: &dyn Fn(&EntityId) -> Option<DayWeather>, root: Stream, now_h: f64) -> Result<(), EntityId> {
    if store.last_day.is_some_and(|d| d >= day) {
        return Ok(());
    }
    let mut wx: BTreeMap<EntityId, DayWeather> = BTreeMap::new();
    for p in store.plots.keys().chain(store.traps.values().map(|t| &t.place)) {
        if !wx.contains_key(p) {
            wx.insert(p.clone(), weather(p).ok_or_else(|| p.clone())?);
        }
    }
    store.last_day = Some(day);
    let s = root.domain(DAY_DOMAIN).sub(day);
    for (p, w) in &wx {
        if let Some(plot) = store.plots.get_mut(p) {
            grow_plot(plot, w);
        }
    }
    let ids: Vec<u64> = store.traps.keys().copied().collect();
    for id in ids {
        let place = store.traps[&id].place.clone();
        let Some(w) = wx.get(&place) else { continue };
        let tracks: BTreeSet<String> = store.traces.get(&place).map(|v| v.iter().filter(|t| strength(t, now_h) > 0.1).map(|t| t.by.clone()).collect()).unwrap_or_default();
        if let Some(t) = store.traps.get_mut(&id) {
            trap_day(id, t, w, &tracks, s);
        }
    }
    decay(store, now_h);
    store.forage.retain(|_, (d, _)| *d >= day);
    Ok(())
}

/// beast_step / choose(facts, roll): the beast's own act this step, or None.
pub fn beast_step(f: &LaFacts, store: &LandStore, dice: &dyn Dice) -> Option<LaFrame> {
    let a = &f.actor;
    if a.human || !a.alive {
        return None;
    }
    let me = EntityId::Actor(a.id);
    let rec = store.rec(&me);
    if rec.dead || rec.follow.is_some() || rec.harnessed {
        return None;
    }
    let has = |b: &str| a.behave.iter().any(|x| x == b);
    let someone = f.persons.iter().any(|(_, d)| *d <= 30.0) || f.creatures.iter().any(|c| c.dist_m <= 30.0 && c.alive && c.id != me);
    let try_class = |cls: &str| -> Option<LaFrame> {
        let fr = LaFrame::new(cls);
        judge(&fr, f, store).is_ok().then_some(fr)
    };
    if someone && has("guard") && !rec.tamed {
        if let Some(fr) = try_class("guard") {
            return Some(fr);
        }
    }
    if a.hungry && a.diet.as_deref() == Some("graze") {
        if let Some(fr) = try_class("graze") {
            return Some(fr);
        }
    }
    if a.breeding {
        if has("display") && dice.unit("display").is_some_and(|u| u < 0.5) {
            if let Some(fr) = try_class("display") {
                return Some(fr);
            }
        }
        if has("nest") {
            if let Some(fr) = try_class("nest") {
                return Some(fr);
            }
        }
    }
    let idle: Vec<&str> = ["mark", "dig", "groom"].into_iter().filter(|b| has(b)).collect();
    if idle.is_empty() || dice.unit("idle").is_none_or(|u| u < 0.6) {
        return None;
    }
    let i = (dice.unit("which").unwrap_or(0.0) * idle.len() as f64) as usize;
    try_class(idle[i.min(idle.len() - 1)])
}

/// One land menu row.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LaOption {
    pub class: String,
    pub patient: LaRef,
    pub weight: i32,
}

fn base_weight(cls: &str) -> i32 {
    match cls {
        "reap" => 6,
        "milk" | "check_trap" | "butcher" => 5,
        "thresh" | "feed_beast" | "treat_beast" | "sow" => 4,
        "plant" | "plow" | "weed" | "water" | "harness" | "herd" | "fish" | "gather" | "hunt" => 3,
        "set_trap" | "fell" | "tame" | "shear" | "lead" => 2,
        _ => 1,
    }
}

/// offer(facts, store): every human class with a judged-ok candidate patient, weighted, sorted.
pub fn offer(f: &LaFacts, store: &LandStore) -> Vec<LaOption> {
    let mut out = Vec::new();
    let proc = store.procs.get(&f.actor.id);
    for (cls, c) in &data().classes {
        if c.actor != "human" {
            continue;
        }
        let mut cands: Vec<LaRef> = Vec::new();
        if c.patient.iter().any(|k| k == "creature") {
            let mut v: Vec<&LaCreature> = f.creatures.iter().collect();
            v.sort_by(|a, b| a.id.cmp(&b.id));
            cands.extend(v.into_iter().map(|cr| LaRef::Creature(cr.id.clone())));
        }
        cands.extend(default_patient(c, f, store));
        let Some(p) = cands.into_iter().find(|p| judge(&LaFrame::new(cls).on(p.clone()), f, store).is_ok()) else { continue };
        let mut w = base_weight(cls);
        if proc.is_some_and(|x| &x.cls == cls && x.patient == p) {
            w += 10;
        }
        if f.actor.hungry && ["gather", "fish", "hunt", "milk", "check_trap"].contains(&cls.as_str()) {
            w += 3;
        }
        out.push(LaOption { class: cls.clone(), patient: p, weight: w });
    }
    out.sort_by(|a, b| b.weight.cmp(&a.weight).then_with(|| a.class.cmp(&b.class)));
    out
}
