//! The element ports of the world (s12 3.5; REQ-ACTS-MAT-ELEM): fire, water, earthworks and shelter of
//! acts done outside a scene.
//!
//! A scene has its own fires and water (we-links `fire::acts`, `water`). An act that runs on the world
//! clock leaves its fire and its water in the `ElementStore`, which is saved with the world. Its earthworks
//! and shelters are the `Feature`s of the place in `LinkWorldData`, the same that the scenes read and leave.
//! A fire is matter that burns: its fuel is a `Lump` like any other, and what lies on it burns by the same laws of the
//! described book (`matter::fire`). Lighting, feeding, fanning and quenching only change that matter; whether it takes,
//! how hot it gets and what is left of it the laws decide.
//!
//! `WorldPorts` serves the port calls of the elements family over that store. The engine burns the store to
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
use crate::matter::fire::Space;
use serde::{Deserialize, Serialize};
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
use we_contracts::makeup;
use we_contracts::scales::{ItemState, PersonSlot, PlaceSlot};
use we_core::geo::Xy;
use we_core::id::{ActorId, ItemId, PlaceId, SiteId};
use we_core::math;
use we_core::record::EventStore;
use we_core::scale::Degree;
use we_core::time::Instant;
use we_core::units::ZERO_CELSIUS_K;
use we_environ::fire::fuel::{wood_ncv_dry_j_kg, WOOD_FSP_PCT};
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
/// Char hotter than this glows, K: the law `char.glows` has the same bound. // [unverified]
const EMBER_K: f64 = 700.0;
/// With less of its skin alight than this a fire is not alight any more. // [unverified]
const LEAST_ALIGHT: f64 = 1e-3;
/// Of what is left when a fire goes out, this much that can still burn, kg, or this share of it, makes no stack any
/// more: it is ash with crumbs of char in it. // [unverified]
const CRUMBS_KG: f64 = 0.05;
const CRUMBS_SHARE: f64 = 0.1;
/// The spec of what a fire leaves.
const ASH: &str = "ash";
/// Names of the laws.
const CHAR: &str = "char";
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

/// The thickness of the sticks that a thing is when it lies in a stack.
fn stick_m(spec: &str, lump: &Lump) -> f64 {
    makeup::of(spec)
        .and_then(|row| row.stick_m)
        .unwrap_or(lump.shape.thick_m)
}

/// Gives a lump the form of a stack of sticks so thick.
fn stacked(lump: &mut Lump, stick_m: f64, inner_k: f64) {
    lump.shape = Shape::stack(lump.kg(), stick_m, inner_k);
}

/// Water in fuel beyond what its fibres hold: people call such wood wet.
pub(super) fn too_wet(fuel: &Lump) -> bool {
    fuel.moisture() > WOOD_FSP_PCT / 100.0
}

/// A fire an act made at a place: a stack of fuel, lit or not, and what lies on it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ActFire {
    /// The fuel as it is at `fuel.aged_to`, in the form of a stack. That is the clock of the fire.
    pub fuel: Lump,
    /// The things that burn on it, in the order they were laid. They lie at the place of the fire as things do.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub laid_on: Vec<ItemId>,
    /// The hot gas in the stack; None: air like that around it. The ledger counts it as air.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub space: Option<Space>,
    /// Who lit it last (who laid it, before that).
    pub by: ActorId,
    /// Heat freed in the last piece of its time, W.
    #[serde(default)]
    pub watts: f64,
    /// What most of the fuel was when it was laid. For people; no law reads it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub what: Option<SpecKey>,
}

impl ActFire {
    /// A stack of this fuel (already in the form of one), not lit unless the fuel burns.
    fn of(fuel: Lump, what: Option<SpecKey>, by: ActorId) -> ActFire {
        ActFire {
            fuel: Lump {
                bed: Bed::Open,
                ..fuel
            },
            laid_on: Vec::new(),
            space: None,
            by,
            watts: 0.0,
            what,
        }
    }

    /// Fuel that has not turned into char yet, kg.
    fn unburnt_kg(&self) -> f64 {
        (self.fuel.dry_kg() - self.fuel.of(CHAR)).max(0.0)
    }

    /// It burns with a flame.
    pub fn lit(&self) -> bool {
        self.fuel.alight >= makeup::fire().kindled && self.unburnt_kg() > MASS_EPS_KG
    }

    /// No flame, but it catches or glows.
    pub fn smoulder(&self) -> bool {
        let alight = self.fuel.alight > LEAST_ALIGHT;
        let glows = self.fuel.of(CHAR) > MASS_EPS_KG
            && self.fuel.kelvin.is_some_and(|k| k > EMBER_K)
            && (alight || self.space.is_some());
        !self.lit() && (glows || (alight && self.unburnt_kg() > MASS_EPS_KG))
    }

    /// Flame or embers.
    pub fn burning(&self) -> bool {
        self.lit() || self.smoulder()
    }

