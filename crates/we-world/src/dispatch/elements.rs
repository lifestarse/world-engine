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
use we_acts_material::elements::ports::{is_key_step, key_primitive, CARRIED_COALS_KG, SMOULDER_SHARE};
use we_acts_material::elements::{data, grade_of, judge, outcome, ElFacts, ElFrame, ElGrade, ElItem, ElementPort, PortCall, PortReply};
use we_contracts::actions::TargetRef;
use we_contracts::body::Clothing;
use we_contracts::effect::Effect;
use we_contracts::items::{Item, ItemAt};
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
use we_links::fire::acts::{new_source, source_area_m2, water_cooling_at_w, wood_moisture_pct, DROWN_KG_M2, POT_AREA_M2, QUENCH_HOLD_S, REHEAT_C};
use we_links::fire::{point_flux_kw_m2, FireBody, FireLabel, PlaceFire, CONTINUOUS_SAFE_KW_M2, FLAME_CONTACT_KW_M2, RAIN_OUT_MM_H};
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
/// Air pressure of a world without a planet model, bar: one standard atmosphere, as in the scenes.
const BARE_PRESSURE_BAR: f64 = 1.01325;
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
}

impl ActFire {
    /// An empty stack.
    fn new(by: ActorId) -> ActFire {
        ActFire { source: new_source(SourceKind::Campfire, 0.0, 0.0, false), smoulder: false, by }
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
        Ok(if kg_s > 0.0 { self.source.fuel_kg / kg_s } else { 0.0 })
    }

    fn add(&mut self, kg: f64, moisture_pct: f64) {
        let s = &mut self.source;
        s.moisture_pct = wood_moisture_pct(&[(s.moisture_pct / 100.0, s.fuel_kg), (moisture_pct / 100.0, kg)]);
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
                self.source.fuel_kg = (self.source.fuel_kg - kg_h / 60.0 * self.burn_share()).max(0.0);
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
    features.get(&place).into_iter().flatten().filter(|f| f.kind == SHELTER).fold(0.0, |best, f| best.max(f.frac))
}

/// Fires and water that acts left in the world. Part of the snapshot; empty maps are left out.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ElementStore {
    /// The act-made fire of a place, which a frame names by the place.
    #[serde(default, with = "we_contracts::validate::pairs", skip_serializing_if = "BTreeMap::is_empty")]
    pub fires: BTreeMap<PlaceId, ActFire>,
    /// Water by the vessel that holds it.
    #[serde(default, with = "we_contracts::validate::pairs", skip_serializing_if = "BTreeMap::is_empty")]
    pub water: BTreeMap<ItemId, HeldWater>,
    /// The minute the fires have burned to; None while none burns.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub burnt_to: Option<i64>,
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
                HeldWater { kg, temp_c: (w.kg * w.temp_c + add.kg * add.temp_c) / kg, boiled: w.boiled && add.boiled }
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
    FuelUsed { item: ItemId, kg: f64 },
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

fn eff(who: &TargetRef, what: &str, key: &str, delta: impl Into<String>) -> (String, String, String, String) {
    (ent_key(who), what.to_string(), key.to_string(), delta.into())
}

fn done(state: &str, effects: Vec<(String, String, String, String)>) -> PortReply {
    PortReply { ok: true, state: Some(state.into()), effects, ..PortReply::default() }
}

/// The act was done and came to nothing.
fn spoiled() -> PortReply {
    done("spoiled", Vec::new())
}

fn fail(reason: &str) -> PortReply {
    PortReply { ok: false, reason: Some(reason.into()), ..PortReply::default() }
}

/// The grade the call carries, else the one of its degree; an act without a check succeeds.
fn grade(c: &PortCall) -> Result<ElGrade, &'static str> {
    match (c.grade, c.degree) {
        (Some(g), _) => Ok(g),
        (None, Some(d)) => Degree::from_value(d).and_then(|d| grade_of(d, None).ok()).ok_or(BAD_DEGREE),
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
    data().world.tags.get(key).is_some_and(|t| t.iter().any(|x| x == tag))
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
fn named<'a>(c: &PortCall, v: &'a PortView, roles: &[&str]) -> Result<Option<(ItemId, &'a PortItem)>, &'static str> {
    match item_role(c, roles) {
        None => Ok(None),
        Some(i) => v.items.get(&i).map(|it| Some((i, it))).ok_or(NO_ITEM),
    }
}

/// The first thing within reach that fits.
fn first(v: &PortView, fits: impl Fn(ItemId, &PortItem) -> bool) -> Option<(ItemId, &PortItem)> {
    v.items.iter().map(|(i, it)| (*i, it)).find(|(i, it)| fits(*i, it))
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
    Ok(Load { item: id, kg, moisture_pct: 100.0 * wet_kg.max(0.0) / it.kg })
}

/// The vessel an act heats water or snow in: the one the call names (`vessel`, the instrument of the
/// frame), else the thing heated itself. No other is taken in its place.
fn fire_vessel<'a>(c: &PortCall, v: &'a PortView, heated: Option<(ItemId, &'a PortItem)>) -> Result<(ItemId, &'a PortItem), &'static str> {
    named(c, v, &["vessel"])?.or(heated).filter(|(_, it)| fireproof_vessel(it)).ok_or(NO_CONTAINER)
}

/// A thing that smothers a fire: a blanket, a cloak, a spade for earth.
fn covers(it: &PortItem) -> bool {
    !it.worn && !it.broken && (tagged(&it.spec, "smother") || tagged(&it.spec, "smother_tool"))
}

/// The fuel nobody named: the heaviest piece, so that a letter is not burnt while there is wood.
fn heaviest_fuel(v: &PortView) -> Option<(ItemId, &PortItem)> {
    let mut best: Option<(ItemId, &PortItem)> = None;
    for (i, it) in v.items.iter().filter(|(_, it)| it.fuel && it.kg > 0.0) {
        if best.is_none_or(|(_, b)| it.kg > b.kg) {
            best = Some((*i, it));
        }
    }
    best
}

/// The bed of a fire lies within the reach of a standing person.
fn bed_in_reach(area_m2: f64) -> bool {
    let reach = geom::FIST_REACH_M + geom::body_radius_m(geom::DEFAULT_HEIGHT_M);
    area_m2 <= math::PI * reach * reach
}

fn bed_m2(f: &ActFire) -> f64 {
    source_area_m2(&PlaceFire { body: FireBody::Source(f.source.clone()), at: Xy::default(), label: FireLabel::Campfire, radius_m: 0.0 })
}

/// Water that puts a fire out, kg: none for a small flame; else what drowns the bed or, if that is less,
/// what cools as much as the fire gives while it is held down (the rule of the scenes for a large source).
fn quench_kg(f: &ActFire, water_c: f64, boil_c: f64) -> Result<f64, &'static str> {
    let watts = f.power_w().map_err(|_| NO_ENV)?;
    if watts <= LinkConfig::default().small_flame_w {
        return Ok(0.0);
    }
    let cooled = watts / water_cooling_at_w(1.0, QUENCH_HOLD_S, water_c, boil_c);
    let area = bed_m2(f);
    Ok(if bed_in_reach(area) { cooled.min(DROWN_KG_M2 * area) } else { cooled })
}

