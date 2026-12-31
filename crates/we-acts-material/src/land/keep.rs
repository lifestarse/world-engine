//! \[NEW\] What hands do for the beasts of a yard in a day: milking, shearing, and hay for the lean part of the year, with
//! which beasts are more than the land and the hay feed. Every kg comes out of a body or off a ground of the store, and the
//! seconds are those of the acts of the same name (`land_classes.json`).

use super::*;
use we_contracts::animals::table;

/// \[A\] Milk of one milking of the length the table gives, kg: less goes faster; and to catch the beast, s.
const MILKING_KG: f64 = 8.0;
const CATCH_S: f64 = 60.0;
/// \[A\] While she has a young one people leave it this part of the milk.
const YOUNG_PART: f64 = 0.5;
/// \[A\] A fleece is shorn when it has so much of its full weight.
const FLEECE_FULL: f64 = 0.95;
/// \[A\] Grass is mown where this much of it stands, g of carbon on a m2, down to the second.
const MOWN_FROM_C: f64 = 45.0;
const MOWN_TO_C: f64 = 20.0;
/// \[A\] One sire is kept for so many mothers; she is old after this part of her life; a herd whose grown ones have less
/// fat than this part of their flesh is more than the land feeds.
const DAMS_OF_A_SIRE: usize = 20;
const OLD: f64 = 0.55;
/// \[A\] A daughter younger than this part of her life takes the place of a mother that goes.
const HEIR: f64 = 0.12;
const THIN: f64 = 0.05;

/// What a day of care gave.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Kept {
    pub milk_kg: f64,
    pub wool_kg: f64,
    /// Those that were slaughtered and cut up; their bodies are out of the store.
    pub slain: Vec<(EntityId, HerdBody)>,
    /// Seconds for which nothing was left to do.
    pub left_s: f64,
}

/// The seconds of an act of the table for one job, or for a unit with a tool.
fn act_s(class: &str, tool: Option<&str>) -> f64 {
    let Some(c) = data().classes.get(class) else {
        return f64::INFINITY;
    };
    let rate = |tag: &str| c.tools.iter().find(|t| t.tag == tag).map(|t| t.rate);
    match tool.and_then(rate) {
        Some(rate) if rate > 0.0 => 3600.0 / rate,
        _ => c.job_min.map_or(f64::INFINITY, |m| m * 60.0),
    }
}

impl LandStore {
    /// The living beasts that people keep on a ground.
    fn kept_on(&self, yard: &EntityId) -> Vec<(EntityId, &HerdBody)> {
        let yard = self.ground_of(yard);
        let rows = self.herd.iter().filter(|(_, r)| !r.dead);
        rows.filter_map(|(id, r)| Some((id.clone(), r.body.as_ref()?)))
            .filter(|(_, b)| self.ground_of(&b.stands) == yard)
            .collect()
    }
}

