//! The element ports of the world (s12 3.5; REQ-ACTS-MAT-ELEM): fire, water, earthworks and shelter of
//! acts done outside a scene.
//!
//! A scene has its own fires and water (we-links `fire::acts`, `water`). An act that runs on the world
//! clock leaves its fire and its water in the `ElementStore`, which is saved with the world. Its earthworks
//! and shelters are the `Feature`s of the place in `LinkWorldData`, the same that the scenes read and leave.
//! The physics is the one the scenes use: a fire is a campfire of `we_environ::fire::sources` and burns down by
//! its own law, a pot takes the contact flux of the flame, water puts a fire out when it drowns the bed or
//! holds it below pyrolysis.
//!
//! `WorldPorts` serves the port calls of the elements family over that store. The engine burns the store to
//! the minute of the act (`ElementStore::burn_to`), builds a `PortView` of what each actor has around at each
//! place he worked at, routes the calls, takes the store and the features back and applies the
//! `ElementChange`s to the things the world owns.
//!
//! What a call does follows from its grade; nothing is rolled here. A full grade does the whole work, a
//! partial one half of it (a fire only smoulders), and a spoiled one or one that ends in an injury does no
//! work, though its fuel is laid or its water spilled: that is an answered call with the state "spoiled".
//! A call that cannot be done fails with a reason: `no_fire`, `no_fuel`, `no_water`, `no_container`,
//! `no_item`, `no_env` (a fact about the surroundings is not known), `no_place`, `no_port`, or
//! `bad_degree` (the degree of a refusal, or none at all).
use super::elements_typed::water_near;
use super::open_site;
use super::residue::MASS_EPS_KG;
use crate::engine::Engine;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use we_acts_material::common::{ent_key, MatEffect};
use we_acts_material::elements::ports::{
    is_key_step, key_primitive, CARRIED_COALS_KG, SMOULDER_SHARE,
};
use we_acts_material::elements::{
    data, grade_of, judge, outcome, ElFacts, ElFrame, ElGrade, ElItem, ElementPort, PortCall,
    PortReply,
};
use we_contracts::actions::TargetRef;
use we_contracts::body::Clothing;
use we_contracts::effect::Effect;
use we_contracts::items::{Item, ItemAt};
use we_contracts::lump::{Grain, Sink, Stuff};
use we_contracts::scales::{ItemState, PersonSlot, PlaceSlot};
use we_core::geo::Xy;
use we_core::id::{ActorId, ItemId, PlaceId, SiteId};
use we_core::math;
use we_core::record::EventStore;
use we_core::scale::Degree;
use we_core::time::Instant;
use we_environ::error::EnvResult;
use we_environ::fire::fuel::WOOD_FSP_PCT;
use we_environ::fire::sources::{FireSource, SourceKind};
use we_links::fire::acts::{
    new_source, source_area_m2, water_cooling_at_w, wood_moisture_pct, DROWN_KG_M2, POT_AREA_M2,
    QUENCH_HOLD_S, REHEAT_C,
};
use we_links::fire::{
    point_flux_kw_m2, FireBody, FireLabel, PlaceFire, CONTINUOUS_SAFE_KW_M2, FLAME_CONTACT_KW_M2,
    RAIN_OUT_MM_H,
};
use we_links::geom;
use we_links::registry::Feature;
use we_links::water::{dry_kg, pot_area, rain_kg, DRY_KG, SHELTER_COVER, TAKE_COVER};
use we_links::LinkConfig;
use we_space::graph::PathOpts;
use we_space::route::route;