impl WorldPorts {
    /// The view of a call; numbers that are not finite are facts nobody knows.
    fn view(&self, c: &PortCall) -> Result<PortView, &'static str> {
        let v = self.views.get(&view_key(c)).ok_or(NO_ENV)?;
        let known = [v.air_c, v.humidity, v.rain_mm_h, v.boil_c].iter().all(|x| x.is_finite());
        if known {
            Ok(v.clone())
        } else {
            Err(NO_ENV)
        }
    }

    /// One thing in every view that has it.
    fn on_item(&mut self, id: ItemId, change: impl Fn(&mut PortItem)) {
        for v in self.views.values_mut() {
            if let Some(it) = v.items.get_mut(&id) {
                change(it);
                if it.kg <= MASS_EPS_KG {
                    v.items.remove(&id);
                }
            }
        }
    }

    fn lose_mass(&mut self, id: ItemId, kg: f64) {
        self.on_item(id, |it| {
            let left = (it.kg - kg).max(0.0);
            let stays = if it.kg > 0.0 { left / it.kg } else { 0.0 };
            it.wet_kg = it.wet_kg.map(|w| w * stays);
            it.kg = left;
        });
    }

    fn set_lit(&mut self, id: ItemId, on: bool) {
        self.on_item(id, |it| it.lit = on);
        self.changes.push(ElementChange::Lit { item: id, on });
    }

    fn burning_at(&self, place: PlaceId) -> Result<&ActFire, &'static str> {
        self.store.fires.get(&place).filter(|f| f.burning()).ok_or(NO_FIRE)
    }

    fn fire_reply(&self, place: PlaceId) -> PortReply {
        let f = self.store.fires.get(&place);
        let state = match f {
            Some(f) if f.source.lit => "lit",
            Some(f) if f.smoulder => "smoulder",
            Some(_) => "laid",
            None => "out",
        };
        let at = TargetRef::Place(place);
        let kg = f.map_or(0.0, |f| f.source.fuel_kg);
        done(state, vec![eff(&at, "fire", "state", state), eff(&at, "fire", "fuel_kg", format!("{kg:.2}"))])
    }

    /// A torch, candle or lamp is lit.
    fn light_up(&mut self, id: ItemId, it: &PortItem, g: ElGrade) -> PortReply {
        if share(g) <= 0.0 {
            return spoiled();
        }
        if !it.lit {
            self.set_lit(id, true);
        }
        done("lit", vec![eff(&TargetRef::Item(id), "light", "lit", "true")])
    }

    /// fire.kindle and fire.set: a light in the hand, or a fire of the thing named. A kindle that names no
    /// fuel lights the stack that is laid here, else the heaviest fuel at hand.
    fn ignite(&mut self, c: &PortCall, v: &PortView, g: ElGrade) -> Done {
        let set = c.port == "fire.set";
        let what = named(c, v, &["patient"])?;
        if let Some((id, it)) = what.filter(|(_, it)| is_light(&it.spec)) {
            return Ok(self.light_up(id, it, g));
        }
        match c.roles.get("patient") {
            None | Some(TargetRef::Item(_) | TargetRef::Place(_)) => {}
            // The wood of a store is a good, not a thing one can hold.
            Some(TargetRef::Good(_)) if !set => {}
            // A body, a door: nothing the store can burn.
            Some(_) => return Err(NO_FUEL),
        }
        let place = place_of(c, v, &["destination", "patient"])?;
        let laid = self.store.fires.get(&place).cloned();
        let load = match what {
            Some((id, it)) => Some(load_of(c, id, it)?),
            None if set || laid.is_some() => None,
            None => heaviest_fuel(v).map(|(id, it)| load_of(c, id, it)).transpose()?,
        };
        let mut fire = laid.unwrap_or_else(|| ActFire::new(c.actor));
        if let Some(l) = &load {
            fire.add(l.kg, l.moisture_pct);
        }
        if !(fire.source.fuel_kg > 0.0 && fire.source.can_burn()) {
            return Err(NO_FUEL);
        }
        match g {
            ElGrade::Full => fire.flame_up(),
            ElGrade::Partial if !fire.source.lit => fire.die_down(),
            ElGrade::Partial => {}
            // The thing did not catch and is where it was.
            ElGrade::Spoil | ElGrade::Injury if set => return Ok(spoiled()),
            // The stack is laid and did not catch.
            ElGrade::Spoil | ElGrade::Injury => {}
        }
        if share(g) > 0.0 {
            fire.by = c.actor;
        }
        self.lay(place, fire, load);
        Ok(if share(g) > 0.0 { self.fire_reply(place) } else { spoiled() })
    }

    /// Puts a fire with the fuel that was added to it.
    fn lay(&mut self, place: PlaceId, fire: ActFire, load: Option<Load>) {
        self.store.put_fire(place, fire, self.minute);
        if let Some(l) = load {
            self.lose_mass(l.item, l.kg);
            self.changes.push(ElementChange::FuelUsed { item: l.item, kg: l.kg });
        }
    }

    fn feed(&mut self, c: &PortCall, v: &PortView, g: ElGrade) -> Done {
        let place = place_of(c, v, &["destination"])?;
        let mut fire = self.store.fires.get(&place).cloned().ok_or(NO_FIRE)?;
        let (id, it) = named(c, v, &["patient"])?.or_else(|| heaviest_fuel(v)).ok_or(NO_FUEL)?;
        let mut load = load_of(c, id, it)?;
        if share(g) <= 0.0 {
            return Ok(spoiled());
        }
        load.kg *= share(g);
        fire.add(load.kg, load.moisture_pct);
        if !fire.source.can_burn() {
            return Err(NO_FUEL);
        }
        self.lay(place, fire, Some(load));
        Ok(self.fire_reply(place))
    }

    fn fan(&mut self, c: &PortCall, v: &PortView, g: ElGrade) -> Done {
        let place = place_of(c, v, &["patient"])?;
        self.burning_at(place)?;
        match g {
            ElGrade::Full => {
                if let Some(f) = self.store.fires.get_mut(&place) {
                    f.flame_up();
                }
            }
            ElGrade::Partial => {}
            ElGrade::Spoil | ElGrade::Injury => return Ok(spoiled()),
        }
        Ok(self.fire_reply(place))
    }

    /// fire.carry: coals go from the fire here to the place named, and smoulder there; a torch takes the
    /// flame itself.
    fn carry_fire(&mut self, c: &PortCall, v: &PortView, g: ElGrade) -> Done {
        let from = act_place(c, v)?;
        let source = self.burning_at(from)?;
        let (coals, moisture) = (CARRIED_COALS_KG.min(source.source.fuel_kg), source.source.moisture_pct);
        let carries = |it: &PortItem| is_light(&it.spec) || tagged(&it.spec, "coal_carrier") || tagged(&it.spec, "fireproof");
        let (id, it) = named(c, v, &["patient"])?.or_else(|| first(v, |_, it| carries(it))).ok_or(NO_CONTAINER)?;
        if !carries(it) {
            return Err(NO_CONTAINER);
        }
        if is_light(&it.spec) {
            return Ok(self.light_up(id, it, g));
        }
        let to = place_role(c, &["destination"]).ok_or(NO_PLACE)?;
        if share(g) > 0.0 {
            if to == from {
                return Ok(self.fire_reply(from));
            }
            let mut fire = self.store.fires.get(&to).cloned().unwrap_or_else(|| ActFire::new(c.actor));
            fire.add(coals * share(g), moisture);
            if !fire.source.lit {
                fire.die_down();
            }
            fire.by = c.actor;
            self.store.put_fire(to, fire, self.minute);
        }
        // Coals dropped on the way are lost as well.
        if let Some(f) = self.store.fires.get_mut(&from) {
            f.source.fuel_kg -= coals;
        }
        self.store.settle();
        Ok(if share(g) > 0.0 { self.fire_reply(to) } else { spoiled() })
    }

    /// The water within reach and its mean temperature.
    fn water_at_hand(&self, v: &PortView) -> Option<(f64, f64)> {
        let (mut kg, mut heat) = (0.0, 0.0);
        for w in v.items.keys().filter_map(|i| self.store.water.get(i)) {
            kg += w.kg;
            heat += w.kg * w.temp_c;
        }
        (kg > 0.0).then(|| (kg, heat / kg))
    }

    /// Takes water from the vessels within reach, in the order of their ids.
    fn spend_water(&mut self, v: &PortView, kg: f64) {
        let mut left = kg;
        for i in v.items.keys() {
            let take = self.store.water_kg(*i).min(left);
            if take > 0.0 {
                self.store.take_water(*i, take);
                left -= take;
            }
        }
    }

    /// fire.quench: a light in the hand and a small flame go out at once; a fire needs water enough
    /// (`quench_kg`) or, \[NEW\], a cover over its whole bed (a blanket, a spade of earth). The cover is the
    /// thing the call names (`cover`, the instrument of the frame) or, when that is the vessel with too little
    /// water, any cover at hand; one that is worn or broken is none (DECISIONS 45, 46). A partial grade leaves embers, a spoiled one wastes the water.
    fn quench(&mut self, c: &PortCall, v: &PortView, g: ElGrade) -> Done {
        if let Some((id, it)) = named(c, v, &["patient"])? {
            if !it.lit {
                return Err(NO_FIRE);
            }
            if share(g) <= 0.0 {
                return Ok(spoiled());
            }
            self.set_lit(id, false);
            return Ok(done("out", vec![eff(&TargetRef::Item(id), "light", "lit", "false")]));
        }
        if matches!(c.roles.get("patient"), Some(TargetRef::Actor(_) | TargetRef::Part(..))) {
            return Err(NO_FIRE);
        }
        let place = place_of(c, v, &["patient"])?;
        let fire = self.burning_at(place)?;
        let cover = named(c, v, &["cover"])?.filter(|(_, it)| covers(it)).or_else(|| first(v, |_, it| covers(it)));
        let covered = bed_in_reach(bed_m2(fire)) && cover.is_some();
        let water = self.water_at_hand(v);
        let have = water.map_or(0.0, |(kg, _)| kg);
        let need = quench_kg(fire, water.map_or(v.air_c, |(_, t)| t), v.boil_c)?;
        let drowned = have >= need;
        if share(g) <= 0.0 {
            self.spend_water(v, need.min(have));
            return Ok(spoiled());
        }
        if !drowned && !covered {
            return Err(NO_WATER);
        }
        if drowned {
            self.spend_water(v, need);
        }
        if let Some(f) = self.store.fires.get_mut(&place) {
            if g == ElGrade::Full {
                f.put_out();
            } else {
                f.die_down();
            }
        }
        self.store.settle();
        Ok(self.fire_reply(place))
    }

    fn warm(&self, c: &PortCall, v: &PortView, g: ElGrade) -> Done {
        let watts = self.flame(c, v, &["source", "destination"])?.watts;
        Ok(done("warm", vec![eff(&TargetRef::Actor(c.actor), "heat", "source_w", format!("{:.0}", watts * share(g)))]))
    }

    /// The flame a role names, else the fire of the place. The burn time of a torch is not in the view, so
    /// its power is not known.
    fn flame(&self, c: &PortCall, v: &PortView, roles: &[&str]) -> Result<Flame, &'static str> {
        if let Some((_, it)) = named(c, v, roles)? {
            if !it.lit {
                return Err(NO_FIRE);
            }
            let kind = match it.spec.as_str() {
                "candle" => SourceKind::Candle,
                "lamp" | "oil_lamp" => SourceKind::OilLamp,
                _ => return Err(NO_ENV),
            };
            let watts = FireSource::new(kind, it.kg).power_w().map_err(|_| NO_ENV)?;
            return Ok(Flame { watts, lasts_s: f64::INFINITY });
        }
        let f = self.burning_at(place_of(c, v, roles)?)?;
        Ok(Flame { watts: f.power_w().map_err(|_| NO_ENV)?, lasts_s: f.lasts_s().map_err(|_| NO_ENV)? })
    }

    /// fire.heat: boil, melt or warm, with the flame that touches one pot.
    fn heat(&mut self, c: &PortCall, v: &PortView, g: ElGrade) -> Done {
        let mut flame = self.flame(c, v, &["instrument", "source"])?;
        flame.watts = flame.watts.min(FLAME_CONTACT_KW_M2 * 1000.0 * POT_AREA_M2);
        if !(flame.watts > 0.0) {
            return Err(NO_FIRE);
        }
        match c.cls.as_str() {
            "el.melt_snow" => self.melt(c, v, g, &flame),
            "el.boil" => self.boil(c, v, g, &flame),
            _ => self.heat_thing(c, v, g, &flame),
        }
    }

    /// Seconds of heating: those of the call, else as long as the energy takes, but no longer than the fire
    /// lasts. The seconds of a call were so bounded when the act began (`Engine::heating_time`), and by its
    /// end they have passed: what the fire has left then does not count.
    fn heating_s(c: &PortCall, need_j: f64, flame: &Flame) -> f64 {
        c.seconds.unwrap_or_else(|| (need_j / flame.watts).min(flame.lasts_s)).max(0.0)
    }

    /// Boils the water in the vessel of the work (`fire_vessel`). Water named in another vessel is poured
    /// over first, as much as there is room for; an empty vessel is filled at the source.
    fn boil(&mut self, c: &PortCall, v: &PortView, g: ElGrade, flame: &Flame) -> Done {
        let what = named(c, v, &["patient"])?;
        let (id, it) = fire_vessel(c, v, what)?;
        match what.map(|(from, _)| from).filter(|from| *from != id) {
            Some(from) => {
                let w = self.store.water.get(&from).copied().ok_or(NO_WATER)?;
                let kg = w.kg.min(self.room_kg(id, it));
                if !(kg > 0.0) {
                    return Err(NO_CONTAINER);
                }
                self.store.take_water(from, kg);
                self.store.add_water(id, HeldWater { kg, ..w });
            }
            None if self.store.water_kg(id) <= 0.0 => {
                // Not the seconds of the call: they are the heating of this water, and `Engine::heating_time`
                // reckoned them for the rain of one step.
                self.fill(c, v, id, it, 1.0, STEP_S)?;
            }
            None => {}
        }
        if share(g) <= 0.0 {
            // The pot tipped over.
            self.store.water.remove(&id);
            return Ok(spoiled());
        }
        self.heat_water(c, id, v.boil_c, v.boil_c, g, flame)
    }

    /// Heats the water of a vessel to a goal; past the boiling point the rest of the energy makes steam.
    fn heat_water(&mut self, c: &PortCall, id: ItemId, goal_c: f64, boil_c: f64, g: ElGrade, flame: &Flame) -> Done {
        let w = self.store.water.get_mut(&id).ok_or(NO_WATER)?;
        let j_per_c = w.kg * c.physics.water_c_j_kg_k;
        let need = (j_per_c * (goal_c - w.temp_c)).max(0.0);
        let to_boil = (j_per_c * (boil_c - w.temp_c)).max(0.0);
        let secs = Self::heating_s(c, need, flame);
        let e = flame.watts * secs * share(g);
        let state = if e >= to_boil * (1.0 - ROUNDING) {
            w.temp_c = w.temp_c.max(boil_c);
            w.boiled = true;
            w.kg -= (e - to_boil).max(0.0) / c.physics.vaporization_j_kg;
            "boiling"
        } else {
            w.temp_c += e / j_per_c;
            if e >= need * (1.0 - ROUNDING) {
                "hot"
            } else {
                "warming"
            }
        };
        let (temp, boiled, gone) = (w.temp_c, w.boiled, w.kg <= WATER_EPS_KG);
        if gone {
            self.store.water.remove(&id);
        }
        let at = TargetRef::Item(id);
        let effects = vec![eff(&at, "thing", "temp_c", format!("{temp:.1}")), eff(&at, "water", "boiled", boiled.to_string())];
        Ok(PortReply { seconds: Some(secs), ..done(state, effects) })
    }

    /// Warms the water in a vessel, or a dry thing, to the heat of warmed food. The world keeps no
    /// temperature of a dry thing: the reply names the one it reaches, taken like water (as the scenes do).
    fn heat_thing(&mut self, c: &PortCall, v: &PortView, g: ElGrade, flame: &Flame) -> Done {
        if matches!(c.roles.get("patient"), Some(TargetRef::Actor(_) | TargetRef::Part(..))) {
            return Err(NO_ITEM);
        }
        let (id, it) = named(c, v, &["patient"])?.or_else(|| first(v, |i, _| self.store.water_kg(i) > 0.0)).ok_or(NO_ITEM)?;
        if share(g) <= 0.0 {
            return Ok(spoiled());
        }
        if self.store.water_kg(id) > 0.0 {
            return self.heat_water(c, id, REHEAT_C, v.boil_c, g, flame);
        }
        if !(it.kg > 0.0) {
            return Err(NO_ITEM);
        }
        let j_per_c = it.kg * c.physics.water_c_j_kg_k;
        let need = (j_per_c * (REHEAT_C - v.air_c)).max(0.0);
        let secs = Self::heating_s(c, need, flame);
        let e = flame.watts * secs * share(g);
        let state = if e >= need * (1.0 - ROUNDING) { "hot" } else { "warming" };
        let effects = vec![eff(&TargetRef::Item(id), "thing", "temp_c", format!("{:.1}", v.air_c + e / j_per_c))];
        Ok(PortReply { seconds: Some(secs), ..done(state, effects) })
    }

    /// Melts snow at the temperature of the air into the vessel of the work (`fire_vessel`): the amount
    /// named, else as much as the vessel takes. Snow held as a thing is used up; snow of the ground is the judge's business.
    fn melt(&mut self, c: &PortCall, v: &PortView, g: ElGrade, flame: &Flame) -> Done {
        let snow = named(c, v, &["patient"])?;
        let (id, it) = fire_vessel(c, v, None)?;
        let room = self.room_kg(id, it);
        if !(room > 0.0) {
            return Err(NO_CONTAINER);
        }
        let want = c.amount.unwrap_or(room).min(room).min(snow.map_or(f64::INFINITY, |(_, s)| s.kg));
        if !(want > 0.0) {
            return Err(NO_ITEM);
        }
        if share(g) <= 0.0 {
            return Ok(spoiled());
        }
        let j_kg = c.physics.ice_c_j_kg_k * (0.0 - v.air_c.min(0.0)) + c.physics.fusion_j_kg;
        let secs = Self::heating_s(c, want * j_kg, flame);
        let kg = (flame.watts * secs * share(g) / j_kg).min(want);
        self.store.add_water(id, HeldWater { kg, temp_c: 0.0, boiled: false });
        if let Some((s, _)) = snow {
            self.lose_mass(s, kg);
            self.changes.push(ElementChange::Melted { item: s, kg });
        }
        let state = if kg >= want * (1.0 - ROUNDING) { "melted" } else { "melting" };
        Ok(PortReply { seconds: Some(secs), ..done(state, vec![eff(&TargetRef::Item(id), "water", "kg", format!("+{kg:.3}"))]) })
    }

    fn room_kg(&self, id: ItemId, it: &PortItem) -> f64 {
        (vessel_kg(it).unwrap_or(0.0) - self.store.water_kg(id)).max(0.0)
    }

    /// Fills a vessel from the source of the place, else with the rain that falls into it in `rain_s` seconds.
    fn fill(&mut self, c: &PortCall, v: &PortView, id: ItemId, it: &PortItem, part: f64, rain_s: f64) -> Result<f64, &'static str> {
        let room = self.room_kg(id, it);
        if !(room > 0.0) {
            return Err(NO_CONTAINER);
        }
        let (most, temp_c) = if v.water_source {
            (f64::INFINITY, v.water_c.filter(|t| t.is_finite()).ok_or(NO_ENV)?)
        } else if !v.indoors && v.rain_mm_h > 0.0 {
            // 1 kg of water is 1 L; rain has the temperature of the air it falls through.
            let mouth = pot_area(vessel_kg(it).unwrap_or(0.0) / 1000.0);
            (rain_kg(v.rain_mm_h, mouth, rain_s), v.air_c.max(0.0))
        } else {
            return Err(NO_WATER);
        };
        let kg = c.amount.unwrap_or(room).max(0.0).min(room).min(most) * part;
        self.store.add_water(id, HeldWater { kg, temp_c, boiled: false });
        Ok(kg)
    }

    fn draw(&mut self, c: &PortCall, v: &PortView, g: ElGrade) -> Done {
        let vessel = named(c, v, &["destination"])?.or_else(|| first(v, |i, it| self.room_kg(i, it) > 0.0));
        let (id, it) = vessel.ok_or(NO_CONTAINER)?;
        if share(g) <= 0.0 {
            return Ok(spoiled());
        }
        let kg = self.fill(c, v, id, it, share(g), c.seconds.unwrap_or(STEP_S))?;
        Ok(done("drawn", vec![eff(&TargetRef::Item(id), "water", "kg", format!("+{kg:.3}"))]))
    }

    /// The vessel with water a role names, else the first within reach.
    fn full_vessel(&self, c: &PortCall, v: &PortView, roles: &[&str]) -> Result<(ItemId, HeldWater), &'static str> {
        let (id, _) = named(c, v, roles)?.or_else(|| first(v, |i, _| self.store.water_kg(i) > 0.0)).ok_or(NO_WATER)?;
        self.store.water.get(&id).map(|w| (id, *w)).ok_or(NO_WATER)
    }

    /// water.carry: the vessel goes with its bearer; what the grade does not bring along is spilled.
    fn carry_water(&mut self, c: &PortCall, v: &PortView, g: ElGrade) -> Done {
        let (id, w) = self.full_vessel(c, v, &["patient"])?;
        let lost = w.kg * (1.0 - share(g));
        self.store.take_water(id, lost);
        if share(g) <= 0.0 {
            return Ok(spoiled());
        }
        Ok(done("carried", vec![eff(&TargetRef::Item(id), "water", "kg", format!("-{lost:.3}"))]))
    }

    /// water.pour: into a vessel (no more than it takes), over a thing, a person or the fire of a place, or
    /// on the ground. A partial grade spills half on the way, a spoiled one all of it.
    fn pour(&mut self, c: &PortCall, v: &PortView, g: ElGrade) -> Done {
        let (from, w) = self.full_vessel(c, v, &["source"])?;
        let out = c.amount.map_or(w.kg, |a| a.max(0.0).min(w.kg));
        if share(g) <= 0.0 {
            self.store.take_water(from, out);
            return Ok(spoiled());
        }
        let into = named(c, v, &["destination"])?;
        let mut kg = out * share(g);
        let mut effects = Vec::new();
        if let Some((id, it)) = into {
            let at = TargetRef::Item(id);
            if vessel_kg(it).is_some() {
                kg = kg.min(self.room_kg(id, it));
                if id == from || !(kg > 0.0) {
                    return Err(NO_CONTAINER);
                }
                self.store.add_water(id, HeldWater { kg, ..w });
                effects.push(eff(&at, "water", "kg", format!("+{kg:.3}")));
            } else if kg > 0.0 {
                self.on_item(id, |it| it.wet_kg = soaked(it.wet_kg, it.soak_share * it.kg, kg));
                self.changes.push(ElementChange::Wet { item: id, soak_kg: kg });
                effects.push(eff(&at, "thing", "wet", "true"));
                if it.lit {
                    self.set_lit(id, false);
                    effects.push(eff(&at, "light", "lit", "false"));
                }
            }
        } else if let Some(TargetRef::Actor(who) | TargetRef::Part(who, _)) = c.roles.get("destination") {
            self.changes.push(ElementChange::WetBody { who: *who, kg });
            effects.push(eff(&TargetRef::Actor(*who), "body", "wet", "true"));
        } else if let Some(place) = place_role(c, &["destination"]) {
            if let Some(f) = self.store.fires.get_mut(&place).filter(|f| f.burning()) {
                if kg > 0.0 && kg >= quench_kg(f, w.temp_c, v.boil_c)? {
                    f.put_out();
                }
                self.store.settle();
                effects = self.fire_reply(place).effects;
            }
        }
        let taken = kg / share(g);
        self.store.take_water(from, taken);
        effects.push(eff(&TargetRef::Item(from), "water", "kg", format!("-{taken:.3}")));
        Ok(done("poured", effects))
    }

    /// fire.dry and water.dry. The view carries no sun, so in the open only the air dries. It dries the
    /// clothes on a body anyway (the body step), so there the call adds nothing without a fire. When a thing
    /// with unknown water would be dry nobody knows: the call fails.
    fn dry(&mut self, c: &PortCall, v: &PortView, g: ElGrade) -> Done {
        let by_fire = c.port == "fire.dry";
        let secs = c.seconds.unwrap_or(STEP_S).max(0.0);
        let mut w_m2 = 0.0;
        let mut fire_s = secs;
        if by_fire {
            let f = self.flame(c, v, &["instrument", "source"])?;
            w_m2 = point_flux_kw_m2(f.watts, DRY_AT_M).min(CONTINUOUS_SAFE_KW_M2) * 1000.0;
            fire_s = secs.min(f.lasts_s);
        }
        let what = match c.roles.get("patient") {
            None => {
                let mut wettest: Option<(ItemId, &PortItem)> = None;
                // A thing with unknown water (None) comes after every one with known water.
                for (i, it) in v.items.iter().filter(|(_, it)| it.wet_kg.is_none_or(|w| w > 0.0)) {
                    if wettest.is_none_or(|(_, b)| it.wet_kg > b.wet_kg) {
                        wettest = Some((*i, it));
                    }
                }
                wettest
            }
            Some(TargetRef::Actor(_)) => None,
            Some(_) => Some(named(c, v, &["patient"])?.ok_or(NO_ITEM)?),
        };
        if share(g) <= 0.0 {
            return Ok(spoiled());
        }
        let by_flame = |area_m2: f64| w_m2 * area_m2 * fire_s / c.physics.vaporization_j_kg;
        let Some((id, it)) = what else {
            let who = c.roles.get("patient").and_then(TargetRef::actor).unwrap_or(c.actor);
            let kg = by_flame(BODY_AREA_M2) * share(g);
            if kg > 0.0 {
                self.changes.push(ElementChange::DriedBody { who, kg });
            }
            return Ok(PortReply { seconds: Some(secs), ..done("drying", vec![eff(&TargetRef::Actor(who), "body", "dried_kg", format!("{kg:.4}"))]) });
        };
        let wet_kg = it.wet_kg.ok_or(NO_ENV)?;
        // The area of a loose thing by its mass, as in the scene port water.dry.
        let area = (it.kg * 2.0).max(0.05);
        let rained_on = !v.indoors && v.rain_mm_h > 0.0;
        let by_air = if by_fire || rained_on { 0.0 } else { dry_kg(0.0, v.air_c, v.humidity, area, secs) };
        let mut kg = ((by_flame(area) + by_air) * share(g)).min(wet_kg);
        if wet_kg - kg <= DRY_KG {
            kg = wet_kg;
        }
        if kg > 0.0 {
            self.on_item(id, |x| x.wet_kg = x.wet_kg.map(|w| (w - kg).max(0.0)));
            self.changes.push(ElementChange::Dried { item: id, kg });
        }
        let state = if kg >= wet_kg { "dry" } else { "damp" };
        Ok(PortReply { seconds: Some(secs), ..done(state, vec![eff(&TargetRef::Item(id), "thing", "wet", state)]) })
    }

    /// fire.light: a lit light is held up; a spoiled try puts it out.
    fn light(&mut self, c: &PortCall, v: &PortView, g: ElGrade) -> Done {
        let light = named(c, v, &["patient", "instrument"])?.or_else(|| first(v, |_, it| it.lit && is_light(&it.spec)));
        let (id, _) = light.filter(|(_, it)| it.lit).ok_or(NO_FIRE)?;
        if share(g) <= 0.0 {
            self.set_lit(id, false);
            return Ok(spoiled());
        }
        Ok(done("raised", vec![eff(&TargetRef::Item(id), "light", "raised", "true")]))
    }

    /// Adds the share an act of `who` did to a work of `kind` at a place; returns the share done now. It goes
    /// on with an unfinished one, his own before that of another; else his finished one stays as it is; else
    /// he begins a new one. Whoever worked on it last is its maker: a scene lets only the maker of an ice hole
    /// draw from it (`we_links::water::open_water`).
    fn work_on(&mut self, place: PlaceId, kind: &str, who: ActorId, add: f64) -> f64 {
        let all = self.features.entry(place).or_default();
        let open = |f: &Feature| f.kind == kind && f.frac < 1.0;
        let found = all
            .iter()
            .position(|f| open(f) && f.by == who)
            .or_else(|| all.iter().position(open))
            .or_else(|| all.iter().position(|f| f.kind == kind && f.by == who));
        let i = found.unwrap_or(all.len());
        if i == all.len() {
            all.push(Feature { kind: kind.into(), by: who, frac: 0.0, minute: self.minute });
        }
        let f = &mut all[i];
        f.frac = (f.frac + add).min(1.0);
        f.by = who;
        f.minute = self.minute;
        f.frac
    }

    /// Dam, ditch, pit, drain and ice hole: the share of the job this act did is added.
    fn work(&mut self, c: &PortCall, v: &PortView, g: ElGrade) -> Done {
        let place = place_of(c, v, &["patient", "place", "destination"])?;
        if share(g) <= 0.0 {
            return Ok(spoiled());
        }
        // The kinds of the scenes (we-links `water`).
        let kind = match (c.port.as_str(), c.cls.as_str()) {
            ("water.dam", _) => "dam",
            ("water.drain", _) => "drained",
            ("water.break_ice", _) => "ice_hole",
            (_, "el.dig_pit") => "pit",
            _ => "ditch",
        };
        let now = self.work_on(place, kind, c.actor, share(g));
        let state = if now >= 1.0 { "finished" } else { "partial" };
        Ok(PortReply { seconds: c.seconds, made: Some(kind.into()), ..done(state, vec![eff(&TargetRef::Place(place), "earth", kind, format!("{now:.2}"))]) })
    }

    /// hazard.shelter: builds one, or takes the cover there is. The record of a scene names no kind of shelter
    /// and all give the same cover, so a half-built one is finished in whatever way the act builds. The thing
    /// the act builds with (`material`: a blanket or a cloak as the sheet) stays at the place.
    fn shelter(&mut self, c: &PortCall, v: &PortView, g: ElGrade) -> Done {
        let place = place_of(c, v, &["destination", "place"])?;
        if share(g) <= 0.0 {
            return Ok(spoiled());
        }
        if c.cls != "el.build_shelter" {
            let built = shelter_share(&self.features, place) * SHELTER_COVER;
            return Ok(done("sheltered", vec![eff(&TargetRef::Actor(c.actor), "hazard", "sheltered", format!("{:.2}", built.max(TAKE_COVER * share(g))))]));
        }
        let material = named(c, v, &["material"])?;
        let now = self.work_on(place, SHELTER, c.actor, share(g));
        if let Some((id, _)) = material {
            self.build_in(id, place);
        }
        let state = if now >= 1.0 { "finished" } else { "partial" };
        let effects = vec![eff(&TargetRef::Place(place), "shelter", "share", format!("{now:.2}"))];
        Ok(PortReply { seconds: c.seconds, made: c.method.clone(), ..done(state, effects) })
    }

    /// A thing goes into a work at a place: from any other place it is out of reach.
    fn build_in(&mut self, id: ItemId, place: PlaceId) {
        for v in self.views.values_mut().filter(|v| v.place != Some(place)) {
            v.items.remove(&id);
        }
        self.changes.push(ElementChange::BuiltIn { item: id, place });
    }

    fn wallow(&mut self, c: &PortCall, g: ElGrade) -> PortReply {
        if share(g) <= 0.0 {
            return spoiled();
        }
        let who = c.roles.get("patient").and_then(TargetRef::actor).unwrap_or(c.actor);
        self.changes.push(ElementChange::SoakBody { who });
        done("soaked", vec![eff(&TargetRef::Actor(who), "body", "wet", "true")])
    }

    fn serve(&mut self, c: &PortCall) -> Done {
        let v = &self.view(c)?;
        let g = grade(c)?;
        match c.port.as_str() {
            "fire.kindle" | "fire.set" => self.ignite(c, v, g),
            "fire.feed" => self.feed(c, v, g),
            "fire.fan" => self.fan(c, v, g),
            "fire.carry" => self.carry_fire(c, v, g),
            "fire.quench" => self.quench(c, v, g),
            "fire.warm" => self.warm(c, v, g),
            "fire.heat" => self.heat(c, v, g),
            "fire.dry" | "water.dry" => self.dry(c, v, g),
            "fire.light" => self.light(c, v, g),
            "water.draw" => self.draw(c, v, g),
            "water.carry" => self.carry_water(c, v, g),
            "water.pour" => self.pour(c, v, g),
            "water.dam" | "water.dig" | "water.drain" | "water.break_ice" => self.work(c, v, g),
            "water.wallow" => Ok(self.wallow(c, g)),
            "hazard.shelter" => self.shelter(c, v, g),
            _ => Err(NO_PORT),
        }
    }
}

