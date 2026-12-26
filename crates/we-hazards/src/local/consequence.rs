//! World-side consequences of hazard events (s10 2.6, 3.10, 6.1) [NEW as a module].
//!
//! `daily` steps the hazard state up to a day (catch-up of at most `catch_up_days`, older days skipped with a
//! gap record), rolls household fires, prunes the event window and applies every due event once, in
//! (start minute, id) order. Scenes call `scene_resolve` for events inside their window; the daily pass then
//! skips those actors.

use super::day::{step_day, u01};
use super::human_fire::{dark_awake_hours, house_fire_p_day, house_fires, Hearth, COOK_HOURS};
use super::site::Site;
use super::tables::HazardTables;
use super::types::*;
use crate::physics::quake::{collapse_share, COLLAPSE_LETHALITY, INJURED_PER_DEATH};
use crate::physics::sky::{drown_share, strike_area_km2, wind_collapse_legacy, wind_fragility, Fuel, MPH, ROOF_COLLECT_KM2, STRIKE_DEATH};
use crate::physics::volcano::{ash_collapse_share, RoofClass};
use crate::physics::G0;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use we_checks::combat::{grade, injury_ratio, pick_part, wound_bleed_ml_min, BLUNT_TRANSFER};
use we_checks::{Body, DamageKind, DiceSource};
use we_contracts::effect::WoundSpec;
use we_contracts::genesis::TechTier;
use we_contracts::scales::{PlaceKind, WoundKind};
use we_core::id::{PersonId, PlaceId};
use we_core::math::{powf, round_to, PI};
use we_environ::dwelling::{RoofMat, WallMat};

/// Centre of mass height per stature (Winter 2009).
pub const COM_PER_HEIGHT: f64 = 0.55;
/// Impact density of a fall onto wood / soil [unverified].
pub const FLOOR_WOOD: f64 = 1.0;
pub const FLOOR_SOIL: f64 = 0.8;
/// Crush wound severity.
pub const CRUSH_SEVERITY: u8 = 4;
/// Lightning burn severity.
pub const STRIKE_BURN_SEVERITY: u8 = 2;
/// [NEW] A knock-down fall never grades above this.
pub const FALL_MAX_SEVERITY: u8 = 3;
/// MMI that knocks people down.
pub const KNOCKDOWN_MMI: f64 = 8.0;
/// Damage level from which a home is lost: its residents are displaced (s10 3.10) and it gives no
/// shelter any more.
pub const DISPLACE_LEVEL: u8 = 3;
/// Largest drought loss used in prices.
pub const MAX_PRICE_LOSS: f64 = 0.95;

#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Good {
    Grain,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct PlaceDamage {
    pub level: u8,
    pub cause: HazardCause,
    pub day: WorldDay,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct BurningPlace {
    pub fuel: Fuel,
    pub area_m2: Option<f64>,
    pub moisture_pct: f64,
    pub day: WorldDay,
    /// \[NEW\] End of the fire (the end of the event that set it), on the ledger's minute
    /// scale. A scene opened after this minute does not light the place again (a quake scene in
    /// a house struck by lightning weeks before used to start a fresh room fire and kill the
    /// household by heatstroke). `daily` drops the row once the fire is out, so `burning` lists
    /// only places on fire and a burnt-out place can catch fire again (s10 3.10 has no
    /// no-relight rule). Required: a row without its end is refused, not read as an endless fire.
    pub until: AbsMinute,
}

impl BurningPlace {
    /// Whether the fire still burns at ledger minute `m`.
    pub fn burning_at(&self, m: AbsMinute) -> bool {
        m <= self.until
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Displaced {
    pub day: WorldDay,
    pub cause: HazardCause,
    /// The home the person lost or fled. A flight from any other place has no `Displaced` at all
    /// (`WorldEffect::Fled`).
    pub home: Option<PlaceId>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct PriceShock {
    pub good: Good,
    pub factor: f64,
    pub since: WorldDay,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeathCause {
    CrushedInCollapse,
    Drowned,
    SweptByWave,
    PyroclasticFlow,
    Buried,
    Lightning,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", content = "value", rename_all = "snake_case")]
pub enum HarmOutcome {
    None,
    Wounds(Vec<WoundSpec>),
    Death(DeathCause),
    Fled,
}

/// Rumour strength classes (s10 3.10a) [kept as an enum, not words].
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Strength {
    Weak,
    Strong,
    Terrible,
    Small,
    Large,
}

/// Strength of an event for rumours.
pub fn strength_of(k: &HazardKind) -> Option<Strength> {
    match k {
        HazardKind::Quake { mmi, .. } => Some(if *mmi < 6.0 {
            Strength::Weak
        } else if *mmi < 8.0 {
            Strength::Strong
        } else {
            Strength::Terrible
        }),
        HazardKind::Storm { level, .. } => Some(if *level < 2 { Strength::Strong } else { Strength::Terrible }),
        HazardKind::Flood { depth_m, .. } => Some(if *depth_m < 0.5 { Strength::Small } else { Strength::Large }),
        _ => None,
    }
}

/// \[NEW\] (s10 9.8 "fragility curves per building class") Structural class of a building, from its
/// wall material (`we_environ::dwelling::wall_material`). The event-level collapse shares (quake
/// `collapse`, eruption ash `collapse`) are those of light timber. There is no default class: whoever does
/// not know the building has no class to resolve with.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BuildingClass {
    /// Light timber walls: log, wattle and daub.
    Timber,
    /// Earth walls: adobe, turf.
    Earthen,
    /// Unreinforced stone or brick masonry.
    Masonry,
    /// Reinforced concrete.
    Concrete,
}

/// \[NEW\] \[unverified\] Deaths per home structure fire (NFPA 2017-2021: about 2 620 civilian deaths
/// in 343 000 home fires a year): the threat to life of a person whose place catches fire.
pub const HOME_FIRE_DEATH_SHARE: f64 = 2620.0 / super::human_fire::US_HOME_FIRES;

impl BuildingClass {
    /// Class of a wall material.
    pub fn of_wall(w: WallMat) -> BuildingClass {
        match w {
            WallMat::Log | WallMat::Wattle => BuildingClass::Timber,
            WallMat::Adobe | WallMat::Turf => BuildingClass::Earthen,
            WallMat::Stone | WallMat::Brick => BuildingClass::Masonry,
            WallMat::Concrete => BuildingClass::Concrete,
        }
    }
    /// \[NEW\] \[unverified\] Quake vulnerability as an intensity shift against timber: earth walls
    /// fail two degrees earlier, unreinforced masonry one, reinforced concrete one degree later. An
    /// engine proposal, not derived from EMS-98: read with one vulnerability class per degree, that
    /// scale would set earth and masonry walls further from timber, and concrete without
    /// earthquake-resistant design no safer than timber (DECISIONS 29, owner to confirm).
    pub fn mmi_shift(self) -> f64 {
        match self {
            BuildingClass::Timber => 0.0,
            BuildingClass::Earthen => 2.0,
            BuildingClass::Masonry => 1.0,
            BuildingClass::Concrete => -1.0,
        }
    }
    /// \[NEW\] \[unverified\] Lognormal wind collapse curve (median gust m/s, beta). Timber is the
    /// EF FR12 "exterior walls collapsed" threshold 132 mph as the median, with beta 0.07 so that the
    /// next threshold (152 mph, level 4) gives about 0.98; earth walls fail lower (110 mph), masonry
    /// at the "most walls collapsed" 152 mph and concrete at 200 mph, with a wider spread (0.1) for
    /// the classes without their own EF damage indicator.
    pub fn wind_curve(self) -> (f64, f64) {
        match self {
            BuildingClass::Timber => (132.0 * MPH, 0.07),
            BuildingClass::Earthen => (110.0 * MPH, 0.1),
            BuildingClass::Masonry => (152.0 * MPH, 0.1),
            BuildingClass::Concrete => (200.0 * MPH, 0.1),
        }
    }
    /// \[NEW\] \[unverified\] Share of the timber ember ignition chance of a wildfire front: walls that
    /// do not burn leave only the roof, openings and contents to catch.
    pub fn ember_factor(self) -> f64 {
        match self {
            BuildingClass::Timber => 1.0,
            BuildingClass::Earthen | BuildingClass::Masonry => 0.5,
            BuildingClass::Concrete => 0.2,
        }
    }
}

/// Ash-load roof class of a roof material (Spence et al. 2005 classes): sheet roofs on purlins are
/// `Sap`, concrete slabs `RcOld`, every other roof a timber structure.
pub fn roof_class_of(r: RoofMat) -> RoofClass {
    match r {
        RoofMat::Metal => RoofClass::Sap,
        RoofMat::Concrete => RoofClass::RcOld,
        RoofMat::Thatch | RoofMat::Bark | RoofMat::Shingles | RoofMat::Tiles | RoofMat::Turf | RoofMat::Earth => RoofClass::Timber,
    }
}

/// A place of the settlement graph.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct PlaceInfo {
    pub id: PlaceId,
    pub indoor: bool,
    /// The home (building) the place belongs to, if any.
    pub home: Option<PlaceId>,
    /// Open ground a wildfire front burns when it reaches the settlement (see [`ground_burns`]).
    /// Read for outdoor places only: an indoor place catches fire from embers.
    pub ground_burns: bool,
    /// \[NEW\] Structural class of the building (quake, wind and ember behaviour). Required, like
    /// `roof`: a graph that does not know its buildings is rejected, not read as light timber.
    pub class: BuildingClass,
    /// \[NEW\] Roof class of the building (ash collapse).
    pub roof: RoofClass,
}

impl PlaceInfo {
    /// Whether losing this place is losing `home`: the home place itself or one of its rooms. The
    /// yard of a house is not a room: the house stands when the yard burns or slides.
    fn is_room_of(&self, home: PlaceId) -> bool {
        self.id == home || (self.indoor && self.home == Some(home))
    }
}

/// Whether the ground of an outdoor place of this kind carries a wildfire: the field and the yard
/// (s10 3.10, w2 3.6) and the forest \[NEW\] (the site graph has forests, the Python one had none).
/// Streets, markets, stations, piers and water do not burn.
pub fn ground_burns(kind: PlaceKind) -> bool {
    matches!(kind, PlaceKind::Field | PlaceKind::Yard | PlaceKind::Forest)
}

/// A person of the settlement graph.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct PersonInfo {
    pub id: PersonId,
    pub place: Option<PlaceId>,
    pub home: Option<PlaceId>,
    pub height_m: f64,
    pub mass_kg: f64,
    pub alive: bool,
    /// Held by an active scene: the scene resolves hazards for this person.
    pub in_scene: bool,
}

/// Where weather comes from (p4).
pub trait WeatherSource {
    fn hours(&self, day: WorldDay) -> Vec<HazardHour>;
    fn month(&self, day: WorldDay) -> MonthClimate;
}

/// Everything `daily` reads about a settlement.
pub struct SettlementCtx<'a> {
    pub site: &'a Site,
    pub tables: &'a HazardTables,
    pub weather: &'a dyn WeatherSource,
    pub day_min: i64,
    pub settle_km: f64,
    pub tech: TechTier,
    pub places: &'a [PlaceInfo],
    pub people: &'a [PersonInfo],
    /// Homes whose hearths can start a house fire today. The house-fire roll of `daily` runs
    /// once per listed home and only for them, so an empty slice switches the roll off: this is
    /// the documented way for a caller that rolls its own household fires (we-sim `wide`) to
    /// keep `daily` from rolling them twice (requests/we-sim.md 20).
    pub hearths: &'a [Hearth],
    pub dice: &'a DiceSource,
    pub params: &'a HazardParams,
}

/// Effects for the world.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum WorldEffect {
    Gap { from: WorldDay, to: WorldDay },
    Event { event: HazardEvent },
    PlaceDamaged { event: String, place: PlaceId, damage: PlaceDamage },
    PlaceBurning { event: String, place: PlaceId, burning: BurningPlace },
    /// `fresh` \[NEW\]: the event struck on the day being settled, not on an earlier day of a
    /// catch-up. Only a fresh wound frightens: the fear of an older one has long faded.
    Wound { event: String, person: PersonId, wound: WoundSpec, fresh: bool },
    Death { event: String, person: PersonId, cause: DeathCause },
    Displaced { event: String, person: PersonId, displaced: Displaced },
    /// A person ran from a burning place. `displaced` is Some only when that place is their own home
    /// (or a room of it); a flight from any other place leaves the home as it was.
    Fled { event: String, person: PersonId, displaced: Option<Displaced> },
    /// \[NEW\] (s07 8.5, spec-mind-perc:F4) A person the event threatened, with the expected
    /// lethality of the event at their place (the scene's fear threat, plus the fire of a place set
    /// burning). A slide threatens only the people of the places it hit. Emitted before the
    /// person's harm, never for one the event kills, and only for an event that struck on the day
    /// being settled: a catch-up over older days brings their harm, not their fear.
    Threat { event: String, person: PersonId, lethality: f64 },
    PriceShock { shock: PriceShock },
    PriceShockEnded { good: Good },
    Rumour { event: String, cause: HazardCause, strength: Option<Strength> },
}

/// Persistent consequence state of one settlement.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct HazardLedger {
    pub state: HazardState,
    pub events: Vec<HazardEvent>,
    pub done: BTreeSet<String>,
    pub applied: BTreeMap<String, BTreeSet<PersonId>>,
    pub damage: BTreeMap<PlaceId, PlaceDamage>,
    pub burning: BTreeMap<PlaceId, BurningPlace>,
    pub prices: BTreeMap<Good, PriceShock>,
    pub displaced: BTreeMap<PersonId, Displaced>,
    /// People who fled their own burning home (a flight from another place is not kept).
    pub fled: BTreeMap<PersonId, Displaced>,
    /// Deepest flood applied on `flood_day`.
    pub flood_m: f64,
    pub flood_day: Option<WorldDay>,
}

