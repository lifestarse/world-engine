//! The daily stepper (s10 3.3-3.8). Every roll is `DiceSource(Hazard).unit(RollKey("hz", day, purpose, ..))`,
//! so a day is a pure function of (state, site, tables, weather, day, dice).

use super::site::{epicentre_km, Site};
use super::tables::{HazardTables, QuakeRow};
use super::types::*;
use crate::physics::ground::{
    goes_down, pick_by_weight, poisson_from_u, slope_fails, snow_fails, soil_water_mm, wettest_mm,
    HILL_REGROWS_Y, HOLLOWS, SNOW_PATHS,
};
use crate::physics::quake::{
    aftershock_magnitude, aftershock_n, collapse_share, mmi_at, quake_level, FELT_MMI,
};
use crate::physics::sky::*;
use crate::physics::{EARTH_DAY_MIN, JULIAN_DAYS};
use we_checks::{DiceSource, RollKey};
use we_core::math::{cos, exp, ln, round_to, sqrt, tan, to_rad, PI};
use we_core::rng::KeyPart;

/// New snow density, kg/m3.
pub const NEW_SNOW_KG_M3: f64 = 100.0;
/// Smallest tsunami wave reported, m.
pub const TSUNAMI_MIN_M: f64 = 0.5;
/// Least slope of the ground beside a river, degrees.
pub const MIN_SLOPE_DEG: f64 = 0.05;
/// Keep a main shock while it expects one felt aftershock per this many days.
pub const MAIN_KEEP_N: f64 = 0.01;

/// Hours of the window of new snow and of flood water: 3 days of 24 h, whatever the length of the world day.
pub const WINDOW_H: usize = 72;

/// Sum over the last `span` world days of `days` (oldest first); of the oldest day in part, its share.
fn window_before(days: &[f64], span: f64) -> f64 {
    let span = span.max(0.0);
    let whole = span.floor();
    let from = days.len().saturating_sub(whole as usize);
    let part = if from > 0 {
        days[from - 1] * (span - whole)
    } else {
        0.0
    };
    part + days[from..].iter().sum::<f64>()
}

/// Add today's value and forget the days no window of `keep` days needs.
fn remember(days: &mut Vec<f64>, today: f64, keep: usize) {
    days.push(today);
    let old = days.len().saturating_sub(keep);
    days.drain(..old);
}

/// A uniform in [0, 1) for a hazard roll.
pub fn u01(dice: &DiceSource, parts: impl KeyPart) -> f64 {
    dice.unit(&RollKey::new(("hz", parts)))
}

/// Smoke horizon: how far a plume top is visible on a sphere, km (Earth, 1 km ~ 112.9 km).
pub fn horizon_km(radius_km: f64, plume_top_m: f64) -> f64 {
    sqrt(2.0 * radius_km * 1000.0 * plume_top_m) / 1000.0
}

struct Out {
    day: WorldDay,
    day_min: i64,
    events: Vec<HazardEvent>,
}

impl Out {
    fn push(
        &mut self,
        sub: impl std::fmt::Display,
        minute: DayMinute,
        dur_min: i64,
        near: bool,
        data: HazardKind,
    ) {
        let id = format!("{}.d{}.{}", data.code(), self.day, sub);
        self.events.push(HazardEvent {
            id,
            day: self.day,
            minute,
            dur_min,
            near,
            start: self.day * self.day_min + minute,
            data,
        });
    }
}

fn shake(out: &mut Out, sub: String, mw: f64, d: f64, minute: DayMinute, main: bool) {
    let mmi = mmi_at(mw, d);
    if mmi < FELT_MMI {
        return;
    }
    let data = HazardKind::Quake {
        mw: round_to(mw, 2),
        dist_km: round_to(d, 2),
        mmi: round_to(mmi, 2),
        collapse: round_to(collapse_share(mmi), 4),
        main,
        level: quake_level(mmi),
    };
    out.push(sub, minute, 1, true, data);
}

fn finite(x: f64) -> f64 {
    if x.is_finite() {
        x
    } else {
        0.0
    }
}