/// So many seconds of hands go into the beasts that stand on a ground: milk first, then wool, then hay for the days in
/// which nothing green is left outside, carried home over `road_m`.
pub fn keep_herd(store: &mut LandStore, yard: &EntityId, seconds: f64, road_m: f64) -> Kept {
    let mut out = Kept {
        left_s: seconds.max(0.0),
        ..Kept::default()
    };
    let mut lean_c = 0.0;
    let mut range = None;
    let mut jobs = Vec::new();
    {
        let rows = store.kept_on(yard);
        let suckled: BTreeSet<&EntityId> =
            rows.iter().filter_map(|(_, b)| b.mother.as_ref()).collect();
        for (id, b) in &rows {
            let part = if suckled.contains(id) {
                1.0 - YOUNG_PART
            } else {
                1.0
            };
            let full = b.card.wool_kg(b.lean_kg);
            let shorn = full > 0.0 && b.fleece_kg >= FLEECE_FULL * full;
            jobs.push((id.clone(), b.udder_kg * part, shorn));
            if !b.card.hunts() && !b.card.in_water() {
                let at = b.range.as_ref().unwrap_or(&b.stands);
                let c_day = b.need_kcal(false) / herd::kcal_g_c() / table().web.digests_plants;
                lean_c += c_day * store.lean_days(at);
                range = Some(store.ground_of(at).clone());
            }
        }
    }
    let (milking, shearing) = (act_s("milk", None), act_s("shear", None));
    for (id, udder, _) in &jobs {
        let s = CATCH_S + milking * (udder / MILKING_KG).min(1.0);
        if *udder > 0.05 && s <= out.left_s {
            out.milk_kg += store.milk_out(id, *udder);
            out.left_s -= s;
        }
    }
    // As the lean season begins those are named whom the hay would not be worth; they go as far as the hands do.
    let today = store.last_day.unwrap_or_default();
    let yard = store.ground_of(yard).clone();
    let mut care = store.care.remove(&yard).unwrap_or_default();
    care.worked(seconds.max(0.0), today);
    let rested = (care.named).is_none_or(|d| (today - d) as f64 > 0.5 * store.year());
    if rested && range.as_ref().is_some_and(|r| store.grows_lean(r, today)) {
        care.doomed = too_many(store, &yard, care.hands_s / DAY_S * HERD_KG);
        care.named = Some(today);
    }
    let mut wait = Vec::new();
    for id in std::mem::take(&mut care.doomed) {
        let Some(kg) = store
            .herd
            .get(&id)
            .and_then(|r| Some(r.body.as_ref()?.kg()))
        else {
            continue;
        };
        let s = act_s("slaughter", None) + kg * act_s("butcher", Some("skin"));
        if s > out.left_s || !wait.is_empty() {
            wait.push(id);
        } else if let Some(body) = store.herd_out(&id) {
            out.left_s -= s;
            store.herd.remove(&id);
            out.slain.push((id, body));
        }
    }
    care.doomed = wait;
    store.care.insert(yard.clone(), care);
    // A shorn beast must not freeze: there is green outside.
    let green = |x: &LandStore| {
        let p = range.as_ref().and_then(|r| x.plots.get(r));
        p.map_or(0.0, |p| p.ground.grass.leaf.c)
    };
    let grass_c = green(store);
    for (id, _, shorn) in &jobs {
        if *shorn && grass_c > MOWN_TO_C && shearing <= out.left_s {
            out.wool_kg += store.wool_out(id, 1.0);
            out.left_s -= shearing;
        }
    }
    let Some(range) = range.filter(|_| grass_c >= MOWN_FROM_C) else {
        return out;
    };
    let has = store.hay.get(&yard).map_or(0.0, |h| h.c);
    let (Some(one), carry) = (Matter::in_spec("hay", 1.0), &data().ground.carry) else {
        return out;
    };
    // A square metre is cut and its hay carried home.
    let kg_m2 = (grass_c - MOWN_TO_C) / one.c;
    let load_s = carry.load_s + 2.0 * road_m.max(0.0) / carry.m_s;
    let s_kg = act_s("reap", Some("sickle")) / kg_m2 + load_s / carry.load_kg;
    let area = store.plots.get(&range).map_or(0.0, |p| p.area_m2);
    let kg = ((lean_c - has).max(0.0) / one.c)
        .min(out.left_s / s_kg)
        .min(kg_m2 * area);
    if kg > 0.0 {
        let want = one.times(kg);
        let got = want.times(store.draw(&range, want, |g, m| g.pick(m, false)));
        store.herd_book.grazed.add(got);
        store.hay.entry(yard).or_default().add(got);
        out.left_s -= kg * s_kg;
    }
    out
}

/// The part of its life that one has behind it.
fn years(b: &HerdBody) -> f64 {
    b.age_d / 365.25 / b.card.life_y
}

/// \[A\] One herder with a day of eight hours has hands for so many kg of beasts; the hands of a yard are those of a month.
const HERD_KG: f64 = 3000.0;
const DAY_S: f64 = 8.0 * 3600.0;
const HANDS_DAYS: f64 = 30.0;
/// \[A\] With so many mothers a herd is begun: the best of them stay in any year.
const FOUNDERS: usize = 4;

/// What the keepers of a yard have in mind.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Care {
    /// Seconds a day that they had for the beasts of late, up to a day.
    pub hands_s: f64,
    pub up_to: Option<i64>,
    /// When they last named those that must go, and those still to be slaughtered.
    pub named: Option<i64>,
    pub doomed: Vec<EntityId>,
}

impl Care {
    fn worked(&mut self, seconds: f64, today: i64) {
        let days = self.up_to.map_or(1, |d| (today - d).max(1)) as f64;
        let part = if self.up_to.is_none() {
            1.0
        } else {
            (days / HANDS_DAYS).min(1.0)
        };
        self.hands_s += (seconds / days - self.hands_s) * part;
        self.up_to = Some(today);
    }
}

