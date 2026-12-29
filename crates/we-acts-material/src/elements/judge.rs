//! Judges an act with fire, water, ice or shelter by its conditions, tools, needs and bound things, and lists its plan steps.

use super::*;

/// Active conditions (s12 3.5.2).
pub fn conditions(f: &ElFacts) -> BTreeSet<&'static str> {
    let t = &data().world.thresholds;
    let e = &f.env;
    let mut c = BTreeSet::new();
    let open = !e.indoors;
    if open && e.rain_mm >= t.rain_mm_h {
        c.insert("rain_open");
    }
    if open && e.rain_mm >= t.heavy_rain_mm_h {
        c.insert("heavy_rain_open");
    }
    if open && e.wind_ms >= t.wind_ms {
        c.insert("wind_open");
    }
    if open && e.wind_ms >= t.strong_wind_ms {
        c.insert("strong_wind_open");
    }
    if e.lux.is_some_and(|l| l < t.dark_lux) && !f.lit_light_held() && !f.lit_within(t.warm_reach_m)
    {
        c.insert("dark");
    }
    if f.fuel_wet {
        c.insert("wet_fuel");
    }
    if f.lit_within(t.fire_reach_m) || f.lit_light_held() {
        c.insert("flame_at_hand");
    }
    if f.water_held() {
        c.insert("water_in_hand");
    }
    if e.water.flow_ms >= t.fast_water_ms {
        c.insert("fast_water");
    }
    if f.deep() {
        c.insert("deep_edge");
    }
    if e.water.temp_c.is_some_and(|x| x < t.cold_water_c) {
        c.insert("cold_water");
    }
    if matches!(e.footing.as_deref(), Some("poor" | "ice")) {
        c.insert("bad_footing");
    }
    if f.frozen_ground
        .unwrap_or(e.surface.as_deref() == Some("ice"))
    {
        c.insert("frozen_ground");
    }
    if e.surface.as_deref() == Some("mud") {
        c.insert("mud");
    }
    if f.hand_factor < t.hand_factor_cold {
        c.insert("cold_hands");
    }
    if f.any_tag("dig_shovel") || f.any_tag("dig_hoe") {
        c.insert("dig_tool");
    }
    if f.any_tag("blade") {
        c.insert("blade");
    }
    c
}

/// flame_method(): flame_at_hand | igniter | friction | None.
pub fn flame_method(f: &ElFacts) -> Option<&'static str> {
    let c = conditions(f);
    if c.contains("flame_at_hand") {
        Some("flame_at_hand")
    } else if f.any_tag("igniter") {
        Some("igniter")
    } else if f.materials.contains("branches") && f.abilities.hands >= 2 && !c.contains("rain_open")
    {
        Some("friction")
    } else {
        None
    }
}

/// dig_tool(): best of shovel, hoe, stick, poor; else hands; else paws.
pub fn dig_tool(f: &ElFacts) -> Option<&'static str> {
    for t in ["dig_shovel", "dig_hoe", "dig_stick", "dig_poor"] {
        if f.any_tag(t) {
            return Some(t);
        }
    }
    if f.abilities.hands >= 1 {
        Some("hands")
    } else if f.abilities.paws || f.abilities.dig {
        Some("paws")
    } else {
        None
    }
}

/// ice_tool(): ice_pick, ice_tool, heavy_strike, ice_tool_poor; else a stone; else hooves.
pub fn ice_tool(f: &ElFacts) -> Option<&'static str> {
    for t in ["ice_pick", "ice_tool", "heavy_strike", "ice_tool_poor"] {
        if f.any_tag(t) {
            return Some(t);
        }
    }
    if f.materials.contains("stones") && f.abilities.hands >= 1 {
        Some("heavy_strike")
    } else if f.abilities.hooves {
        Some("hooves")
    } else {
        None
    }
}

/// Shelter kinds feasible here, in order.
pub fn shelter_kinds(f: &ElFacts) -> Vec<&'static str> {
    let w = &data().world;
    data::SHELTER_ORDER
        .into_iter()
        .filter(|k| {
            let s = &w.shelter_kinds[*k];
            s.needs.iter().all(|m| f.materials.contains(m))
                && s.needs_tag.as_ref().is_none_or(|t| f.any_tag(t))
        })
        .collect()
}