fn pos(x: f64) -> f64 {
    if x.is_finite() && x > 0.0 {
        x
    } else {
        0.0
    }
}

/// [NEW] One weather hour over the snow of a site (s09 3.16), under the sunlight of its hour; returns the melt, mm. `unseen_mm` is the most
/// older snow that may still lie (`HazardState::snow_unseen_mm`): it shrinks by the melt the stepped pack
/// had no snow for, reckoned at the albedo of fresh snow (the least melt). An hour that cannot be stepped
/// may have brought snow: no bound any more.
pub fn step_snow(
    snow: &mut we_environ::snow::SnowState,
    unseen_mm: &mut Option<f64>,
    row: &HazardHour,
) -> f64 {
    let flux = row.flux_ratio;
    let w = row.to_environ();
    let Ok(melt) = snow.step_hour(&w, flux) else {
        *unseen_mm = None;
        return 0.0;
    };
    let spare = we_environ::snow::melt_potential_mm(&w, we_environ::snow::ALBEDO_FRESH, flux, 1.0)
        .map_or(0.0, |p| (p - melt).max(0.0));
    *unseen_mm = unseen_mm.map(|mm| (mm - spare).max(0.0));
    melt
}

/// Step one world day. Empty `hours` -> no events and no state change.
#[allow(clippy::too_many_arguments)]
pub fn step_day(
    state: &mut HazardState,
    site: &Site,
    tables: &HazardTables,
    hours: &DayHours,
    month: &MonthClimate,
    day: WorldDay,
    day_min: i64,
    settle_km: f64,
    dice: &DiceSource,
    params: &HazardParams,
) -> Vec<HazardEvent> {
    if hours.is_empty() {
        return Vec::new();
    }
    // [NEW] [unverified] A year of normal precipitation bounds the snow lying before the first stepped day
    // (DECISIONS.md 56). A wet month of a year of unknown length gives no bound.
    let norm = month.norm_precip_mm.max(0.0);
    if state.snow_unseen_mm.is_none()
        && month.norm_precip_mm.is_finite()
        && (month.months_per_year > 0.0 || norm <= 0.0)
    {
        state.snow_unseen_mm = Some(month.months_per_year.max(0.0) * norm);
    }
    let day_min = day_min.max(1);
    let n_h = hours.rows.len();
    let mut out = Out {
        day,
        day_min,
        events: Vec::new(),
    };
    let horizon = horizon_km(site.radius_km, params.plume_top_m);
    let slow = if site.fuel == Some(Fuel::Timber) {
        Fuel::Timber
    } else {
        Fuel::Litter
    };
    // The 3-day window in world days, and the rows of today inside it.
    let window = WINDOW_H as f64 * 60.0 / day_min as f64;
    let keep = (window.ceil() as usize).max(3);
    let recent = n_h.saturating_sub(WINDOW_H);
    let profile = params.tree_profile(site.biome);
    let max_fires = params.max_fires;

    let (mut gust_max, mut gust_h, mut ros_max, mut thunder_h) = (0.0f64, 0usize, 0.0f64, 0u32);
    // The same gust in the air the damage curves were measured in (equal pressure).
    let mut gust_eq = 0.0f64;
    // The first and the last hour with thunder.
    let mut thunder_span: Option<(usize, usize)> = None;
    let (mut snow_day, mut rain_on_snow) = (0.0, 0.0); // snow of the rows inside the window
    let mut raw_inputs = Vec::with_capacity(n_h);
    let mut rains = Vec::with_capacity(n_h);
    for (h, row) in hours.rows.iter().enumerate() {
        // The trace of snow in a rain is water here, as it is for the pack below.
        let w = row.to_environ();
        let (temp, rh, rain, wind) = (
            finite(row.temp_c),
            if row.rh_pct.is_finite() {
                row.rh_pct
            } else {
                50.0
            },
            w.rain_mm,
            pos(row.wind_ms),
        );
        rains.push(rain);
        // 1. fuels
        for f in Fuel::ALL {
            let m = state.fuel_m(f);
            state.fuel.insert(f, step_fuel(m, temp, rh, rain, f));
        }
        // 2. rain on snow
        if state.swe_mm > 0.0 {
            rain_on_snow += rain;
        }
        // 3. snow
        let mut snow = we_environ::snow::SnowState {
            swe_mm: state.swe_mm,
            melted: state.snow_melted,
        };
        let melt = step_snow(&mut snow, &mut state.snow_unseen_mm, row);
        state.swe_mm = snow.swe_mm;
        state.snow_melted = snow.melted;
        raw_inputs.push(rain + melt);
        state.rain72.push_back(rain + melt);
        while state.rain72.len() > WINDOW_H {
            state.rain72.pop_front();
        }
        if h >= recent {
            snow_day += w.snow_mm;
        }
        // 4. gust
        let gust = pos(row.gust_ms);
        if gust > gust_max {
            gust_max = gust;
            gust_h = h;
            gust_eq = equal_pressure_gust(gust, air_density(row.pressure_hpa, temp, site.r_dry));
        }
        // 5. danger
        let covered = state.swe_mm > 0.0;
        let bar = row.pressure_hpa / 1000.0;
        let flames = we_core::air::open_fire_lives(site.o2_share * bar, bar);
        let ros = if covered || !flames {
            0.0
        } else {
            fire_danger(site.fuel, site.fuel.map_or(0.0, |f| state.fuel_m(f)), wind)
        };
        ros_max = ros_max.max(ros);
        // 6. thunder
        if row.thunder {
            thunder_h += 1;
            thunder_span = Some((thunder_span.map_or(h, |(first, _)| first), h));
            let flash = flashes_per_km2(f64::from(thunder_h), params.flash_exponent)
                - flashes_per_km2(f64::from(thunder_h - 1), params.flash_exponent);
            let feeds = |f: &Fuel| state.load(*f) > 0.0;
            if let (Some(fuel), false) = (site.fuel.filter(feeds), covered || !flames) {
                let rho = flash * lightning_fire_p(fuel, state.fuel_m(fuel), temp);
                if rho > 0.0 {
                    let mut r2 = settle_km * settle_km;
                    for k in 0..max_fires {
                        let e = -ln((1.0 - u01(dice, (day, "ign", h as u32, k as u32))).max(1e-12));
                        r2 += e / (PI * rho);
                        let r = sqrt(r2);
                        if r > horizon {
                            break;
                        }
                        state.fire_n += 1;
                        // Nobody in town knows of it before its smoke is seen (7).
                        let id = format!("wf{}", state.fire_n);
                        let bearing =
                            round_to(360.0 * u01(dice, (day, "ignb", h as u32, k as u32)), 1);
                        state.fires.push(Wildfire {
                            id,
                            day0: day,
                            dist_km: round_to(r, 3),
                            bearing_deg: bearing,
                            fuel,
                            head_m: 0.0,
                            area_ha: 0.0,
                            ros_m_s: 0.0,
                            front_m: 0.0,
                            seen: false,
                            at: false,
                            out: false,
                        });
                    }
                    state
                        .fires
                        .sort_by(|a, b| a.dist_km.total_cmp(&b.dist_km).then(a.id.cmp(&b.id)));
                    state.fires.truncate(max_fires);
                }
            }
            let a = PI * settle_km * settle_km;
            let dry_roof = state.fuel_m(Fuel::Timber) < Fuel::Timber.mx_pct();
            let p_roof = flash * a * LCC_SHARE * if dry_roof && flames { 1.0 } else { 0.0 };
            if u01(dice, (day, "roof", h as u32)) < 1.0 - exp(-p_roof) {
                out.push(
                    format!("h{h}"),
                    hours.minute(h, day_min) + 30,
                    60,
                    true,
                    HazardKind::LightningFire {
                        roll: u01(dice, (day, "roofwho", h as u32)),
                    },
                );
            }
        }
        // 7. spread
        let wind_from = finite(row.wind_dir_deg);
        let covered = state.swe_mm > 0.0;
        let country_ha = PI * horizon * horizon * 100.0;
        for f in state.fires.iter_mut().filter(|f| !f.out) {
            let load = state.load_kg_m2.unwrap_or(f.fuel.load_kg_m2());
            let own_wet = state.fuel.get(&f.fuel).copied().unwrap_or(M_INIT) >= f.fuel.mx_pct();
            let slow_m = state.fuel.get(&slow).copied().unwrap_or(M_INIT);
            let dead = if params.legacy_extinction {
                slow_m >= f.fuel.mx_pct()
            } else {
                own_wet || slow_m >= slow.mx_pct()
            };
            if covered || dead || !flames || load <= 0.0 {
                f.out = true;
                continue;
            }
            let m = state.fuel.get(&f.fuel).copied().unwrap_or(M_INIT);
            let along = cos(to_rad(wind_from - f.bearing_deg));
            let toward = ros_m_s(f.fuel, m, wind, along, false);
            let head = ros_m_s(f.fuel, m, wind, 1.0, false);
            f.ros_m_s = head;
            f.head_m += head * 3600.0;
            let lb = length_breadth(wind, f.fuel);
            let was = f.area_ha;
            f.area_ha = PI / 4.0 * f.head_m * f.head_m / lb / 1e4;
            // The ground of the country burns with it.
            state.burnt = (state.burnt + (f.area_ha - was).max(0.0) / country_ha).min(1.0);
            f.front_m = f.head_m / lb;
            if !f.at {
                f.dist_km = (f.dist_km - toward * 3.6).max(0.0);
                let top = smoke_rise_m(
                    fire_burn_kg_s(head, f.front_m, load),
                    m,
                    wind,
                    site.g_m_s2,
                    row.pressure_hpa,
                    site.cp_j_kg_k / site.r_dry,
                )
                .min(params.plume_top_m);
                if !f.seen && f.dist_km <= horizon_km(site.radius_km, top) {
                    f.seen = true;
                    out.push(
                        &f.id,
                        hours.minute(h, day_min),
                        1,
                        false,
                        HazardKind::Wildfire {
                            fire: f.id.clone(),
                            dist_km: round_to(f.dist_km, 2),
                            bearing: f.bearing_deg,
                            cause: IgnitionCause::Lightning,
                        },
                    );
                }
                if f.dist_km <= settle_km {
                    f.at = true;
                    let tm = state.fuel.get(&Fuel::Timber).copied().unwrap_or(M_INIT);
                    let bldg_p = ignition_probability(temp, tm, IgnitionTool::Ember, Fuel::Timber);
                    let data = HazardKind::WildfireReach {
                        fire: f.id.clone(),
                        fuel: f.fuel,
                        moisture: round_to(m, 2),
                        ros: round_to(toward, 4),
                        bearing: f.bearing_deg,
                        bldg_p: round_to(bldg_p, 4),
                    };
                    out.push(&f.id, hours.minute(h, day_min), day_min, true, data);
                } else if f.dist_km > horizon {
                    f.out = true;
                }
            }
        }
    }
    state.fires.retain(|f| !f.out);

    // 2. new snow
    let hn_cm = snow_day * 1000.0 / NEW_SNOW_KG_M3 / 10.0;
    let hn3 = window_before(&state.hn, window - 1.0) + hn_cm;
    remember(&mut state.hn, hn_cm, keep);

    // 3. thunder
    if let Some((first, last)) = thunder_span {
        out.push(
            "all",
            hours.minute(first, day_min),
            (last - first + 1) as i64 * 60,
            true,
            HazardKind::Thunder {
                hours: thunder_h,
                ng: round_to(
                    flashes_per_km2(f64::from(thunder_h), params.flash_exponent),
                    4,
                ),
            },
        );
    }
    // 4. storm
    let lvl = wind_damage(gust_eq);
    let trees = tree_down_share(gust_eq, profile);
    if lvl > 0 || trees > 0.0 {
        out.push(
            format!("h{gust_h}"),
            hours.minute(gust_h, day_min),
            180,
            true,
            HazardKind::Storm {
                gust_ms: round_to(gust_eq, 1),
                level: lvl,
                trees: round_to(trees, 3),
                cover: site.cover,
            },
        );
    }
    // 5. flood
    let inputs = match params.routing_lag_h {
        Some(lag) if lag > 0.0 => {
            let (routed, store) = route_linear(&raw_inputs, lag, state.route_store);
            state.route_store = store;
            routed
        }
        _ => raw_inputs.clone(),
    };
    let inputs = &inputs[recent..];
    let inp: f64 = inputs.iter().sum();
    let in_prev = window_before(&state.in3, window - 1.0);
    remember(&mut state.in3, inp, keep);
    let law = &site.channel;
    // The window is 3 days of 24 h, so the year of the precipitation is counted in them too.
    let (stage, bank_ratio) = flood_stage(in_prev + inp, site.precip_mm, JULIAN_DAYS, law);
    let prev = state.stage;
    state.stage = stage;
    if let (Some(q), Some(d_km)) = (site.river_q_m3s, site.river_dist_km) {
        let over = overbank_depth_m(Some(q), stage, bank_ratio, law);
        // the lowest ground of the settlement: the edge of its disc nearest to the river, or the bank itself.
        // How deep it is elsewhere in the settlement is `flood_depth_at`.
        let above = (d_km - settle_km.max(0.0)).max(0.0)
            * 1000.0
            * tan(to_rad(site.slope_deg.max(MIN_SLOPE_DEG)));
        let depth = over - above;
        if depth > 0.0 {
            let depths = flood_depths(
                Some(q),
                in_prev,
                inputs,
                site.precip_mm,
                above,
                JULIAN_DAYS,
                law,
            );
            let rise = max_rise(&depths);
            let mut wettest = 0usize;
            for (i, &r) in rains.iter().enumerate() {
                if r > rains[wettest] {
                    wettest = i;
                }
            }
            let flow = river_speed_ms(q * bank_ratio * stage, q * bank_ratio, law);
            let data = HazardKind::Flood {
                depth_m: round_to(depth, 2),
                rise_m_h: round_to(rise, 3),
                fast: flood_fast(rise, depth),
                onset: prev <= 1.0,
                flow_ms: round_to(flow, 2),
            };
            out.push("all", hours.minute(wettest, day_min), day_min, true, data);
        }
    }
    // 6. landslide / mudflow: the water in the soil brings down the hollows that hold worst; one that went is bare until its
    // soil has gathered again
    let g = site.g_m_s2;
    let earth_days = day_min as f64 / EARTH_DAY_MIN;
    let bare = state
        .slid
        .get_or_insert_with(|| slope_fails(wettest_mm(site.precip_mm), site.up_deg, g));
    *bare *= exp(-earth_days / (HILL_REGROWS_Y * JULIAN_DAYS));
    let fails = slope_fails(soil_water_mm(state.rain72.iter()), site.up_deg, g);
    let down = goes_down(fails, bare) * HOLLOWS;
    let n = poisson_from_u(u01(dice, (day, "slide")), down);
    if n > 0 {
        let minute = hours.minute(
            (u01(dice, (day, "slidem")) * n_h as f64).floor() as usize,
            day_min,
        );
        let roll = u01(dice, (day, "slidew"));
        let data = if site.river_dist_km.is_some_and(|d| d < 1.0) {
            HazardKind::Mudflow { n, roll }
        } else {
            HazardKind::Landslide { n, roll }
        };
        out.push("all", minute, 10, true, data);
    }
    // 7. avalanche: the snow of these days pulls down the slope; a path that let go of it waits for new snow
    state.snow_gone *= (1.0 - 1.0 / window.max(1.0)).max(0.0);
    let new_mm = hn3 * NEW_SNOW_KG_M3 / 100.0;
    let fails = snow_fails(new_mm, rain_on_snow, state.swe_mm, site.up_deg, g);
    let down = goes_down(fails, &mut state.snow_gone) * SNOW_PATHS;
    let n = poisson_from_u(u01(dice, (day, "aval")), down);
    if n > 0 {
        let minute = hours.minute(
            (u01(dice, (day, "avalm")) * n_h as f64).floor() as usize,
            day_min,
        );
        out.push(
            "all",
            minute,
            5,
            true,
            HazardKind::Avalanche {
                n,
                roll: u01(dice, (day, "avalw")),
            },
        );
    }
    // 8. quakes
    step_quakes(state, &tables.quakes, &mut out, day, day_min, dice);
    // 9. drought
    let dry = month.spi3 <= -1.0;
    if dry != state.drought {
        let data = if dry {
            HazardKind::Drought {
                loss: round_to(month.crop_loss(site.t_mean_c, site.precip_mm), 3),
                spi3: round_to(month.spi3, 2),
            }
        } else {
            HazardKind::DroughtEnd {
                spi3: round_to(month.spi3, 2),
            }
        };
        out.push("all", 0, day_min, true, data);
        state.drought = dry;
    }
    // 10. summary
    state.today = DaySummary {
        ros_max,
        swe: state.swe_mm,
        hn3_cm: hn3,
        stage,
        gust_max,
        thunder_h,
        fuel: state.fuel.clone(),
    };
    state.day = Some(day);
    out.events
}

