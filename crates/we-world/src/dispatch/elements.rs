//! The element ports of the world (s12 3.5; REQ-ACTS-MAT-ELEM): fire, water, earthworks and shelter of
//! acts done outside a scene.
//!
//! A scene has its own fires and water (we-links `fire::acts`). An act that runs on the world
//! clock leaves its fire in the store of the world's fires (`WorldState::fires`), which the scenes read too, and its water
//! in the vessels as the matter it is (`we_sim::vessel`). Its earthworks and shelters are the `Feature`s of the place in `LinkWorldData`, which the knowledge of the place reads too.
//! A fire is matter that burns: its fuel is a `Lump` like any other, and what lies on it burns by the same laws of the
//! described book (`matter::fire`). Lighting, feeding, fanning and quenching only change that matter; whether it takes,
//! how hot it gets and what is left of it the laws decide.
//!
//! `WorldPorts` serves the port calls of the elements family over those stores. The engine burns the fires to
//! the instant of the act (`Engine::burn_fires`), builds a `PortView` of what each actor has around at each
//! place he worked at, routes the calls, takes the store and the features back and applies the
//! `ElementChange`s to the things the world owns.
//!
//! What a call does follows from its grade; nothing is rolled here. A full grade does the whole work, a
//! partial one half of it (half as much of the skin of the fuel is lit), and a spoiled one or one that ends in an injury does no
//! work, though its fuel is laid or its water spilled: that is an answered call with the state "spoiled".
//! A call that cannot be done fails with a reason: `no_fire`, `no_fuel`, `no_water`, `no_container`,
//! `no_item`, `no_matter` (nobody knows what the fuel is made of), `no_env` (a fact about the surroundings is not known), `no_place`, `no_port`, or
//! `bad_degree` (the degree of a refusal, or none at all).
use super::elements_typed::water_near;
use super::open_site;
use super::residue::MASS_EPS_KG;
use crate::engine::Engine;
use std::collections::{BTreeMap, BTreeSet};
use we_acts_material::common::{ent_key, MatEffect};
use we_acts_material::elements::ports::{is_key_step, key_primitive, CARRIED_COALS_KG};
use we_acts_material::elements::{
    data, grade_of, judge, outcome, ElFacts, ElFrame, ElGrade, ElItem, ElementPort, PortCall,
    PortReply,
};
use we_contracts::actions::TargetRef;
use we_contracts::body::{Clothing, VisibleSign};
use we_contracts::effect::Effect;
use we_contracts::items::{Item, ItemAt};
use we_contracts::keys::SpecKey;
use we_contracts::lump::{Bed, Grain, Lump, Shape, Sink, Stuff};
use we_contracts::scales::{ItemState, PersonSlot, PlaceSlot};
use we_core::geo::Xy;
use we_core::id::{ActorId, ItemId, PlaceId, SiteId};
use we_core::math;
use we_core::record::EventStore;
use we_core::scale::Degree;
use we_core::time::Instant;
use we_core::units::ZERO_CELSIUS_K;
use we_environ::fire::fuel::WOOD_FSP_PCT;
use we_environ::fire::sources::{FireSource, SourceKind};
use we_links::fire::acts::{
    new_source, source_area_m2, water_cooling_at_w, DROWN_KG_M2, POT_AREA_M2, QUENCH_HOLD_S,
    REHEAT_C,
};
use we_links::fire::{
    point_flux_kw_m2, FireBody, FireLabel, PlaceFire, CONTINUOUS_SAFE_KW_M2, FLAME_CONTACT_KW_M2,
    RAIN_OUT_MM_H,
};
use we_links::geom;
use we_links::registry::Feature;
use we_links::water::{dry_kg, pot_area, rain_kg, DRY_KG, SHELTER_COVER, TAKE_COVER};
use we_links::LinkConfig;
use we_sim::fires::{self, stacked, stick_m, Fire, Fires};
use we_space::graph::PathOpts;
use we_space::route::route;

/// Seconds of an open-ended step (s12 3.5.1 `step_s`): the call names no duration.
const STEP_S: f64 = 60.0;
/// \[NEW\] Distance at which a thing is hung to dry by a fire, m; nearer to a large fire than the safe
/// flux allows, it is moved off until the flux is safe. // [unverified]
const DRY_AT_M: f64 = 0.5;
/// Clothed area of a body that dries by a fire, m2.
const BODY_AREA_M2: f64 = 0.9;
/// \[NEW\] Water that soaked cloth holds, as a share of its dry mass: its own mass, as the clothes of the
/// reference actor of the scenes do. // [unverified]
const CLOTH_SOAK: f64 = 1.0;
/// \[NEW\] Water that stays on a thing of any other stuff, as a share of its mass: a wet surface.
/// // [unverified]
const SURFACE_SOAK: f64 = 0.05;
/// The spec of what a fire leaves.
const ASH: &str = "ash";
/// Names of the laws.
const WATER: &str = "water";
const FROZEN_WATER: &str = "frozen_water";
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
const NO_MATTER: &str = "no_matter";
const NO_ENV: &str = "no_env";
const NO_PLACE: &str = "no_place";
const NO_PORT: &str = "no_port";
const BAD_DEGREE: &str = "bad_degree";