impl ElementPort for WorldPorts {
    fn serves(&self, port: &str) -> bool {
        key_primitive(port, "").is_some()
    }
    fn call(&mut self, call: &PortCall) -> PortReply {
        match is_key_step(call) {
            Some(true) => self.serve(call).unwrap_or_else(fail),
            Some(false) => PortReply { ok: true, ..PortReply::default() },
            None => fail(NO_PORT),
        }
    }
}

/// The port calls among family effects; `deep`: with those that wait inside a process as well.
pub(super) fn port_calls(effects: &[MatEffect], deep: bool, out: &mut Vec<PortCall>) {
    for e in effects {
        match e {
            MatEffect::Port(c) => out.push(PortCall::clone(c)),
            MatEffect::Process { then, .. } if deep => port_calls(then, true, out),
            _ => {}
        }
    }
}

/// The tags of a world item in the element tables.
fn tags_of(it: &Item) -> ElItem {
    ElItem::of(TargetRef::Item(it.id), it.spec.as_str(), Some(it.kind.key()), it.mass_kg)
}

/// The water in a world item: none unless it is wet; None: it is wet and its record does not say how much.
fn water_in(it: &Item) -> Option<f64> {
    if it.state == ItemState::Wet {
        it.soak
    } else {
        Some(0.0)
    }
}

/// A world item as the ports see it. A broken vessel holds nothing, and what is worn is not burnt.
fn port_item(it: &Item) -> PortItem {
    let worn = matches!(it.at, ItemAt::Person { slot: PersonSlot::Worn, .. });
    let broken = it.state == ItemState::Broken;
    let tags = tags_of(it);
    PortItem {
        spec: it.spec.as_str().to_string(),
        kg: it.mass_kg,
        // One litre of water is one kilogram.
        cap_kg: if broken { None } else { we_space::items::capacity_l(it.spec.as_str()) },
        lit: it.state == ItemState::Lit,
        wet_kg: water_in(it),
        soak_share: soak_share(&tags),
        fuel: !worn && tags.has("fuel"),
        worn,
        broken,
    }
}