impl HazardLedger {
    pub fn new() -> HazardLedger {
        HazardLedger::default()
    }
}

/// Grain price factor of a drought loss: (1 - min(.95, loss))^(1/eps). The elasticity is finite and
/// negative, as `HazardParams::from_config` checks; the rule of the config (`HazardsConfig::validate`)
/// also keeps it at or below -0.01, so the price at `MAX_PRICE_LOSS` is finite.
pub fn drought_price_factor(loss: f64, elasticity: f64) -> f64 {
    debug_assert!(elasticity.is_finite() && elasticity < 0.0, "grain demand elasticity {elasticity}");
    powf(1.0 - loss.clamp(0.0, MAX_PRICE_LOSS), 1.0 / elasticity)
}

/// Deterministic place-level effects of one event.
#[derive(Clone, Debug, Default)]
struct Impact {
    hit: BTreeSet<PlaceId>,
    collapsed: BTreeSet<PlaceId>,
    burning: BTreeSet<PlaceId>,
    /// Collapse share of the event for the building of every place of the graph (`collapse_share_of`).
    share: BTreeMap<PlaceId, f64>,
}

fn sorted_places(ctx_places: &[PlaceInfo]) -> Vec<PlaceInfo> {
    let mut v = ctx_places.to_vec();
    v.sort_by_key(|p| p.id);
    v.dedup_by_key(|p| p.id);
    v
}

/// The `n` draws of a slide over all places, indoor and outdoor, repeated hits merged (s10 3.10).
fn pick_places(ev: &HazardEvent, places: &[PlaceInfo], n: u32, dice: &DiceSource) -> BTreeSet<PlaceId> {
    let mut out = BTreeSet::new();
    if places.is_empty() {
        return out;
    }
    for k in 0..n {
        let u = u01(dice, (ev.id.as_str(), "place", k));
        let i = ((u * places.len() as f64).floor() as usize).min(places.len() - 1);
        out.insert(places[i].id);
    }
    out
}

/// Collapse share of an event for a building of a class and roof (s10 9.8). The event carries the
/// share of light timber (walls and roof); another class is computed from the
/// event's intensity, ash load or gust. The intensity shift of a class never moves the floor of the
/// curve: shaking in which the unshifted curve has no collapse (below MMI VI, s10 3.6) brings down no
/// building of any class. `g` is the site's surface gravity (ash load).
fn collapse_share_of(ev: &HazardEvent, class: BuildingClass, roof: RoofClass, g: f64, params: &HazardParams) -> f64 {
    match &ev.data {
        HazardKind::Quake { collapse, .. } if class == BuildingClass::Timber => *collapse,
        HazardKind::Quake { mmi, .. } if collapse_share(*mmi) <= 0.0 => 0.0,
        HazardKind::Quake { mmi, .. } => round_to(collapse_share(mmi + class.mmi_shift()), 4),
        HazardKind::Eruption { collapse, .. } if roof == RoofClass::Timber => *collapse,
        HazardKind::Eruption { ash_m, wet, .. } => round_to(ash_collapse_share(*ash_m, g, *wet, roof), 4),
        HazardKind::Storm { level, gust_ms, .. } => match params.wind {
            WindFragility::Legacy => wind_collapse_legacy(*level),
            WindFragility::Lognormal => {
                let (median, beta) = class.wind_curve();
                wind_fragility(*gust_ms, median, beta)
            }
        },
        _ => 0.0,
    }
}

