//! [NEW] A reference implementation of the element ports (pass 4).
//!
//! The elements family only emits the contract ('PortCall'); the physics belongs to the fire,
//! water and hazard subsystems. 'LocalPorts' is a small, self-contained, deterministic stand-in for
//! those subsystems so that a world (or a test) without them still gets consistent results: fires
//! that are lit, fed, fanned, carried and quenched and burn their fuel down; containers that hold
//! water; things that are heated with sensible and latent heat (the family 'Physics' table), get
//! wet and dry; earthworks, ice holes and shelters.
//!
//! One act sends one call per plan step. Only the step that does the physical work (the "key"
//! primitive of the port, e.g. 'ignite' for fire.kindle) changes the state; the other steps are
//! acknowledged with no effect. Every state map is a BTreeMap keyed by 'ent_key', so the state
//! serializes and iterates in a fixed order. A call that names no thing for a role is kept under its
//! place or its actor, so the calls of several actors in one pass do not share a state. There is no
//! randomness: the roll has already been made (the call carries the grade).

use super::{ElGrade, ElementPort, PortCall, PortReply};
use crate::common::ent_key;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use we_contracts::actions::TargetRef;

/// Heat output of a lit open wood fire, W. [NEW] [unverified] a small campfire or hearth fire,
/// 3-10 kW; 5 kW taken.
pub const FIRE_POWER_W: f64 = 5000.0;
/// Share of a fire's output that reaches a pot or a thing set to it. [NEW] [unverified] open fires
/// heat pots at 10-30 % efficiency.
pub const HEAT_EFFICIENCY: f64 = 0.25;
/// A smouldering fire gives this share of the lit power and burns fuel at the same share.
/// [NEW] [unverified]
pub const SMOULDER_SHARE: f64 = 0.1;
/// Heat of combustion of air-dry wood, J/kg. [unverified] about 15-16 MJ/kg at 15-20 % moisture.
pub const WOOD_J_KG: f64 = 16.0e6;
/// Fuel laid by a kindle or a feed when the call names no amount, kg. [NEW]
pub const DEFAULT_FUEL_KG: f64 = 1.0;
/// Fuel of a thing set on fire (a hut wall, a haystack) when no amount is named, kg. [NEW]
pub const SET_FIRE_FUEL_KG: f64 = 20.0;
/// Coals moved by carry_fire, kg. [NEW]
pub const CARRIED_COALS_KG: f64 = 0.2;
/// Water scooped by one draw when no amount is named, l. [NEW]
pub const DEFAULT_SCOOP_L: f64 = 1.0;
/// Snow scooped by melt_snow when no amount is named, kg. [NEW]
pub const DEFAULT_SNOW_KG: f64 = 2.0;
/// Seconds of heating when the call has no duration (open-ended "keep_doing"). [NEW]
pub const DEFAULT_HEAT_S: f64 = 600.0;
/// Earth moved by one person with a spade, m3/h. [NEW] [unverified] about 0.5-1 m3/h in loose soil.
pub const DIG_M3_H: f64 = 0.6;
/// Newton cooling rate of a heated thing toward the air, 1/s. [NEW] [unverified] (a pot of water
/// loses half its excess heat in roughly 40 min).
pub const COOL_PER_S: f64 = 1.0 / 3600.0;
/// Ambient air when the world has not set one, deg C. [NEW]
pub const DEFAULT_AIR_C: f64 = 15.0;

/// One fire the ports know.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct FireRec {
    pub lit: bool,
    pub smoulder: bool,
    pub fuel_kg: f64,
}

impl FireRec {
    /// Heat output now, W.
    pub fn power_w(&self) -> f64 {
        if self.fuel_kg <= 0.0 {
            0.0
        } else if self.lit {
            FIRE_POWER_W
        } else if self.smoulder {
            FIRE_POWER_W * SMOULDER_SHARE
        } else {
            0.0
        }
    }
    pub fn burning(&self) -> bool {
        self.power_w() > 0.0
    }
}