/// The effects of a served call that no store of the world holds: heat on a body, the temperature of a
/// dry thing, a light held up, cover taken from a hazard.
fn unkept(r: &PortReply) -> BTreeSet<String> {
    let water = r.effects.iter().any(|(_, what, _, _)| what == "water");
    r.effects
        .iter()
        .filter(|(_, what, key, _)| match what.as_str() {
            "fire" | "water" | "body" | "earth" | "shelter" => false,
            "light" => key != "lit",
            "thing" => key != "wet" && !water,
            _ => true,
        })
        .map(|(_, what, key, _)| format!("{what}.{key}"))
        .collect()
}

const GONE: &str = "the thing is gone";
const NO_BODY: &str = "no body with clothes";
const OTHER_STATE: &str = "the one state of the thing says something else";
const NO_SOAK: &str = "how much water is in it is not known";

impl<S: EventStore> Engine<S> {
    /// Burns the fires that acts lit down to `at`, under the rain of their places. A fire whose rain is
    /// not known burns on, and its place is the gap `world.acts.weather`.
    pub(super) fn burn_elements(&mut self, at: Instant) {
        let mut store = std::mem::take(&mut self.acts_ext.elements);
        let mut unknown = BTreeSet::new();
        // A fire can outlive the people of its site, and the place graphs with them: the site comes from the
        // saved state, so a reopened world burns its fires as the one that ran on.
        let mut sites = BTreeMap::new();
        store.burn_to(at.minute().0, &mut |place, minute| {
            let rain = match *sites.entry(place).or_insert_with(|| open_site(&self.st, place)) {
                Some(site) => self.rain_at(site, minute),
                // Every place of a site that is not an open one is under a roof.
                None => Some(0.0),
            };
            if rain.is_none() {
                unknown.insert(place);
            }
            rain
        });
        self.acts_ext.elements = store;
        for place in unknown {
            self.gap("world.acts.weather", format!("{place:?}: the rain on its fire is unknown, taken as none"));
        }
    }

    /// Rain on the open ground of a site, mm/h, without the snow (it puts no fire out); None with the
    /// weather unknown.
    fn rain_at(&self, site: SiteId, minute: i64) -> Option<f64> {
        let s = self.st.sites.get(site)?;
        let w = self.or.weather.as_ref()?.at(s.lat, s.lon, Instant::at_minute(minute))?;
        Some(crate::surround::sample_hour(&w, 0.0).rain_mm)
    }

    /// The ports for the calls of one routing pass, over the store burnt down to `at` and the works of the
    /// world; both go back with `settle_elements`. None: nothing is called. An actor whose surroundings at a
    /// place are unknown has no view there: the reason is a gap and his calls from there fail with `no_env`.
    pub(super) fn element_ports(&mut self, calls: &[PortCall], at: Instant) -> Option<WorldPorts> {
        if calls.is_empty() {
            return None;
        }
        self.burn_elements(at);
        let mut views = BTreeMap::new();
        for key in calls.iter().map(view_key).collect::<BTreeSet<ViewKey>>() {
            let own: Vec<&PortCall> = calls.iter().filter(|c| view_key(c) == key).collect();
            match self.port_view(key, &own, at) {
                Ok(v) => {
                    views.insert(key, v);
                }
                Err(why) => self.gap("world.acts.port", why),
            }
        }
        Some(WorldPorts {
            store: std::mem::take(&mut self.acts_ext.elements),
            features: std::mem::take(&mut self.link.features),
            views,
            minute: at.minute().0,
            changes: Vec::new(),
        })
    }

    /// Seconds an act that heats takes (s12 3.5.2: its port decides): what the port answers for the whole work
    /// when the call is tried on a copy of the store, so the length of the act, its process and the minute its
    /// heat lands are those of the port. None: the act does not heat, is refused, has nothing to heat, or the
    /// port cannot do it now; the act then has the handling time of its class, and the call itself says why.
    pub(super) fn heating_time(&mut self, frame: &ElFrame, facts: &ElFacts, at: Instant) -> Option<f64> {
        let ruling = judge(frame, facts).ok().filter(|r| r.port.as_deref() == Some("fire.heat"))?;
        let calls = outcome(frame, &ruling, None, facts).ok()?.port_calls;
        let key = view_key(calls.first()?);
        let view = self.port_view(key, &calls.iter().collect::<Vec<_>>(), at).ok()?;
        let store = self.acts_ext.elements.clone();
        // Heating reads no works.
        let mut trial = WorldPorts { store, features: BTreeMap::new(), views: BTreeMap::from([(key, view)]), minute: at.minute().0, changes: Vec::new() };
        calls.iter().filter_map(|c| trial.call(c).seconds).find(|s| *s > 0.0)
    }