/// \[NEW\] (s10 9.4 calibration) The place a lightning roof strike lands on, if any. The roll of
/// each thunder hour (`step_day`) is for a strike on any roof of the settlement disc (`settle_km`), while the
/// graph holds only the modelled buildings (indoor places grouped by `home`). Building `i` of
/// the sorted buildings is hit when `u01(eid,"place",0)` falls in `[i q, (i + 1) q)` with
/// `q = min(ROOF_COLLECT_KM2 / disc, 1 / n)`; a uniform above `n q` lands on an unmodelled roof.
/// So below the `1 / n` cap, and while a strike in one hour is unlikely (the roll is
/// `1 - exp(-flash * disc * LCC_SHARE)`, at most one strike an hour), a modelled building burns at
/// about `flash * ROOF_COLLECT_KM2 * LCC_SHARE` whatever the disc; a disc no larger than its
/// modelled buildings keeps the old pick over the indoor places.
fn roof_strike(ev: &HazardEvent, places: &[PlaceInfo], settle_km: f64, dice: &DiceSource) -> BTreeSet<PlaceId> {
    let mut out = BTreeSet::new();
    let mut bldgs: BTreeMap<PlaceId, Vec<PlaceId>> = BTreeMap::new();
    for p in places.iter().filter(|p| p.indoor) {
        bldgs.entry(p.home.unwrap_or(p.id)).or_default().push(p.id);
    }
    let n = bldgs.len();
    if n == 0 {
        return out;
    }
    let disc = PI * settle_km * settle_km;
    let q = if disc.is_finite() && disc > 0.0 { (ROOF_COLLECT_KM2 / disc).min(1.0 / n as f64) } else { 1.0 / n as f64 };
    let u = u01(dice, (ev.id.as_str(), "place", 0u32));
    let i = (u / q).floor();
    if !(i < n as f64) {
        return out;
    }
    let Some(rooms) = bldgs.values().nth(i as usize) else { return out };
    let k = if rooms.len() > 1 { ((u01(dice, (ev.id.as_str(), "room")) * rooms.len() as f64).floor() as usize).min(rooms.len() - 1) } else { 0 };
    out.insert(rooms[k]);
    out
}

/// Events that hit a number of places and leave the rest of the settlement untouched.
fn is_slide(k: &HazardKind) -> bool {
    matches!(k, HazardKind::Landslide { .. } | HazardKind::Mudflow { .. } | HazardKind::Avalanche { .. })
}

fn impact_of(ev: &HazardEvent, places: &[PlaceInfo], settle_km: f64, g: f64, dice: &DiceSource, params: &HazardParams, burning_now: &BTreeMap<PlaceId, BurningPlace>) -> Impact {
    let mut im = Impact::default();
    match &ev.data {
        HazardKind::Landslide { n, .. } | HazardKind::Mudflow { n, .. } | HazardKind::Avalanche { n, .. } => im.hit = pick_places(ev, places, *n, dice),
        HazardKind::LightningFire { .. } => im.hit = roof_strike(ev, places, settle_km, dice),
        HazardKind::HouseFire { place } => {
            im.hit.insert(*place);
        }
        _ => {}
    }
    let slide = is_slide(&ev.data);
    for p in places {
        let share = collapse_share_of(ev, p.class, p.roof, g, params);
        im.share.insert(p.id, share);
        let c = if slide { im.hit.contains(&p.id) } else { share > 0.0 && u01(dice, (ev.id.as_str(), p.id, "col")) < share };
        if p.indoor && c {
            im.collapsed.insert(p.id);
        }
    }
    match &ev.data {
        HazardKind::LightningFire { .. } | HazardKind::HouseFire { .. } => im.burning = im.hit.clone(),
        HazardKind::WildfireReach { bldg_p, .. } => {
            for p in places {
                let burns = if p.indoor { u01(dice, (ev.id.as_str(), p.id, "ember")) < *bldg_p * p.class.ember_factor() } else { p.ground_burns };
                if burns {
                    im.burning.insert(p.id);
                }
            }
        }
        _ => {}
    }
    // A place still on fire when the front arrives burns on; a burnt-out row (its fire ended
    // before this event) is not a burning place.
    for (p, b) in burning_now {
        if matches!(ev.data, HazardKind::WildfireReach { .. }) && b.burning_at(ev.start) && places.iter().any(|q| q.id == *p) {
            im.burning.insert(*p);
        }
    }
    im
}

fn damage_level(ev: &HazardEvent, p: &PlaceInfo, im: &Impact, site: &Site) -> u8 {
    if im.collapsed.contains(&p.id) {
        return 4;
    }
    match &ev.data {
        HazardKind::Quake { level, .. } | HazardKind::Storm { level, .. } if p.indoor => (*level).min(3),
        HazardKind::Flood { depth_m, .. } => {
            if *depth_m <= 0.0 {
                0
            } else if *depth_m < 0.5 {
                1
            } else if *depth_m < 2.0 {
                2
            } else {
                3
            }
        }
        HazardKind::Tsunami { wave_m, .. } => {
            if *wave_m > site.elev_m {
                4
            } else {
                0
            }
        }
        HazardKind::Eruption { ash_m, .. } if p.indoor && *ash_m >= 0.01 => 1,
        HazardKind::Landslide { .. } | HazardKind::Mudflow { .. } | HazardKind::Avalanche { .. } if im.hit.contains(&p.id) => 4,
        HazardKind::WildfireReach { .. } if im.burning.contains(&p.id) => {
            if p.indoor {
                4
            } else {
                2
            }
        }
        _ => 0,
    }
}

fn body_of(height_m: f64, mass_kg: f64) -> Option<Body> {
    let mut b = Body::reference(30.0).ok()?;
    if height_m.is_finite() && height_m > 0.0 {
        b.height_m = height_m;
    }
    if mass_kg.is_finite() && mass_kg > 0.0 {
        b.mass_kg = mass_kg;
    }
    Some(b)
}

fn part_roll(dice: &DiceSource, eid: &str, who: PersonId) -> u8 {
    (1.0 + (u01(dice, (eid, who, "part")) * 100.0).floor()).min(100.0) as u8
}

fn crush_wound(dice: &DiceSource, eid: &str, who: PersonId, body: &Body) -> WoundSpec {
    let part = pick_part(body, part_roll(dice, eid, who));
    WoundSpec { id: None, part: Some(part), kind: WoundKind::Crush, severity: CRUSH_SEVERITY, bleed_ml_min: wound_bleed_ml_min(CRUSH_SEVERITY, DamageKind::Blunt, part), dirty_water: false }
}

/// [NEW] Knock-down fall from centre-of-mass height onto wood (indoors) or soil (outdoors).
fn fall_wound(dice: &DiceSource, eid: &str, who: PersonId, body: &Body, indoor: bool) -> Option<WoundSpec> {
    let part = pick_part(body, part_roll(dice, eid, who));
    let energy = body.mass_kg * G0 * COM_PER_HEIGHT * body.height_m * BLUNT_TRANSFER;
    let density = if indoor { FLOOR_WOOD } else { FLOOR_SOIL };
    let sev = grade(injury_ratio(energy, part, DamageKind::Blunt, density, body.mass_kg)).min(FALL_MAX_SEVERITY);
    (sev > 0).then(|| WoundSpec { id: None, part: Some(part), kind: WoundKind::Blunt, severity: sev, bleed_ml_min: wound_bleed_ml_min(sev, DamageKind::Blunt, part), dirty_water: false })
}

/// Harm of one event to one person.
#[allow(clippy::too_many_arguments)]
fn harm(ev: &HazardEvent, im: &Impact, who: PersonId, place: Option<&PlaceInfo>, height_m: f64, mass_kg: f64, dice: &DiceSource, params: &HazardParams) -> HarmOutcome {
    let Some(body) = body_of(height_m, mass_kg) else { return HarmOutcome::None };
    let eid = ev.id.as_str();
    let u = u01(dice, (eid, who, "harm"));
    let indoor = place.is_some_and(|p| p.indoor);
    let pid = place.map(|p| p.id);
    // A pyroclastic flow kills everyone it reaches, before the roof matters: a roof that fell under
    // the ash is no shelter from it.
    if matches!(ev.data, HazardKind::Eruption { pyro: true, .. }) {
        return HarmOutcome::Death(DeathCause::PyroclasticFlow);
    }
    if pid.is_some_and(|p| im.collapsed.contains(&p)) {
        if u < COLLAPSE_LETHALITY {
            return HarmOutcome::Death(DeathCause::CrushedInCollapse);
        }
        if u < COLLAPSE_LETHALITY * (1.0 + INJURED_PER_DEATH) {
            return HarmOutcome::Wounds(vec![crush_wound(dice, eid, who, &body)]);
        }
        return fall_wound(dice, eid, who, &body, indoor).map_or(HarmOutcome::None, |w| HarmOutcome::Wounds(vec![w]));
    }
    match &ev.data {
        HazardKind::Quake { mmi, .. } if *mmi >= KNOCKDOWN_MMI => fall_wound(dice, eid, who, &body, indoor).map_or(HarmOutcome::None, |w| HarmOutcome::Wounds(vec![w])),
        HazardKind::Storm { trees, cover, .. } if !indoor && u < trees * cover => HarmOutcome::Wounds(vec![crush_wound(dice, eid, who, &body)]),
        HazardKind::Flood { depth_m, fast, .. } if u < drown_share(*depth_m, *fast) => HarmOutcome::Death(DeathCause::Drowned),
        HazardKind::Tsunami { death, .. } if u < *death => HarmOutcome::Death(DeathCause::SweptByWave),
        HazardKind::Landslide { .. } | HazardKind::Mudflow { .. } | HazardKind::Avalanche { .. } if !indoor && pid.is_some_and(|p| im.hit.contains(&p)) => {
            if u < params.burial_death {
                HarmOutcome::Death(DeathCause::Buried)
            } else {
                HarmOutcome::Wounds(vec![crush_wound(dice, eid, who, &body)])
            }
        }
        HazardKind::Thunder { ng, .. } if !indoor && u < ng * strike_area_km2(body.height_m) => {
            if u01(dice, (eid, who, "strike")) < STRIKE_DEATH {
                HarmOutcome::Death(DeathCause::Lightning)
            } else {
                HarmOutcome::Wounds(vec![WoundSpec { id: None, part: None, kind: WoundKind::Burn, severity: STRIKE_BURN_SEVERITY, bleed_ml_min: 0.0, dirty_water: false }])
            }
        }
        HazardKind::WildfireReach { .. } if pid.is_some_and(|p| im.burning.contains(&p)) => HarmOutcome::Fled,
        _ => HarmOutcome::None,
    }
}