fn step_quakes(
    state: &mut HazardState,
    rows: &[QuakeRow],
    out: &mut Out,
    day: WorldDay,
    day_min: i64,
    dice: &DiceSource,
) {
    let day_earth = day_min as f64 / EARTH_DAY_MIN;
    let lam: f64 = rows.iter().map(|r| r.rate).sum();
    if !rows.is_empty() && u01(dice, (day, "eq")) < 1.0 - exp(-lam) {
        let w: Vec<f64> = rows.iter().map(|r| r.rate).collect();
        if let Some(i) = pick_by_weight(&w, u01(dice, (day, "eqrow"))) {
            let r = rows[i];
            let minute = (u01(dice, (day, "eqm")) * day_min as f64).floor() as i64;
            // the shock starts somewhere along the fault; its aftershocks start there too
            let d = epicentre_km(r.dist_km, r.length_km, r.along, u01(dice, (day, "eqpos")));
            shake(out, "main".into(), r.mw, d, minute, true);
            state.mains.push(MainShock {
                mw: r.mw,
                day,
                dist_km: d,
                minute,
            });
        }
    }
    let mut keep = Vec::new();
    for m in std::mem::take(&mut state.mains) {
        let age = day - m.day;
        let t0 = age as f64 * day_earth;
        let t1 = t0 + day_earth;
        let floor = (m.mw - 2.0).max(4.0);
        let start = if age == 0 { m.minute } else { 0 };
        let n = aftershock_n(m.mw, floor, t0, t1);
        let count = poisson_from_u(u01(dice, (day, "as", m.day)), n);
        for j in 0..count {
            let mw = aftershock_magnitude(m.mw, floor, u01(dice, (day, "asm", m.day, j)));
            let span = (day_min - start).max(1) as f64;
            let minute = start + (u01(dice, (day, "ast", m.day, j)) * span).floor() as i64;
            shake(
                out,
                format!("as{}.{j}", m.day),
                mw,
                m.dist_km,
                minute,
                false,
            );
        }
        if aftershock_n(m.mw, floor, t1, t1 + day_earth) >= MAIN_KEEP_N {
            keep.push(m);
        }
    }
    state.mains = keep;
}

/// Whether any rain falls from the eruption hour to the end of the day (s10 item 16).
/// A minute past the last row uses the last row (`DayHours::row_at`); empty input or non-finite rain counts as dry.
pub fn wet_from(hours: &DayHours, minute: DayMinute) -> bool {
    let Some(from) = hours.row_at(minute) else {
        return false;
    };
    hours.rows[from..]
        .iter()
        .any(|h| h.rain_mm.is_finite() && h.rain_mm > 0.0)
}