    /// Seconds of the walk an act makes to another place of the site (s12 3.5.2, the work "move": its port
    /// decides): the shortest way through the place graph at the walking speed of the actor. Err: there is no
    /// way, or its length or the speed is not known; no time is made up.
    pub(super) fn walk_s(&self, site: SiteId, from: PlaceId, to: PlaceId, speed_m_s: Option<f64>) -> Result<f64, &'static str> {
        let graph = &self.graphs.get(&site).ok_or("the site has no place graph")?.graph;
        let way = route(graph, from, to, &PathOpts::default());
        let metres = way.metres.filter(|_| way.ok).ok_or("there is no way to the place named")?;
        if way.unknown > 0 {
            return Err("the length of the way to the place named is not known");
        }
        let speed = speed_m_s.filter(|v| v.is_finite() && *v > 0.0).ok_or("the walking speed of the actor is not known")?;
        Ok(metres / speed)
    }

    /// What a person has around where the act was done (where he is now, when the calls carry no place):
    /// the air there, the things on him, and the things lying there that a call names. A vessel he carried
    /// away is by now where he brought it.
    fn port_view(&mut self, (a, done_at): ViewKey, calls: &[&PortCall], at: Instant) -> Result<PortView, String> {
        let person = a.person().ok_or("the actor is not a person")?;
        let site = self.st.people.get(person).ok_or("the actor is not a person of the world")?.core.site;
        let place = done_at.or_else(|| self.st.whereabouts.place_of(a));
        let indoors = place.is_some_and(|p| self.graphs.get(&site).is_some_and(|g| g.indoors(p)));
        let (air_c, rh_pct) = self.act_air(person, indoors)?;
        let (outside, _) = we_sim::sky::outside_env(&self.st, &self.or, site, at).ok_or("the weather is unknown")?;
        let in_water = self.place_is_water(person, place);
        let near = place.and_then(|p| self.graphs.get(&site)?.place(p)).and_then(|pl| water_near(pl, in_water));
        let water_c = match near.as_deref() {
            // The weather history gives the temperature of the water at the surface, not of ground water.
            None | Some("well" | "spring") => None,
            Some(_) => self.source_water_c(site, at),
        };
        let p_bar = self.or.model.as_ref().map_or(BARE_PRESSURE_BAR, |m| m.planet.atmosphere.pressure_bar);
        let mut items: BTreeMap<ItemId, PortItem> = self.st.items.on(a).into_iter().map(|it| (it.id, port_item(it))).collect();
        for c in calls {
            let to = c.roles.get("destination").filter(|_| c.port == "water.carry");
            let at_hand = |it: &&Item| match &it.at {
                ItemAt::Place { holder, .. } => Some(*holder) == place || to == Some(&TargetRef::Place(*holder)),
                ItemAt::Person { holder, .. } => to == Some(&TargetRef::Actor(*holder)),
            };
            for t in c.roles.values() {
                let TargetRef::Item(id) = t else { continue };
                if let Some(it) = self.st.items.get(*id).filter(at_hand) {
                    items.insert(*id, port_item(it));
                }
            }
        }
        Ok(PortView {
            place,
            indoors,
            air_c,
            humidity: rh_pct / 100.0,
            rain_mm_h: crate::surround::sample_hour(&outside, 0.0).rain_mm,
            boil_c: we_planet::atmosphere::boiling_k(p_bar) - 273.15,
            water_c,
            water_source: near.is_some(),
            items,
        })
    }

    /// Takes the store and the works back from the ports, applies what the calls did to the things and bodies
    /// of the world, and records as gaps the calls that failed (`class:port:reason`) and what no store holds. A
    /// change of a thing that is gone by now is the gap `world.acts.late`, as for every other row.
    pub(super) fn settle_elements(&mut self, ports: WorldPorts, replies: &[(PortCall, PortReply)], at: Instant) {
        self.acts_ext.elements = ports.store;
        self.link.features = ports.features;
        for c in &ports.changes {
            if let Err((what, why)) = self.apply_element(c, at) {
                let code = if why == GONE { "world.acts.late" } else { "world.acts.element" };
                self.gap(code, format!("{what}: {why}"));
            }
        }
        for (call, r) in replies {
            let id = format!("{}:{}", call.cls, call.port);
            if !r.ok {
                self.gap("world.acts.port", format!("{id}:{}", r.reason.as_deref().unwrap_or("no reason")));
            }
            for what in unkept(r) {
                self.gap("world.acts.element", format!("{id}: no store for {what}"));
            }
        }
    }

    fn apply_element(&mut self, c: &ElementChange, at: Instant) -> Result<(), (&'static str, &'static str)> {
        match c {
            ElementChange::FuelUsed { item, kg } => {
                let it = self.st.items.get_mut(*item).ok_or(("fuel_used", GONE))?;
                let left = (it.mass_kg - kg).max(0.0);
                if let Some(s) = it.soak.as_mut() {
                    *s *= left / it.mass_kg;
                }
                self.set_mass(*item, left).then_some(()).ok_or(("fuel_used", GONE))
            }
            ElementChange::Melted { item, kg } => {
                let left = self.st.items.get(*item).ok_or(("melted", GONE))?.mass_kg - kg;
                self.set_mass(*item, left).then_some(()).ok_or(("melted", GONE))
            }
            ElementChange::Lit { item, on: true } => self.element_state(*item, &[ItemState::Whole, ItemState::Lit], ItemState::Lit, at).map_err(|e| ("lit", e)),
            ElementChange::Lit { item, on: false } => match self.st.items.get(*item).map(|it| it.state) {
                None => Err(("put_out", GONE)),
                Some(ItemState::Lit) => self.element_state(*item, &[ItemState::Lit], ItemState::Whole, at).map_err(|e| ("put_out", e)),
                // The water that put it out has made it wet already.
                Some(_) => Ok(()),
            },
            ElementChange::Wet { item, soak_kg } => {
                let it = self.st.items.get(*item).ok_or(("wet", GONE))?;
                let wet_kg = soaked(water_in(it), soak_share(&tags_of(it)) * it.mass_kg, *soak_kg);
                self.element_state(*item, &[ItemState::Whole, ItemState::Lit, ItemState::Wet], ItemState::Wet, at).map_err(|e| ("wet", e))?;
                if let Some(it) = self.st.items.get_mut(*item).filter(|it| it.state == ItemState::Wet) {
                    it.soak = wet_kg;
                }
                Ok(())
            }
            ElementChange::Dried { item, kg } => {
                let it = self.st.items.get(*item).ok_or(("dried", GONE))?;
                if it.state != ItemState::Wet {
                    return Err(("dried", OTHER_STATE));
                }
                let left = it.soak.ok_or(("dried", NO_SOAK))? - kg;
                if left > DRY_KG {
                    if let Some(it) = self.st.items.get_mut(*item) {
                        it.soak = Some(left);
                    }
                    return Ok(());
                }
                // The effect ends the known amount of water with the state.
                self.element_state(*item, &[ItemState::Wet], ItemState::Whole, at).map_err(|e| ("dried", e))
            }
            ElementChange::WetBody { who, kg } => {
                let c = self.clothes_of(*who).ok_or(("wet_body", NO_BODY))?;
                c.water_kg = (c.water_kg + kg).min(c.hold_kg);
                Ok(())
            }
            ElementChange::SoakBody { who } => {
                we_body::thermal::soak(self.clothes_of(*who).ok_or(("soak_body", NO_BODY))?);
                Ok(())
            }
            ElementChange::DriedBody { who, kg } => {
                let c = self.clothes_of(*who).ok_or(("dried_body", NO_BODY))?;
                c.water_kg = (c.water_kg - kg).max(0.0);
                Ok(())
            }
            ElementChange::BuiltIn { item, place } => {
                let it = self.st.items.get(*item).ok_or(("built_in", GONE))?;
                // The sheet of a half-built shelter lies there already.
                if !matches!(&it.at, ItemAt::Place { holder, .. } if holder == place) {
                    let to = ItemAt::Place { slot: PlaceSlot::Place, holder: *place, pos: None };
                    self.apply_one(Effect::ItemMoved { item: *item, to }, at);
                }
                Ok(())
            }
        }
    }

    /// Sets the state of a thing that is now in one of the states `from`. A state the world refuses is a
    /// gap of `apply_one`.
    fn element_state(&mut self, item: ItemId, from: &[ItemState], to: ItemState, at: Instant) -> Result<(), &'static str> {
        let now = self.st.items.get(item).ok_or(GONE)?.state;
        if !from.contains(&now) {
            return Err(OTHER_STATE);
        }
        if now != to {
            self.apply_one(Effect::ItemState { item, from: Some(now), to }, at);
        }
        Ok(())
    }

    fn clothes_of(&mut self, who: ActorId) -> Option<&mut Clothing> {
        let body = self.st.people.get_mut(who.person()?)?.body.as_mut()?;
        Some(&mut body.clothing)
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests_typed::{elements_facts, frame, frame_on, gaps, give, put_fire, with_nothing_at};
    use super::*;
    use crate::control::HKey;
    use we_acts_material::elements::ElFire;
    use we_contracts::control::{EntityRef, Handle};
    use we_contracts::keys::SceneKey;
    use we_contracts::scales::{CastTier, ItemKind, Role, SceneKind};
    use we_contracts::scene::{CastRole, SceneSpec};
    use we_core::id::{PersonId, SceneId};
    use we_core::record::MemStore;
    use we_core::time::Span;

    const HOME: PlaceId = PlaceId(7);
    const WOOD: ItemId = ItemId(1);
    const POT: ItemId = ItemId(2);
    const MUG: ItemId = ItemId(3);
    const TORCH: ItemId = ItemId(4);
    const SHIRT: ItemId = ItemId(5);
    const FLASK: ItemId = ItemId(6);
    const KETTLE: ItemId = ItemId(8);
    const COVER: ItemId = ItemId(9);

    fn me() -> ActorId {
        ActorId::Person(PersonId(1))
    }

    fn at_home() -> ViewKey {
        (me(), Some(HOME))
    }

    fn thing(spec: &str, kg: f64) -> PortItem {
        PortItem { spec: spec.into(), kg, cap_kg: None, lit: false, wet_kg: Some(0.0), soak_share: 0.0, fuel: false, worn: false, broken: false }
    }

    fn vessel(spec: &str, cap: f64) -> PortItem {
        PortItem { cap_kg: Some(cap), ..thing(spec, 0.5) }
    }

    fn view() -> PortView {
        let items = [
            (WOOD, PortItem { fuel: true, ..thing("firewood", 6.0) }),
            (POT, vessel("pot", 1.5)),
            (MUG, vessel("mug", 0.3)),
            (TORCH, thing("torch", 0.5)),
            (SHIRT, PortItem { wet_kg: Some(0.2), soak_share: CLOTH_SOAK, ..thing("shirt", 0.3) }),
            (FLASK, vessel("flask", 0.75)),
        ];
        PortView { place: Some(HOME), indoors: false, air_c: 15.0, humidity: 0.5, rain_mm_h: 0.0, boil_c: 100.0, water_c: Some(8.0), water_source: true, items: items.into_iter().collect() }
    }

    fn ports() -> WorldPorts {
        WorldPorts {
            store: ElementStore::default(),
            features: BTreeMap::new(),
            views: [(at_home(), view())].into_iter().collect(),
            minute: 100,
            changes: Vec::new(),
        }
    }

    /// The call of the key step of a class.
    fn call(port: &str, cls: &str, roles: &[(&str, TargetRef)]) -> PortCall {
        PortCall {
            family: "elements".into(),
            port: port.into(),
            cls: cls.into(),
            actor: me(),
            place: Some(TargetRef::Place(HOME)),
            n: 0,
            primitive: key_primitive(port, cls).unwrap().into(),
            roles: roles.iter().map(|(k, v)| (k.to_string(), v.clone())).collect(),
            manner: None,
            amount: None,
            topic: None,
            check: None,
            degree: None,
            grade: Some(ElGrade::Full),
            seconds: None,
            open: false,
            method: None,
            tool: None,
            met: "stand".into(),
            met_detail: None,
            physics: data().world.physics.clone(),
        }
    }

    fn kindle(kg: f64) -> PortCall {
        PortCall { amount: Some(kg), ..call("fire.kindle", "el.kindle", &[("patient", TargetRef::Item(WOOD))]) }
    }

    fn lit(kg: f64) -> WorldPorts {
        let mut p = ports();
        let r = p.call(&kindle(kg));
        assert!(r.ok, "{r:?}");
        p.changes.clear();
        p
    }

    fn give_water(p: &mut WorldPorts, id: ItemId, kg: f64) {
        p.store.water.insert(id, HeldWater { kg, temp_c: 15.0, boiled: false });
    }

    fn dry_sky(_: PlaceId, _: i64) -> Option<f64> {
        None
    }

    fn reason(r: &PortReply) -> Option<&str> {
        assert!(!r.ok, "{r:?}");
        r.reason.as_deref()
    }

    #[test]
    fn kindle_uses_the_fuel_and_lights_a_fire() {
        let mut p = ports();
        let r = p.call(&kindle(2.0));
        assert!(r.ok, "{r:?}");
        let f = &p.store.fires[&HOME];
        assert!(f.source.lit && !f.smoulder && f.by == me());
        assert_eq!((f.source.kind, f.source.fuel_kg), (SourceKind::Campfire, 2.0));
        assert_eq!(p.store.burnt_to, Some(100));
        assert_eq!(p.changes, [ElementChange::FuelUsed { item: WOOD, kg: 2.0 }]);
        assert_eq!(p.views[&at_home()].items[&WOOD].kg, 4.0, "the next call sees what is left");

        let feed = call("fire.feed", "el.feed", &[("patient", TargetRef::Item(WOOD)), ("destination", TargetRef::Place(HOME))]);
        assert!(p.call(&feed).ok);
        assert_eq!(p.store.fires[&HOME].source.fuel_kg, 6.0);
        assert!(!p.views[&at_home()].items.contains_key(&WOOD));
        assert_eq!(reason(&p.call(&feed)), Some(NO_ITEM));
    }

    /// Acts of one person at two places that land in one pass: each call is served from the view of its own
    /// place, and what one uses up is gone from the other.
    #[test]
    fn the_calls_of_one_actor_from_two_places_have_a_view_each() {
        let yard = PlaceId(8);
        let mut p = ports();
        p.views.insert((me(), Some(yard)), PortView { place: Some(yard), ..view() });
        assert!(p.call(&kindle(2.0)).ok);
        let there = PortCall { place: Some(TargetRef::Place(yard)), ..kindle(6.0) };
        assert!(p.call(&there).ok);
        assert_eq!(p.store.fires[&HOME].source.fuel_kg, 2.0);
        assert_eq!(p.store.fires[&yard].source.fuel_kg, 4.0, "what the first left");
        assert_eq!(reason(&p.call(&kindle(1.0))), Some(NO_ITEM));
        let nowhere = PortCall { place: Some(TargetRef::Place(PlaceId(9))), ..kindle(1.0) };
        assert_eq!(reason(&p.call(&nowhere)), Some(NO_ENV));
    }

    #[test]
    fn the_grade_decides_what_a_kindle_leaves() {
        let mut p = ports();
        assert!(p.call(&PortCall { grade: Some(ElGrade::Partial), ..kindle(2.0) }).ok);
        assert!(p.store.fires[&HOME].smoulder && !p.store.fires[&HOME].source.lit);
        // fanned embers flame up
        assert!(p.call(&call("fire.fan", "el.fan", &[("patient", TargetRef::Place(HOME))])).ok);
        assert!(p.store.fires[&HOME].source.lit && !p.store.fires[&HOME].smoulder);

        // a spoiled kindle leaves a cold stack, and the next one lights it without more wood
        let mut p = ports();
        let r = p.call(&PortCall { grade: Some(ElGrade::Spoil), ..kindle(2.0) });
        assert_eq!((r.ok, r.state.as_deref()), (true, Some("spoiled")));
        assert!(!p.store.fires[&HOME].burning() && p.store.burnt_to.is_none());
        assert!(p.call(&call("fire.kindle", "el.kindle", &[])).ok);
        assert_eq!((p.store.fires[&HOME].source.lit, p.store.fires[&HOME].source.fuel_kg), (true, 2.0));
        assert_eq!(p.changes.len(), 1);

        // the degree stands in for a missing grade, and the degree of a refusal is no outcome
        let mut p = ports();
        assert!(p.call(&PortCall { grade: None, degree: Some(-1), ..kindle(2.0) }).ok);
        assert!(p.store.fires[&HOME].smoulder);
        assert_eq!(reason(&p.call(&PortCall { grade: None, degree: Some(-4), ..kindle(2.0) })), Some(BAD_DEGREE));
    }

    #[test]
    fn fuel_that_cannot_burn_is_no_fuel() {
        let mut p = ports();
        p.views.get_mut(&at_home()).unwrap().items.get_mut(&WOOD).unwrap().wet_kg = Some(48.0); // 800 % of the dry mass
        assert_eq!(reason(&p.call(&kindle(2.0))), Some(NO_FUEL));
        assert_eq!(reason(&p.call(&call("fire.set", "el.set_fire", &[("patient", TargetRef::Item(SHIRT))]))), Some(NO_FUEL));
        assert_eq!(reason(&p.call(&call("fire.set", "el.set_fire", &[("patient", TargetRef::Place(HOME))]))), Some(NO_FUEL));
        assert!(p.store.is_empty() && p.changes.is_empty());
    }

    #[test]
    fn a_torch_is_lit_and_put_out_as_a_thing() {
        let mut p = ports();
        assert!(p.call(&call("fire.set", "el.set_fire", &[("patient", TargetRef::Item(TORCH))])).ok);
        assert!(p.call(&call("fire.light", "el.light", &[("patient", TargetRef::Item(TORCH))])).ok);
        assert!(p.call(&call("fire.quench", "el.extinguish", &[("patient", TargetRef::Item(TORCH))])).ok);
        assert_eq!(p.changes, [ElementChange::Lit { item: TORCH, on: true }, ElementChange::Lit { item: TORCH, on: false }]);
        assert!(p.store.is_empty());
        assert_eq!(reason(&p.call(&call("fire.light", "el.light", &[("patient", TargetRef::Item(TORCH))]))), Some(NO_FIRE));
    }

    #[test]
    fn burning_in_one_pass_equals_many_small_passes() {
        let start = lit(5.0).store;
        let mut one = start.clone();
        one.burn_to(130, &mut dry_sky);
        let mut many = start.clone();
        for m in 101..=130 {
            many.burn_to(m, &mut dry_sky);
            many.burn_to(m, &mut dry_sky); // the same minute again burns nothing
        }
        assert_eq!(one, many);
        let left = one.fires[&HOME].source.fuel_kg;
        assert!(left > 0.0 && left < 5.0, "{left}");

        // to the end, past the minute the fuel ran out
        one.burn_to(1000, &mut dry_sky);
        for m in (131..=1000).step_by(7) {
            many.burn_to(m, &mut dry_sky);
        }
        assert_eq!(one, many);
        assert!(one.is_empty(), "a burnt-out fire is dropped: {one:?}");
    }

    #[test]
    fn rain_puts_a_fire_out_and_leaves_the_stack() {
        let mut s = lit(5.0).store;
        s.burn_to(110, &mut |_, _| Some(RAIN_OUT_MM_H / 2.0));
        assert!(s.fires[&HOME].source.lit, "a light rain does not");
        s.burn_to(120, &mut |p, m| (p == HOME && m == 115).then_some(RAIN_OUT_MM_H));
        let f = &s.fires[&HOME];
        assert!(!f.burning() && f.source.fuel_kg > 0.0);
        assert_eq!(s.burnt_to, None);
        let cold = s.clone();
        s.burn_to(500, &mut |_, _| panic!("no fire burns, so nobody asks for the rain"));
        assert_eq!(s, cold);
    }

    #[test]
    fn quenching_takes_enough_water() {
        let quench = call("fire.quench", "el.extinguish", &[("patient", TargetRef::Place(HOME))]);
        let mut p = lit(5.0);
        assert_eq!(reason(&p.call(&quench)), Some(NO_WATER), "none at hand");
        give_water(&mut p, POT, 0.1);
        assert_eq!(reason(&p.call(&quench)), Some(NO_WATER), "too little");
        assert!(p.store.fires[&HOME].source.lit);
        assert_eq!(p.store.water[&POT].kg, 0.1);

        give_water(&mut p, POT, 1.5);
        let need = quench_kg(&p.store.fires[&HOME], 15.0, 100.0).unwrap();
        assert!(need > 0.1 && need < 1.5, "{need}");
        assert!(p.call(&quench).ok);
        assert!(!p.store.fires[&HOME].burning() && p.store.burnt_to.is_none());
        assert!((p.store.water[&POT].kg - (1.5 - need)).abs() < 1e-12);
        assert_eq!(reason(&p.call(&quench)), Some(NO_FIRE), "it is out");
    }

    #[test]
    fn a_cover_smothers_and_a_partial_quench_leaves_embers() {
        let quench = call("fire.quench", "el.extinguish", &[("cover", TargetRef::Item(COVER))]);
        let mut p = lit(5.0);
        p.views.get_mut(&at_home()).unwrap().items.insert(COVER, thing("blanket", 1.5));
        assert!(p.call(&PortCall { grade: Some(ElGrade::Partial), ..quench.clone() }).ok);
        assert!(p.store.fires[&HOME].smoulder && p.store.burnt_to == Some(100));
        assert!(p.call(&quench).ok);
        assert!(!p.store.fires[&HOME].burning());
    }

    /// The call names the flask as the thing in the hand. Its water is too little, and the blanket beside it
    /// does the work; a cloak on the back does not.
    #[test]
    fn a_blanket_at_hand_helps_out_when_the_water_is_too_little() {
        for (cover, out) in [(thing("blanket", 1.5), true), (PortItem { worn: true, ..thing("cloak", 1.5) }, false)] {
            let mut p = lit(5.0);
            give_water(&mut p, FLASK, 0.1);
            p.views.get_mut(&at_home()).unwrap().items.insert(COVER, cover);
            let calls = act_calls("el.extinguish", &[], vec![el(FLASK, "flask", 0.1)]);
            assert_eq!(run(&mut p, &calls), if out { vec![] } else { vec![NO_WATER.to_string()] });
            assert_eq!(p.store.fires[&HOME].burning(), !out);
            assert_eq!(p.store.water[&FLASK].kg, 0.1, "not spent in vain");
        }
    }

    #[test]
    fn drawing_and_pouring_conserve_water() {
        let mut p = ports();
        let draw = PortCall { amount: Some(1.0), ..call("water.draw", "el.draw_water", &[("destination", TargetRef::Item(POT))]) };
        assert!(p.call(&draw).ok);
        assert_eq!(p.store.water[&POT], HeldWater { kg: 1.0, temp_c: 8.0, boiled: false });
        assert!(p.call(&draw).ok);
        assert_eq!(p.store.water[&POT].kg, 1.5, "no more than the pot holds");
        assert_eq!(reason(&p.call(&draw)), Some(NO_CONTAINER), "it is full");

        let pour = |to: TargetRef| call("water.pour", "el.pour", &[("source", TargetRef::Item(POT)), ("destination", to)]);
        assert!(p.call(&pour(TargetRef::Item(MUG))).ok);
        assert_eq!(p.store.water[&MUG].kg, 0.3);
        assert!((p.store.water[&POT].kg - 1.2).abs() < 1e-12);
        assert_eq!(reason(&p.call(&pour(TargetRef::Item(MUG)))), Some(NO_CONTAINER));

        let some = |to: TargetRef| PortCall { amount: Some(0.2), ..pour(to) };
        assert!(p.call(&some(TargetRef::Item(SHIRT))).ok);
        assert!(p.call(&some(TargetRef::Actor(me()))).ok);
        assert_eq!(p.changes, [ElementChange::Wet { item: SHIRT, soak_kg: 0.2 }, ElementChange::WetBody { who: me(), kg: 0.2 }]);
        assert!((p.store.water[&POT].kg - 0.8).abs() < 1e-12);
        assert!(p.call(&pour(TargetRef::Place(HOME))).ok);
        assert!(!p.store.water.contains_key(&POT), "an empty pot has no row");
        assert_eq!(reason(&p.call(&pour(TargetRef::Place(HOME)))), Some(NO_WATER));
    }

    fn pour_over_the_shirt(kg: f64) -> PortCall {
        PortCall { amount: Some(kg), ..call("water.pour", "el.pour", &[("source", TargetRef::Item(POT)), ("destination", TargetRef::Item(SHIRT))]) }
    }

    #[test]
    fn a_thing_soaks_up_no_more_than_it_holds() {
        let mut p = ports();
        give_water(&mut p, POT, 1.5);
        assert!(p.call(&pour_over_the_shirt(0.05)).ok);
        assert!((p.views[&at_home()].items[&SHIRT].wet_kg.unwrap() - 0.25).abs() < 1e-12);
        assert!(p.call(&pour_over_the_shirt(1.0)).ok);
        assert_eq!(p.views[&at_home()].items[&SHIRT].wet_kg, Some(0.3), "its own mass");
        assert!((p.store.water[&POT].kg - 0.45).abs() < 1e-12, "the rest ran off");
        // No water wets nothing.
        p.changes.clear();
        assert!(p.call(&pour_over_the_shirt(0.0)).ok);
        assert!(p.changes.is_empty(), "{:?}", p.changes);
    }

    /// Lands changes of the ports on the things of the world.
    fn land(e: &mut Engine<MemStore>, changes: Vec<ElementChange>) {
        let ports = WorldPorts {
            store: std::mem::take(&mut e.acts_ext.elements),
            features: std::mem::take(&mut e.link.features),
            views: BTreeMap::new(),
            minute: 0,
            changes,
        };
        let now = e.st.now;
        e.settle_elements(ports, &[], now);
    }

    /// What a thing keeps of the water poured over it hangs on the thing, not on the first splash.
    #[test]
    fn the_record_keeps_the_water_a_thing_can_hold() {
        let (mut e, _, who, _) = with_nothing_at(114, "street");
        let shirt = give(&mut e, who, ItemKind::Clothing, "shirt", 0.3, PersonSlot::Bag);
        let wood = give(&mut e, who, ItemKind::Misc, "firewood", 2.0, PersonSlot::Bag);
        let knife = give(&mut e, who, ItemKind::Tool, "knife", 0.2, PersonSlot::Bag);
        let wet = |item: ItemId, soak_kg: f64| ElementChange::Wet { item, soak_kg };
        let record = |e: &Engine<MemStore>, id: ItemId| e.st.items.get(id).map(|it| (it.state, it.soak)).unwrap();

        land(&mut e, vec![wet(shirt, 0.01)]);
        assert_eq!(record(&e, shirt), (ItemState::Wet, Some(0.01)));
        land(&mut e, vec![ElementChange::Dried { item: shirt, kg: 0.01 }]);
        assert_eq!(record(&e, shirt), (ItemState::Whole, None));
        land(&mut e, vec![wet(shirt, 8.0), wet(wood, 5.0), wet(knife, 5.0)]);
        assert_eq!(record(&e, shirt), (ItemState::Wet, Some(0.3)));
        for (id, hold) in [(wood, 2.0 * WOOD_FSP_PCT / 100.0), (knife, 0.2 * SURFACE_SOAK)] {
            let (state, soak) = record(&e, id);
            assert!(state == ItemState::Wet && (soak.unwrap() - hold).abs() < 1e-12, "{soak:?} of {hold} kg");
        }
        assert!(gaps(&e, "world.acts.element").is_empty(), "{:?}", e.st.gaps);

        // Wet by an act that does not say how much: a splash leaves that unknown, a bucket does not.
        e.st.items.get_mut(shirt).unwrap().soak = None;
        land(&mut e, vec![wet(shirt, 0.1)]);
        assert_eq!(record(&e, shirt), (ItemState::Wet, None));
        land(&mut e, vec![wet(shirt, 8.0)]);
        assert_eq!(record(&e, shirt), (ItemState::Wet, Some(0.3)));
    }

    /// Snowfall is no rain: it does not put out a fire in the open that a rain of the same strength puts out,
    /// and nobody sees rain in it.
    #[test]
    fn snow_does_not_put_a_fire_out() {
        for (air_c, snow_mm_h, rain) in [(-5.0, 4.0, 0.0), (-5.0, 0.0, 0.0), (8.0, 0.0, 4.0)] {
            let (mut e, _, who, street) = with_nothing_at(125, "street");
            let mut w = crate::config::EngineConfig::bare().bare_weather.unwrap();
            (w.air_c, w.precip_mm_h, w.snow_mm_h) = (air_c, 4.0, snow_mm_h);
            e.or.weather = Some(std::sync::Arc::new(crate::genesis::ConstWeather(w)));
            put_fire(&mut e, who, street, true);
            let now = e.st.now;
            e.burn_elements(now);
            e.burn_elements(now.saturating_add(we_core::time::Span::minutes(5)));
            assert_eq!(e.acts_ext.elements.fires[&street].burning(), rain == 0.0, "{air_c} C");
            let v = e.port_view((ActorId::Person(who), Some(street)), &[], now).unwrap();
            assert_eq!(v.rain_mm_h, rain, "{air_c} C");
        }
    }

    /// Everybody dies on the day a fire was lit. The place graph of the site is gone from midnight on, and the
    /// fire still burns down, the same in the running world and in a reopened one.
    #[test]
    fn a_fire_whose_people_died_burns_the_same_after_a_reopen() {
        for key in ["home", "street"] {
            let left = || {
                let (mut e, c, who, place) = with_nothing_at(117, key);
                put_fire(&mut e, who, place, true);
                e.detach(c).unwrap();
                let now = e.st.now;
                e.burn_elements(now);
                let all: Vec<(PersonId, String)> = e.st.people.keys().map(|p| (p, "t".to_string())).collect();
                we_sim::life::apply_deaths(&mut e.st, &all, now);
                e
            };
            let (mut kept, mut other) = (left(), left());
            assert!(kept.acts_ext.elements.burnt_to.is_some());
            other.close().unwrap();
            let mut reopened = Engine::open(other.into_store(), None).unwrap();
            assert!(!kept.graphs.is_empty() && reopened.graphs == kept.graphs, "both have the graph until midnight");
            for e in [&mut kept, &mut reopened] {
                e.advance(we_core::time::Span::std_days(2)).unwrap();
                assert!(e.graphs.is_empty(), "nobody lives there any more");
                assert!(gaps(e, "world.acts.weather").is_empty(), "{key}: {:?}", e.st.gaps);
                assert!(e.acts_ext.elements.is_empty(), "{key}: {:?}", e.acts_ext.elements);
            }
            assert_eq!(reopened.fingerprint().unwrap(), kept.fingerprint().unwrap(), "{key}");
        }
    }

    #[test]
    fn water_poured_on_a_fire_puts_it_out_when_it_is_enough() {
        let mut p = lit(5.0);
        give_water(&mut p, POT, 1.0);
        let pour = |kg: f64| PortCall { amount: Some(kg), ..call("water.pour", "el.pour", &[("source", TargetRef::Item(POT)), ("destination", TargetRef::Place(HOME))]) };
        assert!(p.call(&pour(0.1)).ok);
        assert!(p.store.fires[&HOME].source.lit);
        assert!(p.call(&pour(0.9)).ok);
        assert!(!p.store.fires[&HOME].burning());
        assert!(p.store.water.is_empty());
    }

    #[test]
    fn boiling_keeps_the_water_and_takes_the_time_of_the_energy() {
        let boil = call("fire.heat", "el.boil", &[("patient", TargetRef::Item(POT))]);
        let mut p = lit(5.0);
        give_water(&mut p, POT, 1.0);
        let r = p.call(&boil);
        assert_eq!((r.ok, r.state.as_deref()), (true, Some("boiling")));
        let w = p.store.water[&POT];
        assert!((w.kg - 1.0).abs() < 1e-9 && w.temp_c == 100.0 && w.boiled);
        // 1 kg from 15 to 100 C by the contact flux on one pot
        let secs = 4186.0 * 85.0 / (FLAME_CONTACT_KW_M2 * 1000.0 * POT_AREA_M2);
        assert!((r.seconds.unwrap() - secs).abs() < 1e-6, "{r:?}");

        // half the energy does not boil it; more time than it needs makes steam
        give_water(&mut p, POT, 1.0);
        assert!(p.call(&PortCall { grade: Some(ElGrade::Partial), ..boil.clone() }).ok);
        let w = p.store.water[&POT];
        assert!((w.temp_c - 57.5).abs() < 1e-6 && !w.boiled && w.kg == 1.0, "{w:?}");
        give_water(&mut p, POT, 1.0);
        assert!(p.call(&PortCall { seconds: Some(secs + 600.0), ..boil.clone() }).ok);
        let w = p.store.water[&POT];
        assert!(w.boiled && w.kg < 1.0 && w.kg > 0.0, "{w:?}");

        // the seconds of a call have passed when it lands: a fire that will not last as long again takes
        // none of them back
        let left_s = p.store.fires[&HOME].lasts_s().unwrap();
        give_water(&mut p, POT, 1.5);
        assert_eq!(p.call(&PortCall { seconds: Some(left_s + 60.0), ..boil.clone() }).seconds, Some(left_s + 60.0));
        // without them the heating is no longer than the fire
        p.store.fires.get_mut(&HOME).unwrap().source.burn_kg_h = Some(5.0 * 36.0);
        let left_s = p.store.fires[&HOME].lasts_s().unwrap();
        give_water(&mut p, POT, 1.5);
        assert!(left_s < secs, "{left_s} s");
        assert_eq!(p.call(&boil).seconds, Some(left_s));
        p.store.fires.get_mut(&HOME).unwrap().source.burn_kg_h = None;

        // water of a flask goes into the pot, and an empty pot is filled at the source
        p.store.water.clear();
        give_water(&mut p, FLASK, 0.5);
        assert!(p.call(&call("fire.heat", "el.boil", &[("patient", TargetRef::Item(FLASK)), ("vessel", TargetRef::Item(POT))])).ok);
        assert!(!p.store.water.contains_key(&FLASK) && (p.store.water[&POT].kg - 0.5).abs() < 1e-9 && p.store.water[&POT].boiled);
        p.store.water.clear();
        assert!(p.call(&boil).ok);
        assert!((p.store.water[&POT].kg - 1.5).abs() < 1e-9);
    }

    /// An empty pot in the rain: the seconds of the trial (`Engine::heating_time`) are those of the rain of one
    /// step, and the call that lands with them boils that same water and not the drops of its own seconds.
    #[test]
    fn rain_boils_in_the_time_reckoned_for_it() {
        let mut p = lit(5.0);
        let v = p.views.get_mut(&at_home()).unwrap();
        (v.water_source, v.water_c, v.rain_mm_h) = (false, None, 2.0);
        let boil = call("fire.heat", "el.boil", &[("patient", TargetRef::Item(POT))]);
        let secs = p.clone().call(&boil).seconds.unwrap();
        assert!(secs > 0.0 && secs < STEP_S, "{secs} s");

        let r = p.call(&PortCall { seconds: Some(secs), ..boil });
        assert_eq!((r.ok, r.state.as_deref()), (true, Some("boiling")), "{r:?}");
        let w = p.store.water.get(&POT).expect("the pot is not dry");
        let rain = rain_kg(2.0, pot_area(1.5 / 1000.0), STEP_S);
        assert!((w.kg - rain).abs() < 1e-9 && w.temp_c == 100.0 && w.boiled, "{w:?} of {rain} kg");

        // Water drawn from the rain is what falls in the time of the draw.
        p.store.water.clear();
        let draw = PortCall { seconds: Some(600.0), ..call("water.draw", "el.draw_water", &[("destination", TargetRef::Item(POT))]) };
        assert!(p.call(&draw).ok);
        assert!((p.store.water[&POT].kg - 10.0 * rain).abs() < 1e-9, "{:?}", p.store.water);
    }

    #[test]
    fn snow_melts_into_the_pot() {
        let mut p = lit(5.0);
        let r = p.call(&PortCall { amount: Some(1.0), ..call("fire.heat", "el.melt_snow", &[("vessel", TargetRef::Item(POT))]) });
        assert_eq!(r.state.as_deref(), Some("melted"), "{r:?}");
        let w = p.store.water[&POT];
        assert!((w.kg - 1.0).abs() < 1e-9 && w.temp_c == 0.0 && !w.boiled);
        assert!((r.seconds.unwrap() - 334_000.0 / (FLAME_CONTACT_KW_M2 * 1000.0 * POT_AREA_M2)).abs() < 1e-6);
    }

    /// The calls the family sends for an act that succeeds with these things in the hands, at home by a fire.
    fn act_calls(cls: &str, roles: &[(&str, ItemId)], held: Vec<ElItem>) -> Vec<PortCall> {
        let mut f = ElFacts::human(me());
        f.at = Some(TargetRef::Place(HOME));
        f.fires = vec![ElFire { id: TargetRef::Place(HOME), lit: true, smoulder: false, dist_m: Some(0.0) }];
        f.held = held;
        let mut fr = ElFrame::new(cls);
        fr.roles.extend(roles.iter().map(|(r, i)| (r.to_string(), TargetRef::Item(*i))));
        outcome(&fr, &judge(&fr, &f).unwrap(), Some(Degree::Great), &f).unwrap().port_calls
    }

    fn el(id: ItemId, spec: &str, water_kg: f64) -> ElItem {
        let mut x = ElItem::of(TargetRef::Item(id), spec, None, 0.5);
        x.cap_kg = we_space::items::capacity_l(spec);
        x.fill_water_kg = (water_kg > 0.0).then_some(water_kg);
        x
    }

    /// The reasons of the calls that failed.
    fn run(p: &mut WorldPorts, calls: &[PortCall]) -> Vec<String> {
        calls.iter().filter_map(|c| p.call(c).reason).collect()
    }

    /// DECISIONS 45: a role the frame names is never replaced. The kettle named has a higher id than the pot
    /// and the mug, and the mug has water of its own.
    #[test]
    fn water_is_boiled_in_the_vessel_the_act_names() {
        let with_kettle = |flask_kg: f64| {
            let mut p = lit(5.0);
            p.views.get_mut(&at_home()).unwrap().items.insert(KETTLE, vessel("kettle", 1.5));
            give_water(&mut p, FLASK, flask_kg);
            give_water(&mut p, MUG, 0.2);
            p
        };
        let mug = HeldWater { kg: 0.2, temp_c: 15.0, boiled: false };
        let calls = act_calls("el.boil", &[("instrument", KETTLE)], vec![el(FLASK, "flask", 0.5), el(KETTLE, "kettle", 0.0)]);
        let mut p = with_kettle(0.5);
        assert_eq!(run(&mut p, &calls), [""; 0]);
        let w = p.store.water[&KETTLE];
        assert!((w.kg - 0.5).abs() < 1e-9 && w.boiled, "{w:?}");
        assert_eq!(p.store.water.keys().copied().collect::<Vec<_>>(), [MUG, KETTLE], "the flask is empty");
        assert_eq!(p.store.water[&MUG], mug);

        // The named water joins what is in the vessel already.
        let boil = |vessel: ItemId| call("fire.heat", "el.boil", &[("patient", TargetRef::Item(FLASK)), ("vessel", TargetRef::Item(vessel))]);
        let mut p = with_kettle(0.5);
        give_water(&mut p, KETTLE, 0.7);
        assert!(p.call(&boil(KETTLE)).ok);
        assert!((p.store.water[&KETTLE].kg - 1.2).abs() < 1e-9 && !p.store.water.contains_key(&FLASK), "{:?}", p.store.water);

        // A vessel that will not do is not replaced either, and nothing is poured.
        let mut p = with_kettle(0.5);
        give_water(&mut p, KETTLE, 1.5);
        let before = p.store.clone();
        assert_eq!(reason(&p.call(&boil(KETTLE))), Some(NO_CONTAINER), "it is full");
        assert_eq!(reason(&p.call(&boil(FLASK))), Some(NO_CONTAINER), "it cannot stand the fire");
        assert_eq!(reason(&p.call(&boil(ItemId(77)))), Some(NO_ITEM));
        p.store.water.remove(&FLASK);
        assert_eq!(reason(&p.call(&boil(KETTLE))), Some(NO_WATER), "the flask named is empty");
        give_water(&mut p, FLASK, 0.5);
        assert_eq!(p.store, before);
    }

    #[test]
    fn snow_is_melted_in_the_vessel_the_act_names() {
        let mut p = lit(5.0);
        let snow = ItemId(10);
        let items = &mut p.views.get_mut(&at_home()).unwrap().items;
        items.insert(KETTLE, vessel("kettle", 1.5));
        items.insert(snow, thing("snow", 0.4));
        let calls = act_calls("el.melt_snow", &[("instrument", KETTLE)], vec![el(snow, "snow", 0.0), el(KETTLE, "kettle", 0.0)]);
        assert_eq!(run(&mut p, &calls), [""; 0]);
        assert_eq!(p.store.water.keys().copied().collect::<Vec<_>>(), [KETTLE]);
        assert!((p.store.water[&KETTLE].kg - 0.4).abs() < 1e-9);
        assert_eq!(reason(&p.call(&call("fire.heat", "el.melt_snow", &[]))), Some(NO_CONTAINER), "no vessel is named");
    }

    /// DECISIONS 45 and 40: the cloak on the back is not taken for it, and a broken spade throws no
    /// earth. A blanket in the hand is taken.
    #[test]
    fn a_worn_cloak_and_a_broken_spade_put_no_fire_out() {
        let mut worn = el(COVER, "cloak", 0.0);
        worn.worn = true;
        // The facts give a broken thing no tag of a tool.
        let mut broken = el(COVER, "spade", 0.0);
        broken.tags.clear();
        for (held, seen) in [(worn, PortItem { worn: true, ..thing("cloak", 1.5) }), (broken, PortItem { broken: true, ..thing("spade", 1.5) })] {
            let mut p = lit(5.0);
            p.views.get_mut(&at_home()).unwrap().items.insert(COVER, seen.clone());
            assert_eq!(run(&mut p, &act_calls("el.extinguish", &[], vec![held])), [NO_WATER], "{seen:?}");
            // Not when the call names it either.
            assert_eq!(reason(&p.call(&call("fire.quench", "el.extinguish", &[("cover", TargetRef::Item(COVER))]))), Some(NO_WATER), "{seen:?}");
            assert!(p.store.fires[&HOME].source.lit, "{seen:?}");
        }
        let mut p = lit(5.0);
        p.views.get_mut(&at_home()).unwrap().items.insert(COVER, thing("blanket", 1.5));
        assert_eq!(run(&mut p, &act_calls("el.extinguish", &[], vec![el(COVER, "blanket", 0.0)])), [""; 0]);
        assert!(!p.store.fires[&HOME].burning());
    }

    /// A wet thing whose water nobody knows is neither dry wood nor soon dry: nothing is made up.
    #[test]
    fn a_wet_thing_with_unknown_water_neither_burns_nor_dries() {
        let mut p = lit(5.0);
        for v in p.views.values_mut() {
            for i in [WOOD, SHIRT] {
                v.items.get_mut(&i).unwrap().wet_kg = None;
            }
        }
        let before = p.store.clone();
        assert_eq!(reason(&p.call(&kindle(1.0))), Some(NO_ENV));
        assert_eq!(reason(&p.call(&call("fire.feed", "el.feed", &[("patient", TargetRef::Item(WOOD))]))), Some(NO_ENV));
        for port in ["fire.dry", "water.dry"] {
            for roles in [vec![], vec![("patient", TargetRef::Item(SHIRT))]] {
                assert_eq!(reason(&p.call(&PortCall { seconds: Some(1e6), ..call(port, "el.dry", &roles) })), Some(NO_ENV), "{port} {roles:?}");
            }
        }
        assert_eq!(p.store, before);
        assert!(p.changes.is_empty());

        // A splash does not make the amount known; water enough to soak it through does.
        give_water(&mut p, POT, 0.5);
        assert!(p.call(&pour_over_the_shirt(0.1)).ok);
        assert_eq!(p.views[&at_home()].items[&SHIRT].wet_kg, None);
        assert!(p.call(&pour_over_the_shirt(0.4)).ok);
        assert_eq!(p.views[&at_home()].items[&SHIRT].wet_kg, Some(0.3));
    }

    /// The same down to the records of the world: a thing made wet by an ordinary act has no soak.
    #[test]
    fn a_record_that_is_wet_without_a_soak_stays_so() {
        let (mut e, _, who, street) = with_nothing_at(121, "street");
        let shirt = give(&mut e, who, ItemKind::Clothing, "shirt", 0.3, PersonSlot::Hand);
        let now = e.st.now;
        e.apply_one(Effect::ItemState { item: shirt, from: Some(ItemState::Whole), to: ItemState::Wet }, now);
        put_fire(&mut e, who, street, true);
        let dry = PortCall { actor: ActorId::Person(who), place: Some(TargetRef::Place(street)), seconds: Some(1e6), ..call("fire.dry", "el.dry", &[("patient", TargetRef::Item(shirt))]) };
        let mut ports = e.element_ports(std::slice::from_ref(&dry), now).unwrap();
        let r = ports.call(&dry);
        assert_eq!(reason(&r), Some(NO_ENV));
        ports.changes.push(ElementChange::Wet { item: shirt, soak_kg: 0.1 });
        e.settle_elements(ports, &[(dry, r)], now);
        assert_eq!(gaps(&e, "world.acts.port"), ["el.dry:fire.dry:no_env"]);
        assert!(gaps(&e, "world.acts.element").is_empty(), "{:?}", e.st.gaps);
        let it = e.st.items.get(shirt).unwrap();
        assert_eq!((it.state, it.soak), (ItemState::Wet, None));
    }

    #[test]
    fn a_walk_takes_the_length_of_the_way_at_the_speed_of_the_walker() {
        let (mut e, _, who, street) = with_nothing_at(122, "street");
        let site = e.st.people.get(who).unwrap().core.site;
        let (home, field) = (e.graphs[&site].home_of[&who], e.graphs[&site].keys["field"]);
        let road = crate::places::FIELD_ROAD_M;
        assert_eq!(e.walk_s(site, street, field, Some(1.5)), Ok(road / 1.5));
        // Through the door of the house first.
        assert_eq!(e.walk_s(site, home, field, Some(1.0)), Ok(road + 10.0));
        assert_eq!(e.walk_s(site, street, street, Some(1.0)), Ok(0.0));
        assert!(e.walk_s(site, street, PlaceId(u64::MAX), Some(1.0)).is_err(), "no way there");
        for speed in [None, Some(0.0), Some(f64::NAN)] {
            assert!(e.walk_s(site, street, field, speed).is_err(), "{speed:?}");
        }
        let links = &mut e.graphs.get_mut(&site).unwrap().graph.links;
        links.iter_mut().find(|l| l.a == field || l.b == field).unwrap().length_m = None;
        assert!(e.walk_s(site, street, field, Some(1.0)).is_err(), "a way of unknown length");
    }

    /// s12 3.5.2: water and coals brought to another place take the walk there, whatever the roll.
    #[test]
    fn carrying_to_the_field_takes_the_walk() {
        for (seed, class, handling_s) in [(123, "el.carry_water", 0.0), (124, "el.carry_fire", 20.0)] {
            let (mut e, c, who, street) = with_nothing_at(seed, "street");
            let pot = give(&mut e, who, ItemKind::Container, "pot", 0.8, PersonSlot::Hand);
            e.acts_ext.elements.water.insert(pot, HeldWater { kg: 1.0, temp_c: 15.0, boiled: false });
            put_fire(&mut e, who, street, true);
            let site = e.st.people.get(who).unwrap().core.site;
            let field = e.graphs[&site].keys["field"];
            let acts = std::sync::Arc::clone(&e.acts);
            let speed = e.act_facts(who, &acts.catalog).speed();
            let walk = e.walk_s(site, street, field, speed).unwrap();
            assert!(walk > 100.0, "{walk} s");
            let mut carry = frame(class);
            let h = e.sessions.get_mut(&c).unwrap().handle(HKey::Place(field));
            carry.roles.insert(Role::Destination, EntityRef::Place(Handle(h)));
            e.dispatch_free_in(c, who, &carry, None);
            assert!(gaps(&e, "world.acts.typed").is_empty(), "{class}: {:?}", e.st.gaps);
            let log = e.st.acts.log.last().unwrap();
            assert!(log.refusal.is_none() && log.seconds >= walk + handling_s - 1e-6, "{class}: a walk of {walk} s, {log:?}");
        }
    }

    #[test]
    fn a_fire_dries_a_thing_by_the_water_it_evaporates() {
        let dry = PortCall { seconds: Some(120.0), ..call("fire.dry", "el.dry", &[("patient", TargetRef::Item(SHIRT))]) };
        let mut p = ports();
        assert_eq!(reason(&p.call(&dry)), Some(NO_FIRE));
        let mut p = lit(5.0);
        assert!(p.call(&dry).ok);
        let [ElementChange::Dried { item, kg }] = p.changes[..] else { panic!("{:?}", p.changes) };
        assert_eq!(item, SHIRT);
        // the safe flux on the 0.6 m2 of a 0.3 kg thing
        let want = CONTINUOUS_SAFE_KW_M2 * 1000.0 * 0.6 * 120.0 / 2_257_000.0;
        assert!((kg - want).abs() < 1e-9, "{kg} {want}");
        assert!((p.views[&at_home()].items[&SHIRT].wet_kg.unwrap() - (0.2 - kg)).abs() < 1e-12);
    }

    #[test]
    fn coals_carried_to_another_place_smoulder_there() {
        let to = PlaceId(8);
        let mut p = lit(5.0);
        let carry = call("fire.carry", "el.carry_fire", &[("patient", TargetRef::Item(POT)), ("destination", TargetRef::Place(to))]);
        assert!(p.call(&carry).ok);
        assert!(p.store.fires[&to].smoulder);
        let sum = p.store.fires[&to].source.fuel_kg + p.store.fires[&HOME].source.fuel_kg;
        assert!((sum - 5.0).abs() < 1e-12, "{sum}");
        assert_eq!(p.store.burnt_to, Some(100));
    }

    fn feature(kind: &str, by: ActorId, frac: f64, minute: i64) -> Feature {
        Feature { kind: kind.into(), by, frac, minute }
    }

    #[test]
    fn works_add_up_to_the_whole_job() {
        let mut p = ports();
        let dig = PortCall { grade: Some(ElGrade::Partial), ..call("water.dig", "el.dig_ditch", &[("patient", TargetRef::Place(HOME))]) };
        assert_eq!(p.call(&dig).state.as_deref(), Some("partial"));
        assert_eq!(p.call(&dig).state.as_deref(), Some("finished"));
        assert!(p.call(&dig).ok);
        // a drain without a vessel digs a channel
        assert!(p.call(&PortCall { primitive: "dig".into(), ..call("water.drain", "el.drain", &[]) }).ok);
        let build = PortCall { grade: Some(ElGrade::Partial), ..call("hazard.shelter", "el.build_shelter", &[]) };
        assert_eq!(p.call(&build).state.as_deref(), Some("partial"));
        assert_eq!(shelter_share(&p.features, HOME), 0.5);
        let want = [feature("ditch", me(), 1.0, 100), feature("drained", me(), 1.0, 100), feature(SHELTER, me(), 0.5, 100)];
        assert_eq!(p.features[&HOME], want);
        // Work that came to nothing leaves nothing.
        assert!(p.call(&PortCall { grade: Some(ElGrade::Spoil), ..call("water.dig", "el.dig_pit", &[]) }).ok);
        assert_eq!(p.features[&HOME].len(), 3);
    }

    /// An act goes on with a work its doer began, then with what another left unfinished. What another has
    /// finished stays the other's, and the doer makes his own.
    #[test]
    fn an_unfinished_work_is_gone_on_with() {
        let other = ActorId::Person(PersonId(2));
        let hole = PortCall { grade: Some(ElGrade::Partial), ..call("water.break_ice", "el.break_ice", &[]) };
        let mut p = ports();
        p.features.insert(HOME, vec![feature("ice_hole", other, 0.5, 1), feature("ice_hole", me(), 0.25, 1), feature("ice_hole", other, 1.0, 1)]);
        assert!(p.call(&hole).ok);
        assert_eq!(p.features[&HOME][1], feature("ice_hole", me(), 0.75, 100));
        assert!(p.call(&hole).ok);
        assert!(p.call(&hole).ok);
        let done = feature("ice_hole", me(), 1.0, 100);
        assert_eq!(p.features[&HOME], [done.clone(), done.clone(), feature("ice_hole", other, 1.0, 1)]);

        p.features.insert(HOME, vec![feature("ice_hole", other, 1.0, 1)]);
        assert!(p.call(&PortCall { grade: Some(ElGrade::Full), ..hole }).ok);
        assert_eq!(p.features[&HOME], [feature("ice_hole", other, 1.0, 1), done]);
    }

    /// Opens a scene of `who` and one other at `place` with steps of 20 s.
    fn open_scene(e: &mut Engine<MemStore>, who: PersonId, place: PlaceId, key: &str) -> SceneId {
        let other = e.st.people.iter().find(|(p, x)| *p != who && x.core.alive && x.body.is_some()).unwrap().0;
        for p in [who, other] {
            assert!(crate::engine::put(&mut e.st, ActorId::Person(p), place));
        }
        let role = |p: PersonId| CastRole { actor: ActorId::Person(p), tier: CastTier::Lead, side: None, group: None, at_m: None, face_deg: None };
        let spec = SceneSpec {
            key: SceneKey::new(key).unwrap(),
            kind: SceneKind::Daily,
            place,
            start: e.st.now,
            step: Span::seconds(20),
            cast: vec![role(who), role(other)],
            ends: vec![],
            max_moments: 20,
            beats: vec![],
        };
        e.open_scene(spec).unwrap()
    }

    /// The key step of a work of `who` at `place`, served and taken into the world.
    fn work_at(e: &mut Engine<MemStore>, who: PersonId, place: PlaceId, port: &str, cls: &str, g: ElGrade) -> Option<String> {
        let c = PortCall { actor: ActorId::Person(who), place: Some(TargetRef::Place(place)), grade: Some(g), ..call(port, cls, &[]) };
        let now = e.st.now;
        let mut ports = e.element_ports(std::slice::from_ref(&c), now).unwrap();
        let r = ports.call(&c);
        assert!(r.ok, "{r:?}");
        let state = r.state.clone();
        e.settle_elements(ports, &[(c, r)], now);
        state
    }

    /// Scenes and acts work on the same features: a shelter begun in a scene is finished by an act, and the
    /// next scene has it, with the ice hole its maker can draw from.
    #[test]
    fn a_work_begun_in_a_scene_is_finished_by_an_act_and_seen_by_the_next_scene() {
        let (mut e, _, who, field) = with_nothing_at(136, "field");
        let me = ActorId::Person(who);
        let first = open_scene(&mut e, who, field, "t.work_first");
        let scene = &mut e.scenes.get_mut(&first).unwrap().scene;
        assert!(!we_links::water::open_water(scene, me));
        let job = we_links::PortCall { method: Some("build".into()), seconds: Some(40.0), ..Default::default() };
        let r = we_links::registry::standard().call_port(scene, me, we_links::PortId::HazardShelter, &job);
        assert!(r.ok && !r.finished, "one step of two: {r:?}");
        e.close_scene(first, "test", None).unwrap();
        let works = |e: &Engine<MemStore>| -> Vec<(String, ActorId, f64)> { e.link.features[&field].iter().map(|f| (f.kind.clone(), f.by, f.frac)).collect() };
        assert_eq!(works(&e), [(SHELTER.to_string(), me, 0.5)]);

        assert_eq!(work_at(&mut e, who, field, "hazard.shelter", "el.build_shelter", ElGrade::Partial).as_deref(), Some("finished"));
        assert_eq!(work_at(&mut e, who, field, "water.break_ice", "el.break_ice", ElGrade::Full).as_deref(), Some("finished"));
        assert_eq!(works(&e), [(SHELTER.to_string(), me, 1.0), ("ice_hole".to_string(), me, 1.0)]);

        let next = open_scene(&mut e, who, field, "t.work_next");
        let scene = &e.scenes[&next].scene;
        assert_eq!(scene.water.features, e.link.features[&field]);
        assert!(we_links::water::open_water(scene, me), "his own ice hole");
    }

    /// The blanket a shelter is built of is part of it: it leaves the hands of the builder with the first work
    /// done, lies at the place when the work goes on, and without it the work does not go on.
    #[test]
    fn the_sheet_of_a_shelter_stays_at_the_place() {
        let (mut e, _, who, field) = with_nothing_at(139, "field");
        let me = ActorId::Person(who);
        let home = e.graphs[&e.st.people.get(who).unwrap().core.site].home_of[&who];
        let blanket = give(&mut e, who, ItemKind::Misc, "blanket", 1.5, PersonSlot::Hand);
        let hand = ItemAt::Person { slot: PersonSlot::Hand, holder: me };
        let lying = |holder: PlaceId| ItemAt::Place { slot: PlaceSlot::Place, holder, pos: None };
        let build = |e: &mut Engine<MemStore>, g: ElGrade| {
            let roles = [("material", TargetRef::Item(blanket)), ("destination", TargetRef::Place(field))];
            let c = PortCall { actor: me, place: Some(TargetRef::Place(field)), grade: Some(g), method: Some("sheet_tarp".into()), ..call("hazard.shelter", "el.build_shelter", &roles) };
            let now = e.st.now;
            let mut ports = e.element_ports(std::slice::from_ref(&c), now).unwrap();
            let r = ports.call(&c);
            e.settle_elements(ports, &[(c, r.clone())], now);
            (r, e.st.items.get(blanket).unwrap().at.clone(), shelter_share(&e.link.features, field))
        };
        let (r, at, built) = build(&mut e, ElGrade::Spoil);
        assert_eq!((r.state.as_deref(), at, built), (Some("spoiled"), hand, 0.0));
        let (r, at, built) = build(&mut e, ElGrade::Partial);
        assert_eq!((r.state.as_deref(), at, built), (Some("partial"), lying(field), 0.5));
        assert!(e.st.items.on(me).is_empty(), "he has it no more");

        // Somebody took it away.
        e.st.items.get_mut(blanket).unwrap().at = lying(home);
        let (r, at, built) = build(&mut e, ElGrade::Partial);
        assert_eq!((reason(&r), at, built), (Some(NO_ITEM), lying(home), 0.5));
        e.st.items.get_mut(blanket).unwrap().at = lying(field);
        let (r, at, built) = build(&mut e, ElGrade::Partial);
        assert_eq!((r.state.as_deref(), at, built), (Some("finished"), lying(field), 1.0));
        for code in ["world.acts.element", "world.acts.late", "world.acts.residue.apply"] {
            assert!(gaps(&e, code).is_empty(), "{:?}", e.st.gaps);
        }
    }

    /// Calls of one pass cannot use the sheet twice: once it is built in here, it is not at hand elsewhere.
    #[test]
    fn a_sheet_built_in_at_one_place_is_not_at_hand_at_another() {
        let yard = PlaceId(8);
        let mut p = ports();
        p.views.get_mut(&at_home()).unwrap().items.insert(COVER, thing("blanket", 1.5));
        let there = PortView { place: Some(yard), ..p.views[&at_home()].clone() };
        p.views.insert((me(), Some(yard)), there);
        let build = call("hazard.shelter", "el.build_shelter", &[("material", TargetRef::Item(COVER))]);
        assert!(p.call(&build).ok);
        assert_eq!(p.changes, [ElementChange::BuiltIn { item: COVER, place: HOME }]);
        assert_eq!(reason(&p.call(&PortCall { place: Some(TargetRef::Place(yard)), ..build })), Some(NO_ITEM));
        assert!(!p.features.contains_key(&yard));
    }

    /// A finished shelter is cover: `el.shelter` in the field, taken there or gone to from home, is staged and
    /// has no cap. Without one, or with half of one, the cover of the field is not known.
    #[test]
    fn a_built_shelter_is_cover_for_the_judge() {
        let (mut e, _, who, field) = with_nothing_at(137, "field");
        let home = e.graphs[&e.st.people.get(who).unwrap().core.site].home_of[&who];
        let cap = |e: &mut Engine<MemStore>, from: PlaceId| {
            assert!(crate::engine::put(&mut e.st, ActorId::Person(who), from));
            let (frame, facts) = elements_facts(e, who, "el.shelter", &[(Role::Destination, TargetRef::Place(field))])?;
            Ok::<_, String>(judge(&frame, &facts).unwrap().cap)
        };
        for state in [None, Some("partial")] {
            if let Some(want) = state {
                assert_eq!(work_at(&mut e, who, field, "hazard.shelter", "el.build_shelter", ElGrade::Partial).as_deref(), Some(want));
            }
            assert!(cap(&mut e, home).is_err() && cap(&mut e, field).is_err(), "{state:?}");
        }
        assert_eq!(work_at(&mut e, who, field, "hazard.shelter", "el.build_shelter", ElGrade::Partial).as_deref(), Some("finished"));
        assert_eq!(cap(&mut e, home), Ok(None));
        assert_eq!(cap(&mut e, field), Ok(None));
    }

    /// One minute by the fire takes only a part of the water out of a soaked shirt. The rest is on the record,
    /// so the shirt is dry after enough of them.
    #[test]
    fn a_soaked_shirt_dries_by_the_fire_act_by_act() {
        let (mut e, c, who, street) = with_nothing_at(138, "street");
        let shirt = give(&mut e, who, ItemKind::Clothing, "shirt", 0.3, PersonSlot::Hand);
        land(&mut e, vec![ElementChange::Wet { item: shirt, soak_kg: 8.0 }]);
        put_fire(&mut e, who, street, true);
        let dry = frame_on(&mut e, c, "el.dry", &[(Role::Patient, shirt)]);
        let mut soak = 0.3;
        for acts in 1..=40 {
            e.dispatch_free_in(c, who, &dry, None);
            for code in ["world.acts.typed", "world.acts.port", "world.acts.element"] {
                assert!(gaps(&e, code).is_empty(), "{:?}", e.st.gaps);
            }
            let log = e.st.acts.log.last().unwrap();
            assert!(log.refusal.is_none(), "{log:?}");
            let it = e.st.items.get(shirt).unwrap();
            if it.state != ItemState::Wet {
                assert_eq!((it.state, it.soak), (ItemState::Whole, None));
                assert!(acts > 1, "a soaked shirt is not dry in a minute");
                return;
            }
            let left = it.soak.expect("the water left in it is known");
            assert!(left > DRY_KG && left < soak, "act {acts}: {left} of {soak} kg");
            soak = left;
        }
        panic!("never dry: {soak} kg left");
    }

    #[test]
    fn a_step_that_is_not_the_key_changes_nothing() {
        let mut p = lit(5.0);
        give_water(&mut p, POT, 1.0);
        let before = p.store.clone();
        for (port, cls) in [("fire.kindle", "el.kindle"), ("fire.quench", "el.extinguish"), ("fire.heat", "el.boil"), ("water.pour", "el.pour"), ("water.dig", "el.dig_pit")] {
            let r = p.call(&PortCall { primitive: "grasp".into(), ..call(port, cls, &[]) });
            assert_eq!(r, PortReply { ok: true, ..PortReply::default() }, "{port}");
        }
        assert_eq!(p.store, before);
        assert!(p.changes.is_empty());
    }

    #[test]
    fn what_is_not_there_fails_with_its_reason() {
        let mut p = ports();
        for (port, cls) in [("fire.feed", "el.feed"), ("fire.fan", "el.fan"), ("fire.carry", "el.carry_fire"), ("fire.quench", "el.extinguish"), ("fire.warm", "el.warm_self"), ("fire.heat", "el.boil")] {
            assert_eq!(reason(&p.call(&call(port, cls, &[]))), Some(NO_FIRE), "{port}");
        }
        assert_eq!(reason(&p.call(&call("water.carry", "el.carry_water", &[]))), Some(NO_WATER));
        let mut dig = call("water.dig", "el.dig_pit", &[]);
        dig.place = None;
        p.views.insert((me(), None), PortView { place: None, ..view() });
        assert_eq!(reason(&p.call(&dig)), Some(NO_PLACE));
        // a source whose temperature nobody knows is not given one
        p.views.get_mut(&at_home()).unwrap().water_c = None;
        assert_eq!(reason(&p.call(&call("water.draw", "el.draw_water", &[]))), Some(NO_ENV));
        assert_eq!(reason(&p.call(&PortCall { actor: ActorId::Person(PersonId(2)), ..kindle(1.0) })), Some(NO_ENV));
        assert!(p.store.is_empty() && p.features.is_empty() && p.changes.is_empty());

        assert!(p.serves("fire.kindle") && p.serves("water.drain") && p.serves("hazard.shelter"));
        assert!(!p.serves("fire.nothing") && !p.serves("body.wash"));
    }

    #[test]
    fn the_store_round_trips_and_an_empty_one_has_no_maps() {
        assert_eq!(serde_json::to_string(&ElementStore::default()).unwrap(), "{}");
        let mut p = lit(5.0);
        give_water(&mut p, POT, 0.7);
        give_water(&mut p, MUG, 0.2);
        p.store.burn_to(117, &mut dry_sky);
        let s = p.store;
        let j = serde_json::to_string(&s).unwrap();
        assert_eq!(serde_json::from_str::<ElementStore>(&j).unwrap(), s);

        let mut s = s;
        s.retain_items(|i| i == POT);
        assert_eq!(s.water.keys().copied().collect::<Vec<_>>(), [POT]);
    }
}