/// Earthworks at one place.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Works {
    pub ditch_m3: f64,
    pub pit_m3: f64,
    pub dam_m3: f64,
    pub drained_l: f64,
}

/// [NEW] The deterministic stand-in for the fire, water and hazard subsystems.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LocalPorts {
    pub fires: BTreeMap<String, FireRec>,
    /// Water held by a container, l.
    pub water_l: BTreeMap<String, f64>,
    /// Temperature of heated things and contents, deg C (absent = air).
    pub temp_c: BTreeMap<String, f64>,
    pub wet: BTreeSet<String>,
    pub muddy: BTreeSet<String>,
    pub boiled: BTreeSet<String>,
    pub lights: BTreeSet<String>,
    pub works: BTreeMap<String, Works>,
    pub ice_holes: BTreeSet<String>,
    /// Shelter quality at a place (0..1).
    pub shelters: BTreeMap<String, f64>,
    pub air_c: f64,
}

impl Default for LocalPorts {
    fn default() -> LocalPorts {
        LocalPorts {
            fires: BTreeMap::new(),
            water_l: BTreeMap::new(),
            temp_c: BTreeMap::new(),
            wet: BTreeSet::new(),
            muddy: BTreeSet::new(),
            boiled: BTreeSet::new(),
            lights: BTreeSet::new(),
            works: BTreeMap::new(),
            ice_holes: BTreeSet::new(),
            shelters: BTreeMap::new(),
            air_c: DEFAULT_AIR_C,
        }
    }
}

/// The primitive of a port's plan that does the physical work.
pub fn key_primitive(port: &str, cls: &str) -> Option<&'static str> {
    Some(match port {
        "fire.kindle" | "fire.set" => "ignite",
        "fire.feed" => "place",
        "fire.fan" => "exert_force",
        "fire.carry" => "carry",
        "fire.quench" => "extinguish",
        "fire.warm" => "rest",
        "fire.heat" => "heat",
        "fire.dry" | "water.dry" => "dry",
        "fire.light" => "exert_force",
        "water.draw" => "place",
        "water.carry" => "carry",
        "water.pour" => "pour",
        "water.dam" => "assemble",
        "water.dig" | "water.drain" => {
            if cls == "el.drain" {
                "pour"
            } else {
                "dig"
            }
        }
        "water.break_ice" => "break",
        "water.wallow" => "wet",
        "hazard.shelter" => {
            if cls == "el.build_shelter" {
                "assemble"
            } else {
                "move_self"
            }
        }
        _ => return None,
    })
}

/// Whether a call is the step of its act that does the physical work; None for an unknown port. A drain
/// without a vessel digs a channel instead of bailing: its plan has that one `dig` step and no `pour`.
pub fn is_key_step(c: &PortCall) -> Option<bool> {
    let key = key_primitive(&c.port, &c.cls)?;
    Some(c.primitive == key || (c.port == "water.drain" && c.primitive == "dig"))
}

fn eff(
    who: &str,
    what: &str,
    key: &str,
    delta: impl Into<String>,
) -> (String, String, String, String) {
    (
        who.to_string(),
        what.to_string(),
        key.to_string(),
        delta.into(),
    )
}

fn ok(effects: Vec<(String, String, String, String)>) -> PortReply {
    PortReply {
        ok: true,
        effects,
        ..PortReply::default()
    }
}

fn fail(reason: &str) -> PortReply {
    PortReply {
        ok: false,
        reason: Some(reason.into()),
        ..PortReply::default()
    }
}

/// The key of the place of a call: works, holes, shelters and fires of the place's own fuel.
fn here(c: &PortCall) -> String {
    c.place.as_ref().map_or_else(|| "here".into(), ent_key)
}

/// The key of the actor of a call.
fn doer(c: &PortCall) -> String {
    ent_key(&TargetRef::Actor(c.actor))
}