/// The shelter an act builds: the kind its manner names when it is feasible here, else the first feasible.
pub(super) fn shelter_method(fr: &ElFrame, f: &ElFacts) -> Option<String> {
    let kinds = shelter_kinds(f);
    fr.manner
        .clone()
        .filter(|m| kinds.contains(&m.as_str()))
        .or_else(|| kinds.first().map(|s| s.to_string()))
}

/// Whether a drain bails (a vessel is at hand) or digs a channel.
pub(super) fn has_bail(f: &ElFacts) -> bool {
    f.any_tag("bail") || f.any_tag("container")
}

impl ElFrame {
    pub fn new(class: &str) -> ElFrame {
        let class = if class.starts_with("el.") {
            class.to_string()
        } else {
            format!("el.{class}")
        };
        ElFrame {
            class,
            roles: BTreeMap::new(),
            manner: None,
            amount: None,
            topic: None,
            destination_person: false,
        }
    }
}

pub(super) fn refuse(code: &str) -> FamRefusal {
    let r = FamRefusal::new(ELEMENTS, code);
    if ATTEMPT.contains(&code) {
        r.tried(10.0)
    } else {
        r
    }
}

/// Whether el.kindle or el.feed has fuel of its own: a thing at hand that burns, the stack that lies ready (it is
/// lit as it is), or the torch or candle to be lit. Without it the need "fuel" can still pass by the branches,
/// grass or leaves of the place (s12 3.5.2), which are no thing of the facts: 'bind' leaves the fuel open, and a
/// port that cannot gather it there has nothing to burn. `fr` is bound.
pub fn fuel_at_hand(c: &ElClass, fr: &ElFrame, f: &ElFacts) -> bool {
    let kindled = c.key == "el.kindle"
        && (f.laid_fuel || taken(fr, f, "material").is_some_and(ElItem::is_light));
    kindled || f.all().any(ElItem::burns)
}