/// Expected lethality of an event for a person: the fear intensity of the daily pass and of a scene.
/// Outdoor slides use the same `params.burial_death` as the harm roll (s10 3.10). `collapse` is the
/// collapse share of the person's building for this event (its class, s10 9.8). Only two events read
/// it, both in a place that stands: a quake for a person indoors and an eruption for everyone; a
/// storm never does (s10 3.10). In a collapsed place the figure is the collapse lethality, or the
/// eruption's own death share if that is higher (a pyroclastic flow).
pub fn expected_lethality(ev: &HazardEvent, indoor: bool, collapsed: bool, collapse: f64, height_m: f64, params: &HazardParams) -> f64 {
    if collapsed {
        return match &ev.data {
            HazardKind::Eruption { death, .. } => death.max(COLLAPSE_LETHALITY),
            _ => COLLAPSE_LETHALITY,
        };
    }
    match &ev.data {
        HazardKind::Tsunami { death, .. } => *death,
        HazardKind::Eruption { death, .. } => (death + COLLAPSE_LETHALITY * collapse).min(1.0),
        HazardKind::Quake { .. } if indoor => COLLAPSE_LETHALITY * collapse,
        HazardKind::Storm { trees, cover, .. } if !indoor => trees * cover,
        HazardKind::Landslide { .. } | HazardKind::Mudflow { .. } | HazardKind::Avalanche { .. } => {
            if indoor {
                COLLAPSE_LETHALITY
            } else {
                params.burial_death
            }
        }
        HazardKind::Flood { depth_m, fast, .. } => drown_share(*depth_m, *fast),
        HazardKind::Thunder { ng, .. } if !indoor => ng * strike_area_km2(height_m) * STRIKE_DEATH,
        _ => 0.0,
    }
}

fn effects_of(out: &mut Vec<WorldEffect>, who: &PersonInfo, place: Option<&PlaceInfo>, o: HarmOutcome, ev: &HazardEvent, fresh: bool, ledger: &mut HazardLedger) {
    let eid = ev.id.as_str();
    match o {
        HarmOutcome::None => {}
        HarmOutcome::Wounds(ws) => {
            for w in ws {
                out.push(WorldEffect::Wound { event: eid.into(), person: who.id, wound: w, fresh });
            }
        }
        HarmOutcome::Death(c) => out.push(WorldEffect::Death { event: eid.into(), person: who.id, cause: c }),
        HarmOutcome::Fled => {
            let displaced = who
                .home
                .filter(|h| place.is_some_and(|p| p.is_room_of(*h)))
                .map(|home| Displaced { day: ev.day, cause: ev.data.cause(), home: Some(home) });
            // The flight from the home is told once per person and home, as for `Displaced`: the row
            // keeps the last home they fled from, so whoever was rehomed since can be driven out again.
            // A flight from elsewhere is told for every fire.
            let known = displaced.is_some_and(|d| ledger.fled.get(&who.id).is_some_and(|x| x.home == d.home));
            if !known {
                if let Some(d) = displaced {
                    ledger.fled.insert(who.id, d);
                }
                out.push(WorldEffect::Fled { event: eid.into(), person: who.id, displaced });
            }
        }
    }
}

/// Threat of an event to a person at `place`, for the daily pass (`WorldEffect::Threat`) and for a
/// scene (`SceneActor.threat`): the expected lethality there, at least the home-fire death share
/// where the event set the place burning. A slide reaches only the places it hit (as in `harm`);
/// `expected_lethality` is the figure of a place in its path. The hit places are drawn over the graph
/// `im` was made from, so a scene agrees with the daily pass on them only when it is given the
/// settlement's graph (see `scene_resolve`). `place` is a place of that graph; a person without one is
/// under no roof, so the collapse term is 0 for them and only the event's own death share counts.
fn threat_at(ev: &HazardEvent, im: &Impact, place: Option<&PlaceInfo>, height_m: f64, params: &HazardParams) -> f64 {
    let at = |set: &BTreeSet<PlaceId>| place.is_some_and(|p| set.contains(&p.id));
    if is_slide(&ev.data) && !at(&im.hit) {
        return 0.0;
    }
    let share = place.map_or(0.0, |p| im.share[&p.id]);
    let fire = if at(&im.burning) { HOME_FIRE_DEATH_SHARE } else { 0.0 };
    expected_lethality(ev, place.is_some_and(|p| p.indoor), at(&im.collapsed), share, height_m, params).max(fire)
}

/// \[NEW\] Where a person is at the minute an event reaches the settlement (`daily_at`).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum PersonSpot {
    /// In a place of the settlement.
    In(PlaceId),
    /// In no place of it, under the open sky.
    Open,
    /// Not in the settlement: its events do not reach him.
    Away,
}

/// Where each person is at a ledger minute.
pub type Stands<'a> = &'a dyn Fn(&PersonInfo, AbsMinute) -> PersonSpot;

/// Apply one due event to the people where they are when it starts (`stands`). `day_start` is the first
/// minute of the day being settled: an event that started before it (a catch-up) harms as usual but
/// frightens nobody now.
fn apply(ledger: &mut HazardLedger, ctx: &SettlementCtx, stands: Stands<'_>, ev: &HazardEvent, day_start: AbsMinute, out: &mut Vec<WorldEffect>) {
    // the start, not `ev.day`: a tsunami can arrive on the day after its quake
    let fresh = ev.start >= day_start;
    let eid = ev.id.clone();
    let cause = ev.data.cause();
    match &ev.data {
        HazardKind::Drought { loss, .. } => {
            let shock = PriceShock { good: Good::Grain, factor: drought_price_factor(*loss, ctx.params.grain_elasticity), since: ev.day };
            ledger.prices.insert(Good::Grain, shock);
            out.push(WorldEffect::PriceShock { shock });
            return;
        }
        HazardKind::DroughtEnd { .. } => {
            if ledger.prices.remove(&Good::Grain).is_some() {
                out.push(WorldEffect::PriceShockEnded { good: Good::Grain });
            }
            return;
        }
        HazardKind::Wildfire { .. } | HazardKind::VolcanoSigns { .. } => {
            out.push(WorldEffect::Rumour { event: eid, cause, strength: None });
            return;
        }
        _ if !ev.near => {
            out.push(WorldEffect::Rumour { event: eid, cause, strength: None });
            return;
        }
        HazardKind::Flood { depth_m, onset, .. } => {
            let prev = if ledger.flood_day == Some(ev.day - 1) || ledger.flood_day == Some(ev.day) { ledger.flood_m } else { 0.0 };
            let d = *depth_m;
            if ledger.flood_day != Some(ev.day) {
                ledger.flood_m = 0.0;
            }
            ledger.flood_day = Some(ev.day);
            ledger.flood_m = ledger.flood_m.max(d);
            if !(d > prev || *onset) {
                return;
            }
        }
        _ => {}
    }
    // Thunder is weather. It is told only when it struck somebody (after the harm, below).
    let rumour = WorldEffect::Rumour { event: eid.clone(), cause, strength: strength_of(&ev.data) };
    let told_if_struck = matches!(ev.data, HazardKind::Thunder { .. });
    if !told_if_struck {
        out.push(rumour.clone());
    }
    let mut struck = false;
    let places = sorted_places(ctx.places);
    let im = impact_of(ev, &places, ctx.settle_km, ctx.site.g_m_s2, ctx.dice, ctx.params, &ledger.burning);
    for p in &places {
        let lvl = damage_level(ev, p, &im, ctx.site);
        if lvl > 0 {
            let d = PlaceDamage { level: lvl, cause, day: ev.day };
            let better = ledger.damage.get(&p.id).is_none_or(|o| lvl > o.level);
            if better {
                ledger.damage.insert(p.id, d);
                out.push(WorldEffect::PlaceDamaged { event: eid.clone(), place: p.id, damage: d });
            }
        }
        if im.burning.contains(&p.id) && !ledger.burning.get(&p.id).is_some_and(|b| b.burning_at(ev.start)) {
            // Open ground burns with the front's own fuel and moisture (w2 3.6), a building as timber.
            let (fuel, moisture_pct) = match &ev.data {
                HazardKind::WildfireReach { fuel, moisture, .. } if !p.indoor => (*fuel, *moisture),
                _ => (Fuel::Timber, ledger.state.fuel_m(Fuel::Timber)),
            };
            let b = BurningPlace { fuel, area_m2: None, moisture_pct, day: ev.day, until: ev.end() };
            ledger.burning.insert(p.id, b);
            out.push(WorldEffect::PlaceBurning { event: eid.clone(), place: p.id, burning: b });
        }
    }
    let mut people = ctx.people.to_vec();
    people.sort_by_key(|p| p.id);
    let done = ledger.applied.entry(eid.clone()).or_default().clone();
    for who in people.iter().filter(|p| p.alive && !p.in_scene && !done.contains(&p.id)) {
        let place = match stands(who, ev.start) {
            PersonSpot::In(id) => places.iter().find(|p| p.id == id),
            PersonSpot::Open => None,
            PersonSpot::Away => continue,
        };
        let o = harm(ev, &im, who.id, place, who.height_m, who.mass_kg, ctx.dice, ctx.params);
        struck |= o != HarmOutcome::None;
        ledger.applied.entry(eid.clone()).or_default().insert(who.id);
        if fresh && !matches!(o, HarmOutcome::Death(_)) {
            let lethality = threat_at(ev, &im, place, who.height_m, ctx.params);
            if lethality > 0.0 {
                out.push(WorldEffect::Threat { event: eid.clone(), person: who.id, lethality });
            }
        }
        effects_of(out, who, place, o, ev, fresh, ledger);
    }
    if told_if_struck && struck {
        out.push(rumour);
    }
    // Displacement: the home (or a room of it) lost (`DISPLACE_LEVEL`) on this event's day, wherever the
    // person is, once per person and home. Lighter damage of the home place does not hide a wrecked
    // room. The row of a person keeps the last home they lost: whoever was rehomed since can lose the
    // new one.
    for who in people.iter().filter(|p| p.alive) {
        let Some(home) = who.home else { continue };
        let wrecked = |id: PlaceId| ledger.damage.get(&id).copied().filter(|d| d.level >= DISPLACE_LEVEL && d.day == ev.day);
        let d = wrecked(home).or_else(|| places.iter().filter(|p| p.is_room_of(home)).filter_map(|p| wrecked(p.id)).max_by_key(|d| d.level));
        if let Some(d) = d {
            let known = ledger.displaced.get(&who.id).is_some_and(|x| x.home == Some(home));
            if !known {
                let x = Displaced { day: ev.day, cause: d.cause, home: Some(home) };
                ledger.displaced.insert(who.id, x);
                out.push(WorldEffect::Displaced { event: eid.clone(), person: who.id, displaced: x });
            }
        }
    }
}