/// Grade share of the work done: full 1, partial 0.5, spoil and injury 0.
fn share(c: &PortCall) -> f64 {
    match c.grade {
        None | Some(ElGrade::Full) => 1.0,
        Some(ElGrade::Partial) => 0.5,
        Some(ElGrade::Spoil) | Some(ElGrade::Injury) => 0.0,
    }
}

impl LocalPorts {
    pub fn new(air_c: f64) -> LocalPorts {
        LocalPorts {
            air_c,
            ..LocalPorts::default()
        }
    }

    fn role(c: &PortCall, names: &[&str]) -> Option<String> {
        names.iter().find_map(|n| c.roles.get(*n)).map(ent_key)
    }

    /// The fire a call is about: the named entity, else the fire of the place, else the single burning
    /// fire, else the place.
    fn fire_key(&self, c: &PortCall, names: &[&str]) -> String {
        if let Some(k) = Self::role(c, names) {
            return k;
        }
        let here = here(c);
        if self.fires.contains_key(&here) {
            return here;
        }
        let mut burning = self
            .fires
            .iter()
            .filter(|(_, f)| f.burning() || f.fuel_kg > 0.0);
        match (burning.next(), burning.next()) {
            (Some((k, _)), None) => k.clone(),
            _ => here,
        }
    }

    fn temp(&self, k: &str) -> f64 {
        self.temp_c.get(k).copied().unwrap_or(self.air_c)
    }

    /// Advance time: fires burn fuel (and go out when it is gone), heated things cool toward the air.
    pub fn tick(&mut self, dt_s: f64) {
        if !(dt_s.is_finite() && dt_s > 0.0) {
            return;
        }
        for f in self.fires.values_mut() {
            let burn = f.power_w() * dt_s / WOOD_J_KG;
            f.fuel_kg = (f.fuel_kg - burn).max(0.0);
            if f.fuel_kg <= 1e-9 {
                f.fuel_kg = 0.0;
                f.lit = false;
                f.smoulder = false;
            }
        }
        let air = self.air_c;
        let k = we_core::math::exp(-COOL_PER_S * dt_s);
        for t in self.temp_c.values_mut() {
            *t = air + (*t - air) * k;
        }
        self.temp_c.retain(|_, t| (*t - air).abs() > 0.05);
    }