/// Seconds of an open-ended step (s12 3.5.1 `step_s`): the call names no duration.
const STEP_S: f64 = 60.0;
/// \[NEW\] Distance at which a thing is hung to dry by a fire, m; nearer to a large fire than the safe
/// flux allows, it is moved off until the flux is safe. // [unverified]
const DRY_AT_M: f64 = 0.5;
/// Clothed area of a body that dries by a fire, m2 (the default of the scene port `fire.dry`).
const BODY_AREA_M2: f64 = 0.9;
/// \[NEW\] Water that soaked cloth holds, as a share of its dry mass: its own mass, as the clothes of the
/// reference actor of the scenes do. // [unverified]
const CLOTH_SOAK: f64 = 1.0;
/// \[NEW\] Water that stays on a thing of any other stuff, as a share of its mass: a wet surface.
/// // [unverified]
const SURFACE_SOAK: f64 = 0.05;
/// Water below this is none, kg.
const WATER_EPS_KG: f64 = 1e-9;
/// Share by which a sum of energies may miss its goal through rounding alone.
const ROUNDING: f64 = 1e-9;

/// The `Feature.kind` of a built shelter, as the scenes name it.
const SHELTER: &str = "shelter";

const NO_FIRE: &str = "no_fire";
const NO_FUEL: &str = "no_fuel";
const NO_WATER: &str = "no_water";
const NO_CONTAINER: &str = "no_container";
const NO_ITEM: &str = "no_item";
const NO_ENV: &str = "no_env";
const NO_PLACE: &str = "no_place";
const NO_PORT: &str = "no_port";
const BAD_DEGREE: &str = "bad_degree";

/// The reply of a served call, or the reason it could not be done.
type Done = Result<PortReply, &'static str>;

/// A fire an act made at a place: a campfire stack.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ActFire {
    /// `lit`: burning with a flame.
    pub source: FireSource,
    /// Embers without a flame; never together with `source.lit`. Neither: laid, or put out with fuel left.
    pub smoulder: bool,
    /// Who lit it last (who laid it, before that).
    pub by: ActorId,
    /// The matter of the fuel that is not burnt yet, as far as it is known (the ledger counts it to the lumps).
    #[serde(default, skip_serializing_if = "Stuff::is_empty")]
    pub matter: Stuff,
}

impl ActFire {
    /// An empty stack.
    fn new(by: ActorId) -> ActFire {
        ActFire {
            source: new_source(SourceKind::Campfire, 0.0, 0.0, false),
            smoulder: false,
            by,
            matter: Stuff::new(),
        }
    }

    /// Takes out the matter that lies here beyond `fuel_kg` of the source: it has burnt, or gone with the fuel.
    fn take_spent(&mut self) -> Stuff {
        let all: Grain = self.matter.values().copied().sum();
        let over = all.kg() - self.source.fuel_kg.max(0.0);
        if !(over > 0.0) {
            return Stuff::new();
        }
        let share = over / all.kg();
        let mut spent = Stuff::new();
        self.matter.retain(|kind, g| {
            let part = g.part(share);
            if part > Grain::ZERO {
                spent.insert(kind.clone(), part);
            }
            *g -= part;
            *g > Grain::ZERO
        });
        spent
    }

    /// Flame or embers, with something to burn.
    pub fn burning(&self) -> bool {
        self.burn_share() > 0.0
    }

    /// A cold stack that a flame would light: laid, spoiled or put out, with fuel that can burn.
    pub(super) fn can_be_lit(&self) -> bool {
        !self.burning() && self.source.fuel_kg > 0.0 && self.source.can_burn()
    }

    /// The share of the burn law it burns at.
    fn burn_share(&self) -> f64 {
        if self.source.fuel_kg <= 0.0 {
            0.0
        } else if self.source.lit {
            1.0
        } else if self.smoulder {
            SMOULDER_SHARE
        } else {
            0.0
        }
    }

    /// Heat output now, W.
    pub fn power_w(&self) -> EnvResult<f64> {
        Ok(self.source.power_w()? * self.burn_share())
    }

    /// Seconds the fuel lasts at the rate of now.
    fn lasts_s(&self) -> EnvResult<f64> {
        let kg_s = self.source.burn_kg_h()? / 3600.0 * self.burn_share();
        Ok(if kg_s > 0.0 {
            self.source.fuel_kg / kg_s
        } else {
            0.0
        })
    }

    fn add(&mut self, kg: f64, moisture_pct: f64) {
        let s = &mut self.source;
        s.moisture_pct = wood_moisture_pct(&[
            (s.moisture_pct / 100.0, s.fuel_kg),
            (moisture_pct / 100.0, kg),
        ]);
        s.fuel_kg += kg;
        s.fuel0_kg += kg;
    }

