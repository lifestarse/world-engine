//! World-side consequences of hazard events (s10 2.6, 3.10, 6.1) [NEW as a module].
//!
//! `draw` steps the hazard state up to a day (catch-up of at most `catch_up_days`, older days skipped with a gap
//! record) and puts the events of the day into the ledger: those of the site, those of the planet schedule and the
//! household fires. `strike` applies one event when its minute comes, once, in (start minute, id) order. `daily` does
//! both for a whole day. Scenes call `scene_resolve` for events inside their window; the daily pass then skips those
//! actors.

use super::day::{step_day, step_river, u01, MIN_SLOPE_DEG};
use super::human_fire::{
    cook_hours, dark_awake_hours, house_fire_p_day, house_fires, Hearth, AWAKE_HOURS,
    HOME_FIRE_DEATH_P,
};
use super::planet::{blast_collapse_share, in_weather};
use super::site::Site;
use super::tables::HazardTables;
use super::types::*;
use crate::physics::quake::{collapse_share, COLLAPSE_LETHALITY, INJURED_PER_DEATH};
use crate::physics::sky::{
    drown_share, strike_area_km2, wind_collapse_legacy, wind_fragility, Fuel, MPH,
    ROOF_COLLECT_KM2, STRIKE_DEATH,
};
use crate::physics::volcano::{ash_collapse_share, RoofClass};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use we_checks::body_ref::{blood_volume_l, hit_shares};
use we_checks::combat::{grade, injury_ratio, pick_part, wound_bleed_ml_min, BLUNT_TRANSFER};
use we_checks::{Body, DamageKind, DiceSource};
use we_contracts::effect::WoundSpec;
use we_contracts::env::{GroundHarm, HV_SWEPT, SWEPT_REF_MASS_KG, SWIM_DEPTH_FRAC};
use we_contracts::genesis::TechTier;
use we_contracts::scales::{PlaceKind, WoundKind};
use we_core::id::{PersonId, PlaceId, WoundId};
use we_core::math::{cos, powf, round_to, sqrt, tan, to_rad, PI};
use we_core::scale::BodyPart;
use we_core::time::Instant;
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
/// Injured per death in home fires (NFPA 2017-2021: about 10 770 to 2 620) \[unverified\].
pub const HOME_FIRE_INJURED_PER_DEATH: f64 = 10_770.0 / 2620.0;
/// Severity of the burn of who gets out of a burning building hurt \[unverified\].
pub const FIRE_BURN_SEVERITY: u8 = 2;
/// Minutes without a felt shock after which a sequence of aftershocks is over: 30 days of 24 h \[unverified\].
const AFTERSHOCK_REST_MIN: i64 = 30 * 1440;
/// Days of 24 h in which a lost or a good harvest comes through to the price: the growing season of small grain (FAO)
/// \[unverified\].
pub const GRAIN_SEASON_DAYS: f64 = 120.0;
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

/// An open price shock: the price goes in a straight line from `from` to `factor` in `GRAIN_SEASON_DAYS`.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct PriceShock {
    pub good: Good,
    /// Factor at `since`.
    pub from: f64,
    /// Factor at the end of the way (1 = back to normal).
    pub factor: f64,
    /// Ledger minute the way began.
    pub since: AbsMinute,
}

/// \[NEW\] Felt shocks of one sequence after its main shock, counted instead of told one by one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Aftershocks {
    pub count: u32,
    /// Ledger minute of the last one.
    pub last: AbsMinute,
}

/// \[NEW\] Water of a flood or a wave standing at a place, ledger minutes [from, until).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FloodedPlace {
    pub event: String,
    pub place: PlaceId,
    pub from: AbsMinute,
    pub until: AbsMinute,
    pub depth_m: f64,
    pub flow_ms: f64,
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
    Fire,
    Blast,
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
        HazardKind::Storm { level, .. } => Some(if *level < 2 {
            Strength::Strong
        } else {
            Strength::Terrible
        }),
        HazardKind::Flood { depth_m, .. } => Some(if *depth_m < 0.5 {
            Strength::Small
        } else {
            Strength::Large
        }),
        HazardKind::Tsunami { wave_m, .. } => Some(if *wave_m < 2.0 {
            Strength::Small
        } else {
            Strength::Large
        }),
        HazardKind::Eruption { ash_m, pyro, .. } => Some(if *pyro || *ash_m >= 0.1 {
            Strength::Terrible
        } else if *ash_m >= 0.01 {
            Strength::Strong
        } else {
            Strength::Weak
        }),
        HazardKind::Blast { psi, .. } => Some(if *psi >= 5.0 {
            Strength::Terrible
        } else if *psi >= 2.0 {
            Strength::Strong
        } else {
            Strength::Weak
        }),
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
        RoofMat::Thatch
        | RoofMat::Bark
        | RoofMat::Shingles
        | RoofMat::Tiles
        | RoofMat::Turf
        | RoofMat::Earth => RoofClass::Timber,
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
    /// The hours that start in the day.
    fn hours(&self, day: WorldDay) -> DayHours;
    fn month(&self, day: WorldDay) -> MonthClimate;
    /// \[NEW\] Mean heat of the day, C, and all that falls in it, mm, on the land that feeds the river of the site
    /// (`we_planet::RiverWater`). None = not known: that of the site stands in.
    fn upstream(&self, _day: WorldDay) -> Option<(f64, f64)> {
        None
    }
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
    /// once per listed home and only for them, so an empty slice means no house fires.
    pub hearths: &'a [Hearth],
    pub dice: &'a DiceSource,
    pub params: &'a HazardParams,
}

/// Effects for the world.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum WorldEffect {
    Gap {
        from: WorldDay,
        to: WorldDay,
    },
    Event {
        event: HazardEvent,
    },
    PlaceDamaged {
        event: String,
        place: PlaceId,
        damage: PlaceDamage,
    },
    PlaceBurning {
        event: String,
        place: PlaceId,
        burning: BurningPlace,
    },
    /// `fresh` \[NEW\]: the event struck on the day being settled, not on an earlier day of a
    /// catch-up. Only a fresh wound frightens: the fear of an older one has long faded.
    Wound {
        event: String,
        person: PersonId,
        wound: WoundSpec,
        fresh: bool,
    },
    Death {
        event: String,
        person: PersonId,
        cause: DeathCause,
    },
    /// `inside` \[NEW\]: he was in a room of that home when the event started.
    Displaced {
        event: String,
        person: PersonId,
        displaced: Displaced,
        inside: bool,
    },
    /// A person ran from a burning place. `displaced` is Some only when that place is their own home
    /// (or a room of it); a flight from any other place leaves the home as it was.
    Fled {
        event: String,
        person: PersonId,
        displaced: Option<Displaced>,
    },
    /// \[NEW\] (s07 8.5, spec-mind-perc:F4) A person the event threatened, with the expected
    /// lethality of the event at their place (the scene's fear threat, plus the fire of a place set
    /// burning). A slide threatens only the people of the places it hit. Emitted before the
    /// person's harm, never for one the event kills, and only for an event that struck on the day
    /// being settled: a catch-up over older days brings their harm, not their fear.
    Threat {
        event: String,
        person: PersonId,
        lethality: f64,
    },
    PriceShock {
        shock: PriceShock,
    },
    PriceShockEnded {
        good: Good,
    },
    /// News of an event. `kind` is the word of its cause ("volcano_signs" for signs), `place` the place it struck
    /// when it struck one, `day` its day (of an eruption to come, the day of the eruption), `minute` its start on the
    /// ledger, `wakes`: it is loud enough to wake whoever sleeps in the settlement.
    Rumour {
        event: String,
        kind: String,
        cause: HazardCause,
        strength: Option<Strength>,
        place: Option<PlaceId>,
        day: WorldDay,
        minute: AbsMinute,
        wakes: bool,
    },
    /// \[NEW\] A sequence of aftershocks is over: so many were felt.
    Aftershocks {
        sequence: String,
        count: u32,
    },
    /// \[NEW\] Open ground an event struck, once per event and place whatever its damage level was before.
    GroundStruck {
        event: String,
        place: PlaceId,
        start: AbsMinute,
        harm: GroundHarm,
    },
}