/// Step the settlement up to `day` and apply due consequences to people who stay where
/// `PersonInfo.place` has them (None = in the open).
pub fn daily(ledger: &mut HazardLedger, ctx: &SettlementCtx, day: WorldDay) -> Vec<WorldEffect> {
    daily_at(ledger, ctx, day, &|who, _| who.place.map_or(PersonSpot::Open, PersonSpot::In))
}

/// \[NEW\] `daily` for people who move: each event meets them where `stands` has them at its start
/// (DECISIONS 65).
pub fn daily_at(ledger: &mut HazardLedger, ctx: &SettlementCtx, day: WorldDay, stands: Stands<'_>) -> Vec<WorldEffect> {
    let mut out = Vec::new();
    let day_min = ctx.day_min.max(1);
    let first = match ledger.state.day {
        None => day,
        Some(last) if last >= day => day + 1,
        Some(last) => last + 1,
    };
    let mut start = first;
    if day - first + 1 > ctx.params.catch_up_days {
        start = day - ctx.params.catch_up_days + 1;
        out.push(WorldEffect::Gap { from: first, to: start - 1 });
        // the skipped days may have brought snow
        ledger.state.snow_unseen_mm = None;
    }
    for d in start..=day {
        let hours = ctx.weather.hours(d);
        let month = ctx.weather.month(d);
        let mut evs = step_day(&mut ledger.state, ctx.site, ctx.tables, &hours, &month, d, day_min, ctx.settle_km, ctx.dice, ctx.params);
        if hours.is_empty() {
            ledger.state.day = Some(d);
            // a day nobody read may have brought snow
            ledger.state.snow_unseen_mm = None;
        }
        let temps: Vec<f64> = hours.iter().map(|h| h.temp_c).collect();
        let sun: Vec<f64> = hours.iter().map(|h| h.sun_elevation_deg).collect();
        let p = house_fire_p_day(ctx.tech, &temps, dark_awake_hours(&sun), COOK_HOURS);
        evs.extend(house_fires(d, ctx.hearths, p, day_min, ctx.dice));
        for e in evs {
            if ledger.events.iter().all(|x| x.id != e.id) {
                out.push(WorldEffect::Event { event: e.clone() });
                ledger.events.push(e);
            }
        }
    }
    // apply due (s10 3.10: every event once after the clock passes its start). This runs before the
    // prune so the older days of a catch-up are applied too, not only the last `ledger_days`.
    let now = (day + 1) * day_min;
    let mut due: Vec<HazardEvent> = ledger.events.iter().filter(|e| e.start < now && !ledger.done.contains(&e.id)).cloned().collect();
    due.sort_by(|a, b| a.start.cmp(&b.start).then(a.id.cmp(&b.id)));
    for e in due {
        apply(ledger, ctx, stands, &e, day * day_min, &mut out);
        ledger.done.insert(e.id.clone());
    }
    // prune: only after applying, so every pruned event is already in `done`.
    let keep_from = day - ctx.params.ledger_days;
    let gone: Vec<String> = ledger.events.iter().filter(|e| e.day < keep_from).map(|e| e.id.clone()).collect();
    ledger.events.retain(|e| e.day >= keep_from);
    for g in gone {
        ledger.done.remove(&g);
        ledger.applied.remove(&g);
    }
    // `burning` lists places on fire: a fire that is out by the end of the day is dropped (so a
    // later strike, house fire or front can set the place burning again).
    ledger.burning.retain(|_, b| b.burning_at(now));
    out
}

/// Events overlapping [m0, m1): start < m1 && start + dur >= m0.
pub fn events_between(ledger: &HazardLedger, m0: AbsMinute, m1: AbsMinute) -> Vec<&HazardEvent> {
    let mut v: Vec<&HazardEvent> = ledger.events.iter().filter(|e| e.start < m1 && e.end() >= m0).collect();
    v.sort_by(|a, b| a.start.cmp(&b.start).then(a.id.cmp(&b.id)));
    v
}

pub fn damage_of(ledger: &HazardLedger, place: PlaceId) -> Option<PlaceDamage> {
    ledger.damage.get(&place).copied()
}

/// Places on fire at ledger minute `at` (spec-body-env:SPEC5-02): a row whose fire is already out
/// is not listed, even on the day it ended (before `daily` drops it).
pub fn place_fires(ledger: &HazardLedger, at: AbsMinute) -> BTreeMap<PlaceId, BurningPlace> {
    ledger.burning.iter().filter(|(_, b)| b.burning_at(at)).map(|(p, b)| (*p, *b)).collect()
}

/// Whether `place` is on fire at ledger minute `at`.
pub fn burning_at(ledger: &HazardLedger, place: PlaceId, at: AbsMinute) -> bool {
    ledger.burning.get(&place).is_some_and(|b| b.burning_at(at))
}

pub fn price_factor(ledger: &HazardLedger, good: Good) -> f64 {
    ledger.prices.get(&good).map_or(1.0, |s| s.factor)
}

/// A scene actor exposed to hazards.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct SceneActor {
    pub person: PersonId,
    pub place: Option<PlaceId>,
    pub height_m: f64,
    pub mass_kg: f64,
    pub alive: bool,
    /// Highest threat seen in the window, by the rule of the daily pass (output; fear intensity).
    pub threat: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SceneHazardEffect {
    pub event: String,
    pub person: PersonId,
    pub minute: AbsMinute,
    pub outcome: HarmOutcome,
}

/// Apply hazards starting inside the scene window [m0, m1) to scene actors, once per actor per event.
/// `ctx.places` should be the graph of the daily pass, plus the scene place when it is not in it: the
/// places a slide hits and the roof a lightning strike lands on are drawn over that graph. With the
/// scene place alone every slide hits it, whatever the daily pass drew.
pub fn scene_resolve(ledger: &mut HazardLedger, ctx: &SettlementCtx, window: (AbsMinute, AbsMinute), actors: &mut [SceneActor]) -> Vec<SceneHazardEffect> {
    let places = sorted_places(ctx.places);
    let evs: Vec<HazardEvent> = events_between(ledger, window.0, window.1).into_iter().cloned().collect();
    let mut out = Vec::new();
    for ev in evs {
        if !ev.near || matches!(ev.data, HazardKind::Drought { .. } | HazardKind::DroughtEnd { .. } | HazardKind::Wildfire { .. } | HazardKind::VolcanoSigns { .. }) {
            continue;
        }
        let im = impact_of(&ev, &places, ctx.settle_km, ctx.site.g_m_s2, ctx.dice, ctx.params, &ledger.burning);
        for a in actors.iter_mut().filter(|a| a.alive) {
            let place = a.place.and_then(|id| places.iter().find(|p| p.id == id));
            a.threat = a.threat.max(threat_at(&ev, &im, place, a.height_m, ctx.params));
            if ev.start < window.0 || ledger.applied.get(&ev.id).is_some_and(|s| s.contains(&a.person)) {
                continue;
            }
            let o = harm(&ev, &im, a.person, place, a.height_m, a.mass_kg, ctx.dice, ctx.params);
            ledger.applied.entry(ev.id.clone()).or_default().insert(a.person);
            if matches!(o, HarmOutcome::Death(_)) {
                a.alive = false;
            }
            out.push(SceneHazardEffect { event: ev.id.clone(), person: a.person, minute: ev.start, outcome: o });
        }
    }
    out
}