    fn flame_up(&mut self) {
        self.source.lit = true;
        self.smoulder = false;
    }

    fn die_down(&mut self) {
        self.source.lit = false;
        self.smoulder = true;
    }

    fn put_out(&mut self) {
        self.source.lit = false;
        self.smoulder = false;
    }

    /// One minute of the burn law. Fuel that cannot sustain a fire, or a source without a law, goes out.
    fn burn_minute(&mut self) {
        match self.source.burn_kg_h() {
            Ok(kg_h) if self.source.can_burn() => {
                self.source.fuel_kg =
                    (self.source.fuel_kg - kg_h / 60.0 * self.burn_share()).max(0.0);
                if self.source.fuel_kg <= 0.0 {
                    self.put_out();
                }
            }
            _ => self.put_out(),
        }
    }
}

/// Water in a vessel.
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HeldWater {
    pub kg: f64,
    pub temp_c: f64,
    /// All of it has been at the boil.
    pub boiled: bool,
}

/// The share done of the best shelter at a place, 0 to 1; only a finished one is cover for the judge.
pub(super) fn shelter_share(features: &BTreeMap<PlaceId, Vec<Feature>>, place: PlaceId) -> f64 {
    features
        .get(&place)
        .into_iter()
        .flatten()
        .filter(|f| f.kind == SHELTER)
        .fold(0.0, |best, f| best.max(f.frac))
}

/// Fires and water that acts left in the world. Part of the snapshot; empty maps are left out.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ElementStore {
    /// The act-made fire of a place, which a frame names by the place.
    #[serde(
        default,
        with = "we_contracts::validate::pairs",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    pub fires: BTreeMap<PlaceId, ActFire>,
    /// Water by the vessel that holds it.
    #[serde(
        default,
        with = "we_contracts::validate::pairs",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    pub water: BTreeMap<ItemId, HeldWater>,
    /// The minute the fires have burned to; None while none burns.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub burnt_to: Option<i64>,
    /// Matter of fuel that has burnt since the ledger was last kept (`Engine::book_ash`).
    #[serde(skip)]
    pub(super) spent: Vec<Stuff>,
}

impl ElementStore {
    pub fn is_empty(&self) -> bool {
        self.fires.is_empty() && self.water.is_empty() && self.burnt_to.is_none()
    }

    fn any_burning(&self) -> bool {
        self.fires.values().any(ActFire::burning)
    }

    /// Burns every fire down to `minute`, one whole minute at a time, so the result does not depend on how
    /// the time is split. `rain_mm_h(place, minute)` is the rain that falls on the fire of a place, 0 under a
    /// roof; None: not known, and the fire burns on as in the dry (the caller records it). Rain that puts out
    /// an open flame in a scene does so here. A burnt-out fire is dropped; one that rain put out stays as a stack that can be lit again.
    pub fn burn_to(&mut self, minute: i64, rain_mm_h: &mut dyn FnMut(PlaceId, i64) -> Option<f64>) {
        if !self.any_burning() {
            return;
        }
        let from = self.burnt_to.unwrap_or(minute);
        for (place, fire) in &mut self.fires {
            for m in from..minute {
                if !fire.burning() {
                    break;
                }
                if rain_mm_h(*place, m).is_some_and(|r| r >= RAIN_OUT_MM_H) {
                    fire.put_out();
                } else {
                    fire.burn_minute();
                }
            }
        }
        self.burnt_to = Some(from.max(minute));
        self.settle();
    }

    /// Drops the fires without fuel and stops the clock when none burns.
    fn settle(&mut self) {
        let spent = self.fires.values_mut().map(ActFire::take_spent);
        self.spent.extend(spent.filter(|s| !s.is_empty()));
        self.fires.retain(|_, f| f.source.fuel_kg > 0.0);
        if !self.any_burning() {
            self.burnt_to = None;
        }
    }