/// Persistent consequence state of one settlement.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct HazardLedger {
    /// State at the end of the last day that is over.
    pub state: HazardState,
    /// \[NEW\] State at the end of the day under way, whose events are drawn already.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ahead: Option<HazardState>,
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
    /// \[NEW\] Water standing at places (the rows of a flood day, or of a wave).
    pub water: Vec<FloodedPlace>,
    /// \[NEW\] Events of the planet schedule that start before this minute are in the ledger or have struck already: a
    /// site that lives past days again after a skip does not take them twice.
    pub shocks_done: Option<AbsMinute>,
    /// \[NEW\] Sequences of aftershocks still going on.
    pub aftershocks: BTreeMap<String, Aftershocks>,
}

impl HazardLedger {
    pub fn new() -> HazardLedger {
        HazardLedger::default()
    }
    /// \[NEW\] What the ground of the open country carries of dry fuel now, kg/m2: the fires of the days to come live on it.
    pub fn tell_fuel(&mut self, kg_m2: f64) {
        for s in std::iter::once(&mut self.state).chain(self.ahead.as_mut()) {
            s.load_kg_m2 = Some(kg_m2);
        }
    }
    /// \[NEW\] Share of the open country that burnt since this was last asked, up to the end of the last day that is over.
    pub fn take_burnt(&mut self) -> f64 {
        let burnt = std::mem::take(&mut self.state.burnt);
        if let Some(s) = self.ahead.as_mut() {
            s.burnt = (s.burnt - burnt).max(0.0);
        }
        burnt
    }
    /// \[NEW\] Last day whose events are drawn.
    pub fn drawn(&self) -> Option<WorldDay> {
        self.evening().day
    }
    /// \[NEW\] The latest state known: that of the end of the day under way, else of the last day that is over.
    pub fn evening(&self) -> &HazardState {
        self.ahead.as_ref().unwrap_or(&self.state)
    }
    /// \[NEW\] `day` is over: the state drawn for its end is the state now.
    pub fn close_day(&mut self, day: WorldDay) {
        if self
            .ahead
            .as_ref()
            .is_some_and(|a| a.day.is_some_and(|d| d <= day))
        {
            if let Some(a) = self.ahead.take() {
                self.state = a;
            }
        }
    }
}