#[cfg(test)]
mod threat_tests {
    use super::*;
    use we_checks::DiceScope;
    use we_core::id::WorldSeed;
    use we_planet::Biome;

    /// Calm, mild, dry weather every day: the stepper itself brings no event.
    struct Calm;

    impl WeatherSource for Calm {
        fn hours(&self, _day: WorldDay) -> Vec<HazardHour> {
            vec![HazardHour::calm(15.0, 60.0); 24]
        }
        fn month(&self, _day: WorldDay) -> MonthClimate {
            MonthClimate::default()
        }
    }

    const FIELD: PlaceId = PlaceId(1);
    /// A resident without a home place.
    const HOMELESS: PersonId = PersonId(999);

    /// `homes` one-room houses with two people each, a field with three people, one person nowhere.
    fn village(homes: u64) -> (Vec<PlaceInfo>, Vec<PersonInfo>) {
        let person = |id: PersonId, place: Option<PlaceId>| PersonInfo { id, place, home: place.filter(|p| *p != FIELD), height_m: 1.7, mass_kg: 70.0, alive: true, in_scene: false };
        let mut places = vec![PlaceInfo { id: FIELD, indoor: false, home: None, ground_burns: true, class: BuildingClass::Timber, roof: RoofClass::Timber }];
        let mut people = vec![person(HOMELESS, None)];
        people.extend((0..3).map(|k| person(PersonId(k), Some(FIELD))));
        for h in 0..homes {
            let home = PlaceId(100 + h);
            places.push(PlaceInfo { id: home, indoor: true, home: Some(home), ground_burns: false, class: BuildingClass::Timber, roof: RoofClass::Timber });
            people.extend((0..2).map(|k| person(PersonId(1000 + 10 * h + k), Some(home))));
        }
        (places, people)
    }

    fn dice() -> DiceSource {
        DiceSource::new(WorldSeed(4), DiceScope::Hazard)
    }

    /// Effects of settling `day` with the ledger last stepped on `seen` and one injected event.
    fn settle(places: &[PlaceInfo], people: &[PersonInfo], seen: WorldDay, day: WorldDay, ev: &HazardEvent) -> Vec<WorldEffect> {
        settle_on(&Site::flat(Biome::Grassland), places, people, seen, day, ev)
    }

    /// `settle` on a given site.
    fn settle_on(site: &Site, places: &[PlaceInfo], people: &[PersonInfo], seen: WorldDay, day: WorldDay, ev: &HazardEvent) -> Vec<WorldEffect> {
        let tables = HazardTables { year_days: 365.25, ..HazardTables::default() };
        let dice = dice();
        let params = HazardParams::default();
        let ctx = SettlementCtx { site, tables: &tables, weather: &Calm, day_min: 1440, settle_km: 1.0, tech: TechTier::Iron, places, people, hearths: &[], dice: &dice, params: &params };
        let mut l = HazardLedger::new();
        l.state.day = Some(seen);
        l.events.push(ev.clone());
        daily(&mut l, &ctx, day)
    }

    fn event(id: String, day: WorldDay, minute: i64, data: HazardKind) -> HazardEvent {
        HazardEvent { id, day, minute, dur_min: 5, near: true, start: day * 1440 + minute, data }
    }

    fn threats(fx: &[WorldEffect], ev: &HazardEvent) -> BTreeMap<PersonId, f64> {
        fx.iter().filter_map(|e| if let WorldEffect::Threat { event, person, lethality } = e { (*event == ev.id).then_some((*person, *lethality)) } else { None }).collect()
    }

    fn dead(fx: &[WorldEffect], ev: &HazardEvent) -> BTreeSet<PersonId> {
        fx.iter().filter_map(|e| if let WorldEffect::Death { event, person, .. } = e { (*event == ev.id).then_some(*person) } else { None }).collect()
    }

    /// Review fix (spec-mind-perc:F4): a slide threatens the survivors of the places it hit and
    /// nobody else, least of all a resident with no place.
    #[test]
    fn a_slide_threatens_only_the_places_it_hit() {
        let (places, people) = village(4);
        let (mut houses, mut fields) = (0, 0);
        for k in 0..60 {
            let data = match k % 3 {
                0 => HazardKind::Avalanche { n: 1, roll: 0.5 },
                1 => HazardKind::Landslide { n: 1, roll: 0.5 },
                _ => HazardKind::Mudflow { n: 1, roll: 0.5 },
            };
            let ev = event(format!("slide.{k}"), 3, 600, data);
            let fx = settle(&places, &people, 2, 3, &ev);
            let hit: Vec<PlaceId> = fx.iter().filter_map(|e| if let WorldEffect::PlaceDamaged { event, place, .. } = e { (*event == ev.id).then_some(*place) } else { None }).collect();
            assert_eq!(hit.len(), 1, "n = 1 hits one place: {hit:?}");
            let lethality = if hit[0] == FIELD { crate::physics::BURIAL_DEATH } else { COLLAPSE_LETHALITY };
            let dead = dead(&fx, &ev);
            let want: BTreeMap<PersonId, f64> = people.iter().filter(|p| p.place == Some(hit[0]) && !dead.contains(&p.id)).map(|p| (p.id, lethality)).collect();
            assert_eq!(threats(&fx, &ev), want, "{} hit {hit:?}", ev.id);
            if hit[0] == FIELD {
                fields += 1;
            } else {
                houses += 1;
            }
        }
        assert!(houses > 0 && fields > 0, "{houses} houses and {fields} fields hit");
    }

    /// Review fix (spec-mind-perc:F4): the catch-up after a long skip applies the harm of an old
    /// event but brings no fear of it; an event that strikes on the settled day does, also one
    /// whose `day` is the day before (a tsunami arriving after midnight).
    #[test]
    fn a_catch_up_brings_no_fear_of_old_events() {
        let (places, people) = village(30);
        let quake = |day: WorldDay| event(format!("quake.d{day}.main"), day, 600, HazardKind::Quake { mw: 7.5, dist_km: 5.0, mmi: 10.0, collapse: 1.0, main: true, level: 4 });
        let wounds = |fx: &[WorldEffect], ev: &HazardEvent| -> Vec<bool> { fx.iter().filter_map(|e| if let WorldEffect::Wound { event, fresh, .. } = e { (*event == ev.id).then_some(*fresh) } else { None }).collect() };

        let old = quake(5);
        let fx = settle(&places, &people, 4, 205, &old);
        assert!(fx.iter().any(|e| matches!(e, WorldEffect::PlaceDamaged { event, damage, .. } if *event == old.id && damage.level == 4)), "the old quake still brings the houses down");
        let w = wounds(&fx, &old);
        assert!(!w.is_empty() && w.iter().all(|fresh| !fresh), "{w:?}");
        assert_eq!(threats(&fx, &old), BTreeMap::new());

        let today = quake(205);
        let fx = settle(&places, &people, 4, 205, &today);
        let w = wounds(&fx, &today);
        assert!(!w.is_empty() && w.iter().all(|fresh| *fresh), "{w:?}");
        assert!(threats(&fx, &today).len() > 30, "{:?}", threats(&fx, &today));

        // quake at 23:20 on day 204, the wave arrives 60 minutes later, on day 205
        let wave = event("tsunami.d204.main".into(), 204, 1460, HazardKind::Tsunami { wave_m: 3.0, death: 0.5, mw: 8.5 });
        let fx = settle(&places, &people, 204, 205, &wave);
        assert_eq!(threats(&fx, &wave).len() + dead(&fx, &wave).len(), people.len());
        assert!(!threats(&fx, &wave).is_empty());
    }

    /// Places an event brought down (level-4 damage).
    fn down(fx: &[WorldEffect], ev: &HazardEvent) -> BTreeSet<PlaceId> {
        fx.iter().filter_map(|e| if let WorldEffect::PlaceDamaged { event, place, damage } = e { (*event == ev.id && damage.level == 4).then_some(*place) } else { None }).collect()
    }

    /// Indoor places whose collapse roll for the event is under `share`.
    fn rolled_down(places: &[PlaceInfo], ev: &HazardEvent, share: f64) -> BTreeSet<PlaceId> {
        places.iter().filter(|p| p.indoor && u01(&dice(), (ev.id.as_str(), p.id, "col")) < share).map(|p| p.id).collect()
    }