    /// Forgets the water of vessels that are gone.
    pub fn retain_items(&mut self, keep: impl Fn(ItemId) -> bool) {
        self.water.retain(|i, _| keep(*i));
    }

    /// Puts the fire of a place; the first that burns starts the clock.
    fn put_fire(&mut self, place: PlaceId, fire: ActFire, minute: i64) {
        if fire.burning() && !self.any_burning() {
            self.burnt_to = Some(minute);
        }
        self.fires.insert(place, fire);
        self.settle();
    }

    fn water_kg(&self, id: ItemId) -> f64 {
        self.water.get(&id).map_or(0.0, |w| w.kg)
    }

    /// Adds water to a vessel; the mixture has the mean temperature.
    fn add_water(&mut self, id: ItemId, add: HeldWater) {
        if add.kg <= 0.0 {
            return;
        }
        let mixed = match self.water.get(&id) {
            None => add,
            Some(w) => {
                let kg = w.kg + add.kg;
                HeldWater {
                    kg,
                    temp_c: (w.kg * w.temp_c + add.kg * add.temp_c) / kg,
                    boiled: w.boiled && add.boiled,
                }
            }
        };
        self.water.insert(id, mixed);
    }

    /// Takes water out of a vessel, at most what is in it.
    fn take_water(&mut self, id: ItemId, kg: f64) {
        if let Some(w) = self.water.get_mut(&id) {
            w.kg -= kg;
            if w.kg <= WATER_EPS_KG {
                self.water.remove(&id);
            }
        }
    }
}

/// A thing in the hands of an actor or within reach, as the ports see it.
#[derive(Clone, Debug, PartialEq)]
pub struct PortItem {
    pub spec: String,
    /// Mass without the water in or on it.
    pub kg: f64,
    /// Water a vessel holds when full; None: not a vessel.
    pub cap_kg: Option<f64>,
    pub lit: bool,
    /// Water soaked into it; None: it is wet and nobody knows how much is in it.
    pub wet_kg: Option<f64>,
    /// The water it can soak up, as a share of its mass (`soak_share`).
    pub soak_share: f64,
    /// It may be burnt.
    pub fuel: bool,
    /// On the body of somebody: it covers no fire (DECISIONS 45).
    pub worn: bool,
    /// A broken thing is no vessel and no cover (DECISIONS 40).
    pub broken: bool,
}

/// What an actor has around, built by the engine at the minute of the call.
#[derive(Clone, Debug, PartialEq)]
pub struct PortView {
    pub place: Option<PlaceId>,
    pub indoors: bool,
    pub air_c: f64,
    /// Relative humidity, 0 to 1.
    pub humidity: f64,
    /// Rain outdoors at the place, without the snow.
    pub rain_mm_h: f64,
    /// Boiling point of water at the air pressure of the place.
    pub boil_c: f64,
    /// Temperature of the water source; None: not known, and then nothing can be drawn from it.
    pub water_c: Option<f64>,
    /// Open water, a well or a spring to draw from (rain is not one).
    pub water_source: bool,
    pub items: BTreeMap<ItemId, PortItem>,
}

/// A change of a thing the world owns and the store does not.
#[derive(Clone, Debug, PartialEq)]
pub enum ElementChange {
    /// Burnt, or laid on a fire. The water soaked into that part goes with it.
    FuelUsed {
        item: ItemId,
        kg: f64,
        place: PlaceId,
    },
    /// Snow or ice that became water in a vessel.
    Melted { item: ItemId, kg: f64 },
    /// A torch, candle or lamp was lit or put out.
    Lit { item: ItemId, on: bool },
    /// Water that reached a thing; the owner keeps what the thing can soak up (`soaked`).
    Wet { item: ItemId, soak_kg: f64 },
    /// Water that reached a body; the owner keeps what its clothes hold.
    WetBody { who: ActorId, kg: f64 },
    /// The clothes of a body took up all the water they hold (it lay in water or mud).
    SoakBody { who: ActorId },
    /// Water that dried out of a thing.
    Dried { item: ItemId, kg: f64 },
    /// Water a fire can dry out of the clothes of a body; the owner stops at dry.
    DriedBody { who: ActorId, kg: f64 },
    /// A thing that is part of a work now (the sheet of a shelter): it stays at the place of the work.
    BuiltIn { item: ItemId, place: PlaceId },
}

