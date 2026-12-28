//! Makes own and bought door and shutter variants, compares them, finds the Pareto front and builds the result.

use super::*;

impl EnvironBuilt {
    /// Variants of one wood and way: divisions of the log while a board holds the push (step 3).
    pub(super) fn way_variants(&self, kind: &str, s: &Site, w: &str, way: Way, dropped: &mut Vec<Dropped>) -> Vec<DoorVariant> {
        let m: &dyn Materials = materials::table();
        let (Some((g_lo, _)), Some(mor)) = (materials::bounds(m, w, "g"), materials::bounds(m, w, "mor")) else {
            drop(dropped, w, "no_data");
            return Vec::new();
        };
        let rho = rho_of(m, w, g_lo);
        let rho_mid = 0.5 * (rho.0 + rho.1);
        let Some(d) = log_diameter_m(s.log_kg, rho_mid, s.height) else {
            drop(dropped, w, "no_log");
            return Vec::new();
        };
        let mut out = Vec::new();
        let mut num = way.first();
        while num < way.first() + MAX_DIVISIONS {
            let cut = way.cut(d, num);
            let tag = format!("{kind}.{w}.{}_{num}", way.key());
            let b_eff = cut.b_m.min(s.width);
            let bend = bar_bend_n(mor.0, b_eff, cut.t_m, s.height).unwrap_or(0.0);
            if bend < s.push {
                drop(dropped, &tag, "too_weak");
                break;
            }
            let leaf_kg = rho_mid * cut.t_m * s.width * s.height;
            if leaf_kg <= s.hang_kg {
                out.extend(self.board_variants(kind, s, w, way, &cut, d, (g_lo, rho, mor, bend, leaf_kg), &tag, dropped));
            } else {
                drop(dropped, &tag, "too_heavy");
            }
            if !way.divides() {
                break;
            }
            num += 1;
        }
        out
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn board_variants(&self, kind: &str, s: &Site, w: &str, way: Way, cut: &Cut, d: f64, props: (f64, (f64, f64), (f64, f64), f64, f64), tag: &str, dropped: &mut Vec<Dropped>) -> Vec<DoorVariant> {
        let (g, _rho, _mor, bend, leaf_kg) = props;
        let l = s.height;
        let boards = (s.width / cut.b_m).ceil().max(1.0) as u32;
        let nb = f64::from(boards);
        let per = f64::from(cut.per_log);
        let (logs, split_m2, hew_m2, saw_m2) = match way {
            Way::Split => ((nb / per, nb / per), nb * d * l / 2.0, 0.0, 0.0),
            Way::Hew => ((nb, nb), 0.0, nb * 4.0 * cut.t_m * l, 0.0),
            Way::Saw => ((nb * cut.b_m * cut.t_m / (math::PI * d * d / 4.0), nb), 0.0, 0.0, nb * 2.0 * (cut.b_m + cut.t_m) * l),
        };
        let geom = Geom { d_m: d, b_m: cut.b_m, length_m: l, area_m2: s.width * l, boards, logs, split_m2, hew_m2, saw_m2 };
        let fasts = self.fasteners(s, g, cut.t_m, true);
        if fasts.is_empty() {
            drop(dropped, tag, "no_fastener");
        }
        fasts.into_iter().map(|fo| self.make_variant(kind, s, w, way, cut.num, cut.t_m, g, bend, leaf_kg, fo, geom.clone(), None)).collect()
    }

    /// Hours of a variant's works (lo, hi) and the estimated work names (step 7).
    pub(super) fn work_hours(&self, s: &Site, way: Way, geom: &Geom, rho_mid: f64, f: &Fastener, bought: Option<f64>) -> ((f64, f64), Vec<String>) {
        let mut est = Vec::new();
        let mut lo = 0.0;
        let mut hi = 0.0;
        let fast_h = f64::from(f.n) * if f.kind == FastenerKind::Peg { bh::PEG_H } else { bh::NAIL_H };
        est.push("fasten".to_string());
        if let Some(cost_h) = bought {
            est.push("buy.leaf".to_string());
            return ((cost_h + HANG_H + fast_h, cost_h + HANG_H + fast_h), est);
        }
        // fell: one log per board share; Putz et al. 2023 in range, the [NEW] area extrapolation beyond
        let stone = !s.metal;
        if s.has(Way::Split.needs(), WOOD_HARD) {
            let sourced = bh::fell(geom.d_m, stone, false, &s.workers);
            let got = sourced.or_else(|| bh::fell_extrapolated(geom.d_m, stone, false, &s.workers));
            if let Some((a, b)) = got {
                lo += a * geom.logs.0;
                hi += b * geom.logs.1;
                if sourced.is_none() {
                    est.push("fell".to_string());
                }
            }
        }
        // haul the board share of the log (upper end) over the [NEW] default distance
        let log_kg = geom.logs.1 * rho_mid * math::PI * geom.d_m * geom.d_m / 4.0 * geom.length_m;
        if let Some((a, b)) = bh::haul(log_kg, bh::HAUL_DIST_M, s.slope_deg, &s.workers) {
            lo += a;
            hi += b;
            est.push("haul".to_string());
        }
        let surf = match way {
            Way::Split => geom.split_m2,
            Way::Hew => geom.hew_m2,
            Way::Saw => geom.saw_m2,
        };
        let craft = s.craft * (way.hours_m2() * surf + fast_h);
        lo += craft;
        hi += craft;
        est.push(way.work().to_string());
        est.sort();
        est.dedup();
        ((lo, hi), est)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn make_variant(&self, kind: &str, s: &Site, w: &str, way: Way, num: u32, t: f64, g: f64, bend: f64, leaf_kg: f64, fo: FastOpt, geom: Geom, bought: Option<f64>) -> DoorVariant {
        let m: &dyn Materials = materials::table();
        let rho = rho_of(m, w, g);
        let rho_mid = 0.5 * (rho.0 + rho.1);
        let (life_y, life_src) = self.life(s, w);
        let (work_h, estimated) = self.work_hours(s, way, &geom, rho_mid, &fo.f, bought);
        let hours = OpenRange {
            lo: life_y.hi.map_or(0.0, |h| if h > 0.0 { work_h.0 / h } else { 0.0 }),
            hi: if life_y.lo > 0.0 { Some(work_h.1 / life_y.lo) } else { None },
        };
        let lam = lam_of(m, w, g);
        let heat = |th: f64, la: f64, dt: f64| geom.area_m2 * dt / (RSI + th / la + RSE);
        let heat_w = s.dt_k.and_then(|dt| lam.map(|(la, _)| heat(t, la, dt)));
        let fk = match fo.f.kind {
            FastenerKind::Peg => format!("peg_{}_{:.1}", fo.peg_wood.as_deref().unwrap_or(""), fo.f.d_m * 1e3),
            _ => format!("nail_{:.1}x{:.2}", fo.f.l_m * 1e3, fo.f.d_m * 1e3),
        };
        let key = match bought {
            Some(_) => format!("{kind}.bought.{w}.{fk}"),
            None => format!("{kind}.{w}.{}_{num}.{fk}", way.key()),
        };
        // step 5 quantities
        let wedge = way == Way::Split && bought.is_none();
        let mut q: Vec<(String, Option<Quant>)> = Vec::new();
        let log_m3 = math::PI * geom.d_m * geom.d_m / 4.0 * geom.length_m;
        let (a, b) = (geom.logs.0 * log_m3, geom.logs.1 * log_m3);
        let wood = if bought.is_some() { same(0.0) } else { [(a * rho_mid, b * rho_mid), (a * rho_mid, b * rho_mid), (a * rho.0, b * rho.1)] };
        q.push(("wood_kg".into(), Some(wood)));
        q.push(("split_m2".into(), Some(same(geom.split_m2))));
        q.push(("saw_m2".into(), Some(same(geom.saw_m2))));
        q.push(("hew_m2".into(), Some(same(geom.hew_m2))));
        let f = &fo.f;
        let f_m3 = f64::from(f.n) * math::PI * f.d_m * f.d_m / 4.0 * f.l_m;
        let is_peg = f.kind == FastenerKind::Peg;
        q.push(("nail_n".into(), Some(same(if is_peg { 0.0 } else { f64::from(f.n) }))));
        q.push(("nail_m3".into(), Some(same(if is_peg { 0.0 } else { f_m3 }))));
        q.push(("peg_n".into(), Some(same(if is_peg { f64::from(f.n) } else { 0.0 }))));
        q.push(("peg_m3".into(), Some(same(if is_peg { f_m3 } else { 0.0 }))));
        let m3 = t * geom.area_m2;
        let share = if wedge { WEDGE_MASS } else { 1.0 };
        q.push(("leaf_kg".into(), Some([(m3 * rho_mid, m3 * rho_mid), (share * m3 * rho_mid, m3 * rho_mid), (share * m3 * rho.0, m3 * rho.1)])));
        let hq = s.dt_k.and_then(|dt| {
            lam.map(|(llo, lhi)| {
                let thin = if wedge { 0.0 } else { t };
                [(heat(t, llo, dt), heat(t, llo, dt)), (heat(t, llo, dt), heat(thin, llo, dt)), (heat(t, llo, dt), heat(thin, lhi, dt))]
            })
        });
        q.push(("heat_w".into(), hq));
        let mor = materials::bounds(m, w, "mor").unwrap_or((0.0, 0.0));
        let b_eff = geom.b_m.min(s.width);
        let f_lo = bar_bend_n(mor.0, b_eff, t, geom.length_m).unwrap_or(0.0);
        let f_hi = bar_bend_n(mor.1, b_eff, t, geom.length_m).unwrap_or(f_lo);
        let bs = if wedge { WEDGE_BEND } else { 1.0 };
        q.push(("leaf_n".into(), Some(minus([(f_lo, f_lo), (bs * f_lo, f_lo), (bs * f_lo, f_hi)]))));
        let n = f64::from(f.n);
        q.push(("fastener_n".into(), Some(minus([(n * fo.one.0, n * fo.one.0), (n * fo.one.0, n * fo.one.1), (n * fo.one.0, n * fo.one.1)]))));
        let life_q = (life_src == LifeSource::Source).then(|| {
            let hi = life_y.hi.unwrap_or(f64::INFINITY);
            minus([(life_y.lo, life_y.lo), (life_y.lo, life_y.lo), (life_y.lo, hi)])
        });
        q.push(("life_y".into(), life_q));
        let buy_h = bought.unwrap_or(0.0);
        q.push(("buy_h".into(), Some(same(buy_h))));
        DoorVariant {
            key,
            mat: w.to_string(),
            way,
            num: if bought.is_some() { 0 } else { num },
            thickness_m: t,
            width_m: s.width,
            height_m: s.height,
            leaf_kg,
            g,
            bend_n: bend,
            fastener: fo.f,
            peg_wood: fo.peg_wood,
            geom,
            work_h,
            life_y,
            life_src,
            hours,
            heat_w,
            bought: bought.is_some(),
            buy_h,
            estimated,
            q,
        }
    }

    /// Labour-hours equal to the price of a bought leaf, or why it cannot be bought.
    pub(super) fn bought_cost_h(&self, s: &Site, facts: &BuiltFacts) -> Result<f64, &'static str> {
        if !has_market(facts) {
            return Err("no_market");
        }
        let unit = facts.price_unit.ok_or("no_price_unit")?;
        let timber = facts.prices.get(&PriceGood::Timber).copied().ok_or("no_price")?;
        let iron = facts.prices.get(&PriceGood::Iron).copied().unwrap_or(0.0);
        let m: &dyn Materials = materials::table();
        let g = materials::mid(m, BOUGHT_WOOD, "g").ok_or("no_data")?;
        let kg = materials::wood_rho(g, 12.0) * s.width * s.height * BOUGHT_T_M;
        // [NEW] nails ~ 0.2 kg per leaf
        let cost = unit * (timber * kg / TIMBER_KG_PER_UNIT + iron * 0.2 / IRON_KG_PER_UNIT);
        let econ = facts.econ.as_ref().ok_or("no_econ")?;
        if let Some(cash) = econ.cash {
            if cash < cost {
                return Err("unaffordable");
            }
        }
        // the money as the hours that earn it; unknown income -> the price cannot be weighed against work
        econ.income_h.filter(|i| *i > 0.0).map(|i| cost / i).ok_or("no_income")
    }

    /// The bought leaf: sawn BOUGHT_WOOD boards BOUGHT_T_M thick, nailed.
    pub(super) fn bought_variants(&self, kind: &str, s: &Site, cost_h: f64, dropped: &mut Vec<Dropped>) -> Vec<DoorVariant> {
        let m: &dyn Materials = materials::table();
        let w = BOUGHT_WOOD;
        let tag = format!("{kind}.bought.{w}");
        let (Some(g), Some((mor, _))) = (materials::mid(m, w, "g"), materials::bounds(m, w, "mor")) else {
            drop(dropped, &tag, "no_data");
            return Vec::new();
        };
        let t = BOUGHT_T_M;
        let bend = bar_bend_n(mor, BOUGHT_B_M.min(s.width), t, s.height).unwrap_or(0.0);
        if bend < s.push {
            drop(dropped, &tag, "too_weak");
            return Vec::new();
        }
        let leaf_kg = materials::wood_rho(g, 12.0) * s.width * s.height * t;
        if leaf_kg > s.hang_kg {
            drop(dropped, &tag, "too_heavy");
            return Vec::new();
        }
        let boards = (s.width / BOUGHT_B_M).ceil().max(1.0) as u32;
        let geom = Geom { d_m: 0.0, b_m: BOUGHT_B_M, length_m: s.height, area_m2: s.width * s.height, boards, logs: (0.0, 0.0), split_m2: 0.0, hew_m2: 0.0, saw_m2: 0.0 };
        let fasts = self.fasteners(s, g, t, false);
        if fasts.is_empty() {
            drop(dropped, &tag, "no_fastener");
        }
        fasts.into_iter().map(|fo| self.make_variant(kind, s, w, Way::Saw, 0, t, g, bend, leaf_kg, fo, geom.clone(), Some(cost_h))).collect()
    }

    /// All door, inner door or window-shutter variants for the facts, with drops, sorted by key.
    pub fn door_variants(&self, kind: &str, facts: &BuiltFacts) -> (Vec<DoorVariant>, Vec<Dropped>) {
        let mut dropped = Vec::new();
        let Some(s) = self.site(kind, facts, &mut dropped) else {
            dropped.sort();
            return (Vec::new(), dropped);
        };
        if s.woods.is_empty() {
            drop(&mut dropped, "raw.wood", "missing");
        }
        if !s.nails {
            drop(&mut dropped, "nail", "no_metal_or_hammer");
        }
        if !s.pegs {
            drop(&mut dropped, "peg", "no_drill");
        }
        let mut out = Vec::new();
        for way in Way::ALL {
            if !s.has(way.needs(), WOOD_HARD) {
                drop(&mut dropped, &format!("way.{}", way.key()), "no_tool");
                continue;
            }
            if way == Way::Saw && !s.metal {
                drop(&mut dropped, "way.saw", "no_metal");
                continue;
            }
            for w in &s.woods {
                out.extend(self.way_variants(kind, &s, w, way, &mut dropped));
            }
        }
        match self.bought_cost_h(&s, facts) {
            Ok(cost_h) => out.extend(self.bought_variants(kind, &s, cost_h, &mut dropped)),
            Err(why) => drop(&mut dropped, &format!("{kind}.bought"), why),
        }
        out.sort_by(|a, b| a.key.cmp(&b.key));
        out.dedup_by(|a, b| a.key == b.key);
        dropped.sort();
        dropped.dedup();
        (out, dropped)
    }
}

/// (no worse, strictly better) of i against j on quantity 'name' (s09 3.19 step 6; Python built_pareto._cmp):
/// fastener quantities compare at level 0 for the same wood and fastener, 1 for the same wood, 2 otherwise;
/// other quantities are equal on the same board, else level 0 for the same wood and way, 1 same wood, 2 else.
/// i is no worse when its hi <= j's lo, strictly better when hi < lo.
pub(super) fn cmp_q(name: &str, qi: &Quant, qj: &Quant, ti: &Tags, tj: &Tags) -> (bool, bool) {
    let level = if FAST_Q.contains(&name) {
        if ti.3 == tj.3 { 0 } else if ti.1 == tj.1 { 1 } else { 2 }
    } else if ti.0 == tj.0 {
        return (true, false);
    } else if ti.2 == tj.2 {
        0
    } else if ti.1 == tj.1 {
        1
    } else {
        2
    };
    let hi = qi[level].1;
    let lo = qj[level].0;
    (hi <= lo, hi < lo)
}

/// Names of the quantities known for every variant (the compared ones).
pub fn compared(vs: &[DoorVariant]) -> Vec<&'static str> {
    QUANTITIES.iter().map(|(n, _)| *n).filter(|n| vs.iter().all(|v| v.quant(n).is_some())).collect()
}