/// One need predicate; Err(reason) on failure.
pub fn need(n: &str, c: &ElClass, fr: &ElFrame, f: &ElFacts) -> Result<(), &'static str> {
    let t = &data().world.thresholds;
    let cond = conditions(f);
    let ok = |b: bool, r: &'static str| if b { Ok(()) } else { Err(r) };
    match n {
        "able" => ok(f.able, "unable"),
        "hands" => {
            if f.abilities.hands < c.species.hands && !c.species.beast_ok {
                Err("species_cannot")
            } else if f.hands_bound && c.species.hands > 0 {
                Err("no_hands")
            } else {
                Ok(())
            }
        }
        "ability" => match c.species.ability.as_deref() {
            Some("fire") => ok(f.abilities.fire, "species_cannot"),
            Some("dig") => ok(f.abilities.dig || f.abilities.paws, "species_cannot"),
            _ => Ok(()),
        },
        "breath" => {
            if !f.abilities.breath {
                Err("species_cannot")
            } else {
                ok(!f.winded, "no_breath")
            }
        }
        "load_ok" => ok(f.load_ok, "too_heavy"),
        "fuel" => ok(
            fuel_at_hand(c, fr, f)
                || ["branches", "grass", "leaves"]
                    .iter()
                    .any(|m| f.materials.contains(*m)),
            "no_fuel",
        ),
        "flame_source" => ok(flame_method(f).is_some(), "no_flame"),
        "not_underwater" => ok(!f.deep(), "underwater"),
        "air_for_fire" => ok(f.o2_ok, "no_air"),
        "fire_lit_reach" => ok(
            f.lit_within(t.fire_reach_m) || (f.fires.iter().any(|x| x.lit) && f.can_move_to_fire()),
            "no_fire_lit",
        ),
        "fire_reach" | "fire_reach_any" => {
            ok(f.fires.iter().any(|x| x.lit || x.smoulder), "no_fire")
        }
        "fire_lit_near" => ok(
            f.lit_within(t.warm_reach_m) || (f.fires.iter().any(|x| x.lit) && f.can_move_to_fire()),
            "no_fire_lit",
        ),
        "fire_carrier" => ok(
            f.any_tag("coal_carrier") || f.any_tag("fireproof") || f.any_tag("torch"),
            "no_fire_carrier",
        ),
        "patient_held_or_near" => ok(
            fr.roles.contains_key("patient")
                || ["heatable", "food", "water", "container"]
                    .iter()
                    .any(|x| f.any_tag(x)),
            "no_patient",
        ),
        // A lit fire or the open air always dries (fire.dry / water.dry); the open-rain refusal
        // belongs to not_raining_open, so rain without fire refuses "raining" (s12 6 elements; Python
        // _n_dry_source is a no-op).
        "dry_source" => Ok(()),
        "not_raining_open" => ok(
            !(cond.contains("rain_open")
                && !f.lit_within(t.warm_reach_m)
                && f.env.cover.is_empty()),
            "raining",
        ),
        "fireproof_container" => ok(f.any_tag("fireproof"), "no_fireproof"),
        "water_in_container" => {
            let boil_ok = c.key == "el.boil"
                && f.any_tag("fireproof")
                && need("water_source", c, fr, f).is_ok();
            ok(f.water_held() || boil_ok, "no_water_in_hand")
        }
        "lit_light_held" => ok(f.lit_light_held(), "no_light"),
        "container" => ok(f.any_tag("container") || f.any_tag("sheet"), "no_container"),
        "water_source" => ok(
            f.env.water.depth_m > 0.0 || f.water_near.is_some() || cond.contains("rain_open"),
            "no_water_source",
        ),
        "outdoors" => ok(!f.env.indoors, "indoors"),
        "flowing_shallow" => ok(
            (f.env.water.flow_ms > 0.0 && t.shallow_wades.contains(&f.env.water.wade))
                || matches!(f.water_near.as_deref(), Some("stream" | "brook" | "ditch")),
            "no_flow",
        ),
        "dam_material" => ok(
            ["stones", "earth", "branches", "mud", "sand"]
                .iter()
                .any(|m| f.materials.contains(*m)),
            "no_material",
        ),
        "diggable" => {
            if f.env.surface.as_deref() == Some("shallow_water")
                || !["earth", "sand", "mud", "snow"]
                    .iter()
                    .any(|m| f.materials.contains(*m))
            {
                return Err("not_diggable");
            }
            let tool = dig_tool(f);
            ok(
                !(cond.contains("frozen_ground")
                    && !matches!(tool, Some("dig_shovel" | "dig_hoe"))
                    && ice_tool(f).is_none()),
                "not_diggable",
            )
        }
        "standing_water" => ok(
            matches!(f.env.surface.as_deref(), Some("shallow_water" | "mud"))
                || f.standing_water
                || matches!(
                    f.env.water.kind.as_deref(),
                    Some("pond" | "puddle" | "pool" | "marsh")
                ),
            "no_standing_water",
        ),
        "bail_or_dig" => ok(
            f.any_tag("bail") || f.any_tag("container") || dig_tool(f).is_some(),
            "nothing_to_bail",
        ),
        "ice_here" => ok(
            f.ice
                || f.env.surface.as_deref() == Some("ice")
                || (f.env.water.temp_c.is_some_and(|x| x <= 0.0) && f.env.air_c < 0.0),
            "no_ice",
        ),
        "ice_tool" => ok(ice_tool(f).is_some(), "nothing_to_break"),
        "snow_or_ice_at_hand" => ok(
            f.env.snow_we_mm >= t.snow_we_mm_min
                || matches!(f.env.surface.as_deref(), Some("snow" | "ice"))
                || f.ice
                || f.held.iter().any(|i| i.spec == "snow" || i.spec == "ice"),
            "no_snow",
        ),
        "cover_or_lee" => Ok(()),
        "shelter_material" => ok(!shelter_kinds(f).is_empty(), "no_material"),
        "wallow_medium" => ok(
            matches!(
                f.env.surface.as_deref(),
                Some("mud" | "shallow_water" | "snow")
            ) || f.env.water.depth_m > 0.0,
            "no_medium",
        ),
        _ => Ok(()),
    }
}