/// Grain price factor of a drought loss: (1 - min(.95, loss))^(1/eps). The elasticity is finite and
/// negative, as `HazardParams::from_config` checks; the rule of the config (`HazardsConfig::validate`)
/// also keeps it at or below -0.01, so the price at `MAX_PRICE_LOSS` is finite.
pub fn drought_price_factor(loss: f64, elasticity: f64) -> f64 {
    debug_assert!(
        elasticity.is_finite() && elasticity < 0.0,
        "grain demand elasticity {elasticity}"
    );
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

/// \[NEW\] Ruins among the places are open ground for an event: nothing there falls or burns again. `before`: only
/// what was lost before that day counts.
fn open_ruins(places: &mut [PlaceInfo], ledger: &HazardLedger, before: Option<WorldDay>) {
    for p in places.iter_mut() {
        if ledger
            .damage
            .get(&p.id)
            .is_some_and(|d| d.level >= DISPLACE_LEVEL && before.is_none_or(|day| d.day < day))
        {
            p.indoor = false;
            p.ground_burns = false;
        }
    }
}

/// The `n` draws of a slide over all places, indoor and outdoor, repeated hits merged (s10 3.10).
fn pick_places(
    ev: &HazardEvent,
    places: &[PlaceInfo],
    n: u32,
    dice: &DiceSource,
) -> BTreeSet<PlaceId> {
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
/// event's intensity, ash load or gust (already that of the reference air density). The intensity shift of a class never moves the floor of the
/// curve: shaking in which the unshifted curve has no collapse (below MMI VI, s10 3.6) brings down no
/// building of any class. `g` is the site's surface gravity (ash load).
fn collapse_share_of(
    ev: &HazardEvent,
    class: BuildingClass,
    roof: RoofClass,
    g: f64,
    params: &HazardParams,
) -> f64 {
    match &ev.data {
        HazardKind::Quake { collapse, .. } if class == BuildingClass::Timber => *collapse,
        HazardKind::Quake { mmi, .. } if collapse_share(*mmi) <= 0.0 => 0.0,
        HazardKind::Quake { mmi, .. } => round_to(collapse_share(mmi + class.mmi_shift()), 4),
        HazardKind::Eruption { collapse, .. } if roof == RoofClass::Timber => *collapse,
        HazardKind::Eruption { ash_m, wet, .. } => {
            round_to(ash_collapse_share(*ash_m, g, *wet, roof), 4)
        }
        HazardKind::Blast { collapse, .. } if class == BuildingClass::Timber => *collapse,
        HazardKind::Blast { psi, .. } => round_to(blast_collapse_share(*psi, class), 4),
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
fn roof_strike(
    ev: &HazardEvent,
    places: &[PlaceInfo],
    settle_km: f64,
    dice: &DiceSource,
) -> BTreeSet<PlaceId> {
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
    let q = if disc.is_finite() && disc > 0.0 {
        (ROOF_COLLECT_KM2 / disc).min(1.0 / n as f64)
    } else {
        1.0 / n as f64
    };
    let u = u01(dice, (ev.id.as_str(), "place", 0u32));
    let i = (u / q).floor();
    if !(i < n as f64) {
        return out;
    }
    let Some(rooms) = bldgs.values().nth(i as usize) else {
        return out;
    };
    let k = if rooms.len() > 1 {
        ((u01(dice, (ev.id.as_str(), "room")) * rooms.len() as f64).floor() as usize)
            .min(rooms.len() - 1)
    } else {
        0
    };
    out.insert(rooms[k]);
    out
}

/// Events that hit a number of places and leave the rest of the settlement untouched.
fn is_slide(k: &HazardKind) -> bool {
    matches!(
        k,
        HazardKind::Landslide { .. } | HazardKind::Mudflow { .. } | HazardKind::Avalanche { .. }
    )
}

fn impact_of(
    ev: &HazardEvent,
    places: &[PlaceInfo],
    settle_km: f64,
    g: f64,
    dice: &DiceSource,
    params: &HazardParams,
    burning_now: &BTreeMap<PlaceId, BurningPlace>,
) -> Impact {
    let mut im = Impact::default();
    match &ev.data {
        HazardKind::Landslide { n, .. }
        | HazardKind::Mudflow { n, .. }
        | HazardKind::Avalanche { n, .. } => im.hit = pick_places(ev, places, *n, dice),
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
        let c = if slide {
            im.hit.contains(&p.id)
        } else {
            share > 0.0 && u01(dice, (ev.id.as_str(), p.id, "col")) < share
        };
        if p.indoor && c {
            im.collapsed.insert(p.id);
        }
    }
    match &ev.data {
        // the whole dwelling burns, as one building
        HazardKind::LightningFire { .. } | HazardKind::HouseFire { .. } => {
            let homes: BTreeSet<PlaceId> = places
                .iter()
                .filter(|p| im.hit.contains(&p.id))
                .filter_map(|p| p.home)
                .collect();
            im.burning = places
                .iter()
                .filter(|p| {
                    p.indoor
                        && (im.hit.contains(&p.id) || p.home.is_some_and(|h| homes.contains(&h)))
                })
                .map(|p| p.id)
                .collect();
        }
        HazardKind::WildfireReach { bldg_p, .. } => {
            for p in places {
                let burns = if p.indoor {
                    u01(dice, (ev.id.as_str(), p.id, "ember")) < *bldg_p * p.class.ember_factor()
                } else {
                    p.ground_burns
                };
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
        if matches!(ev.data, HazardKind::WildfireReach { .. })
            && b.burning_at(ev.start)
            && places.iter().any(|q| q.id == *p)
        {
            im.burning.insert(*p);
        }
    }
    im
}

/// \[NEW\] Where somebody or something stands in the settlement, for the depth of a flood.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum WaterSpot {
    /// A building with its rooms and yard, by its home place (a place without one: by its own id).
    Building(PlaceId),
    /// Under the open sky in no place.
    Open(PersonId),
}

impl WaterSpot {
    pub fn of(place: Option<&PlaceInfo>, person: PersonId) -> WaterSpot {
        match place {
            Some(p) => WaterSpot::Building(p.home.unwrap_or(p.id)),
            None => WaterSpot::Open(person),
        }
    }
}

/// \[NEW\] Depth of the water of a flood event at a spot, m; 0 on dry ground and for every other event. The event tells
/// the depth at the lowest ground of the settlement. The ground rises from the river by the slope of the site, on both
/// banks, and each building has its own fixed point in the disc of the settlement, so the same houses are wet in every
/// flood. Who stands in no place gets a point for the event. With no river distance there is no ground to go by: the
/// depth of the event holds everywhere (the stepper makes no flood there).
pub fn flood_depth_at(
    ev: &HazardEvent,
    spot: WaterSpot,
    site: &Site,
    settle_km: f64,
    dice: &DiceSource,
) -> f64 {
    let HazardKind::Flood { depth_m, .. } = &ev.data else {
        return 0.0;
    };
    let Some(river_km) = site.river_dist_km else {
        return *depth_m;
    };
    let (u, v) = match spot {
        WaterSpot::Building(id) => (u01(dice, ("river_r", id)), u01(dice, ("river_a", id))),
        WaterSpot::Open(who) => (
            u01(dice, (ev.id.as_str(), who, "river_r")),
            u01(dice, (ev.id.as_str(), who, "river_a")),
        ),
    };
    let r = settle_km.max(0.0);
    // uniform over the disc: the part of the offset across the river
    let off = r * sqrt(u) * cos(2.0 * PI * v);
    let from_river = (river_km + off).abs();
    let lowest = (river_km - r).max(0.0);
    (depth_m - (from_river - lowest) * 1000.0 * tan(to_rad(site.slope_deg.max(MIN_SLOPE_DEG))))
        .max(0.0)
}

/// \[A\] How deep water stands when who is awake sees it, and when who sleeps wakes in it, m.
const SEEN_M: f64 = 0.1;
const BED_M: f64 = 0.4;
/// \[A\] How fast a grown person wades, m/s, and how tall he is, m.
const WADES_MS: f64 = 0.7;
const GROWN_M: f64 = 1.7;

/// Speed of the water of a flood where it is `water_m` deep: shallow water runs slower, as its depth to the 2/3 (Manning).
fn flows_at(flow_ms: f64, depth_m: f64, water_m: f64) -> f64 {
    flow_ms * powf(water_m / depth_m.max(1.0e-9), 2.0 / 3.0)
}

/// \[NEW\] The chance that a flood drowns a person where it becomes `water_m` deep; 0 for every other event. The water rises
/// from where he finds it to where his feet no longer hold (`we_contracts::env::feet_hold`); in that time he wades up the slope of the site to
/// dry ground, the shorter the slower. Whom it catches drowns as `drown_share` has it for grown people, by the depth in his
/// own measure.
pub fn drowns(
    ev: &HazardEvent,
    water_m: f64,
    site: &Site,
    day_min: i64,
    height_m: f64,
    mass_kg: f64,
) -> f64 {
    let HazardKind::Flood {
        depth_m,
        rise_m_h,
        flow_ms,
        ..
    } = &ev.data
    else {
        return 0.0;
    };
    if !(water_m > 0.0 && height_m > 0.0 && mass_kg > 0.0) {
        return 0.0;
    }
    // the depth d at which d times `flows_at` d takes this body away
    let push =
        HV_SWEPT * mass_kg / SWEPT_REF_MASS_KG / flows_at(*flow_ms, *depth_m, 1.0).max(1.0e-9);
    let holds = powf(push, 0.6).min(SWIM_DEPTH_FRAC * height_m);
    if water_m <= holds {
        return 0.0;
    }
    let len = day_min.max(1);
    let awake = AWAKE_HOURS.0 as i64 * len..AWAKE_HOURS.1 as i64 * len;
    let finds = if awake.contains(&(24 * ev.minute)) {
        SEEN_M
    } else {
        BED_M
    };
    let has_h = (holds - finds).max(0.0) / rise_m_h.max(1.0e-9);
    let way_m = water_m / tan(to_rad(site.slope_deg.max(MIN_SLOPE_DEG)));
    let needs_h = way_m / (WADES_MS * height_m / GROWN_M) / 3600.0;
    (1.0 - has_h / needs_h).max(0.0) * drown_share(water_m * GROWN_M / height_m)
}

/// Depth and speed of the water an event brings to a place; None = none. The one rule for ground, roads and scenes.
fn water_over(ev: &HazardEvent, p: &PlaceInfo, ctx: &SettlementCtx) -> Option<(f64, f64)> {
    match &ev.data {
        HazardKind::Flood {
            depth_m, flow_ms, ..
        } => {
            let depth = flood_depth_at(
                ev,
                WaterSpot::Building(p.home.unwrap_or(p.id)),
                ctx.site,
                ctx.settle_km,
                ctx.dice,
            );
            (depth > 0.0).then(|| (depth, flows_at(*flow_ms, *depth_m, depth)))
        }
        // A wave runs inland at about the speed of a long wave of its depth, sqrt(g h) \[unverified\].
        HazardKind::Tsunami { wave_m, .. } if *wave_m > ctx.site.elev_m => {
            let h = *wave_m - ctx.site.elev_m;
            Some((h, sqrt(ctx.site.g_m_s2 * h)))
        }
        _ => None,
    }
}

/// Puts the water of an event on the places it reaches and strikes the open ones.
fn water_strikes(
    ledger: &mut HazardLedger,
    ev: &HazardEvent,
    places: &[PlaceInfo],
    ctx: &SettlementCtx,
    out: &mut Vec<WorldEffect>,
) {
    for p in places {
        let Some((depth_m, flow_ms)) = water_over(ev, p, ctx) else {
            continue;
        };
        ledger.water.push(FloodedPlace {
            event: ev.id.clone(),
            place: p.id,
            from: ev.start,
            until: ev.end(),
            depth_m,
            flow_ms,
        });
        if !p.indoor {
            out.push(WorldEffect::GroundStruck {
                event: ev.id.clone(),
                place: p.id,
                start: ev.start,
                harm: GroundHarm::Flooded { depth_m },
            });
        }
    }
}

/// Damage level of a place; `water_m` is the depth of a flood there (`flood_depth_at`).
fn damage_level(ev: &HazardEvent, p: &PlaceInfo, im: &Impact, site: &Site, water_m: f64) -> u8 {
    if im.collapsed.contains(&p.id) {
        return 4;
    }
    match &ev.data {
        HazardKind::Quake { level, .. }
        | HazardKind::Storm { level, .. }
        | HazardKind::Blast { level, .. }
            if p.indoor =>
        {
            (*level).min(3)
        }
        HazardKind::Flood { .. } => {
            if water_m <= 0.0 {
                0
            } else if water_m < 0.5 {
                1
            } else if water_m < 2.0 {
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
        HazardKind::Landslide { .. }
        | HazardKind::Mudflow { .. }
        | HazardKind::Avalanche { .. }
            if im.hit.contains(&p.id) =>
        {
            4
        }
        HazardKind::WildfireReach { .. } if im.burning.contains(&p.id) => {
            if p.indoor {
                4
            } else {
                2
            }
        }
        HazardKind::LightningFire { .. } | HazardKind::HouseFire { .. }
            if im.burning.contains(&p.id) =>
        {
            4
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
    WoundSpec {
        id: None,
        part: Some(part),
        kind: WoundKind::Crush,
        severity: CRUSH_SEVERITY,
        bleed_ml_min: wound_bleed_ml_min(CRUSH_SEVERITY, DamageKind::Blunt, part),
        dirty_water: false,
    }
}

/// Mean lethality of the wound of a falling tree or roof (`crush_wound`) over the parts of the body it can hit: the
/// blood lost in 6 h without care against the blood of the body, as we-body counts it. 0 for no body, as in `harm`.
pub fn crush_lethality(height_m: f64, mass_kg: f64) -> f64 {
    let Some(body) = body_of(height_m, mass_kg) else {
        return 0.0;
    };
    let v = blood_volume_l(&body);
    BodyPart::ALL
        .iter()
        .zip(hit_shares(&body))
        .map(|(&part, share)| {
            let bleed = wound_bleed_ml_min(CRUSH_SEVERITY, DamageKind::Blunt, part);
            let w = we_body::types::Wound::new(
                WoundId(1),
                part,
                WoundKind::Crush,
                CRUSH_SEVERITY,
                bleed,
                Instant::ZERO,
            );
            share / 100.0 * we_body::bleeding::wound_lethality(&w, v)
        })
        .sum()
}

/// [NEW] Knock-down fall from centre-of-mass height onto wood (indoors) or soil (outdoors).
fn fall_wound(
    dice: &DiceSource,
    eid: &str,
    who: PersonId,
    body: &Body,
    indoor: bool,
    g_m_s2: f64,
) -> Option<WoundSpec> {
    let part = pick_part(body, part_roll(dice, eid, who));
    let energy = body.mass_kg * g_m_s2 * COM_PER_HEIGHT * body.height_m * BLUNT_TRANSFER;
    let density = if indoor { FLOOR_WOOD } else { FLOOR_SOIL };
    let sev = grade(injury_ratio(
        energy,
        part,
        DamageKind::Blunt,
        density,
        body.mass_kg,
    ))
    .min(FALL_MAX_SEVERITY);
    (sev > 0).then(|| WoundSpec {
        id: None,
        part: Some(part),
        kind: WoundKind::Blunt,
        severity: sev,
        bleed_ml_min: wound_bleed_ml_min(sev, DamageKind::Blunt, part),
        dirty_water: false,
    })
}

/// Harm of one event to one person; `drowned` is the chance that its water drowns him (`drowns`).
#[allow(clippy::too_many_arguments)]
fn harm(
    ev: &HazardEvent,
    im: &Impact,
    who: PersonId,
    place: Option<&PlaceInfo>,
    drowned: f64,
    height_m: f64,
    mass_kg: f64,
    dice: &DiceSource,
    params: &HazardParams,
    g_m_s2: f64,
) -> HarmOutcome {
    let Some(body) = body_of(height_m, mass_kg) else {
        return HarmOutcome::None;
    };
    let eid = ev.id.as_str();
    let u = u01(dice, (eid, who, "harm"));
    let indoor = place.is_some_and(|p| p.indoor);
    let pid = place.map(|p| p.id);
    // A pyroclastic flow kills everyone it reaches, before the roof matters: a roof that fell under
    // the ash is no shelter from it.
    if matches!(ev.data, HazardKind::Eruption { pyro: true, .. }) {
        return HarmOutcome::Death(DeathCause::PyroclasticFlow);
    }
    // the death share of a blast already holds those the buildings kill
    if let HazardKind::Blast { death, .. } = &ev.data {
        return if u < *death {
            HarmOutcome::Death(DeathCause::Blast)
        } else if u < death * (1.0 + INJURED_PER_DEATH) {
            HarmOutcome::Wounds(vec![crush_wound(dice, eid, who, &body)])
        } else {
            fall_wound(dice, eid, who, &body, indoor, g_m_s2)
                .map_or(HarmOutcome::None, |w| HarmOutcome::Wounds(vec![w]))
        };
    }
    if pid.is_some_and(|p| im.collapsed.contains(&p)) {
        if u < COLLAPSE_LETHALITY {
            return HarmOutcome::Death(DeathCause::CrushedInCollapse);
        }
        if u < COLLAPSE_LETHALITY * (1.0 + INJURED_PER_DEATH) {
            return HarmOutcome::Wounds(vec![crush_wound(dice, eid, who, &body)]);
        }
        return fall_wound(dice, eid, who, &body, indoor, g_m_s2)
            .map_or(HarmOutcome::None, |w| HarmOutcome::Wounds(vec![w]));
    }
    match &ev.data {
        HazardKind::Quake { mmi, .. } if *mmi >= KNOCKDOWN_MMI => {
            fall_wound(dice, eid, who, &body, indoor, g_m_s2)
                .map_or(HarmOutcome::None, |w| HarmOutcome::Wounds(vec![w]))
        }
        HazardKind::Storm { trees, cover, .. } if !indoor && u < trees * cover => {
            HarmOutcome::Wounds(vec![crush_wound(dice, eid, who, &body)])
        }
        HazardKind::Flood { .. } if u < drowned => HarmOutcome::Death(DeathCause::Drowned),
        HazardKind::Tsunami { death, .. } if u < *death => {
            HarmOutcome::Death(DeathCause::SweptByWave)
        }
        HazardKind::Landslide { .. }
        | HazardKind::Mudflow { .. }
        | HazardKind::Avalanche { .. }
            if !indoor && pid.is_some_and(|p| im.hit.contains(&p)) =>
        {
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
                HarmOutcome::Wounds(vec![WoundSpec {
                    id: None,
                    part: None,
                    kind: WoundKind::Burn,
                    severity: STRIKE_BURN_SEVERITY,
                    bleed_ml_min: 0.0,
                    dirty_water: false,
                }])
            }
        }
        HazardKind::WildfireReach { .. }
        | HazardKind::LightningFire { .. }
        | HazardKind::HouseFire { .. }
            if pid.is_some_and(|p| im.burning.contains(&p)) =>
        {
            if indoor && u < HOME_FIRE_DEATH_P {
                HarmOutcome::Death(DeathCause::Fire)
            } else if indoor && u < HOME_FIRE_DEATH_P * (1.0 + HOME_FIRE_INJURED_PER_DEATH) {
                HarmOutcome::Wounds(vec![WoundSpec {
                    id: None,
                    part: None,
                    kind: WoundKind::Burn,
                    severity: FIRE_BURN_SEVERITY,
                    bleed_ml_min: 0.0,
                    dirty_water: false,
                }])
            } else {
                HarmOutcome::Fled
            }
        }
        _ => HarmOutcome::None,
    }
}

/// Expected lethality of an event for a person: the fear intensity of the daily pass and of a scene.
/// Outdoor slides use the same `params.burial_death` as the harm roll (s10 3.10). `collapse` is the
/// collapse share of the person's building for this event (its class, s10 9.8). Only two events read
/// it, both in a place that stands: a quake for a person indoors and an eruption for everyone; a
/// storm never does (s10 3.10). In a collapsed place the figure is the collapse lethality, or the
/// eruption's own death share if that is higher (a pyroclastic flow). A blast is its own death share, fallen or not: it
/// holds those the buildings kill. A tree that falls on somebody wounds: the storm counts the lethality of that wound.
/// `drowned` is `drowns` of the person, read by a flood alone.
#[allow(clippy::too_many_arguments)]
pub fn expected_lethality(
    ev: &HazardEvent,
    indoor: bool,
    collapsed: bool,
    collapse: f64,
    drowned: f64,
    height_m: f64,
    mass_kg: f64,
    params: &HazardParams,
) -> f64 {
    if let HazardKind::Blast { death, .. } = &ev.data {
        return *death;
    }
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
        HazardKind::Storm { trees, cover, .. } if !indoor => {
            trees * cover * crush_lethality(height_m, mass_kg)
        }
        HazardKind::Landslide { .. }
        | HazardKind::Mudflow { .. }
        | HazardKind::Avalanche { .. } => {
            if indoor {
                COLLAPSE_LETHALITY
            } else {
                params.burial_death
            }
        }
        HazardKind::Flood { .. } => drowned,
        HazardKind::Thunder { ng, .. } if !indoor => ng * strike_area_km2(height_m) * STRIKE_DEATH,
        _ => 0.0,
    }
}

fn effects_of(
    out: &mut Vec<WorldEffect>,
    who: &PersonInfo,
    place: Option<&PlaceInfo>,
    o: HarmOutcome,
    ev: &HazardEvent,
    fresh: bool,
    ledger: &mut HazardLedger,
) {
    let eid = ev.id.as_str();
    match o {
        HarmOutcome::None => {}
        HarmOutcome::Wounds(ws) => {
            for w in ws {
                out.push(WorldEffect::Wound {
                    event: eid.into(),
                    person: who.id,
                    wound: w,
                    fresh,
                });
            }
        }
        HarmOutcome::Death(c) => out.push(WorldEffect::Death {
            event: eid.into(),
            person: who.id,
            cause: c,
        }),
        HarmOutcome::Fled => {
            let displaced = who
                .home
                .filter(|h| place.is_some_and(|p| p.is_room_of(*h)))
                .map(|home| Displaced {
                    day: ev.day,
                    cause: ev.data.cause(),
                    home: Some(home),
                });
            // The flight from the home is told once per person, home and day: another day is another fire.
            // A flight from elsewhere is told for every fire.
            let known = displaced.is_some_and(|d| {
                let last = ledger.fled.get(&who.id);
                last.is_some_and(|x| (x.home, x.day) == (d.home, d.day))
            });
            if !known {
                if let Some(d) = displaced {
                    ledger.fled.insert(who.id, d);
                }
                out.push(WorldEffect::Fled {
                    event: eid.into(),
                    person: who.id,
                    displaced,
                });
            }
        }
    }
}

/// Threat of an event to a person at `place`, for the daily pass (`WorldEffect::Threat`) and for a
/// scene (`SceneActor.threat`): the expected lethality there, at least the chance to die in a burning
/// building (`HOME_FIRE_DEATH_P`, the figure of the harm roll) where the event set the place burning. A slide reaches only the places it hit (as in `harm`);
/// `expected_lethality` is the figure of a place in its path. The hit places are drawn over the graph
/// `im` was made from, so a scene agrees with the daily pass on them only when it is given the
/// settlement's graph (see `scene_resolve`). `place` is a place of that graph; a person without one is
/// under no roof, so the collapse term is 0 for them and only the event's own death share counts.
fn threat_at(
    ev: &HazardEvent,
    im: &Impact,
    place: Option<&PlaceInfo>,
    drowned: f64,
    height_m: f64,
    mass_kg: f64,
    params: &HazardParams,
) -> f64 {
    let at = |set: &BTreeSet<PlaceId>| place.is_some_and(|p| set.contains(&p.id));
    if is_slide(&ev.data) && !at(&im.hit) {
        return 0.0;
    }
    let share = place.map_or(0.0, |p| im.share[&p.id]);
    let fire = if at(&im.burning) {
        HOME_FIRE_DEATH_P
    } else {
        0.0
    };
    expected_lethality(
        ev,
        place.is_some_and(|p| p.indoor),
        at(&im.collapsed),
        share,
        drowned,
        height_m,
        mass_kg,
        params,
    )
    .max(fire)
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

/// The news of an event; `place` is the one it struck, if it struck one.
fn rumour_of(ev: &HazardEvent, place: Option<PlaceId>) -> WorldEffect {
    let cause = ev.data.cause();
    let (kind, day) = match &ev.data {
        HazardKind::VolcanoSigns { days_left, .. } => {
            ("volcano_signs".to_string(), ev.day + i64::from(*days_left))
        }
        _ => (format!("{cause:?}").to_lowercase(), ev.day),
    };
    let wakes = ev.near
        && match &ev.data {
            HazardKind::Quake { mmi, .. } => *mmi >= 5.0,
            HazardKind::Tsunami { .. } | HazardKind::Blast { .. } => true,
            HazardKind::Eruption { pyro, .. } => *pyro,
            HazardKind::Flood { fast, .. } => *fast,
            _ => false,
        };
    let strength = if ev.near { strength_of(&ev.data) } else { None };
    WorldEffect::Rumour {
        event: ev.id.clone(),
        kind,
        cause,
        strength,
        place,
        day,
        minute: ev.start,
        wakes,
    }
}

/// The price of grain sets out for `factor` from where it stands. Nothing opens where nothing was lost.
fn turn_price(
    ledger: &mut HazardLedger,
    factor: f64,
    since: AbsMinute,
    out: &mut Vec<WorldEffect>,
) {
    let from = price_factor(ledger, Good::Grain, since);
    if from == factor {
        return;
    }
    let shock = PriceShock {
        good: Good::Grain,
        from,
        factor,
        since,
    };
    ledger.prices.insert(Good::Grain, shock);
    out.push(WorldEffect::PriceShock { shock });
}

/// What an event other than water does to open ground, once per event whatever its damage level was before.
fn ground_harm(ev: &HazardEvent, p: &PlaceInfo, im: &Impact) -> Option<GroundHarm> {
    if p.indoor {
        return None;
    }
    match &ev.data {
        HazardKind::WildfireReach { .. } if im.burning.contains(&p.id) => Some(GroundHarm::Burnt),
        HazardKind::Eruption { pyro: true, .. } if p.ground_burns => Some(GroundHarm::Burnt),
        d if is_slide(d) && im.hit.contains(&p.id) => Some(GroundHarm::Buried),
        _ => None,
    }
}

/// Writes what an event does to the places into the ledger: damage and fire.
fn mark_places(
    ledger: &mut HazardLedger,
    ctx: &SettlementCtx,
    places: &[PlaceInfo],
    im: &Impact,
    ev: &HazardEvent,
    out: &mut Vec<WorldEffect>,
) {
    let cause = ev.data.cause();
    for p in places {
        let water = flood_depth_at(
            ev,
            WaterSpot::Building(p.home.unwrap_or(p.id)),
            ctx.site,
            ctx.settle_km,
            ctx.dice,
        );
        let lvl = damage_level(ev, p, im, ctx.site, water);
        if lvl > 0 {
            let d = PlaceDamage {
                level: lvl,
                cause,
                day: ev.day,
            };
            let better = ledger.damage.get(&p.id).is_none_or(|o| lvl > o.level);
            if better {
                ledger.damage.insert(p.id, d);
                out.push(WorldEffect::PlaceDamaged {
                    event: ev.id.clone(),
                    place: p.id,
                    damage: d,
                });
            }
        }
        if im.burning.contains(&p.id)
            && !ledger
                .burning
                .get(&p.id)
                .is_some_and(|b| b.burning_at(ev.start))
        {
            // Open ground burns with the front's own fuel and moisture (w2 3.6), a building as timber.
            let (fuel, moisture_pct) = match &ev.data {
                HazardKind::WildfireReach { fuel, moisture, .. } if !p.indoor => (*fuel, *moisture),
                _ => (Fuel::Timber, ledger.evening().fuel_m(Fuel::Timber)),
            };
            let b = BurningPlace {
                fuel,
                moisture_pct,
                day: ev.day,
                until: ev.end(),
            };
            ledger.burning.insert(p.id, b);
            out.push(WorldEffect::PlaceBurning {
                event: ev.id.clone(),
                place: p.id,
                burning: b,
            });
        }
    }
}

/// Harm and fear of an event to the people where they are when it starts, once each. Returns whether it hurt or drove
/// out anybody.
#[allow(clippy::too_many_arguments)]
fn meet(
    ledger: &mut HazardLedger,
    ctx: &SettlementCtx,
    places: &[PlaceInfo],
    im: &Impact,
    stands: Stands<'_>,
    ev: &HazardEvent,
    fresh: bool,
    out: &mut Vec<WorldEffect>,
) -> bool {
    let mut struck = false;
    let mut people = ctx.people.to_vec();
    people.sort_by_key(|p| p.id);
    let done = ledger.applied.entry(ev.id.clone()).or_default().clone();
    for who in people
        .iter()
        .filter(|p| p.alive && !p.in_scene && !done.contains(&p.id))
    {
        let place = match stands(who, ev.start) {
            PersonSpot::In(id) => places.iter().find(|p| p.id == id),
            PersonSpot::Open => None,
            PersonSpot::Away => continue,
        };
        let water = flood_depth_at(
            ev,
            WaterSpot::of(place, who.id),
            ctx.site,
            ctx.settle_km,
            ctx.dice,
        );
        let drowned = drowns(ev, water, ctx.site, ctx.day_min, who.height_m, who.mass_kg);
        let o = harm(
            ev,
            im,
            who.id,
            place,
            drowned,
            who.height_m,
            who.mass_kg,
            ctx.dice,
            ctx.params,
            ctx.site.g_m_s2,
        );
        struck |= o != HarmOutcome::None;
        ledger
            .applied
            .entry(ev.id.clone())
            .or_default()
            .insert(who.id);
        if fresh && !matches!(o, HarmOutcome::Death(_)) {
            let lethality = threat_at(
                ev,
                im,
                place,
                drowned,
                who.height_m,
                who.mass_kg,
                ctx.params,
            );
            if lethality > 0.0 {
                out.push(WorldEffect::Threat {
                    event: ev.id.clone(),
                    person: who.id,
                    lethality,
                });
            }
        }
        effects_of(out, who, place, o, ev, fresh, ledger);
    }
    struck
}

/// Apply one event to the people where they are when it starts (`stands`). `fresh`: it strikes now; an event of a day
/// that is caught up harms as usual but frightens nobody now.
fn apply(
    ledger: &mut HazardLedger,
    ctx: &SettlementCtx,
    stands: Stands<'_>,
    ev: &HazardEvent,
    fresh: bool,
    out: &mut Vec<WorldEffect>,
) {
    let whole = sorted_places(ctx.places);
    match &ev.data {
        HazardKind::Drought { loss, .. } => {
            let factor = drought_price_factor(*loss, ctx.params.grain_elasticity);
            turn_price(ledger, factor, ev.start, out);
            return;
        }
        HazardKind::DroughtEnd { .. } => {
            turn_price(ledger, 1.0, ev.start, out);
            return;
        }
        _ if !meets_people(ev) => {
            out.push(rumour_of(ev, None));
            return;
        }
        HazardKind::Flood { depth_m, onset, .. } => {
            // each day of a flood wets its ground, also one no deeper than the day before
            water_strikes(ledger, ev, &whole, ctx, out);
            let prev = if ledger.flood_day == Some(ev.day - 1) || ledger.flood_day == Some(ev.day) {
                ledger.flood_m
            } else {
                0.0
            };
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
        _ => water_strikes(ledger, ev, &whole, ctx, out),
    }
    let mut places = whole.clone();
    open_ruins(&mut places, ledger, None);
    let im = impact_of(
        ev,
        &places,
        ctx.settle_km,
        ctx.site.g_m_s2,
        ctx.dice,
        ctx.params,
        &ledger.burning,
    );
    let struck_one = matches!(
        ev.data,
        HazardKind::HouseFire { .. } | HazardKind::LightningFire { .. }
    ) || is_slide(&ev.data);
    let rumour = rumour_of(
        ev,
        if struck_one {
            im.hit.first().copied()
        } else {
            None
        },
    );
    // Thunder is weather. It is told only when it struck somebody (after the harm, below).
    let told_if_struck = matches!(ev.data, HazardKind::Thunder { .. });
    if !told_if_struck {
        out.push(rumour.clone());
    }
    for p in &whole {
        if let Some(harm) = ground_harm(ev, p, &im) {
            out.push(WorldEffect::GroundStruck {
                event: ev.id.clone(),
                place: p.id,
                start: ev.start,
                harm,
            });
        }
    }
    mark_places(ledger, ctx, &places, &im, ev, out);
    let struck = meet(ledger, ctx, &places, &im, stands, ev, fresh, out);
    if told_if_struck && struck {
        out.push(rumour);
    }
    // Displacement: the home (or a room of it) lost (`DISPLACE_LEVEL`) on this event's day, wherever the
    // person is, once per person and home. Lighter damage of the home place does not hide a wrecked
    // room. The row of a person keeps the last home they lost: whoever was rehomed since can lose the
    // new one.
    let mut people = ctx.people.to_vec();
    people.sort_by_key(|p| p.id);
    for who in people.iter().filter(|p| p.alive) {
        let Some(home) = who.home else { continue };
        let wrecked = |id: PlaceId| {
            ledger
                .damage
                .get(&id)
                .copied()
                .filter(|d| d.level >= DISPLACE_LEVEL && d.day == ev.day)
        };
        let d = wrecked(home).or_else(|| {
            whole
                .iter()
                .filter(|p| p.is_room_of(home))
                .filter_map(|p| wrecked(p.id))
                .max_by_key(|d| d.level)
        });
        if let Some(d) = d {
            let known = ledger
                .displaced
                .get(&who.id)
                .is_some_and(|x| x.home == Some(home));
            if !known {
                let x = Displaced {
                    day: ev.day,
                    cause: d.cause,
                    home: Some(home),
                };
                ledger.displaced.insert(who.id, x);
                let inside = matches!(stands(who, ev.start), PersonSpot::In(id) if whole.iter().any(|p| p.id == id && p.indoor && p.is_room_of(home)));
                out.push(WorldEffect::Displaced {
                    event: ev.id.clone(),
                    person: who.id,
                    displaced: x,
                    inside,
                });
            }
        }
    }
}

/// Step the settlement up to `day` and apply due consequences to people who stay where
/// `PersonInfo.place` has them (None = in the open).
pub fn daily(ledger: &mut HazardLedger, ctx: &SettlementCtx, day: WorldDay) -> Vec<WorldEffect> {
    daily_at(ledger, ctx, day, &|who, _| {
        who.place.map_or(PersonSpot::Open, PersonSpot::In)
    })
}

/// \[NEW\] `daily` for people who move: each event meets them where `stands` has them at its start
/// (DECISIONS 65).
pub fn daily_at(
    ledger: &mut HazardLedger,
    ctx: &SettlementCtx,
    day: WorldDay,
    stands: Stands<'_>,
) -> Vec<WorldEffect> {
    let day_min = ctx.day_min.max(1);
    let mut out = draw(ledger, ctx, day);
    let (first_min, now) = (day * day_min, (day + 1) * day_min);
    while let Some(e) = next_due(ledger, now - 1) {
        out.extend(strike(ledger, ctx, stands, &e, e.start >= first_min));
    }
    ledger.close_day(day);
    prune(ledger, ctx, day, &mut out);
    out
}

/// \[NEW\] Draws the events of every day not drawn yet up to `day` into the ledger: those of the site, those of the planet
/// schedule at it and the fires of its hearths. Nothing strikes yet. A day is drawn once.
pub fn draw(ledger: &mut HazardLedger, ctx: &SettlementCtx, day: WorldDay) -> Vec<WorldEffect> {
    let mut out = Vec::new();
    let day_min = ctx.day_min.max(1);
    let first = match ledger.drawn() {
        None => day,
        Some(last) if last >= day => return out,
        Some(last) => last + 1,
    };
    let mut evening = ledger.evening().clone();
    let mut start = first;
    if day - first + 1 > ctx.params.catch_up_days {
        start = day - ctx.params.catch_up_days + 1;
        out.push(WorldEffect::Gap {
            from: first,
            to: start - 1,
        });
        // the skipped days may have brought snow
        evening.snow_unseen_mm = None;
    }
    let from = ledger.shocks_done.unwrap_or(i64::MIN);
    for d in start..=day {
        ledger.state = evening.clone();
        let hours = ctx.weather.hours(d);
        let month = ctx.weather.month(d);
        river_day(&mut evening, ctx, &hours, d);
        let mut evs = step_day(
            &mut evening,
            ctx.site,
            ctx.tables,
            &hours,
            &month,
            d,
            day_min,
            ctx.settle_km,
            ctx.dice,
            ctx.params,
        );
        evs.extend(
            ctx.tables
                .planet
                .iter()
                .filter(|e| e.day == d && e.start >= from)
                .map(|e| in_weather(e, &hours, ctx.site.g_m_s2)),
        );
        if hours.is_empty() {
            evening.day = Some(d);
            // a day nobody read may have brought snow
            evening.snow_unseen_mm = None;
        } else {
            let temps: Vec<f64> = hours.rows.iter().map(|h| h.temp_c).collect();
            let day = |h: &HazardHour| {
                we_sky::light::day_elevation_deg(h.sun_elevation_deg, h.second_sun)
            };
            let sun: Vec<f64> = hours.rows.iter().map(day).collect();
            let p = house_fire_p_day(
                ctx.tech,
                &temps,
                dark_awake_hours(&sun),
                cook_hours(day_min),
            );
            evs.extend(house_fires(d, ctx.hearths, p, day_min, ctx.dice));
        }
        for e in evs {
            take(ledger, e, &mut out);
        }
    }
    ledger.ahead = Some(evening);
    ledger.shocks_done = Some(from.max((day + 1) * day_min));
    prune(ledger, ctx, day - 1, &mut out);
    out
}

/// \[NEW\] The day of the river of the site. Where nobody looked at its land before, the year before fills it.
fn river_day(state: &mut HazardState, ctx: &SettlementCtx, hours: &DayHours, day: WorldDay) {
    let Some(river) = &ctx.site.river else { return };
    let day_min = ctx.day_min.max(1);
    let new = state.basin.is_none();
    let mut pass = |(t_c, falls_mm): (f64, f64)| {
        step_river(state, ctx.site, t_c, falls_mm, day_min);
    };
    if new {
        let year = (river.year_days * crate::physics::EARTH_DAY_MIN / day_min as f64).ceil() as i64;
        (day - year..day)
            .filter_map(|d| ctx.weather.upstream(d))
            .for_each(&mut pass);
    }
    if let Some(w) = ctx.weather.upstream(day).or_else(|| hours.heat_and_fall()) {
        pass(w);
    }
}

/// Puts an event into the ledger, once. The felt shocks after a main one are counted, not told one by one.
fn take(ledger: &mut HazardLedger, ev: HazardEvent, out: &mut Vec<WorldEffect>) {
    if ledger.events.iter().any(|x| x.id == ev.id) {
        return;
    }
    match ev.sequence() {
        Some(sequence) => {
            let row = ledger.aftershocks.entry(sequence).or_insert(Aftershocks {
                count: 0,
                last: ev.start,
            });
            row.count += 1;
            row.last = row.last.max(ev.start);
        }
        None => out.push(WorldEffect::Event { event: ev.clone() }),
    }
    ledger.events.push(ev);
}

/// The sequences of aftershocks that have been still for `AFTERSHOCK_REST_MIN` are over.
fn close_sequences(ledger: &mut HazardLedger, now: AbsMinute, out: &mut Vec<WorldEffect>) {
    ledger.aftershocks.retain(|sequence, row| {
        let over = row.last + AFTERSHOCK_REST_MIN <= now;
        if over {
            out.push(WorldEffect::Aftershocks {
                sequence: sequence.clone(),
                count: row.count,
            });
        }
        !over
    });
}

/// Puts away what is over at the end of the day `ended`: struck events out of the window, fires that are out, water that
/// has run off, prices back to normal and sequences at rest.
fn prune(
    ledger: &mut HazardLedger,
    ctx: &SettlementCtx,
    ended: WorldDay,
    out: &mut Vec<WorldEffect>,
) {
    let now = (ended + 1) * ctx.day_min.max(1);
    let keep_from = ended - ctx.params.ledger_days;
    // an event that has not struck yet is never forgotten
    let old = |e: &HazardEvent, done: &BTreeSet<String>| e.day < keep_from && done.contains(&e.id);
    let gone: Vec<String> = ledger
        .events
        .iter()
        .filter(|e| old(e, &ledger.done))
        .map(|e| e.id.clone())
        .collect();
    let done = &ledger.done;
    ledger.events.retain(|e| !old(e, done));
    for g in gone {
        ledger.done.remove(&g);
        ledger.applied.remove(&g);
    }
    // `burning` lists places on fire: a fire that is out by the end of the day is dropped (so a
    // later strike, house fire or front can set the place burning again).
    ledger.burning.retain(|_, b| b.burning_at(now));
    ledger.water.retain(|w| w.until > now);
    // a price that is back to normal is no shock any more
    let back: Vec<Good> = ledger
        .prices
        .iter()
        .filter(|(g, s)| s.factor == 1.0 && price_factor(ledger, **g, now) == 1.0)
        .map(|(g, _)| *g)
        .collect();
    for good in back {
        ledger.prices.remove(&good);
        out.push(WorldEffect::PriceShockEnded { good });
    }
    close_sequences(ledger, now, out);
}

/// \[NEW\] Puts an event that somebody made into the ledger, to strike when its caller says so. Who is `spared` meets it
/// elsewhere and is not hurt again. False = the ledger has it already.
pub fn enter(ledger: &mut HazardLedger, ev: HazardEvent, spared: &BTreeSet<PersonId>) -> bool {
    if ledger.events.iter().any(|x| x.id == ev.id) {
        return false;
    }
    let met = ledger.applied.entry(ev.id.clone()).or_default();
    met.extend(spared.iter().copied());
    ledger.events.push(ev);
    true
}

/// \[NEW\] The earliest event that has not struck yet and starts at `until` or before, by (start, id).
pub fn next_due(ledger: &HazardLedger, until: AbsMinute) -> Option<HazardEvent> {
    ledger
        .events
        .iter()
        .filter(|e| e.start <= until && !ledger.done.contains(&e.id))
        .min_by(|a, b| a.start.cmp(&b.start).then_with(|| a.id.cmp(&b.id)))
        .cloned()
}

/// \[NEW\] The earliest minute after `after` at which a drawn event strikes.
pub fn next_start(ledger: &HazardLedger, after: AbsMinute) -> Option<AbsMinute> {
    ledger
        .events
        .iter()
        .filter(|e| e.start > after && !ledger.done.contains(&e.id))
        .map(|e| e.start)
        .min()
}

/// \[NEW\] Whether an event does something to the people where they stand when it starts.
pub fn meets_people(ev: &HazardEvent) -> bool {
    ev.near
        && !matches!(
            ev.data,
            HazardKind::Drought { .. }
                | HazardKind::DroughtEnd { .. }
                | HazardKind::Wildfire { .. }
                | HazardKind::VolcanoSigns { .. }
        )
}

/// \[NEW\] One event strikes: its places, its people, its news. `fresh`: it strikes now and frightens; an event of a day
/// that is caught up harms as usual but frightens nobody now.
pub fn strike(
    ledger: &mut HazardLedger,
    ctx: &SettlementCtx,
    stands: Stands<'_>,
    ev: &HazardEvent,
    fresh: bool,
) -> Vec<WorldEffect> {
    let mut out = Vec::new();
    apply(ledger, ctx, stands, ev, fresh, &mut out);
    ledger.done.insert(ev.id.clone());
    out
}

/// \[NEW\] An event that struck already meets people it has not met (those a scene gave back; `ctx.people` holds them
/// alone). It damages nothing more and tells nothing.
pub fn strike_late(
    ledger: &mut HazardLedger,
    ctx: &SettlementCtx,
    stands: Stands<'_>,
    ev: &HazardEvent,
    fresh: bool,
) -> Vec<WorldEffect> {
    let mut out = Vec::new();
    if !meets_people(ev) {
        return out;
    }
    let mut places = sorted_places(ctx.places);
    // the rows of the same day may be this event's own
    open_ruins(&mut places, ledger, Some(ev.day));
    let im = impact_of(
        ev,
        &places,
        ctx.settle_km,
        ctx.site.g_m_s2,
        ctx.dice,
        ctx.params,
        &ledger.burning,
    );
    meet(ledger, ctx, &places, &im, stands, ev, fresh, &mut out);
    out
}

/// \[NEW\] Events of a skip strike, in the order of (start, id): what the ledger has already, or what starts before
/// `shocks_done`, does not strike again. Nobody is frightened now by what happened then. `shocks_done` stays as it is, so
/// that a second event of the same minute is not lost; the caller closes its window once with `close_window`.
pub fn settle_events(
    ledger: &mut HazardLedger,
    ctx: &SettlementCtx,
    events: Vec<HazardEvent>,
    stands: Stands<'_>,
) -> Vec<WorldEffect> {
    let mut out = Vec::new();
    let mut events = events;
    events.sort_by(|a, b| a.start.cmp(&b.start).then_with(|| a.id.cmp(&b.id)));
    let Some(last) = events
        .last()
        .map(|e| e.start.div_euclid(ctx.day_min.max(1)))
    else {
        return out;
    };
    let from = ledger.shocks_done.unwrap_or(i64::MIN);
    for ev in events.into_iter().filter(|e| e.start >= from) {
        if ledger.events.iter().any(|x| x.id == ev.id) {
            continue;
        }
        take(ledger, ev.clone(), &mut out);
        out.extend(strike(ledger, ctx, stands, &ev, false));
    }
    prune(ledger, ctx, last, &mut out);
    out
}

/// \[NEW\] The window of a skip is over at ledger minute `now`: every event of the planet schedule before it is done.
pub fn close_window(ledger: &mut HazardLedger, now: AbsMinute) -> Vec<WorldEffect> {
    let mut out = Vec::new();
    ledger.shocks_done = Some(ledger.shocks_done.map_or(now, |m| m.max(now)));
    close_sequences(ledger, now, &mut out);
    out
}

/// Events overlapping [m0, m1): start < m1 && start + dur >= m0.
pub fn events_between(ledger: &HazardLedger, m0: AbsMinute, m1: AbsMinute) -> Vec<&HazardEvent> {
    let mut v: Vec<&HazardEvent> = ledger
        .events
        .iter()
        .filter(|e| e.start < m1 && e.end() >= m0)
        .collect();
    v.sort_by(|a, b| a.start.cmp(&b.start).then(a.id.cmp(&b.id)));
    v
}

pub fn damage_of(ledger: &HazardLedger, place: PlaceId) -> Option<PlaceDamage> {
    ledger.damage.get(&place).copied()
}

/// Places on fire at ledger minute `at` (spec-body-env:SPEC5-02): a row whose fire is already out
/// is not listed, even on the day it ended (before `daily` drops it).
pub fn place_fires(ledger: &HazardLedger, at: AbsMinute) -> BTreeMap<PlaceId, BurningPlace> {
    ledger
        .burning
        .iter()
        .filter(|(_, b)| b.burning_at(at))
        .map(|(p, b)| (*p, *b))
        .collect()
}

/// Whether `place` is on fire at ledger minute `at`.
pub fn burning_at(ledger: &HazardLedger, place: PlaceId, at: AbsMinute) -> bool {
    ledger.burning.get(&place).is_some_and(|b| b.burning_at(at))
}

/// \[NEW\] The deepest water standing at `place` at ledger minute `at`.
pub fn flood_at(ledger: &HazardLedger, place: PlaceId, at: AbsMinute) -> Option<&FloodedPlace> {
    ledger
        .water
        .iter()
        .filter(|w| w.place == place && w.from <= at && at < w.until)
        .max_by(|a, b| a.depth_m.total_cmp(&b.depth_m))
}

/// \[NEW\] The places under water at ledger minute `at`. The rows of two flood days may overlap: the deepest wins.
pub fn floods_now(ledger: &HazardLedger, at: AbsMinute) -> BTreeMap<PlaceId, &FloodedPlace> {
    let mut out: BTreeMap<PlaceId, &FloodedPlace> = BTreeMap::new();
    for w in ledger.water.iter().filter(|w| w.from <= at && at < w.until) {
        let row = out.entry(w.place).or_insert(w);
        if w.depth_m > row.depth_m {
            *row = w;
        }
    }
    out
}

/// Price factor of a good at a ledger minute (1 = no shock open).
pub fn price_factor(ledger: &HazardLedger, good: Good, at: AbsMinute) -> f64 {
    ledger.prices.get(&good).map_or(1.0, |s| {
        let way = (at - s.since) as f64 / (GRAIN_SEASON_DAYS * 1440.0);
        if way >= 1.0 {
            s.factor
        } else {
            s.from + (s.factor - s.from) * way.max(0.0)
        }
    })
}

/// A scene actor exposed to hazards.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct SceneActor {
    pub person: PersonId,
    pub place: Option<PlaceId>,
    pub height_m: f64,
    pub mass_kg: f64,
    pub alive: bool,
    /// \[NEW\] Ledger minute from which the scene answers for him: what struck before it met him in the world.
    pub since: AbsMinute,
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
/// scene place alone every slide hits it, whatever the daily pass drew. `window.0` may lie before the moment played,
/// for events drawn after their moment was resolved; an actor meets only what starts from his `since` on. What the
/// events do to the places is written into `ledger`, the scene's own copy: the world's rows come from its own pass.
pub fn scene_resolve(
    ledger: &mut HazardLedger,
    ctx: &SettlementCtx,
    window: (AbsMinute, AbsMinute),
    actors: &mut [SceneActor],
) -> Vec<SceneHazardEffect> {
    let places = sorted_places(ctx.places);
    let evs: Vec<HazardEvent> = events_between(ledger, window.0, window.1)
        .into_iter()
        .cloned()
        .collect();
    let mut out = Vec::new();
    for ev in evs {
        if !meets_people(&ev) {
            continue;
        }
        // the rows of the same day may be this event's own
        let mut here = places.clone();
        open_ruins(&mut here, ledger, Some(ev.day));
        let im = impact_of(
            &ev,
            &here,
            ctx.settle_km,
            ctx.site.g_m_s2,
            ctx.dice,
            ctx.params,
            &ledger.burning,
        );
        for a in actors.iter_mut().filter(|a| a.alive) {
            let place = a.place.and_then(|id| here.iter().find(|p| p.id == id));
            let water = flood_depth_at(
                &ev,
                WaterSpot::of(place, a.person),
                ctx.site,
                ctx.settle_km,
                ctx.dice,
            );
            let drowned = drowns(&ev, water, ctx.site, ctx.day_min, a.height_m, a.mass_kg);
            a.threat = a.threat.max(threat_at(
                &ev, &im, place, drowned, a.height_m, a.mass_kg, ctx.params,
            ));
            if ev.start < a.since
                || ledger
                    .applied
                    .get(&ev.id)
                    .is_some_and(|s| s.contains(&a.person))
            {
                continue;
            }
            let o = harm(
                &ev,
                &im,
                a.person,
                place,
                drowned,
                a.height_m,
                a.mass_kg,
                ctx.dice,
                ctx.params,
                ctx.site.g_m_s2,
            );
            ledger
                .applied
                .entry(ev.id.clone())
                .or_default()
                .insert(a.person);
            if matches!(o, HarmOutcome::Death(_)) {
                a.alive = false;
            }
            out.push(SceneHazardEffect {
                event: ev.id.clone(),
                person: a.person,
                minute: ev.start,
                outcome: o,
            });
        }
        if ev.start >= window.0 {
            mark_places(ledger, ctx, &here, &im, &ev, &mut Vec::new());
        }
    }
    out
}

#[cfg(test)]
mod threat_tests;
