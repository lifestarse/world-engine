use super::*;

impl EnvironBuilt {
    /// Walls, roof or hearth of the household's dwelling (s09 3.2 dwelling physics), as PartSpec::Other with
    /// the material and its numbers, person-hours per world year from the build volume, and life.
    pub fn fabric(&self, kind: &str, facts: &BuiltFacts) -> BuiltResult {
        let tier = tier_of_facts(facts);
        let climate = DwellingClimate::from_contract(&facts.climate, facts.slope_deg);
        let tallest = facts
            .bodies
            .iter()
            .map(|b| b.m)
            .fold(anthro::ADULT_HEIGHT_M, f64::max);
        let n = facts.bodies.len().max(1) as u32;
        let b = build_dwelling(HousingClass::House, tier, &climate, n, None, tallest);
        let total: f64 = [AreaKey::Room, AreaKey::Kitchen, AreaKey::Hall]
            .iter()
            .filter_map(|k| b.area(*k))
            .sum::<f64>()
            + b.area(AreaKey::Room).unwrap_or(0.0) * f64::from(b.living_rooms.saturating_sub(1));
        let side = math::sqrt(total.max(ROOM_MIN_M2));
        let ages: Vec<f64> = facts.bodies.iter().map(|x| x.age_y).collect();
        let workers: Vec<Worker> = facts
            .bodies
            .iter()
            .filter(|x| x.age_y >= ADULT_AGE_Y)
            .map(|x| Worker {
                age_y: x.age_y,
                kg: x.kg,
            })
            .collect();
        let slope = facts
            .slope_deg
            .filter(|s| (0.0..=90.0).contains(s))
            .unwrap_or(0.0);
        let year_ratio = facts.year_s.map_or(1.0, |ys| JULIAN_YEAR_S / ys);
        let mut p = SimpleMap::new();
        let mut put = |k: &str, v: SimpleValue| {
            p.insert(k.to_string(), v);
        };
        let num = |x: f64| SimpleValue::number(math::round_to(x, 4)).unwrap_or(SimpleValue::NULL);
        let mut est: Vec<String> = Vec::new();
        let (key, work_h, life) = match kind {
            "walls" => {
                let wm = b.walls.material;
                let vol = 4.0 * side * b.ceiling_m * b.walls.thickness_m;
                put("material", SimpleValue::text(wm.key()));
                put("thickness_m", num(b.walls.thickness_m));
                put("insulation_m", num(b.walls.insulation_m));
                put("u_w_m2k", num(b.walls.u_w_m2k));
                put("volume_m3", num(vol));
                put("combustible", SimpleValue::flag(b.walls.combustible));
                let life = match wm {
                    WallMat::Log => part_life_y("log", Exposure::Above)
                        .or_else(|| part_life_y("wood", Exposure::Above)),
                    WallMat::Wattle => Some((WATTLE_LIFE_Y, None)),
                    WallMat::Adobe | WallMat::Turf => Some((EARTH_LIFE_Y, None)),
                    _ => Some((MASONRY_LIFE_Y, None)),
                };
                let iron = has_metal(facts)
                    && facts
                        .tools
                        .iter()
                        .any(|t| STONE_TOOLS.contains(&t.capability.as_str()));
                let wh = wall_work_h(
                    wm,
                    vol,
                    b.walls.thickness_m,
                    side,
                    iron,
                    slope,
                    &workers,
                    &mut est,
                );
                (format!("walls.{}", wm.key()), wh, life)
            }
            "roof" => {
                let pitch = math::to_rad(b.roof.pitch_deg);
                let area = total / math::cos(pitch).max(0.1);
                let rk = serde_json::to_value(b.roof.material)
                    .ok()
                    .and_then(|v| v.as_str().map(str::to_string))
                    .unwrap_or_default();
                put("material", SimpleValue::text(rk.clone()));
                put("pitch_deg", num(b.roof.pitch_deg));
                put("area_m2", num(area));
                put("combustible", SimpleValue::flag(b.roof.combustible));
                let life = if b.roof.combustible {
                    Some((ORGANIC_ROOF_LIFE_Y, Some(2.0 * ORGANIC_ROOF_LIFE_Y)))
                } else {
                    Some((MASONRY_LIFE_Y, None))
                };
                est.push(format!("work.roof.{rk}"));
                let h = roof_hours_m2(b.roof.material) * area;
                (format!("roof.{rk}"), (h, h), life)
            }
            "hearth" => {
                let hk = facts.hearth.or_else(|| hearth_kind(tier));
                let Some(hk) = hk else {
                    let mut d = Vec::new();
                    drop(&mut d, "hearth", "modern_heating");
                    return BuiltResult::none(Vec::new(), false, d);
                };
                let name = crate::fire::hearths::hearth_key(hk);
                put("kind", SimpleValue::text(name));
                put(
                    "open_flame",
                    SimpleValue::flag(crate::fire::hearths::open_flame(hk)),
                );
                est.push(format!("work.hearth.{name}"));
                let h = hearth_hours(hk);
                (
                    format!("hearth.{name}"),
                    (h, h),
                    Some((HEARTH_LIFE_Y, None)),
                )
            }
            _ => {
                let mut d = Vec::new();
                drop(&mut d, kind, "unsupported");
                return BuiltResult::none(Vec::new(), false, d);
            }
        };
        put("work_h_lo", num(work_h.0));
        put("work_h_hi", num(work_h.1));
        let (life_y, life_src) = match life {
            Some((lo, hi)) => (
                OpenRange {
                    lo: lo * year_ratio,
                    hi: hi.map(|h| h * year_ratio),
                },
                LifeSource::Source,
            ),
            None => {
                let r = resident_horizon_y(&ages) * year_ratio;
                (OpenRange::closed(r, r), LifeSource::Resident)
            }
        };
        let hours = OpenRange {
            lo: life_y
                .hi
                .map_or(0.0, |h| if h > 0.0 { work_h.0 / h } else { 0.0 }),
            hi: if life_y.lo > 0.0 {
                Some(work_h.1 / life_y.lo)
            } else {
                None
            },
        };
        let Ok(kk) = PropKey::new(kind) else {
            return BuiltResult::none(Vec::new(), false, Vec::new());
        };
        est.sort();
        est.dedup();
        BuiltResult {
            spec: Some(PartSpec::Other {
                kind: kk,
                params: p,
            }),
            hours,
            dropped: Vec::new(),
            choice: BuiltChoice {
                key: PropKey::new(&key).ok(),
                life_y,
                life_src,
                tie: false,
                estimated: est.iter().filter_map(|e| PropKey::new(e).ok()).collect(),
                front: Vec::new(),
            },
        }
    }
}