/// The thing at hand that has a role.
pub(super) fn taken<'a>(fr: &ElFrame, f: &'a ElFacts, role: &str) -> Option<&'a ElItem> {
    let id = fr.roles.get(role)?;
    f.all().find(|i| i.id == *id)
}

/// Whether the things of the bound frame will do for the act; Err(reason) for one the port could not use. A
/// named thing is never replaced by another ('bind'), so the act is refused (DECISIONS 45). The needs ask only
/// whether there is such a thing at all.
pub(super) fn fit(c: &ElClass, fr: &ElFrame, f: &ElFacts) -> Result<(), &'static str> {
    let ok = |b: bool, r: &'static str| if b { Ok(()) } else { Err(r) };
    let has = |role: &str, tags: &[&str]| {
        taken(fr, f, role).is_some_and(|i| tags.iter().any(|t| i.has(t)))
    };
    match c.key.as_str() {
        "el.kindle" | "el.feed" => match fr.roles.get("material") {
            // The branches and the stack of the place and the wood of a store are no things of the facts.
            None | Some(EntityId::Place(_) | EntityId::Good(_)) => Ok(()),
            Some(_) => ok(
                taken(fr, f, "material")
                    .is_some_and(|i| i.burns() || (c.key == "el.kindle" && i.is_light())),
                "not_fuel",
            ),
        },
        "el.set_fire" => match fr.roles.get("patient") {
            None => Err("no_patient"),
            // Of a place its house can be set on fire, or the stack laid there.
            Some(p @ EntityId::Place(_)) => ok(
                (f.house_burns || f.laid_fuel) && f.at.as_ref() == Some(p),
                "not_fuel",
            ),
            Some(_) => ok(
                taken(fr, f, "patient").is_some_and(|i| i.burns() || i.is_light()),
                "not_fuel",
            ),
        },
        "el.pour" | "el.carry_water" => ok(
            taken(fr, f, "instrument").is_some_and(ElItem::water),
            "empty_vessel",
        ),
        "el.extinguish" if fr.roles.contains_key("instrument") => {
            let covers = |i: &ElItem| !i.worn && (i.has("smother") || i.has("smother_tool"));
            ok(
                taken(fr, f, "instrument").is_some_and(|i| i.water() || covers(i)),
                "empty_vessel",
            )
        }
        "el.draw_water" => ok(
            has("destination", &["water_holder", "container", "sheet"]),
            "no_container",
        ),
        "el.boil" => {
            ok(has("instrument", &["fireproof"]), "no_fireproof")?;
            // Another thing than the vessel is the water that is poured over into it.
            let poured = fr.roles.get("patient").filter(|p| {
                matches!(p, EntityId::Item(_)) && Some(*p) != fr.roles.get("instrument")
            });
            ok(
                poured.is_none() || taken(fr, f, "patient").is_some_and(ElItem::water),
                "empty_vessel",
            )
        }
        "el.melt_snow" => {
            ok(has("instrument", &["fireproof"]), "no_fireproof")?;
            let snow = fr
                .roles
                .get("patient")
                .filter(|p| matches!(p, EntityId::Item(_)));
            ok(
                snow.is_none()
                    || taken(fr, f, "patient").is_some_and(|i| i.spec == "snow" || i.spec == "ice"),
                "no_snow",
            )
        }
        "el.carry_fire" => ok(
            has(
                "instrument",
                &["coal_carrier", "fireproof", "torch", "light"],
            ),
            "no_fire_carrier",
        ),
        _ => Ok(()),
    }
}

