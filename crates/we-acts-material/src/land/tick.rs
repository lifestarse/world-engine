//! Daily tick, traces, the beast chooser and the offer (s12 3.6.2).

use super::*;
use we_core::rng::Stream;
use we_core::time::STD_DAY_MINUTES;

/// Weather of one place for one day.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DayWeather {
    pub t_c: f64,
    /// Water that reached the soil: rain and melt, mm.
    pub rain_mm: f64,
    /// The snow lying at the end of the day.
    pub snow: SnowPack,
    /// Sunlight on the ground through the day, MJ/m2.
    pub sun_mj_m2: f64,
    /// Heat the ground gets from the sky less what it gives to it, MJ/m2.
    pub sky_mj_m2: f64,
    /// Species class -> how thick it stands before what was taken, and how it fills a gap.
    pub density: BTreeMap<String, WildStock>,
}

impl From<we_acts::DayWeatherView> for DayWeather {
    fn from(w: we_acts::DayWeatherView) -> DayWeather {
        DayWeather {
            t_c: w.t_c,
            rain_mm: w.rain_mm,
            snow: w.snow,
            sun_mj_m2: w.sun_mj_m2,
            sky_mj_m2: w.sky_mj_m2,
            density: w.density,
        }
    }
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
pub fn add_trace(
    store: &mut LandStore,
    place: &LaPlace,
    kind: &str,
    by: &str,
    now_h: f64,
    s: f64,
) -> (f64, Sense) {
    let (life, sense) = trace_life(kind, place);
    let v = store.traces.entry(place.id.clone()).or_default();
    match v.iter_mut().find(|t| t.kind == kind && t.by == by) {
        Some(t) => {
            let cur = strength(t, now_h);
            t.t_h = now_h;
            t.strength = (cur + 0.5 * s).min(1.0);
            t.life_h = life;
        }
        None => v.push(LaTrace {
            kind: kind.into(),
            t_h: now_h,
            by: by.into(),
            strength: s.min(1.0),
            life_h: life,
        }),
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
    store
        .traces
        .get(place)
        .map(|v| v.iter().filter(|t| strength(t, now_h) >= 0.02).collect())
        .unwrap_or_default()
}

/// Drop traces below 0.02.
pub fn decay(store: &mut LandStore, now_h: f64) {
    for v in store.traces.values_mut() {
        v.retain(|t| strength(t, now_h) >= 0.02);
    }
    store.traces.retain(|_, v| !v.is_empty());
}

/// Share of the grass and the sprouts on a spot that one foot on it kills \[A\]: half of a sward is gone after some thirty
/// passes (Cole 1995).
const FOOT_KILLS: f64 = 0.02;

/// grow_plot for one day: the ground and all that grows on it, then the age of the crop.
pub fn grow_plot(p: &mut Plot, w: &DayWeather) {
    if p.trodden > 0.0 {
        p.ground
            .pull(1.0 - we_core::math::exp(-FOOT_KILLS * p.trodden));
    }
    p.snow = w.snow;
    let crop = p.crop_row().filter(|_| p.sown > 0.0);
    let day = GroundDay {
        t_c: w.t_c,
        rain_mm: w.rain_mm,
        // Under snow nothing sees the sun.
        sun_mj_m2: if w.snow.swe_mm > 0.0 {
            0.0
        } else {
            w.sun_mj_m2
        },
        sky_mj_m2: w.sky_mj_m2,
        tilled: p.tilled,
    };
    let ripe = p.ripe;
    p.ground
        .day(&day, crop.as_ref().map(|crop| Standing { crop, ripe }));
    let Some(crop) = crop else {
        p.tilled = (p.tilled - data().crops.soil.revert_per_day).max(0.0);
        return;
    };
    if w.t_c < crop.frost_c && !p.ripe {
        p.lose_crop(0.5);
    }
    p.gdd += (w.t_c - crop.base_c).max(0.0);
    p.ripe |= p.gdd >= crop.gdd;
    p.watered = false;
    // Nobody reaped it: it fell and rotted, and the field lies open to what grows by itself.
    if p.ripe && p.ground.crop.leaf.c < GONE_C {
        p.clear_crop();
    }
}

/// \[A\] Less than this is left of a crop that nobody reaped, g of carbon on a m2: no crop.
const GONE_C: f64 = 1.0;
/// \[A\] Trees with less wood than this fall under the hoe, kg/m2; those that must be felled are so high, m.
const BRUSH_KG_M2: f64 = 0.1;
const FELLED_M: f64 = 15.0;

/// \[NEW\] Hands fell the trees of a plot for as long as they last: the way to every field, and to one that was left and grew
/// over. What falls lies there and is burnt when it is dry and all trees are down: its ash feeds the first crops. Gives the seconds left.
fn clear_trees(p: &mut Plot, seconds: f64) -> f64 {
    let s_m2 = fell_s_m2(p);
    if s_m2 > 0.0 {
        let area = p.area_m2.max(1.0);
        let m2 = (seconds / s_m2).min(area);
        p.ground.fell_trees(m2 / area);
        return seconds - m2 * s_m2;
    }
    if p.ground.dead_wood.c > 0.0 && p.tilled <= 0.0 && p.ground.catches() {
        p.ground.burn(false, 1.0);
    }
    seconds
}

/// Seconds a square metre of a plot takes to fell; 0 = the hoe is enough.
fn fell_s_m2(p: &Plot) -> f64 {
    let kg_m2 = p.trunks_kg_m2();
    if kg_m2 <= BRUSH_KG_M2 {
        return 0.0;
    }
    let (dm, kg) = a_tree(FELLED_M);
    let cut_cm2 = std::f64::consts::PI * (dm * 50.0) * (dm * 50.0);
    let chops = data().forage.trees.cm2_h.get("chop");
    3600.0 * cut_cm2 / chops.copied().unwrap_or(1.0) / kg * kg_m2
}

/// \[NEW\] Hands take more ground out of the open country into a field on which nothing stands, no more than `most` m2: as much
/// as they can fell and hoe in so many seconds. The felling is done now, and the trees are burnt where they lie when they are
/// dry; the hoeing waits for the sowing. Gives the m2 and the seconds left.
pub fn widen_field(field: &mut Plot, country: &mut Plot, most: f64, seconds: f64) -> (f64, f64) {
    let fells = fell_s_m2(country);
    let m2 = (seconds / (fells + s_per_unit("plow", "hoe"))).min(most);
    if field.crop.is_some() || !(m2 > 0.0) {
        return (0.0, seconds);
    }
    let mut strip = country.cut_off(m2);
    clear_trees(&mut strip, fells * m2 * (1.0 + 1e-9));
    clear_trees(&mut strip, 0.0);
    field.join(&strip);
    (m2, seconds - fells * m2)
}

/// \[NEW\] So many m2 of a field on which nothing stands go back to the open country: nobody has the hands to till them.
pub fn leave_field(field: &mut Plot, country: &mut Plot, m2: f64) {
    if field.crop.is_none() && m2 > 0.0 {
        country.join(&field.cut_off(m2));
    }
}

/// Seconds of work of a class with a tool on one unit of it.
fn s_per_unit(class: &str, tag: &str) -> f64 {
    let row = data().classes.get(class);
    let tool = row.and_then(|c| c.tools.iter().find(|t| t.tag == tag));
    3600.0 / tool.map_or(0.0, |t| t.rate)
}

/// \[A\] So many years ago the field that people work today was taken out of the country.
const FIELD_YEARS: i64 = 12;

/// \[NEW\] The field of so many hands as it came to be: a part of the open country, cleared by them, sown with seed gathered in the wild
/// and worked year after year up to the day before `today` by the laws of a day (`grow_plot`, `work_plot`). `sows`: whether
/// the crop is sown on that day of a year of the past. Gives the field, and what it gave over its seed in a year of the last half, kg.
pub fn past_field(
    country: &Plot,
    area: f64,
    seconds: f64,
    (id, crop): (&str, &data::Crop),
    past: &Past<'_>,
    sows: &dyn Fn(i64) -> bool,
    today: i64,
) -> (Plot, f64) {
    let mut gave = 0.0;
    let mut p = Plot {
        area_m2: area,
        ground: country.ground.clone(),
        ..Plot::default()
    };
    let days = past.year.len().max(1) as i64;
    for day in today - FIELD_YEARS * days..today {
        let of_year = (day - past.from).rem_euclid(days);
        let Some(w) = past.year.get(of_year as usize) else {
            continue;
        };
        grow_plot(&mut p, w);
        let sow = p.crop.is_none() && sows(past.from + of_year);
        // Whose seed is lost gathers it anew.
        if sow && p.seed_kg.get(id).is_none_or(|kg| *kg <= 0.0) {
            p.seed_kg.insert(id.to_string(), crop.seed_kg_m2 * area);
        }
        let (kg, _) = work_plot(&mut p, seconds, sow.then_some((id, crop)), day);
        if 2 * (today - day) <= FIELD_YEARS * days {
            gave += 2.0 * kg / FIELD_YEARS as f64;
        }
    }
    (p, gave)
}

/// \[NEW\] The seconds the hands of a plot worked on it, spent on what it needs: reaping and threshing with sickle and
/// flail, else weeding, else hoeing and sowing `sow` (None = nothing would ripen now, or the ground is frozen). Gives the
/// grain brought in, kg, and the seconds that were left over. The seed of the next crop is kept back from it, and only what was kept (`Plot::seed_kg`) is
/// sown. Straw and chaff stay on the field.
pub fn work_plot(
    p: &mut Plot,
    seconds: f64,
    sow: Option<(&str, &data::Crop)>,
    day: i64,
) -> (f64, f64) {
    /// Fewer weeds than this nobody goes out for \[unverified\].
    const WEEDS_MIN: f64 = 0.2;
    let area = p.area_m2.max(1.0);
    let (mut left, mut grain) = (seconds.max(0.0), 0.0);
    if let (Some(crop), Some(id)) = (p.crop_row().filter(|_| p.ripe), p.crop.clone()) {
        let s_m2 = s_per_unit("reap", "sickle") + p.yield_kg_m2() * s_per_unit("thresh", "flail");
        let m2 = (left / s_m2).min(p.uncut_m2());
        left -= m2 * s_m2;
        grain = p.cut_m2(m2, false);
        let kept = p.seed_kg.entry(id).or_insert(0.0);
        let back = (crop.seed_kg_m2 * area - *kept).clamp(0.0, grain);
        *kept += back;
        grain -= back;
    }
    if p.crop.is_some() {
        let weeds = p.weeds();
        if !p.ripe && weeds > WEEDS_MIN {
            let s_m2 = s_per_unit("weed", "weed_tool");
            let m2 = (left / s_m2).min(weeds * area);
            p.weed_m2(m2);
            left -= m2 * s_m2;
        }
        return (grain, left);
    }
    let Some((id, crop)) = sow else {
        return (grain, clear_trees(p, left));
    };
    left = clear_trees(p, left);
    if left <= 0.0 {
        return (grain, left);
    }
    let has = p.seed_kg.get(id).copied().unwrap_or(0.0);
    if has <= 0.0 {
        return (grain, left);
    }
    let s_m2 = s_per_unit("plow", "hoe");
    let m2 = (left / s_m2).min((1.0 - p.tilled).max(0.0) * area);
    p.till_m2(m2);
    left -= m2 * s_m2;
    let sowing = area * s_per_unit("sow", "hands");
    if p.tilled >= 1.0 - 1e-6 && left >= sowing {
        left -= sowing;
        // Too little seed is sown thin.
        let kg = has.min(crop.seed_kg_m2 * area);
        p.seed_kg.remove(id);
        if has > kg {
            p.seed_kg.insert(id.to_string(), has - kg);
        }
        p.ground.sow(crop, kg / area, 1.0);
        (p.crop, p.row) = (Some(id.to_string()), Some(crop.clone()));
        (p.sown, p.sown_day) = (1.0, Some(day));
        p.density = kg / (crop.seed_kg_m2 * area);
    }
    (grain, left)
}

/// \[NEW\] In so many seconds hands carry what lies in the yard, dung and ash and waste, to a field so far off, load by
/// load, as long as there is any. The seconds pay for it, and the yard has it no more. Gives the seconds left over.
pub fn carry_dung(
    store: &mut LandStore,
    yard: &EntityId,
    field: &EntityId,
    seconds: f64,
    road_m: f64,
) -> f64 {
    let c = &data().ground.carry;
    let a_load = c.load_s + 2.0 * road_m.max(0.0) / c.m_s;
    let load_c = 1000.0 * c.load_kg * c.c_share;
    if yard == field || !store.plots.contains_key(field) {
        return seconds;
    }
    let Some(from) = store.plots.get_mut(yard) else {
        return seconds;
    };
    let lies = from.ground.litter.c * from.area_m2;
    let loads = (seconds.max(0.0) / a_load).min(lies / load_c);
    if loads < 1.0 {
        return seconds;
    }
    let m = from.ground.scrape(loads * load_c / lies);
    let area = from.area_m2;
    if let Some(to) = store.plots.get_mut(field) {
        to.ground.spread(m.times(area / to.area_m2.max(1.0)));
    }
    seconds - loads * a_load
}

/// \[NEW\] The days after the last one up to 'to' go over the grounds alone, faster than 'daily' and by the same law of a
/// day: 'weather' gives the day of a place. For a gap whose own weather nobody reads day by day.
pub fn far_days<'a>(
    store: &mut LandStore,
    to: i64,
    weather: &dyn Fn(&EntityId, i64) -> Option<&'a DayWeather>,
) {
    let Some(last) = store.last_day else { return };
    for day in last + 1..=to {
        store.lay_due(day);
        for (place, plot) in &mut store.plots {
            if plot.sown_day.is_none_or(|s| day > s) {
                if let Some(w) = weather(place, day) {
                    grow_plot(plot, w);
                }
            }
        }
        super::herd::herd_day(store, day);
        settle_strikes(store, day);
        store.last_day = Some(day);
    }
}

/// trap_day: one day of a trap. Returns the species caught, if any. What is caught dies at a minute of that
/// day; a day that began before the trap was set (`Trap::day`) catches nothing.
pub fn trap_day(
    id: u64,
    t: &mut Trap,
    w: &DayWeather,
    tracks: &BTreeSet<String>,
    day: i64,
    day_stream: Stream,
) -> Option<String> {
    if t.caught.is_some() || day <= t.day {
        return None;
    }
    let tr = &data().beasts.trap;
    let kind = tr.kinds.get(&t.kind)?;
    let mut best: Option<(f64, String)> = None;
    for (sp, s) in w.density.iter().filter(|(_, s)| kind.holds(&s.card)) {
        // So many cross the strip of the trap in a day: each goes his way over the land. Who lives high up seldom comes down.
        let down = if t.kind == "net" {
            1.0
        } else {
            1.0 - s.card.above
        };
        let cross = s.per_km2 * s.card.day_km() * kind.width_m / 1000.0 * down;
        let sees = t.quality
            * if tracks.contains(sp) {
                tr.tracks_mult
            } else {
                1.0
            };
        let p = (1.0 - we_core::math::exp(-cross * sees)).min(0.9);
        if day_stream.unit(format!("trap:{id}:{sp}")) < p
            && best.as_ref().is_none_or(|(bp, _)| p > *bp)
        {
            best = Some((p, sp.clone()));
        }
    }
    let sp = best.map(|(_, s)| s)?;
    let into_day = day_stream.unit(format!("trap:{id}:minute")) * STD_DAY_MINUTES as f64;
    t.caught = Some(Caught {
        species: sp.clone(),
        died_min: day * STD_DAY_MINUTES + into_day as i64,
    });
    Some(sp)
}

/// daily(store, day, weather, seed): once per world day, places in sorted order. 'weather' is
/// asked once for every place the day reads (each plot, the place of each trap, each hunted place) before anything
/// changes. A place whose weather is unknown (None) does not hold up the others: its plot and its
/// traps stay as they were and that day is lost for them. The caller, who answers 'weather', knows
/// which places these are. Only when there are plots and no place at all has known weather does the
/// day not run: the store, its last day included, is left as it was and the first plot is returned as
/// Err. Traps alone never hold up the day, or a trap under a roof would leave days to be caught
/// up by a plot that is made later. 'weather' is told the snow that lay on the plot before the day (none
/// for a place without a plot). The traps catch what 'LandStore::taken' has left, one animal at a time, and
/// the strikes of the day act after it. A plot is left alone on the day it was sown and before
/// ('Plot::sown_day'), when such a day is only caught up later.
pub fn daily(
    store: &mut LandStore,
    day: i64,
    weather: &dyn Fn(&EntityId, SnowPack) -> Option<DayWeather>,
    root: Stream,
    now_h: f64,
) -> Result<(), EntityId> {
    if store.last_day.is_some_and(|d| d >= day) {
        return Ok(());
    }
    let places: BTreeSet<&EntityId> = store
        .plots
        .keys()
        .chain(store.traps.values().map(|t| &t.place))
        .collect();
    let wx: BTreeMap<EntityId, DayWeather> = places
        .into_iter()
        .filter_map(|p| {
            let snow = store
                .plots
                .get(p)
                .map_or_else(SnowPack::default, |x| x.snow);
            Some((p.clone(), weather(p, snow)?))
        })
        .collect();
    if let (true, Some(p)) = (wx.is_empty(), store.plots.keys().next()) {
        return Err(p.clone());
    }
    store.last_day = Some(day);
    store.lay_due(day);
    let s = root.domain(DAY_DOMAIN).sub(day);
    for (p, w) in &wx {
        if let Some(plot) = store
            .plots
            .get_mut(p)
            .filter(|x| x.sown_day.is_none_or(|s| day > s))
        {
            grow_plot(plot, w);
        }
    }
    super::herd::herd_day(store, day);
    let ids: Vec<u64> = store.traps.keys().copied().collect();
    for id in ids {
        let place = store.traps[&id].place.clone();
        let Some(w) = wx.get(&place) else { continue };
        let tracks: BTreeSet<String> = store
            .traces
            .get(&place)
            .map(|v| {
                v.iter()
                    .filter(|t| strength(t, now_h) > 0.1)
                    .map(|t| t.by.clone())
                    .collect()
            })
            .unwrap_or_default();
        // What is left around the place now.
        let density = w
            .density
            .iter()
            .filter_map(|(sp, of)| {
                let per_km2 = store.density_now(&place, sp, of.per_km2);
                store
                    .some_left(&place, sp, of)
                    .then(|| (sp.clone(), WildStock { per_km2, ..*of }))
            })
            .collect();
        let now = DayWeather {
            density,
            ..w.clone()
        };
        let caught = store
            .traps
            .get_mut(&id)
            .and_then(|t| trap_day(id, t, &now, &tracks, day, s));
        if let Some(sp) = caught {
            store.take_game(&place, &sp, 1.0);
        }
    }
    decay(store, now_h);
    store.forage.retain(|_, (d, _)| *d >= day);
    settle_strikes(store, day);
    Ok(())
}

/// The strikes of the days up to 'upto', in the order they came.
pub(super) fn settle_strikes(store: &mut LandStore, upto: i64) {
    let (due, later): (Vec<LaStrike>, Vec<LaStrike>) = std::mem::take(&mut store.strikes)
        .into_iter()
        .partition(|s| s.day <= upto);
    store.strikes = later;
    for s in due {
        // What was sown after the strike did not feel it.
        if let Some(p) = store
            .plots
            .get_mut(&s.place)
            .filter(|p| p.sown_day.is_none_or(|d| d <= s.day))
        {
            strike_plot(p, &s.harm, s.share);
        }
    }
}

fn strike_plot(p: &mut Plot, harm: &GroundHarm, share: f64) {
    let crop = p.crop_row();
    match harm {
        GroundHarm::Burnt => {
            // A ripe root lies in the ground under the fire; everything else is gone.
            let roots = p.ripe && crop.as_ref().is_some_and(|c| c.kind == "root");
            p.ground.burn(roots, share);
            if !roots && share >= 1.0 {
                p.clear_crop();
            }
        }
        GroundHarm::Buried => {
            p.clear_crop();
            p.ground.pull(1.0);
            p.tilled = 0.0;
        }
        GroundHarm::Flooded { depth_m } => {
            p.ground.drown();
            let Some(c) = crop else { return };
            // The plant stands as high as it has grown.
            let height = c.height_m * (p.gdd / c.gdd.max(1e-9)).clamp(0.0, 1.0);
            let under = if height > 0.0 {
                (depth_m / height).clamp(0.0, 1.0)
            } else {
                1.0
            };
            p.lose_crop(under * data().crops.flood.loss_per_day);
            if p.loss >= 1.0 - 1e-9 {
                p.clear_crop();
            }
        }
    }
}

/// Share of the sheaves lying on struck ground that is lost: fire and a slide take all, water takes what
/// stands in it.
pub fn sheaves_lost(harm: &GroundHarm) -> f64 {
    match harm {
        GroundHarm::Burnt | GroundHarm::Buried => 1.0,
        GroundHarm::Flooded { depth_m } => (depth_m / data().crops.flood.stook_m).clamp(0.0, 1.0),
    }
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
    let someone = f.persons.iter().any(|(_, d)| *d <= 30.0)
        || f.creatures
            .iter()
            .any(|c| c.dist_m <= 30.0 && c.alive && c.id != me);
    let try_class = |cls: &str| -> Option<LaFrame> {
        let fr = LaFrame::new(cls);
        judge(&fr, f, store).is_ok().then_some(fr)
    };
    if someone && has("guard") && !rec.tamed {
        if let Some(fr) = try_class("guard") {
            return Some(fr);
        }
    }
    if a.hungry && a.diet.as_deref() == Some("herbivore") {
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
    let idle: Vec<&str> = ["mark", "dig", "groom"]
        .into_iter()
        .filter(|b| has(b))
        .collect();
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
        "milk" | "take_eggs" | "check_trap" | "butcher" => 5,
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
        let Some(p) = cands
            .into_iter()
            .find(|p| judge(&LaFrame::new(cls).on(p.clone()), f, store).is_ok())
        else {
            continue;
        };
        let mut w = base_weight(cls);
        if proc.is_some_and(|x| &x.cls == cls && x.patient == p) {
            w += 10;
        }
        if f.actor.hungry
            && ["gather", "fish", "hunt", "milk", "take_eggs", "check_trap"].contains(&cls.as_str())
        {
            w += 3;
        }
        out.push(LaOption {
            class: cls.clone(),
            patient: p,
            weight: w,
        });
    }
    out.sort_by(|a, b| b.weight.cmp(&a.weight).then_with(|| a.class.cmp(&b.class)));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use we_core::id::{PlaceId, WorldSeed};

    fn at(n: u64) -> EntityId {
        EntityId::Place(PlaceId(n))
    }

    fn sown() -> Plot {
        Plot {
            tilled: 1.0,
            crop: Some("wheat".into()),
            row: data::Crop::given("wheat"),
            sown: 1.0,
            ..Plot::default()
        }
    }

    fn empty_snare(place: EntityId) -> Trap {
        Trap {
            kind: "snare".into(),
            place,
            owner: None,
            quality: 1.0,
            day: 0,
            caught: None,
            item: None,
        }
    }

    /// A day on which only the weather of the places 'known' is known: warm, wet and full of rodents.
    fn run(store: &mut LandStore, day: i64, known: &[EntityId]) -> Result<(), EntityId> {
        let w = DayWeather {
            t_c: 30.0,
            rain_mm: 10.0,
            snow: SnowPack::default(),
            sun_mj_m2: 15.0,
            sky_mj_m2: -4.0,
            density: BTreeMap::from([(
                "rodent".to_string(),
                super::super::tests::stock("rodent", 900.0, 0.0, 1.0),
            )]),
        };
        daily(
            store,
            day,
            &|p, _| known.contains(p).then(|| w.clone()),
            Stream::root(WorldSeed(42)),
            day as f64 * 24.0,
        )
    }

    /// Two fields and two snares, one of each at a place whose weather is unknown: these stay as they were,
    /// the others go on day by day as if they were alone.
    #[test]
    fn a_place_with_unknown_weather_does_not_hold_up_the_others() {
        // The unknown place comes first in the order of the places, then last.
        for (known, unknown) in [(at(2), at(1)), (at(1), at(2))] {
            let mut alone = LandStore {
                last_day: Some(0),
                ..LandStore::default()
            };
            alone.plots.insert(known.clone(), sown());
            alone.traps.insert(1, empty_snare(known.clone()));
            let mut both = alone.clone();
            both.plots.insert(unknown.clone(), sown());
            both.traps.insert(2, empty_snare(unknown.clone()));
            for day in 1..30 {
                let before = both.plots[&known].gdd;
                assert_eq!(run(&mut both, day, std::slice::from_ref(&known)), Ok(()));
                assert_eq!(run(&mut alone, day, std::slice::from_ref(&known)), Ok(()));
                assert!(
                    both.plots[&known].gdd > before,
                    "day {day}: the field does not grow"
                );
                assert_eq!(both.last_day, Some(day));
            }
            assert_eq!(both.plots[&known], alone.plots[&known]);
            assert_eq!(both.traps[&1], alone.traps[&1]);
            assert!(both.traps[&1].caught.is_some());
            assert_eq!(both.plots[&unknown], sown());
            assert_eq!(both.traps[&2], empty_snare(unknown));
        }
    }

    /// Days that are caught up late do not grow a crop that was not in the ground yet: sown on day 10, it has
    /// the heat of day 11 only.
    #[test]
    fn a_late_day_does_not_grow_a_crop_sown_after_it() {
        let mut one = LandStore {
            last_day: Some(10),
            ..LandStore::default()
        };
        one.plots.insert(
            at(3),
            Plot {
                sown_day: Some(10),
                ..sown()
            },
        );
        let mut late = LandStore {
            last_day: Some(3),
            ..one.clone()
        };
        assert_eq!(run(&mut one, 11, &[at(3)]), Ok(()));
        for day in 4..=10 {
            assert_eq!(run(&mut late, day, &[at(3)]), Ok(()));
            assert_eq!(late.plots[&at(3)].gdd, 0.0, "day {day}");
        }
        assert_eq!(run(&mut late, 11, &[at(3)]), Ok(()));
        assert!(late.plots[&at(3)].gdd > 0.0);
        assert_eq!(late, one);
    }

    /// A snare in a dwelling, which has no weather of its own, does not stop the days; fields of
    /// which none has known weather wait at their last day.
    #[test]
    fn only_fields_wait_for_the_weather() {
        let mut store = LandStore {
            last_day: Some(4),
            ..LandStore::default()
        };
        store.traps.insert(1, empty_snare(at(9)));
        assert_eq!(run(&mut store, 5, &[]), Ok(()));
        assert_eq!(store.last_day, Some(5));
        assert_eq!(store.traps[&1], empty_snare(at(9)));

        store.plots.insert(at(3), sown());
        let before = store.clone();
        assert_eq!(run(&mut store, 6, &[]), Err(at(3)));
        assert_eq!(store, before);
        assert_eq!(run(&mut store, 6, &[at(3)]), Ok(()));
        assert_eq!(store.last_day, Some(6));
        assert!(store.plots[&at(3)].gdd > 0.0);
    }

    /// A store at day 5 with one field at place 3: a crop that has this heat, ripe when it has all of it.
    fn field(crop: &str, gdd: f64) -> LandStore {
        let mut s = LandStore {
            last_day: Some(5),
            ..LandStore::default()
        };
        let row = data::Crop::given(crop).unwrap();
        s.plots
            .insert(at(3), Plot::standing(crop, &row, gdd / row.gdd));
        s
    }

    fn strike(day: i64, harm: GroundHarm) -> LaStrike {
        LaStrike {
            day,
            place: at(3),
            harm,
            share: 1.0,
        }
    }

    fn loss(s: &LandStore) -> f64 {
        s.plots[&at(3)].loss
    }

    #[test]
    fn a_flood_takes_by_the_depth_and_by_the_day() {
        let deep = |m: f64| strike(5, GroundHarm::Flooded { depth_m: m });
        let mut s = field("wheat", 1250.0);
        s.strike(deep(2.0));
        assert!((loss(&s) - 0.30).abs() < 1e-9, "{}", loss(&s));
        assert_eq!(s.plots[&at(3)].moisture(), 1.0);
        s.strike(deep(2.0));
        assert!((loss(&s) - 0.51).abs() < 1e-9, "{}", loss(&s));
        // Half of a full-grown plant stands in the water; a half-grown one is wholly under it.
        for (gdd, want) in [(1250.0, 0.15), (625.0, 0.30)] {
            let mut s = field("wheat", gdd);
            s.strike(deep(0.5));
            assert!((loss(&s) - want).abs() < 1e-9, "{gdd}: {}", loss(&s));
        }
        // A place without a plot has nothing to lose and gets none.
        s.strike(LaStrike {
            place: at(4),
            ..deep(2.0)
        });
        assert!(s.strikes.is_empty() && s.plots.len() == 1);
    }

    #[test]
    fn a_fire_takes_the_crop_each_time() {
        let mut s = field("wheat", 1250.0);
        for _ in 0..2 {
            let p = s.plots.get_mut(&at(3)).unwrap();
            (p.crop, p.sown, p.gdd, p.ripe) = (Some("wheat".into()), 1.0, 1250.0, true);
            p.row = data::Crop::given("wheat");
            s.strike(strike(5, GroundHarm::Burnt));
            let p = &s.plots[&at(3)];
            assert_eq!(
                (p.crop.as_deref(), p.sown, p.ripe, p.tilled),
                (None, 0.0, false, 1.0)
            );
        }
        let mut roots = field("turnip", 650.0);
        let before = roots.clone();
        roots.strike(strike(5, GroundHarm::Burnt));
        let (p, was) = (&roots.plots[&at(3)], &before.plots[&at(3)]);
        assert_eq!(p.crop, was.crop, "a ripe root lies in the ground");
        assert_eq!(p.yield_kg_m2(), was.yield_kg_m2());
        roots.strike(strike(5, GroundHarm::Buried));
        assert_eq!(
            (
                roots.plots[&at(3)].crop.as_deref(),
                roots.plots[&at(3)].tilled
            ),
            (None, 0.0)
        );
    }

    /// A skip brings the strike before the days are caught up, a live world after: both end the same.
    #[test]
    fn a_strike_waits_for_its_day() {
        let hit = || strike(5, GroundHarm::Flooded { depth_m: 2.0 });
        let start = LandStore {
            last_day: Some(3),
            ..field("wheat", 1250.0)
        };
        let mut skip = start.clone();
        skip.strike(hit());
        assert_eq!(run(&mut skip, 4, &[at(3)]), Ok(()));
        assert_eq!((skip.strikes.len(), loss(&skip)), (1, 0.0));
        assert_eq!(run(&mut skip, 5, &[at(3)]), Ok(()));
        assert!(skip.strikes.is_empty());
        assert!((loss(&skip) - 0.30).abs() < 1e-9, "{}", loss(&skip));
        let mut live = start;
        for day in [4, 5] {
            assert_eq!(run(&mut live, day, &[at(3)]), Ok(()));
        }
        live.strike(hit());
        assert_eq!(live, skip);
    }

    #[test]
    fn a_field_grows_out_of_the_country_by_the_work_in_it() {
        let mut land = Plot {
            area_m2: 1e5,
            ..Plot::default()
        };
        land.ground.trees.wood.c = 5000.0;
        let mut own = Plot {
            area_m2: 1000.0,
            tilled: 1.0,
            ..Plot::default()
        };
        let carbon = |a: &Plot, b: &Plot| {
            let c = |p: &Plot| {
                let g = &p.ground;
                (g.trees.sum().c + g.litter.c + g.dead_wood.c + g.humus.c) * p.area_m2
            };
            c(a) + c(b)
        };
        let before = carbon(&own, &land);
        // No hours, no ground.
        assert_eq!(widen_field(&mut own, &mut land, 500.0, 0.0), (0.0, 0.0));
        let (m2, left) = widen_field(&mut own, &mut land, 500.0, 1e4);
        assert!(m2 > 0.0 && m2 < 500.0 && left < 1e4, "{m2} {left}");
        assert!((own.area_m2 + land.area_m2 - 101_000.0).abs() < 1e-6);
        assert!(own.tilled < 1.0 && own.trunks_kg_m2() < 1e-9);
        // What burnt went into the air; nothing came of itself.
        assert!(carbon(&own, &land) <= before * (1.0 + 1e-9));
        leave_field(&mut own, &mut land, 700.0);
        assert!((own.area_m2 + land.area_m2 - 101_000.0).abs() < 1e-6 && own.area_m2 < 1000.0);
    }

    #[test]
    fn what_is_sown_after_a_strike_does_not_feel_it() {
        let mut s = field("wheat", 0.0);
        s.last_day = Some(6);
        s.plots.get_mut(&at(3)).unwrap().sown_day = Some(6);
        let before = s.clone();
        s.strike(strike(5, GroundHarm::Burnt));
        assert_eq!(s, before);
    }

    /// Water takes the share of the sheaves that stands in it, fire and a slide take all.
    #[test]
    fn struck_sheaves_are_lost_by_the_harm() {
        let shares = [
            (GroundHarm::Burnt, 1.0),
            (GroundHarm::Buried, 1.0),
            (GroundHarm::Flooded { depth_m: 0.5 }, 0.5),
            (GroundHarm::Flooded { depth_m: 3.0 }, 1.0),
        ];
        for (harm, want) in shares {
            assert_eq!(sheaves_lost(&harm), want, "{harm:?}");
            let mut s = LandStore::default();
            s.lots.insert(
                1,
                Lot {
                    crop: "wheat".into(),
                    good: "grain".into(),
                    straw: 1.3,
                    grain_kg: 10.0,
                    place: at(3),
                    owner: None,
                },
            );
            s.lose_from_lot(1, sheaves_lost(&harm));
            assert_eq!(
                s.lots.get(&1).map(|l| l.grain_kg),
                (want < 1.0).then_some(10.0 * (1.0 - want))
            );
        }
    }
}