/// i beats j: no worse on all compared quantities and strictly better on one.
pub(super) fn beats(i: &DoorVariant, j: &DoorVariant, ti: &Tags, tj: &Tags, names: &[&str]) -> bool {
    let mut better = false;
    for n in names {
        let (Some(a), Some(b)) = (i.quant(n), j.quant(n)) else { continue };
        let (ok, strict) = cmp_q(n, &a, &b, ti, tj);
        if !ok {
            return false;
        }
        better |= strict;
    }
    better
}

/// Pareto front (in the order of 'vs', which door_variants sorts by key).
pub fn pareto(vs: &[DoorVariant]) -> Vec<&DoorVariant> {
    let names = compared(vs);
    let tags: Vec<Tags> = vs.iter().map(DoorVariant::tags).collect();
    vs.iter()
        .enumerate()
        .filter(|(j, v)| !vs.iter().enumerate().any(|(i, o)| i != *j && beats(o, v, &tags[i], &tags[*j], &names)))
        .map(|(_, v)| v)
        .collect()
}

pub(super) fn result_of(v: &DoorVariant, front: Vec<PropKey>, tie: bool, dropped: Vec<Dropped>) -> BuiltResult {
    let spec = DoorSpec {
        leaf_mat: MaterialKey::new(&v.mat).ok(),
        thickness_m: Some(v.thickness_m),
        width_m: Some(v.width_m),
        height_m: Some(v.height_m),
        leaf_kg: Some(v.leaf_kg),
        wood_g: Some(v.g),
        fastener: Some(v.fastener.clone()),
        bar: None,
        glass_m: None,
    };
    BuiltResult {
        spec: Some(PartSpec::Door(spec)),
        hours: v.hours.clone(),
        dropped,
        choice: BuiltChoice {
            key: PropKey::new(&v.key).ok(),
            life_y: v.life_y.clone(),
            life_src: v.life_src,
            tie,
            estimated: v.estimated.iter().filter_map(|e| PropKey::new(e).ok()).collect(),
            front,
        },
    }
}

pub(super) fn wood_hi(v: &DoorVariant) -> f64 {
    v.quant("wood_kg").map_or(f64::INFINITY, |q| q[2].1)
}