/// The element ports over the store.
#[derive(Clone, Debug)]
pub struct WorldPorts {
    /// Burnt to `minute` by the engine.
    pub store: ElementStore,
    /// The works at the places of the world (`LinkWorldData.features`), which the scenes read and leave too.
    pub features: BTreeMap<PlaceId, Vec<Feature>>,
    /// One view per actor that may call and place of his calls (`view_key`); any other call fails with
    /// `no_env`. The ports keep the views in step with their own changes, so the calls of one pass cannot
    /// use a thing twice.
    pub views: BTreeMap<ViewKey, PortView>,
    pub minute: i64,
    pub changes: Vec<ElementChange>,
}

/// A flame to heat with.
struct Flame {
    watts: f64,
    lasts_s: f64,
}

/// Fuel an act lays.
struct Load {
    item: ItemId,
    kg: f64,
    moisture_pct: f64,
}

fn eff(
    who: &TargetRef,
    what: &str,
    key: &str,
    delta: impl Into<String>,
) -> (String, String, String, String) {
    (
        ent_key(who),
        what.to_string(),
        key.to_string(),
        delta.into(),
    )
}

fn done(state: &str, effects: Vec<(String, String, String, String)>) -> PortReply {
    PortReply {
        ok: true,
        state: Some(state.into()),
        effects,
        ..PortReply::default()
    }
}

/// The act was done and came to nothing.
fn spoiled() -> PortReply {
    done("spoiled", Vec::new())
}

fn fail(reason: &str) -> PortReply {
    PortReply {
        ok: false,
        reason: Some(reason.into()),
        ..PortReply::default()
    }
}

/// The grade the call carries, else the one of its degree; an act without a check succeeds.
fn grade(c: &PortCall) -> Result<ElGrade, &'static str> {
    match (c.grade, c.degree) {
        (Some(g), _) => Ok(g),
        (None, Some(d)) => Degree::from_value(d)
            .and_then(|d| grade_of(d, None).ok())
            .ok_or(BAD_DEGREE),
        (None, None) => Ok(ElGrade::Full),
    }
}

/// The share of the work done at a grade.
fn share(g: ElGrade) -> f64 {
    match g {
        ElGrade::Full => 1.0,
        ElGrade::Partial => 0.5,
        ElGrade::Spoil | ElGrade::Injury => 0.0,
    }
}

/// Whether a thing has a tag of the element tables. The plain `pot` of the item catalogue is their
/// `small_pot`.
fn tagged(spec: &str, tag: &str) -> bool {
    let key = if spec == "pot" { "small_pot" } else { spec };
    data()
        .world
        .tags
        .get(key)
        .is_some_and(|t| t.iter().any(|x| x == tag))
}

/// A torch, candle or lamp: named by its item, lit and put out in the hand.
fn is_light(spec: &str) -> bool {
    spec.contains("torch") || tagged(spec, "light")
}

/// The water a thing can soak up, as a share of its dry mass. Wood and paper take it up to the fibre
/// saturation of wood; the rest runs off.
fn soak_share(tags: &ElItem) -> f64 {
    if tags.has("fabric") {
        CLOTH_SOAK
    } else if tags.has("fuel") {
        WOOD_FSP_PCT / 100.0
    } else {
        SURFACE_SOAK
    }
}

/// The water in a thing that had `wet_kg` in it when `kg` more reaches it: it holds `hold_kg` and the rest
/// runs off. When nobody knows how wet it was (None), that is known again only if the new water alone
/// soaks it through.
fn soaked(wet_kg: Option<f64>, hold_kg: f64, kg: f64) -> Option<f64> {
    match wet_kg {
        Some(w) => Some((w + kg).min(hold_kg.max(w))),
        None => (kg >= hold_kg).then_some(hold_kg),
    }
}