/// Person-hours (lo, hi) to build a wall of 'vol' m3, pushing the estimated work names into 'est'.
/// Earth (adobe, turf): dig 5 h / 2.6 m3 (Erasmus 1965) + lift (0, 0.342 x 5 h/m3) (ECAFE), plus the haul of the
/// earth (\[NEW\] distance). Stone with iron tools and a chisel: limestone quarry (Pegoretti) + dressing of both
/// faces; without them the \[NEW\] rate. Log: one tree felled per log of the wall's thickness (Putz et al.,
/// extrapolated), hauled, plus \[NEW\] notching. Others: the \[NEW\] wall_hours_m3 rate.
#[allow(clippy::too_many_arguments)]
pub fn wall_work_h(
    w: WallMat,
    vol: f64,
    thick_m: f64,
    side_m: f64,
    iron: bool,
    slope_deg: f64,
    workers: &[Worker],
    est: &mut Vec<String>,
) -> (f64, f64) {
    let add = |a: (f64, f64), b: Option<(f64, f64)>| b.map_or(a, |b| (a.0 + b.0, a.1 + b.1));
    let flat = |r: f64| (r * vol, r * vol);
    match w {
        WallMat::Adobe | WallMat::Turf => {
            let mut h = add(add((0.0, 0.0), bh::dig(vol)), bh::lift(vol));
            if let Some(x) = bh::haul(vol * bh::EARTH_RHO, bh::HAUL_DIST_M, slope_deg, workers) {
                h = add(h, Some(x));
                est.push("haul".into());
            }
            h
        }
        WallMat::Stone if iron => {
            let faces = if thick_m > 0.0 {
                2.0 * vol / thick_m
            } else {
                0.0
            };
            add(
                add((0.0, 0.0), bh::quarry(Stone::Limestone, vol)),
                bh::dress_stone(Stone::Limestone, faces),
            )
        }
        WallMat::Log if thick_m > 0.0 && side_m > 0.0 => {
            let one_m3 = math::PI * thick_m * thick_m / 4.0 * side_m;
            let logs = (vol / one_m3).ceil();
            let mut h = flat(LOG_NOTCH_H_M3);
            est.push("work.walls.log".into());
            if let Some((a, b)) = bh::fell_extrapolated(thick_m, !iron, false, workers) {
                h = add(h, Some((a * logs, b * logs)));
                est.push("fell".into());
            }
            if let Some(x) = bh::haul(vol * LOG_WALL_RHO, bh::HAUL_DIST_M, slope_deg, workers) {
                h = add(h, Some(x));
                est.push("haul".into());
            }
            h
        }
        _ => {
            est.push(format!("work.walls.{}", w.key()));
            flat(wall_hours_m3(w))
        }
    }
}