/// The beasts of a ground that are more than their keepers can use, feed or look after, the first to go first: sires beyond
/// those the mothers need; as many of the mothers past their years as there are daughters to take their place; those too
/// thin to live through the lean season, for the land did not feed them in the good one; and the oldest until the rest is
/// no more than `most_kg`. The founders of a herd stay.
pub fn too_many(store: &LandStore, yard: &EntityId, most_kg: f64) -> Vec<EntityId> {
    let rows = store.kept_on(yard);
    let mut kinds: BTreeMap<&str, Vec<&(EntityId, &HerdBody)>> = BTreeMap::new();
    for row in &rows {
        kinds.entry(row.1.sp.as_str()).or_default().push(row);
    }
    let share = most_kg / kinds.len().max(1) as f64;
    let mut out: Vec<EntityId> = Vec::new();
    for mut herd in kinds.into_values() {
        herd.sort_by(|a, b| b.1.age_d.total_cmp(&a.1.age_d).then(a.0.cmp(&b.0)));
        let dams: Vec<_> = (herd.iter())
            .filter(|(_, b)| b.female && years(b) >= HEIR)
            .collect();
        let heirs = herd.iter().filter(|(_, b)| b.female && years(b) < HEIR);
        let need = dams.len().div_ceil(DAMS_OF_A_SIRE).max(1);
        let mut go: BTreeSet<&EntityId> = BTreeSet::new();
        let mut name = |id| {
            if go.insert(id) {
                out.push(id.clone());
            }
        };
        // The youngest of the sires in their prime stay, and as many of the last year to follow them: a first winter kills.
        for young in [false, true] {
            let sires = herd.iter().filter(|(_, b)| !b.female && b.grown());
            let sires: Vec<_> = sires.filter(|(_, b)| (years(b) < HEIR) == young).collect();
            let spare = sires.len().saturating_sub(need);
            sires.into_iter().take(spare).for_each(|r| name(&r.0));
        }
        let heirs = heirs.count();
        let old = dams.iter().filter(|(_, b)| years(b) > OLD);
        old.take(heirs).for_each(|r| name(&r.0));
        // The fattest first: they are the founders.
        let fat = |b: &HerdBody| b.fat_kg / b.lean_kg.max(1e-9);
        let mut best = dams.clone();
        best.sort_by(|a, b| fat(b.1).total_cmp(&fat(a.1)).then(a.0.cmp(&b.0)));
        let stay: BTreeSet<&EntityId> = best.iter().take(FOUNDERS).map(|r| &r.0).collect();
        for r in best.iter().skip(FOUNDERS).rev().filter(|r| fat(r.1) < THIN) {
            name(&r.0);
        }
        let mut kg: f64 = (herd.iter().filter(|r| !go.contains(&r.0)))
            .map(|r| r.1.kg())
            .sum();
        for r in herd.iter().filter(|r| r.1.female && !stay.contains(&r.0)) {
            if kg <= share {
                break;
            }
            if go.insert(&r.0) {
                kg -= r.1.kg();
                out.push(r.0.clone());
            }
        }
    }
    out
}

/// The herd a people comes with on the day somebody first looks: how it came to be.
#[derive(Clone, Debug)]
pub struct Herders<'a> {
    /// The open country, the ground between the houses where the beasts stand at night, and how far off the first is, m.
    pub range: &'a EntityId,
    pub yard: &'a EntityId,
    pub road_m: f64,
    /// The kind they keep.
    pub sp: &'a str,
    pub card: AnimalCard,
    /// Seconds a day that go into the herd.
    pub seconds: f64,
    /// The numbers of the first ones.
    pub first: &'a [EntityId],
}

/// \[A\] So many years the herd has lived on this land; of so many of the first ones one is a sire; they were so old, years.
const HERD_YEARS: i64 = 6;
const FIRST_OF_A_SIRE: usize = 5;
const FIRST_AGES: usize = 5;

impl LandStore {
    /// Another store with its own grounds and herds becomes a part of this one, with the books of its herds.
    pub fn join(&mut self, o: LandStore) {
        self.plots.extend(o.plots);
        self.herd.extend(o.herd);
        self.hay.extend(o.hay);
        self.care.extend(o.care);
        let (b, more) = (&mut self.herd_book, o.herd_book);
        for (to, m) in [
            (&mut b.came, more.came),
            (&mut b.grazed, more.grazed),
            (&mut b.breath, more.breath),
            (&mut b.dung, more.dung),
            (&mut b.gone, more.gone),
        ] {
            to.add(m);
        }
    }
}

/// The last years of a country with a herd on it, up to the day before `today`: the beasts that are there now ate of its
/// grass and of its hay, bore, starved and were slaughtered by the same laws as from now on. `store` holds the two grounds
/// and nothing else. A land that feeds none has none left.
pub fn past_herd(store: &mut LandStore, past: &Past<'_>, h: &Herders<'_>, today: i64) {
    let days = past.year.len().max(1) as i64;
    store.year_d = past.year_d;
    for (n, id) in h.first.iter().enumerate() {
        let age_y = (2 + n % FIRST_AGES) as f64;
        let mut b = HerdBody::of(h.sp, h.card, h.card.kg, age_y, h.yard.clone());
        b.female = n % FIRST_OF_A_SIRE != 0;
        b.range = Some(h.range.clone());
        store.herd_in(id, b);
        let rec = store.herd.entry(id.clone()).or_default();
        (rec.tame, rec.tamed) = (1.0, true);
    }
    let first = today - HERD_YEARS * days;
    store.last_day = Some(first - 1);
    for day in first..today {
        tick::far_days(store, day, &|_, d| {
            past.year.get((d - past.from).rem_euclid(days) as usize)
        });
        keep_herd(store, h.yard, h.seconds, h.road_m);
        store.herd.retain(|_, r| r.body.is_some() && !r.dead);
        store.herd_news.clear();
    }
}