    fn heat(&mut self, c: &PortCall) -> PortReply {
        let src = self.fire_key(c, &["instrument", "source"]);
        let Some(fire) = self.fires.get(&src).cloned() else {
            return fail("no_fire");
        };
        if !fire.burning() {
            return fail("fire_out");
        }
        let ph = &c.physics;
        let p_w = fire.power_w() * HEAT_EFFICIENCY;
        let target = Self::role(c, &["patient"]).unwrap_or_else(|| format!("{}.pot", here(c)));
        let t0 = self.temp(&target);
        let boil = ph.boil_c_sea_level;
        let water_kg = self
            .water_l
            .get(&target)
            .copied()
            .map(|l| l * ph.water_kg_l);
        let mut out = Vec::new();
        if c.cls == "el.melt_snow" {
            // Snow at air temperature (at most 0) is warmed to 0 and melted; the melt water is kept.
            let snow = c.amount.unwrap_or(DEFAULT_SNOW_KG) * share(c);
            let ts = self.air_c.min(0.0);
            let need = snow * (ph.ice_c_j_kg_k * (0.0 - ts) + ph.fusion_j_kg);
            let secs = c.seconds.unwrap_or(need / p_w.max(1e-9));
            let melted = if need <= 0.0 {
                snow
            } else {
                (p_w * secs / need).min(1.0) * snow
            };
            let l = melted / ph.water_kg_l;
            *self.water_l.entry(target.clone()).or_insert(0.0) += l;
            self.temp_c.insert(target.clone(), 0.0);
            out.push(eff(&target, "water", "ml", format!("+{:.0}", l * 1000.0)));
            return PortReply {
                seconds: Some(secs),
                state: Some(if melted >= snow {
                    "melted".into()
                } else {
                    "melting".into()
                }),
                ..ok(out)
            };
        }
        let g = share(c);
        if g <= 0.0 {
            return fail("spoiled");
        }
        let m = water_kg.or(c.amount).unwrap_or(1.0).max(1e-6);
        let to_boil = c.manner.as_deref() == Some("to_boil");
        let need_boil = (m * ph.water_c_j_kg_k * (boil - t0)).max(0.0);
        // A partial grade delivers half the heat in the same time.
        let p_eff = p_w * g;
        let secs = match (c.seconds, to_boil) {
            (Some(s), false) => s,
            (Some(s), true) if !c.open => s,
            (_, true) => need_boil / p_eff.max(1e-9),
            (None, false) => DEFAULT_HEAT_S,
        };
        let e = p_eff * secs;
        let (t1, state) = if water_kg.is_none() && !to_boil {
            // [NEW] a dry thing: heat capacity of water as a proxy, capped at a wood fire's 250 C.
            ((t0 + e / (m * ph.water_c_j_kg_k)).min(250.0), "hot")
        } else if e + 1e-6 < need_boil {
            (t0 + e / (m * ph.water_c_j_kg_k), "hot")
        } else {
            // At the boil the rest of the energy turns water to steam.
            let steam = ((e - need_boil).max(0.0) / ph.vaporization_j_kg).min(m);
            if let Some(l) = self.water_l.get_mut(&target) {
                *l = (*l - steam / ph.water_kg_l).max(0.0);
            }
            self.boiled.insert(target.clone());
            (boil, "boiling")
        };
        self.temp_c.insert(target.clone(), t1);
        out.push(eff(&target, "thing", "temp_c", format!("{t1:.1}")));
        if state == "boiling" && to_boil {
            out.push(eff(&target, "water", "boiled", "true"));
        }
        PortReply {
            seconds: Some(secs),
            state: Some(state.into()),
            ..ok(out)
        }
    }