    /// Review fix (s10 3.10): a roof that fell under the ash does not save anyone from the
    /// pyroclastic flow, and the threat of the flow is certain death there too.
    #[test]
    fn a_fallen_roof_is_no_shelter_from_a_pyroclastic_flow() {
        let (mut places, people) = village(60);
        for p in &mut places {
            p.roof = RoofClass::Sap;
        }
        let eruption = |pyro: bool, death: f64| event("eruption.d3.0".into(), 3, 600, HazardKind::Eruption { vei: 4.5, dist_km: 4.0, wet: false, ash_m: 0.2, collapse: 0.03, pyro, death });
        let ev = eruption(true, 1.0);
        let fx = settle(&places, &people, 2, 3, &ev);
        let fallen = down(&fx, &ev).len();
        assert!(fallen > 0 && fallen < 60, "{fallen} of 60 roofs fell");
        assert_eq!(dead(&fx, &ev).len(), people.len(), "everyone dies");
        assert!(fx.iter().all(|e| !matches!(e, WorldEffect::Death { cause, .. } if *cause != DeathCause::PyroclasticFlow)));
        let params = HazardParams::default();
        assert_eq!(expected_lethality(&ev, true, true, 0.7, 1.7, &params), 1.0);
        assert_eq!(expected_lethality(&eruption(false, 0.0), true, true, 0.7, 1.7, &params), COLLAPSE_LETHALITY);
    }

    /// Review fix: the flight of a person without a home names no home (it used to say
    /// `PlaceId(0)`); a resident's names their own.
    #[test]
    fn a_homeless_person_flees_from_no_home() {
        let (places, people) = village(3);
        let front = event("wildfire_reach.d3.wf1".into(), 3, 600, HazardKind::WildfireReach { fire: "wf1".into(), fuel: Fuel::Grass, moisture: 5.0, ros: 0.5, bearing: 90.0, bldg_p: 1.0 });
        let fx = settle(&places, &people, 2, 3, &front);
        let fled: BTreeMap<PersonId, Option<PlaceId>> = fx.iter().filter_map(|e| if let WorldEffect::Fled { person, displaced, .. } = e { Some((*person, displaced.and_then(|d| d.home))) } else { None }).collect();
        let want: BTreeMap<PersonId, Option<PlaceId>> = people.iter().filter(|p| p.place.is_some()).map(|p| (p.id, p.home)).collect();
        assert_eq!(fled, want);
        assert!(fled.values().any(|h| h.is_none()) && fled.values().any(|h| h.is_some()));
    }

    /// Review fix (spec-body-env:SPEC5-05): the class numbers of DECISIONS 29.
    #[test]
    fn building_class_numbers() {
        let rows = [
            (BuildingClass::Timber, 0.0, (132.0 * MPH, 0.07), 1.0),
            (BuildingClass::Earthen, 2.0, (110.0 * MPH, 0.1), 0.5),
            (BuildingClass::Masonry, 1.0, (152.0 * MPH, 0.1), 0.5),
            (BuildingClass::Concrete, -1.0, (200.0 * MPH, 0.1), 0.2),
        ];
        for (class, shift, wind, ember) in rows {
            assert_eq!((class.mmi_shift(), class.wind_curve(), class.ember_factor()), (shift, wind, ember), "{class:?}");
        }
    }

    /// Review fix (spec-mind-perc:F4): a scene threatens its people by the rule of the daily pass: at
    /// least the home-fire death share where the event set the place burning, nothing where a slide
    /// did not come.
    #[test]
    fn a_scene_threatens_by_the_rule_of_the_daily_pass() {
        let (places, people) = village(4);
        let site = Site::flat(Biome::Grassland);
        let tables = HazardTables { year_days: 365.25, ..HazardTables::default() };
        let dice = dice();
        let params = HazardParams::default();
        let ctx = SettlementCtx { site: &site, tables: &tables, weather: &Calm, day_min: 1440, settle_km: 1.0, tech: TechTier::Iron, places: &places, people: &people, hearths: &[], dice: &dice, params: &params };
        let in_scene = |ev: &HazardEvent| -> Vec<(Option<PlaceId>, f64)> {
            let mut l = HazardLedger::new();
            l.events.push(ev.clone());
            let mut actors: Vec<SceneActor> = people.iter().map(|p| SceneActor { person: p.id, place: p.place, height_m: p.height_m, mass_kg: p.mass_kg, alive: true, threat: 0.0 }).collect();
            scene_resolve(&mut l, &ctx, (ev.start, ev.start + 1), &mut actors);
            actors.iter().map(|a| (a.place, a.threat)).collect()
        };
        let home = PlaceId(100);
        for (place, threat) in in_scene(&event("house_fire.d3.0".into(), 3, 600, HazardKind::HouseFire { place: home })) {
            assert_eq!(threat, if place == Some(home) { HOME_FIRE_DEATH_SHARE } else { 0.0 }, "house fire, {place:?}");
        }
        let front = HazardKind::WildfireReach { fire: "wf1".into(), fuel: Fuel::Grass, moisture: 5.0, ros: 0.5, bearing: 90.0, bldg_p: 1.0 };
        for (place, threat) in in_scene(&event("wildfire_reach.d3.wf1".into(), 3, 600, front)) {
            assert_eq!(threat, if place.is_some() { HOME_FIRE_DEATH_SHARE } else { 0.0 }, "wildfire, {place:?}");
        }
        for k in 0..20 {
            let ev = event(format!("landslide.d3.{k}"), 3, 600, HazardKind::Landslide { n: 1, roll: 0.5 });
            let hit = pick_places(&ev, &sorted_places(&places), 1, &dice);
            assert_eq!(hit.len(), 1);
            for (place, threat) in in_scene(&ev) {
                let want = match place {
                    Some(p) if !hit.contains(&p) => 0.0,
                    Some(p) if p == FIELD => crate::physics::BURIAL_DEATH,
                    Some(_) => COLLAPSE_LETHALITY,
                    None => 0.0,
                };
                assert_eq!(threat, want, "{} hit {hit:?}, {place:?}", ev.id);
            }
        }
    }

    /// Review fix (spec-body-env:SPEC5-05, s10 3.6): the intensity shift of a class does not lower the
    /// MMI VI floor: weaker shaking brings down no building, from MMI VI on the weak classes fall.
    #[test]
    fn no_class_collapses_below_the_intensity_floor() {
        let params = HazardParams::default();
        let share = |class: BuildingClass, mmi: f64| {
            let ev = event("quake.d3.main".into(), 3, 600, HazardKind::Quake { mw: 5.5, dist_km: 20.0, mmi, collapse: round_to(collapse_share(mmi), 4), main: true, level: 1 });
            collapse_share_of(&ev, class, RoofClass::Timber, G0, &params)
        };
        for class in [BuildingClass::Timber, BuildingClass::Earthen, BuildingClass::Masonry, BuildingClass::Concrete] {
            for mmi in [4.0, 5.0, 5.9] {
                assert_eq!(share(class, mmi), 0.0, "{class:?} at MMI {mmi}");
            }
        }
        assert_eq!(share(BuildingClass::Earthen, 6.0), round_to(collapse_share(8.0), 4));
        assert_eq!(share(BuildingClass::Masonry, 6.0), round_to(collapse_share(7.0), 4));
        assert!(share(BuildingClass::Earthen, 6.0) > share(BuildingClass::Masonry, 6.0) && share(BuildingClass::Masonry, 6.0) > share(BuildingClass::Timber, 6.0));
    }

    /// Review fix (s10 3.10): a person is displaced once per home they lose, not once in their life:
    /// further damage to the lost home moves nobody again, the loss of the next home does.
    #[test]
    fn losing_the_next_home_displaces_again() {
        let site = Site::flat(Biome::Grassland);
        let tables = HazardTables { year_days: 365.25, ..HazardTables::default() };
        let dice = dice();
        let params = HazardParams::default();
        let (first, next) = (PlaceId(100), PlaceId(101));
        let who = PersonId(7);
        let mut l = HazardLedger::new();
        // settles one quake on `day` with the person living in `home`, the only place of the graph
        let mut lost = |day: WorldDay, home: PlaceId, collapse: f64, level: u8| -> Vec<(PersonId, Displaced)> {
            let places = [PlaceInfo { id: home, indoor: true, home: Some(home), ground_burns: false, class: BuildingClass::Timber, roof: RoofClass::Timber }];
            let people = [PersonInfo { id: who, place: Some(home), home: Some(home), height_m: 1.7, mass_kg: 70.0, alive: true, in_scene: false }];
            let ctx = SettlementCtx { site: &site, tables: &tables, weather: &Calm, day_min: 1440, settle_km: 1.0, tech: TechTier::Iron, places: &places, people: &people, hearths: &[], dice: &dice, params: &params };
            l.events.push(event(format!("quake.d{day}.main"), day, 600, HazardKind::Quake { mw: 6.5, dist_km: 20.0, mmi: 7.9, collapse, main: true, level }));
            daily(&mut l, &ctx, day).into_iter().filter_map(|e| if let WorldEffect::Displaced { person, displaced, .. } = e { Some((person, displaced)) } else { None }).collect()
        };
        let none: Vec<(PersonId, Displaced)> = Vec::new();
        let row = |day: WorldDay, home: PlaceId| vec![(who, Displaced { day, cause: HazardCause::Quake, home: Some(home) })];
        assert_eq!(lost(3, first, 0.0, DISPLACE_LEVEL - 1), none, "a damaged home is kept");
        assert_eq!(lost(4, first, 0.0, DISPLACE_LEVEL), row(4, first));
        assert_eq!(lost(5, first, 1.0, 4), none, "the home was lost already");
        assert_eq!(lost(6, next, 1.0, 4), row(6, next), "the new home is lost too");
        assert_eq!(l.displaced.get(&who).map(|x| x.home), Some(Some(next)));
    }