fn vessel_kg(it: &PortItem) -> Option<f64> {
    it.cap_kg.filter(|k| *k > 0.0)
}

fn fireproof_vessel(it: &PortItem) -> bool {
    tagged(&it.spec, "fireproof") && vessel_kg(it).is_some()
}

fn item_role(c: &PortCall, roles: &[&str]) -> Option<ItemId> {
    roles.iter().find_map(|r| match c.roles.get(*r) {
        Some(TargetRef::Item(i)) => Some(*i),
        _ => None,
    })
}

fn place_role(c: &PortCall, roles: &[&str]) -> Option<PlaceId> {
    roles.iter().find_map(|r| match c.roles.get(*r) {
        Some(TargetRef::Place(p)) => Some(*p),
        _ => None,
    })
}

/// The thing a role names; it must be within reach.
fn named<'a>(
    c: &PortCall,
    v: &'a PortView,
    roles: &[&str],
) -> Result<Option<(ItemId, &'a PortItem)>, &'static str> {
    match item_role(c, roles) {
        None => Ok(None),
        Some(i) => v.items.get(&i).map(|it| Some((i, it))).ok_or(NO_ITEM),
    }
}

/// The first thing within reach that fits.
fn first(v: &PortView, fits: impl Fn(ItemId, &PortItem) -> bool) -> Option<(ItemId, &PortItem)> {
    v.items
        .iter()
        .map(|(i, it)| (*i, it))
        .find(|(i, it)| fits(*i, it))
}

/// An actor and the place his calls carry; None: they carry none.
pub type ViewKey = (ActorId, Option<PlaceId>);

/// The view a call is served from. The acts of one actor at two places can land in the same pass.
fn view_key(c: &PortCall) -> ViewKey {
    let place = match &c.place {
        Some(TargetRef::Place(p)) => Some(*p),
        _ => None,
    };
    (c.actor, place)
}

/// The place where the act was done.
fn act_place(c: &PortCall, v: &PortView) -> Result<PlaceId, &'static str> {
    view_key(c).1.or(v.place).ok_or(NO_PLACE)
}

/// The place a role names, else the one of the act.
fn place_of(c: &PortCall, v: &PortView, roles: &[&str]) -> Result<PlaceId, &'static str> {
    place_role(c, roles).map_or_else(|| act_place(c, v), Ok)
}

/// The fuel an act takes from a thing: the amount it names, else all of it. How a wet thing burns is not
/// known when its water is not.
fn load_of(c: &PortCall, id: ItemId, it: &PortItem) -> Result<Load, &'static str> {
    let kg = c.amount.map_or(it.kg, |a| a.min(it.kg));
    if !it.fuel || !(kg > 0.0) {
        return Err(NO_FUEL);
    }
    let wet_kg = it.wet_kg.ok_or(NO_ENV)?;
    Ok(Load {
        item: id,
        kg,
        moisture_pct: 100.0 * wet_kg.max(0.0) / it.kg,
    })
}

/// The vessel an act heats water or snow in: the one the call names (`vessel`, the instrument of the
/// frame), else the thing heated itself. No other is taken in its place.
fn fire_vessel<'a>(
    c: &PortCall,
    v: &'a PortView,
    heated: Option<(ItemId, &'a PortItem)>,
) -> Result<(ItemId, &'a PortItem), &'static str> {
    named(c, v, &["vessel"])?
        .or(heated)
        .filter(|(_, it)| fireproof_vessel(it))
        .ok_or(NO_CONTAINER)
}

/// A thing that smothers a fire: a blanket, a cloak, a spade for earth.
fn covers(it: &PortItem) -> bool {
    !it.worn && !it.broken && (tagged(&it.spec, "smother") || tagged(&it.spec, "smother_tool"))
}

const GONE: &str = "the thing is gone";
const NO_BODY: &str = "no body with clothes";
const OTHER_STATE: &str = "the one state of the thing says something else";
const NO_SOAK: &str = "how much water is in it is not known";

#[cfg(test)]
mod tests;

mod fire_calls;
use fire_calls::*;

mod water_and_works;

mod port_service;
pub(super) use port_service::*;