/// judge(frame, facts) (s12 3.5.2): needs by stage Body -> Things -> Place; first failure wins. The
/// open roles are bound first ('bind'), and with the needs of the stage Things the things bound must fit.
pub fn judge(fr: &ElFrame, f: &ElFacts) -> Result<ElRuling, FamRefusal> {
    let fr = &bind(fr, f);
    let c = data()
        .classes
        .get(&fr.class)
        .ok_or_else(|| refuse("unclear"))?;
    for stage in [Stage::Body, Stage::Things, Stage::Place] {
        for n in c.needs.iter().filter(|n| stage_of(n) == stage) {
            need(n, c, fr, f).map_err(refuse)?;
        }
        if stage == Stage::Things {
            fit(c, fr, f).map_err(refuse)?;
        }
    }
    let cond = conditions(f);
    let shift: i32 = c
        .shifts
        .iter()
        .filter(|(k, _)| cond.contains(k.as_str()))
        .map(|(_, s)| *s)
        .sum();
    let check = c.skill.as_deref().and_then(skill_of).map(|s| {
        CheckSpec::new(
            s,
            shift_difficulty(
                difficulty_of(&c.difficulty).unwrap_or(Difficulty::Easy),
                shift,
            ),
        )
    });
    let cap = (c.key == "el.shelter" && !f.entered_cover(fr)).then_some(ElGrade::Partial);
    let port = if !f.lit_within(data().world.thresholds.warm_reach_m) {
        c.port_alt
            .get("no_fire")
            .cloned()
            .or_else(|| c.port.clone())
    } else {
        c.port.clone()
    };
    let society = c
        .society
        .iter()
        .filter_map(|s| match s.as_str() {
            "insult_if_person" => fr.destination_person.then(|| "insult".to_string()),
            "trespass_if_owned" => wronged("trespass", fr, f).map(|_| "trespass".to_string()),
            o => Some(o.to_string()),
        })
        .collect();
    Ok(ElRuling {
        class: c.key.clone(),
        check,
        shift,
        conditions: cond.iter().map(|s| s.to_string()).collect(),
        cap,
        port,
        society,
    })
}

/// plan_of(frame, facts): manner filters, release and scoop steps. The open roles are bound first.
pub fn plan_of(fr: &ElFrame, f: &ElFacts, port: Option<&str>) -> Vec<ElStep> {
    plan_bound(&bind(fr, f), f, port)
}

pub(super) fn plan_bound(fr: &ElFrame, f: &ElFacts, port: Option<&str>) -> Vec<ElStep> {
    let Some(c) = data().classes.get(&fr.class) else {
        return Vec::new();
    };
    let mut steps: Vec<(String, BTreeMap<String, String>, Option<String>)> = Vec::new();
    if c.species.hands > 0 && f.hands_free < c.species.hands && !f.held.is_empty() {
        steps.push((
            "release".into(),
            [("patient".to_string(), "held".to_string())]
                .into_iter()
                .collect(),
            Some("put_down".into()),
        ));
    }
    if c.key == "el.boil" && !f.water_held() {
        steps.push((
            "place".into(),
            [
                ("patient".to_string(), "water".to_string()),
                ("destination".to_string(), "instrument".to_string()),
            ]
            .into_iter()
            .collect(),
            Some("scoop".into()),
        ));
    }
    let has_bail = has_bail(f);
    let worn = fr
        .roles
        .get("patient")
        .is_some_and(|p| f.all().any(|i| i.worn && i.id == *p));
    for s in &c.plan {
        let keep = match s.manner.as_deref() {
            Some("if_worn_and_hands") | Some("if_doffed") => worn && f.abilities.hands >= 1,
            Some("if_blade") => f.any_tag("blade"),
            Some("water") if c.key == "el.extinguish" => f.water_held(),
            Some("smother") if c.key == "el.extinguish" => !f.water_held(),
            Some("bail") | Some("away") if c.key == "el.drain" => has_bail,
            Some("channel") if c.key == "el.drain" => !has_bail,
            Some("if_closable") => f.any_tag("closable"),
            _ => true,
        };
        if keep {
            steps.push((s.p.clone(), s.roles.clone(), s.manner.clone()));
        }
    }
    steps
        .into_iter()
        .enumerate()
        .map(|(n, (prim, roles, manner))| ElStep {
            n,
            prim,
            roles,
            manner,
            port: port.map(String::from),
        })
        .collect()
}