    /// Heat output now, W.
    pub fn power_w(&self) -> f64 {
        if self.burning() {
            self.watts
        } else {
            0.0
        }
    }

    /// A cold stack with something in it that can burn: laid, spoiled or put out. Whether it takes the laws decide.
    pub(super) fn can_be_lit(&self) -> bool {
        !self.burning() && self.fuel.dry_kg() > 0.0
    }

    /// How long the heat that is in the fuel would last at the output of now, s. A guess of who plans an act, reckoned
    /// for wood; the fire itself burns by the laws.
    fn outlook_s(&self) -> f64 {
        let watts = self.power_w();
        if watts > 0.0 {
            self.fuel.dry_kg() * wood_ncv_dry_j_kg(100.0 * self.fuel.moisture()) / watts
        } else {
            0.0
        }
    }

    /// The form of a stack for the mass it has now, of sticks as thick as before.
    fn restack(&mut self) {
        let Shape {
            thick_m, inner_k, ..
        } = self.fuel.shape;
        stacked(&mut self.fuel, thick_m, inner_k);
    }

    /// Adds fuel that has the form of a stack. It is as old as the fuel here from now on: a fire runs in whole pieces of
    /// a few minutes, and what is laid in between is there from the start of its piece.
    fn add(&mut self, mut more: Lump, what: Option<SpecKey>) {
        let (own, new) = (self.fuel.kg(), more.kg());
        if !(new > 0.0) {
            return;
        }
        if new > own {
            self.what = what;
        }
        more.aged_to = self.fuel.aged_to;
        more.born = more.born.min(more.aged_to);
        // As much skin as the sticks of both have.
        let per_m = own / self.fuel.shape.thick_m + new / more.shape.thick_m;
        self.fuel.join(more);
        let inner_k = self.fuel.shape.inner_k;
        stacked(&mut self.fuel, (own + new) / per_m, inner_k);
    }

    /// Water falls on the fuel: it holds as much as its fibres can and the rest runs off. What it took.
    fn pour(&mut self, kg: f64, kelvin: f64) -> Stuff {
        let room = self.fuel.dry_kg() * WOOD_FSP_PCT / 100.0 - self.fuel.water_kg();
        let water = Lump::of_spec(WATER, kg.min(room), Some(kelvin), self.fuel.aged_to);
        let Some(mut water) = water else {
            return Stuff::new();
        };
        water.born = self.fuel.born;
        let came = water.stuff.clone();
        let (alight, shape) = (self.fuel.alight, self.fuel.shape);
        self.fuel.join(water);
        self.fuel.alight = alight;
        self.fuel.shape = shape;
        self.restack();
        came
    }

    /// A flame is held to so much of what people light at once.
    fn kindle(&mut self, share: f64) {
        self.fuel.alight = self.fuel.alight.max(makeup::fire().kindled * share);
    }

    /// The flames are beaten down.
    fn die_down(&mut self) {
        let least = makeup::fire().kindled * share(ElGrade::Partial);
        self.fuel.alight = self.fuel.alight.min(least);
    }

    fn put_out(&mut self) {
        self.fuel.alight = 0.0;
        self.space = None;
        self.watts = 0.0;
    }

    /// Too little is left that could burn: this is ash.
    fn burnt_down(&self) -> bool {
        self.fuel.dry_kg() <= CRUMBS_KG.max(CRUMBS_SHARE * self.fuel.kg())
    }
}

/// A fire as who stands by sees it.
pub(crate) struct FireSeen {
    pub signs: Vec<VisibleSign>,
    pub what: Option<SpecKey>,
    pub kg: f64,
    pub watts: f64,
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
}

impl ElementStore {
    pub fn is_empty(&self) -> bool {
        self.fires.is_empty() && self.water.is_empty()
    }

    /// Whether this thing lies in a fire that burns: then the fire brings it on, and nothing else does.
    pub(crate) fn burns(&self, item: ItemId) -> bool {
        self.fires
            .values()
            .any(|f| f.laid_on.contains(&item) && f.burning())
    }

    /// Drops the stacks without anything in them.
    fn settle(&mut self) {
        self.fires.retain(|_, f| !f.fuel.stuff.is_empty());
    }

    /// Forgets the water of vessels that are gone, and what lay on a fire and is gone.
    pub fn retain_items(&mut self, keep: impl Fn(ItemId) -> bool) {
        self.water.retain(|i, _| keep(*i));
        for f in self.fires.values_mut() {
            f.laid_on.retain(|i| keep(*i));
        }
    }

    /// Puts the fire of a place.
    fn put_fire(&mut self, place: PlaceId, fire: ActFire) {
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
    /// Water out of vessels went into the fuel of a fire.
    Poured(Stuff),
    /// Coals that fell on the way.
    Dropped(Stuff),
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
    /// Burnt to `minute` by the engine, up to the last mark of the clock of fires.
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