/// The reply of a served call, or the reason it could not be done.
type Done = Result<PortReply, &'static str>;

/// Takes these rows out of a lump, to the grain. False, and nothing changed: it has less of one of them.
fn take_rows(lump: &mut Lump, rows: &Stuff) -> bool {
    let has = |kind: &String| lump.stuff.get(kind).copied().unwrap_or_default();
    if rows.iter().any(|(kind, g)| has(kind) < *g) {
        return false;
    }
    for (kind, g) in rows {
        if let Some(x) = lump.stuff.get_mut(kind) {
            *x -= *g;
        }
    }
    lump.stuff.retain(|_, g| *g > Grain::ZERO);
    true
}

/// Wets a thing with so much water; what came into its matter.
fn wet_lump(lump: &mut Lump, kg: f64) -> Stuff {
    let water = Lump::of_spec(WATER, kg, lump.kelvin, lump.aged_to);
    let came = water.map(|w| w.stuff).unwrap_or_default();
    for (kind, g) in &came {
        *lump.stuff.entry(kind.clone()).or_default() += *g;
    }
    came
}

/// Takes water out of a thing, at most what is in it; the liquid goes before the ice.
fn dry_lump(lump: &mut Lump, kg: f64) -> Stuff {
    let mut left = Grain::from_kg(kg).unwrap_or_default().max(Grain::ZERO);
    let mut went = Stuff::new();
    for kind in [WATER, FROZEN_WATER] {
        let part = lump.stuff.get(kind).copied().unwrap_or_default().min(left);
        if part > Grain::ZERO {
            left -= part;
            went.insert(kind.to_string(), part);
        }
    }
    take_rows(lump, &went);
    went
}

/// A fire as who stands by sees it.
pub(crate) struct FireSeen {
    pub signs: Vec<VisibleSign>,
    pub what: Option<SpecKey>,
    pub kg: f64,
}

/// Water in a vessel, as the calls of one pass reckon with it.
#[derive(Copy, Clone, Debug, PartialEq)]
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

/// \[NEW\] What the calls of a pass did to the water of the vessels; the world does the same to the matter in them.
#[derive(Clone, Debug, PartialEq)]
pub enum Flow {
    /// From open water, the rain or melted snow.
    In {
        into: ItemId,
        water: HeldWater,
    },
    Out {
        from: ItemId,
        kg: f64,
    },
    Over {
        from: ItemId,
        into: ItemId,
        kg: f64,
    },
    Heated {
        item: ItemId,
        temp_c: f64,
        boiled: bool,
        steam_kg: f64,
    },
}

/// The water of the vessels at hand while the calls of one pass are served: read from the vessels, and what the calls did
/// goes back to them (`Engine::settle_elements`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ElementStore {
    /// Water by the vessel that holds it.
    pub water: BTreeMap<ItemId, HeldWater>,
    pub flows: Vec<Flow>,
}