    fn handle(&mut self, c: &PortCall) -> PortReply {
        let g = share(c);
        match c.port.as_str() {
            "fire.kindle" | "fire.set" => {
                let site = Self::role(c, &["patient", "destination"]).unwrap_or_else(|| here(c));
                if g <= 0.0 {
                    return fail("no_catch");
                }
                let base = if c.port == "fire.set" {
                    SET_FIRE_FUEL_KG
                } else {
                    DEFAULT_FUEL_KG
                };
                let f = self.fires.entry(site.clone()).or_default();
                f.fuel_kg += c.amount.unwrap_or(base);
                f.lit = g >= 1.0;
                f.smoulder = g < 1.0;
                self.wet.remove(&site);
                ok(vec![eff(
                    &site,
                    "fire",
                    "state",
                    if f.lit { "lit" } else { "smoulder" },
                )])
            }
            "fire.feed" => {
                let site = self.fire_key(c, &["destination"]);
                let Some(f) = self.fires.get_mut(&site) else {
                    return fail("no_fire");
                };
                f.fuel_kg += c.amount.unwrap_or(DEFAULT_FUEL_KG) * g;
                if !f.lit && !f.smoulder {
                    return PortReply {
                        state: Some("laid".into()),
                        ..ok(vec![eff(
                            &site,
                            "fire",
                            "fuel_kg",
                            format!("{:.2}", f.fuel_kg),
                        )])
                    };
                }
                ok(vec![eff(
                    &site,
                    "fire",
                    "fuel_kg",
                    format!("{:.2}", f.fuel_kg),
                )])
            }
            "fire.fan" => {
                let site = self.fire_key(c, &["patient"]);
                let Some(f) = self.fires.get_mut(&site) else {
                    return fail("no_fire");
                };
                if f.fuel_kg <= 0.0 {
                    return fail("no_fuel");
                }
                if g >= 1.0 && (f.smoulder || f.lit) {
                    f.lit = true;
                    f.smoulder = false;
                }
                ok(vec![eff(
                    &site,
                    "fire",
                    "state",
                    if f.lit { "lit" } else { "smoulder" },
                )])
            }
            "fire.carry" => {
                let from = self.fire_key(c, &["source"]);
                let to = Self::role(c, &["destination"])
                    .unwrap_or_else(|| format!("{}.carried", doer(c)));
                if Self::role(c, &["source"]).is_some()
                    && !self.fires.get(&from).is_some_and(FireRec::burning)
                {
                    return fail("fire_out");
                }
                if g <= 0.0 {
                    return fail("coals_lost");
                }
                if let Some(f) = self.fires.get_mut(&from) {
                    f.fuel_kg = (f.fuel_kg - CARRIED_COALS_KG).max(0.0);
                }
                let d = self.fires.entry(to.clone()).or_default();
                d.fuel_kg += CARRIED_COALS_KG * g;
                d.smoulder = true;
                ok(vec![eff(&to, "fire", "state", "smoulder")])
            }
            "fire.quench" => {
                let site = self.fire_key(c, &["patient"]);
                let Some(f) = self.fires.get_mut(&site) else {
                    return fail("no_fire");
                };
                if g >= 1.0 {
                    f.lit = false;
                    f.smoulder = false;
                } else if g > 0.0 {
                    f.lit = false;
                    f.smoulder = true;
                } else {
                    return fail("still_burning");
                }
                if c.manner.as_deref() != Some("smother") {
                    self.wet.insert(site.clone());
                }
                ok(vec![eff(
                    &site,
                    "fire",
                    "state",
                    if f.smoulder { "smoulder" } else { "out" },
                )])
            }
            "fire.warm" => {
                let site = self.fire_key(c, &["source", "destination"]);
                match self.fires.get(&site) {
                    Some(f) if f.burning() => ok(vec![eff(
                        &doer(c),
                        "heat",
                        "source_w",
                        format!("{:.0}", f.power_w() * g),
                    )]),
                    _ => fail("no_fire"),
                }
            }
            "fire.heat" => self.heat(c),
            "fire.dry" | "water.dry" => {
                let target = Self::role(c, &["patient"]).unwrap_or_else(|| doer(c));
                if c.port == "fire.dry" {
                    let src = self.fire_key(c, &["instrument", "source"]);
                    if !self.fires.get(&src).is_some_and(FireRec::burning) {
                        return fail("no_fire");
                    }
                }
                if g >= 1.0 {
                    self.wet.remove(&target);
                    ok(vec![eff(&target, "thing", "wet", "false")])
                } else {
                    PortReply {
                        state: Some("damp".into()),
                        ..ok(vec![eff(&target, "thing", "wet", "damp")])
                    }
                }
            }
            "fire.light" => {
                let l = Self::role(c, &["patient", "instrument"]).unwrap_or_else(|| "light".into());
                if g <= 0.0 {
                    return fail("no_light");
                }
                self.lights.insert(l.clone());
                ok(vec![eff(&l, "light", "raised", "true")])
            }
            "water.draw" => {
                let dest =
                    Self::role(c, &["destination"]).unwrap_or_else(|| format!("{}.hands", doer(c)));
                let l = c.amount.unwrap_or(DEFAULT_SCOOP_L) * g;
                *self.water_l.entry(dest.clone()).or_insert(0.0) += l;
                ok(vec![eff(
                    &dest,
                    "water",
                    "ml",
                    format!("+{:.0}", l * 1000.0),
                )])
            }
            "water.carry" => ok(Vec::new()),
            "water.pour" => {
                let src =
                    Self::role(c, &["source"]).unwrap_or_else(|| format!("{}.hands", doer(c)));
                let dest = Self::role(c, &["destination"])
                    .unwrap_or_else(|| format!("{}.ground", here(c)));
                let have = self.water_l.get(&src).copied().unwrap_or(0.0);
                if have <= 0.0 {
                    return fail("empty");
                }
                let l = c.amount.unwrap_or(have).min(have);
                let poured = l * g.max(0.5);
                self.water_l.insert(src.clone(), have - poured);
                let mut out = vec![eff(&src, "water", "ml", format!("-{:.0}", poured * 1000.0))];
                if let Some(f) = self.fires.get_mut(&dest) {
                    // [NEW] a litre or more puts a small fire out; less only damps it.
                    if poured >= 1.0 {
                        f.lit = false;
                        f.smoulder = false;
                    } else {
                        f.lit = false;
                        f.smoulder = f.fuel_kg > 0.0;
                    }
                    out.push(eff(
                        &dest,
                        "fire",
                        "state",
                        if f.smoulder { "smoulder" } else { "out" },
                    ));
                }
                if self.water_l.contains_key(&dest) {
                    *self.water_l.get_mut(&dest).expect("present") += poured;
                } else {
                    self.wet.insert(dest.clone());
                    out.push(eff(&dest, "thing", "wet", "true"));
                }
                ok(out)
            }
            "water.dam" | "water.dig" | "water.drain" => {
                let place =
                    Self::role(c, &["patient", "place", "destination"]).unwrap_or_else(|| here(c));
                let secs = c.seconds.unwrap_or(3600.0);
                let m3 = DIG_M3_H * secs / 3600.0 * g;
                let w = self.works.entry(place.clone()).or_default();
                let (key, v) = match c.cls.as_str() {
                    "el.dam" => {
                        w.dam_m3 += m3;
                        ("dam_m3", w.dam_m3)
                    }
                    "el.dig_pit" => {
                        w.pit_m3 += m3;
                        ("pit_m3", w.pit_m3)
                    }
                    "el.drain" => {
                        w.drained_l += m3 * 1000.0;
                        ("drained_l", w.drained_l)
                    }
                    _ => {
                        w.ditch_m3 += m3;
                        ("ditch_m3", w.ditch_m3)
                    }
                };
                PortReply {
                    seconds: Some(secs),
                    ..ok(vec![eff(&place, "earth", key, format!("{v:.3}"))])
                }
            }
            "water.break_ice" => {
                if g <= 0.0 {
                    return fail("ice_holds");
                }
                let k = Self::role(c, &["patient"]).unwrap_or_else(|| here(c));
                self.ice_holes.insert(k.clone());
                ok(vec![eff(&k, "ice", "hole", "true")])
            }
            "water.wallow" => {
                let k = Self::role(c, &["patient"]).unwrap_or_else(|| doer(c));
                self.wet.insert(k.clone());
                self.muddy.insert(k.clone());
                ok(vec![eff(&k, "body", "mud", "true")])
            }
            "hazard.shelter" => {
                let place = Self::role(c, &["destination", "place"]).unwrap_or_else(|| here(c));
                if c.cls == "el.build_shelter" {
                    if g <= 0.0 {
                        return fail("collapsed");
                    }
                    let q = self.shelters.entry(place.clone()).or_insert(0.0);
                    *q = q.max(g);
                    ok(vec![eff(
                        &place,
                        "shelter",
                        "quality",
                        format!("{:.2}", *q),
                    )])
                } else {
                    let q = self.shelters.get(&place).copied().unwrap_or(0.5 * g);
                    ok(vec![eff(
                        &doer(c),
                        "hazard",
                        "sheltered",
                        format!("{q:.2}"),
                    )])
                }
            }
            _ => fail("no_port"),
        }
    }
}

impl ElementPort for LocalPorts {
    fn serves(&self, port: &str) -> bool {
        port.starts_with("fire.") || port.starts_with("water.") || port.starts_with("hazard.")
    }
    fn call(&mut self, c: &PortCall) -> PortReply {
        match is_key_step(c) {
            Some(true) => self.handle(c),
            Some(false) => ok(Vec::new()),
            None => fail("no_port"),
        }
    }
}

#[cfg(test)]
#[path = "ports_tests.rs"]
mod tests;