/// Person-hours per m3 of wall, one number: earth walls dig 5 h / 2.6 m3 + the lift upper end 0.342 x 5 h/m3
/// (s09 3.19); \[NEW\] others [unverified, estimate]: wattle 6, log 6, stone 10, brick 8, concrete 6.
pub fn wall_hours_m3(w: WallMat) -> f64 {
    match w {
        WallMat::Adobe | WallMat::Turf => bh::DIG_H_M3 + bh::LIFT_H_M3,
        WallMat::Wattle | WallMat::Log | WallMat::Concrete => 6.0,
        WallMat::Stone => 10.0,
        WallMat::Brick => 8.0,
    }
}

/// \[NEW\] Person-hours per m2 of roof [unverified, estimate]: thatch 1.5, turf 1, bark and shingles 1, tiles
/// 0.8, metal 0.3, earth 1.2, concrete 0.6.
pub fn roof_hours_m2(r: RoofMat) -> f64 {
    match r {
        RoofMat::Thatch => 1.5,
        RoofMat::Bark | RoofMat::Shingles | RoofMat::Turf => 1.0,
        RoofMat::Tiles => 0.8,
        RoofMat::Metal => 0.3,
        RoofMat::Earth => 1.2,
        RoofMat::Concrete => 0.6,
    }
}

/// \[NEW\] Person-hours to build a hearth (stone ring and hood 20), stove (40, bought parts) or range (60)
/// [unverified, estimate].
pub fn hearth_hours(h: HearthKind) -> f64 {
    match h {
        HearthKind::Hearth => 20.0,
        HearthKind::Stove => 40.0,
        HearthKind::Range => 60.0,
    }
}