impl ElementStore {
    fn of<'a>(st: &we_sim::state::WorldState, vessels: impl Iterator<Item = &'a ItemId>) -> Self {
        let water = vessels.filter_map(|id| {
            let w = we_sim::vessel::water_in(st, *id)?;
            let (kg, temp_c, boiled) = (w.kg, w.temp_c, w.boiled);
            Some((*id, HeldWater { kg, temp_c, boiled }))
        });
        Self {
            water: water.collect(),
            flows: Vec::new(),
        }
    }

    fn water_kg(&self, id: ItemId) -> f64 {
        self.water.get(&id).map_or(0.0, |w| w.kg)
    }

    /// Adds water from outside to a vessel.
    fn add_water(&mut self, id: ItemId, add: HeldWater) {
        if add.kg > 0.0 {
            self.mix(id, add);
            self.flows.push(Flow::In {
                into: id,
                water: add,
            });
        }
    }

    /// Pours water from one vessel into another.
    fn pour_over(&mut self, from: ItemId, into: ItemId, kg: f64) {
        let Some(w) = self.water.get(&from).copied().filter(|_| kg > 0.0) else {
            return;
        };
        let kg = kg.min(w.kg);
        self.less(from, kg);
        self.mix(into, HeldWater { kg, ..w });
        self.flows.push(Flow::Over { from, into, kg });
    }

    /// The mixture has the mean temperature.
    fn mix(&mut self, id: ItemId, add: HeldWater) {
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
        let kg = kg.min(self.water_kg(id));
        if kg > 0.0 {
            self.less(id, kg);
            self.flows.push(Flow::Out { from: id, kg });
        }
    }

    fn less(&mut self, id: ItemId, kg: f64) {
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
    /// Mass; of a thing without a lump that without the water in or on it.
    pub kg: f64,
    /// Its matter; None: nobody knows what it is made of.
    pub lump: Option<Lump>,
    /// It is called wet.
    pub wet: bool,
    /// Water a vessel holds when full; None: not a vessel.
    pub cap_kg: Option<f64>,
    pub lit: bool,
    /// Water in it: all the water of a lump, else what soaked in. None: it is wet and nobody knows how much is in it.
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

impl PortItem {
    /// The most water it holds when more reaches it.
    fn hold_kg(&self) -> f64 {
        let own = self.lump.as_ref().map_or(0.0, Lump::water_kg);
        self.soak_share * (self.kg - own)
    }

    /// Water reaches it.
    fn wet_by(&mut self, kg: f64) {
        self.wet = true;
        let had = self.wet_kg;
        self.wet_kg = soaked(had, self.hold_kg(), kg);
        if let (Some(lump), Some(had), Some(has)) = (&mut self.lump, had, self.wet_kg) {
            wet_lump(lump, has - had);
            self.kg = lump.kg();
        }
    }

    /// Water dries out of it.
    fn dry_by(&mut self, kg: f64) {
        self.wet_kg = self.wet_kg.map(|w| (w - kg).max(0.0));
        if let Some(lump) = &mut self.lump {
            dry_lump(lump, kg);
            self.kg = lump.kg();
        }
    }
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
    /// The house of the place can be set on fire (`we_sim::hazards::can_burn_house`).
    pub house_burns: bool,
    pub items: BTreeMap<ItemId, PortItem>,
}

/// A change of a thing the world owns and the store does not.
#[derive(Clone, Debug, PartialEq)]
pub enum ElementChange {
    /// This matter of a thing lies in the fire of a place now; what is left of the thing has this form (None: nothing
    /// is left).
    FuelUsed {
        item: ItemId,
        place: PlaceId,
        laid: Stuff,
        left: Option<Shape>,
    },
    /// The house of a place was set on fire.
    HouseSet { place: PlaceId, by: ActorId },
    /// Water out of vessels went into the fuel of a fire.
    Poured(Stuff),
    /// Coals that fell on the way, at the place they were taken from.
    Dropped { place: PlaceId, stuff: Stuff },
    /// Earth that a work of this kind moved.
    Earth {
        place: PlaceId,
        kind: &'static str,
        m3: f64,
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
    pub store: ElementStore,
    /// The fires of the world, burnt to `minute` by the engine, up to the last mark of their clock.
    pub fires: Fires,
    /// The works at the places of the world (`LinkWorldData.features`).
    pub features: BTreeMap<PlaceId, Vec<Feature>>,
    /// One view per actor that may call and place of his calls (`view_key`); any other call fails with
    /// `no_env`. The ports keep the views in step with their own changes, so the calls of one pass cannot
    /// use a thing twice.
    pub views: BTreeMap<ViewKey, PortView>,
    pub minute: i64,
    pub changes: Vec<ElementChange>,
}

/// A flame to heat with, and how long it can be reckoned with.
struct Flame {
    watts: f64,
    lasts_s: f64,
}

/// Fuel an act lays.
struct Load {
    item: ItemId,
    what: Option<SpecKey>,
    /// In the form of a stack.
    fuel: Lump,
    /// What stays of the thing.
    left: Option<Lump>,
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

/// The fuel an act takes from a thing: the amount it names, else all of it, and of that the share `part`. Only matter
/// that is known can burn.
fn load_of(c: &PortCall, id: ItemId, it: &PortItem, part: f64) -> Result<Load, &'static str> {
    let kg = c.amount.map_or(it.kg, |a| a.min(it.kg)) * part;
    if !it.fuel || !(kg > 0.0) {
        return Err(NO_FUEL);
    }
    let mut left = it.lump.clone().ok_or(NO_MATTER)?;
    let stick = stick_m(&it.spec, &left);
    let mut fuel = left.take(kg / it.kg, &BTreeMap::new());
    let inner_k = fuel.shape.inner_k;
    stacked(&mut fuel, stick, inner_k);
    Ok(Load {
        item: id,
        what: SpecKey::new(it.spec.as_str()).ok(),
        fuel,
        left: Some(left).filter(|l| !l.stuff.is_empty()),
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

/// For the tests: what water a vessel holds, and to have it hold so much.
#[cfg(test)]
pub(super) fn water_of(e: &Engine<we_core::record::MemStore>, vessel: ItemId) -> Option<HeldWater> {
    ElementStore::of(&e.st, [vessel].iter())
        .water
        .remove(&vessel)
}

#[cfg(test)]
pub(super) fn set_water(e: &mut Engine<we_core::record::MemStore>, vessel: ItemId, w: HeldWater) {
    we_sim::vessel::take_water(&mut e.st, vessel, f64::INFINITY, Sink::Water);
    we_sim::vessel::pour_in(&mut e.st, vessel, w.kg, w.temp_c, w.boiled);
}

const GONE: &str = "the thing is gone";
const NO_BODY: &str = "no body with clothes";
const OTHER_STATE: &str = "the one state of the thing says something else";
const NO_SOAK: &str = "how much water is in it is not known";
const OTHER_MATTER: &str = "its matter is not what was laid in the fire";

#[cfg(test)]
mod tests;

mod fire_calls;
use fire_calls::*;

mod water_and_works;

mod port_service;
pub(super) use port_service::*;