    /// Review fix: a burning row carries the end of its fire. One without it is refused; it used to be
    /// read as a fire that never goes out.
    #[test]
    fn a_burning_row_without_its_end_is_refused() {
        let row = BurningPlace { fuel: Fuel::Timber, area_m2: None, moisture_pct: 10.0, day: 3, until: 5000 };
        let mut v = serde_json::to_value(row).expect("row");
        assert_eq!(serde_json::from_value::<BurningPlace>(v.clone()).expect("whole row"), row);
        assert!(row.burning_at(5000) && !row.burning_at(5001));
        v.as_object_mut().expect("object").remove("until").expect("the end is written");
        let e = serde_json::from_value::<BurningPlace>(v).expect_err("a row without its end");
        assert!(e.to_string().contains("until"), "{e}");
    }

    /// Review fix (w2 3.6): a person is driven out once per home they flee, not once in their life;
    /// someone without a home flees from every fire.
    #[test]
    fn a_fire_at_the_next_home_drives_out_again() {
        let site = Site::flat(Biome::Grassland);
        let tables = HazardTables { year_days: 365.25, ..HazardTables::default() };
        let dice = dice();
        let params = HazardParams::default();
        let (first, next) = (PlaceId(100), PlaceId(101));
        let who = PersonId(7);
        let mut l = HazardLedger::new();
        // settles one wildfire front on `day` with the person at `home` and a homeless one in the field
        let mut fled = |day: WorldDay, home: PlaceId| -> BTreeMap<PersonId, Option<Displaced>> {
            let place = |id: PlaceId, home: Option<PlaceId>| PlaceInfo { id, indoor: home.is_some(), home, ground_burns: home.is_none(), class: BuildingClass::Timber, roof: RoofClass::Timber };
            let person = |id: PersonId, place: PlaceId, home: Option<PlaceId>| PersonInfo { id, place: Some(place), home, height_m: 1.7, mass_kg: 70.0, alive: true, in_scene: false };
            let places = [place(FIELD, None), place(home, Some(home))];
            let people = [person(who, home, Some(home)), person(HOMELESS, FIELD, None)];
            let ctx = SettlementCtx { site: &site, tables: &tables, weather: &Calm, day_min: 1440, settle_km: 1.0, tech: TechTier::Iron, places: &places, people: &people, hearths: &[], dice: &dice, params: &params };
            l.events.push(event(format!("wildfire_reach.d{day}.wf1"), day, 600, HazardKind::WildfireReach { fire: "wf1".into(), fuel: Fuel::Grass, moisture: 5.0, ros: 0.5, bearing: 90.0, bldg_p: 1.0 }));
            daily(&mut l, &ctx, day).into_iter().filter_map(|e| if let WorldEffect::Fled { person, displaced, .. } = e { Some((person, displaced)) } else { None }).collect()
        };
        let row = |day: WorldDay, home: PlaceId| Some(Displaced { day, cause: HazardCause::Wildfire, home: Some(home) });
        assert_eq!(fled(3, first), BTreeMap::from([(who, row(3, first)), (HOMELESS, None)]));
        assert_eq!(fled(4, first), BTreeMap::from([(HOMELESS, None)]), "the home was fled already");
        assert_eq!(fled(5, next), BTreeMap::from([(who, row(5, next)), (HOMELESS, None)]));
        assert_eq!(l.fled.get(&who).map(|x| x.home), Some(Some(next)));
    }

    /// Review fix (spec-mind-perc:F4, s10 3.10): a person with no place of the graph is under no roof.
    /// Heavy ash that kills nobody by itself threatens the residents of the houses, not them; the
    /// event's own death share still reaches them.
    #[test]
    fn no_building_means_no_threat_of_a_falling_roof() {
        let (places, mut people) = village(4);
        let lost = PersonId(998);
        people.push(PersonInfo { id: lost, place: Some(PlaceId(77)), ..people[0] });
        let ash = |death: f64| event("eruption.d3.0".into(), 3, 600, HazardKind::Eruption { vei: 5.0, dist_km: 30.0, wet: false, ash_m: 0.5, collapse: 0.9957, pyro: false, death });
        let ev = ash(0.0);
        let fx = settle(&places, &people, 2, 3, &ev);
        let (threatened, dead) = (threats(&fx, &ev), dead(&fx, &ev));
        for p in &people {
            let roofed = p.home.is_some() && !dead.contains(&p.id);
            if roofed {
                assert!(threatened[&p.id] > 0.09, "{:?}: {threatened:?}", p.id);
            }
        }
        assert!(threatened.keys().any(|p| people.iter().any(|q| q.id == *p && q.home.is_some())));
        assert!(!threatened.contains_key(&HOMELESS) && !threatened.contains_key(&lost), "{threatened:?}");
        let ev = ash(0.2);
        let threatened = threats(&settle(&places, &people, 2, 3, &ev), &ev);
        assert_eq!((threatened.get(&HOMELESS), threatened.get(&lost)), (Some(&0.2), Some(&0.2)));
    }

    /// Review fix (spec-body-env:SPEC5-05): the legacy wind rule knows no building classes: half of
    /// the houses fall at level 3 and all at level 4, whatever they are built of.
    #[test]
    fn legacy_wind_shares_hold_for_every_class() {
        let params = HazardParams { wind: WindFragility::Legacy, ..HazardParams::default() };
        for class in [BuildingClass::Timber, BuildingClass::Earthen, BuildingClass::Masonry, BuildingClass::Concrete] {
            for (level, share) in [(2, 0.0), (3, 0.5), (4, 1.0)] {
                let ev = event("storm.d3.0".into(), 3, 600, HazardKind::Storm { gust_ms: 60.0, level, trees: 0.0, cover: 0.0 });
                assert_eq!(collapse_share_of(&ev, class, RoofClass::Timber, G0, &params), share, "{class:?} at level {level}");
            }
        }
    }

    /// Review fix (spec-body-env:SPEC5-05): timber houses fall by the share the event carries (not
    /// one worked out again from its intensity), other roofs by their own ash curve under the
    /// gravity of the site.
    #[test]
    fn collapse_shares_come_from_the_event_the_roof_and_the_gravity() {
        let (mut places, _) = village(200);
        // the intensity alone would give about 0.02
        let quake = event("quake.d3.main".into(), 3, 600, HazardKind::Quake { mw: 6.5, dist_km: 20.0, mmi: 8.5, collapse: 0.5, main: true, level: 2 });
        assert_eq!(down(&settle(&places, &[], 2, 3, &quake), &quake), rolled_down(&places, &quake, 0.5));

        let mut light = Site::flat(Biome::Grassland);
        light.g_m_s2 = 3.7;
        // 0.7 m of dry ash: 9.6 kPa at Earth gravity, 3.6 kPa at 3.7 m/s2
        let ash = event("eruption.d3.0".into(), 3, 600, HazardKind::Eruption { vei: 5.0, dist_km: 30.0, wet: false, ash_m: 0.7, collapse: 0.0, pyro: false, death: 0.0 });
        for (roof, site, lo, hi) in [(RoofClass::RcOld, Site::flat(Biome::Grassland), 0.4, 0.6), (RoofClass::RcOld, light.clone(), 0.0, 0.01), (RoofClass::Sap, light, 0.95, 0.999)] {
            for p in &mut places {
                p.roof = roof;
            }
            let share = round_to(ash_collapse_share(0.7, site.g_m_s2, false, roof), 4);
            assert!((lo..hi).contains(&share), "{roof:?} at {} m/s2: {share}", site.g_m_s2);
            assert_eq!(down(&settle_on(&site, &places, &[], 2, 3, &ash), &ash), rolled_down(&places, &ash, share), "{roof:?} at {} m/s2", site.g_m_s2);
        }

        // 0.2 m of wet ash on sheet roofs; the same ash dry would give about 0.69
        for p in &mut places {
            p.roof = RoofClass::Sap;
        }
        let wet = event("eruption.d3.0".into(), 3, 600, HazardKind::Eruption { vei: 5.0, dist_km: 30.0, wet: true, ash_m: 0.2, collapse: 0.0, pyro: false, death: 0.0 });
        let share = round_to(ash_collapse_share(0.2, G0, true, RoofClass::Sap), 4);
        assert!(share > 0.95, "{share}");
        assert_eq!(down(&settle(&places, &[], 2, 3, &wet), &wet), rolled_down(&places, &wet, share));
    }
}