/// (no worse, strictly better) of i against j on quantity 'name' (s09 3.19 step 6; Python built_pareto._cmp):
/// fastener quantities compare at level 0 for the same wood and fastener, 1 for the same wood, 2 otherwise;
/// other quantities are equal on the same board, else level 0 for the same wood and way, 1 same wood, 2 else.
/// i is no worse when its hi <= j's lo, strictly better when hi < lo.
pub(in super::super) fn cmp_q(
    name: &str,
    qi: &Quant,
    qj: &Quant,
    ti: &Tags,
    tj: &Tags,
) -> (bool, bool) {
    let level = if FAST_Q.contains(&name) {
        if ti.3 == tj.3 {
            0
        } else if ti.1 == tj.1 {
            1
        } else {
            2
        }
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
    QUANTITIES
        .iter()
        .map(|(n, _)| *n)
        .filter(|n| vs.iter().all(|v| v.quant(n).is_some()))
        .collect()
}

/// i beats j: no worse on all compared quantities and strictly better on one.
pub(in super::super) fn beats(
    i: &DoorVariant,
    j: &DoorVariant,
    ti: &Tags,
    tj: &Tags,
    names: &[&str],
) -> bool {
    let mut better = false;
    for n in names {
        let (Some(a), Some(b)) = (i.quant(n), j.quant(n)) else {
            continue;
        };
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
        .filter(|(j, v)| {
            !vs.iter()
                .enumerate()
                .any(|(i, o)| i != *j && beats(o, v, &tags[i], &tags[*j], &names))
        })
        .map(|(_, v)| v)
        .collect()
}

pub(in super::super) fn result_of(
    v: &DoorVariant,
    front: Vec<PropKey>,
    tie: bool,
    dropped: Vec<Dropped>,
) -> BuiltResult {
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
            estimated: v
                .estimated
                .iter()
                .filter_map(|e| PropKey::new(e).ok())
                .collect(),
            front,
        },
    }
}

pub(in super::super) fn wood_hi(v: &DoorVariant) -> f64 {
    v.quant("wood_kg").map_or(f64::INFINITY, |q| q[2].1)
}

impl Built for EnvironBuilt {
    /// Doors ("door", "door_in") and window shutters ("window"); "walls", "roof" and "hearth" come from the
    /// dwelling physics (EnvironBuilt::fabric); other kinds are dropped as unsupported. One front member is
    /// chosen; several (front listed) are a tie decided deterministically (s09 7, \[NEW\]; tie stays false
    /// because the contract keeps tie for an undecided choice, and "built.choice" is dropped with the rule used): by the
    /// household's labour when 'econ.free_h' is known (fewest hours, then least wood, then key), otherwise by
    /// least wood (wood_kg hi) then key, so a spec exists whenever a variant does.
    fn choose(&self, kind: &PropKey, facts: &BuiltFacts) -> BuiltResult {
        let k = kind.as_str();
        let facts = facts.normalized();
        if !matches!(k, "door" | "door_in" | "window") {
            return self.fabric(k, &facts);
        }
        let (vs, mut dropped) = self.door_variants(k, &facts);
        for (n, _) in QUANTITIES {
            if !vs.is_empty() && vs.iter().any(|v| v.quant(n).is_none()) {
                drop(&mut dropped, n, "not_compared");
            }
        }
        dropped.sort();
        dropped.dedup();
        let front = pareto(&vs);
        let mut keys: Vec<PropKey> = front
            .iter()
            .filter_map(|v| PropKey::new(&v.key).ok())
            .collect();
        keys.sort();
        match front.len() {
            0 => BuiltResult::none(Vec::new(), false, dropped),
            1 => result_of(front[0], keys, false, dropped),
            _ => {
                let by_labour = facts.econ.as_ref().and_then(|e| e.free_h).is_some();
                let best = front.iter().min_by(|a, b| {
                    let lab = if by_labour {
                        a.hours.lo.total_cmp(&b.hours.lo)
                    } else {
                        std::cmp::Ordering::Equal
                    };
                    lab.then(wood_hi(a).total_cmp(&wood_hi(b)))
                        .then(a.key.cmp(&b.key))
                });
                // the contract keeps 'tie' for an undecided choice (no spec): a broken tie is a decision, logged
                drop(
                    &mut dropped,
                    "built.choice",
                    if by_labour {
                        "tie_broken_by_labour"
                    } else {
                        "tie_broken_by_wood"
                    },
                );
                dropped.sort();
                match best {
                    Some(b) => result_of(b, keys, false, dropped),
                    None => BuiltResult::none(keys, true, dropped),
                }
            }
        }
    }
}
