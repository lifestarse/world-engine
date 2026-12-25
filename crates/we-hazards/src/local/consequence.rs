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
use crate::physics::quake::{COLLAPSE_LETHALITY, INJURED_PER_DEATH};
use crate::physics::sky::{drown_share, strike_area_km2, wind_collapse_fragility, wind_collapse_legacy, Fuel, ROOF_COLLECT_KM2, STRIKE_DEATH};
use crate::physics::G0;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use we_checks::combat::{grade, injury_ratio, pick_part, wound_bleed_ml_min, BLUNT_TRANSFER};
use we_checks::{Body, DamageKind, DiceSource};
use we_contracts::effect::WoundSpec;
use we_contracts::genesis::TechTier;
use we_contracts::scales::{PlaceKind, WoundKind};
use we_core::id::{PersonId, PlaceId};
use we_core::math::{powf, PI};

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
    /// no-relight rule). None in old saves: burning until the ledger forgets the day.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until: Option<AbsMinute>,
}

impl BurningPlace {
    /// Whether the fire still burns at ledger minute `m`.
    pub fn burning_at(&self, m: AbsMinute) -> bool {
        self.until.is_none_or(|u| m <= u)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Displaced {
    pub day: WorldDay,
    pub cause: HazardCause,
    pub home: PlaceId,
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
    Wound { event: String, person: PersonId, wound: WoundSpec },
    Death { event: String, person: PersonId, cause: DeathCause },
    Displaced { event: String, person: PersonId, displaced: Displaced },
    /// A person ran from a burning place. `displaced` is Some only when that place is their own home
    /// (or a room of it); a flight from any other place leaves the home as it was.
    Fled { event: String, person: PersonId, displaced: Option<Displaced> },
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

/// Grain price factor of a drought loss: (1 - min(.95, loss))^(1/eps).
pub fn drought_price_factor(loss: f64, elasticity: f64) -> f64 {
    let e = if elasticity < 0.0 && elasticity.is_finite() { elasticity } else { -0.3 };
    powf(1.0 - loss.clamp(0.0, MAX_PRICE_LOSS), 1.0 / e)
}

/// Deterministic place-level effects of one event.
#[derive(Clone, Debug, Default)]
struct Impact {
    hit: BTreeSet<PlaceId>,
    collapsed: BTreeSet<PlaceId>,
    burning: BTreeSet<PlaceId>,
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

fn collapse_share_of(ev: &HazardEvent, params: &HazardParams) -> f64 {
    match &ev.data {
        HazardKind::Quake { collapse, .. } | HazardKind::Eruption { collapse, .. } => *collapse,
        HazardKind::Storm { level, gust_ms, .. } => match params.wind {
            WindFragility::Legacy => wind_collapse_legacy(*level),
            WindFragility::Lognormal => wind_collapse_fragility(*gust_ms),
        },
        _ => 0.0,
    }
}

/// \[NEW\] (s10 9.4 calibration) The place a lightning roof strike lands on, if any. The day's
/// roll (`step_day`) is for a strike on any roof of the settlement disc (`settle_km`), while the
/// graph holds only the modelled buildings (indoor places grouped by `home`). Building `i` of
/// the sorted buildings is hit when `u01(eid,"place",0)` falls in `[i q, (i + 1) q)` with
/// `q = min(ROOF_COLLECT_KM2 / disc, 1 / n)`; a uniform above `n q` lands on an unmodelled roof.
/// So a modelled building burns at `flash * ROOF_COLLECT_KM2 * LCC_SHARE` whatever the disc, and
/// a disc no larger than its modelled buildings keeps the old pick over the indoor places.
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

fn impact_of(ev: &HazardEvent, places: &[PlaceInfo], settle_km: f64, dice: &DiceSource, params: &HazardParams, burning_now: &BTreeMap<PlaceId, BurningPlace>) -> Impact {
    let mut im = Impact::default();
    match &ev.data {
        HazardKind::Landslide { n, .. } | HazardKind::Mudflow { n, .. } | HazardKind::Avalanche { n, .. } => im.hit = pick_places(ev, places, *n, dice),
        HazardKind::LightningFire { .. } => im.hit = roof_strike(ev, places, settle_km, dice),
        HazardKind::HouseFire { place } => {
            im.hit.insert(*place);
        }
        _ => {}
    }
    let slide = matches!(ev.data, HazardKind::Landslide { .. } | HazardKind::Mudflow { .. } | HazardKind::Avalanche { .. });
    let share = collapse_share_of(ev, params);
    for p in places.iter().filter(|p| p.indoor) {
        let c = if slide { im.hit.contains(&p.id) } else { share > 0.0 && u01(dice, (ev.id.as_str(), p.id, "col")) < share };
        if c {
            im.collapsed.insert(p.id);
        }
    }
    match &ev.data {
        HazardKind::LightningFire { .. } | HazardKind::HouseFire { .. } => im.burning = im.hit.clone(),
        HazardKind::WildfireReach { bldg_p, .. } => {
            for p in places {
                let burns = if p.indoor { u01(dice, (ev.id.as_str(), p.id, "ember")) < *bldg_p } else { p.ground_burns };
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
    WoundSpec { part: Some(part), kind: WoundKind::Crush, severity: CRUSH_SEVERITY, bleed_ml_min: wound_bleed_ml_min(CRUSH_SEVERITY, DamageKind::Blunt, part), dirty_water: false }
}

/// [NEW] Knock-down fall from centre-of-mass height onto wood (indoors) or soil (outdoors).
fn fall_wound(dice: &DiceSource, eid: &str, who: PersonId, body: &Body, indoor: bool) -> Option<WoundSpec> {
    let part = pick_part(body, part_roll(dice, eid, who));
    let energy = body.mass_kg * G0 * COM_PER_HEIGHT * body.height_m * BLUNT_TRANSFER;
    let density = if indoor { FLOOR_WOOD } else { FLOOR_SOIL };
    let sev = grade(injury_ratio(energy, part, DamageKind::Blunt, density, body.mass_kg)).min(FALL_MAX_SEVERITY);
    (sev > 0).then(|| WoundSpec { part: Some(part), kind: WoundKind::Blunt, severity: sev, bleed_ml_min: wound_bleed_ml_min(sev, DamageKind::Blunt, part), dirty_water: false })
}

/// Harm of one event to one person.
#[allow(clippy::too_many_arguments)]
fn harm(ev: &HazardEvent, im: &Impact, who: PersonId, place: Option<&PlaceInfo>, height_m: f64, mass_kg: f64, dice: &DiceSource, params: &HazardParams) -> HarmOutcome {
    let Some(body) = body_of(height_m, mass_kg) else { return HarmOutcome::None };
    let eid = ev.id.as_str();
    let u = u01(dice, (eid, who, "harm"));
    let indoor = place.is_some_and(|p| p.indoor);
    let pid = place.map(|p| p.id);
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
        HazardKind::Eruption { pyro: true, .. } => HarmOutcome::Death(DeathCause::PyroclasticFlow),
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
                HarmOutcome::Wounds(vec![WoundSpec { part: None, kind: WoundKind::Burn, severity: STRIKE_BURN_SEVERITY, bleed_ml_min: 0.0, dirty_water: false }])
            }
        }
        HazardKind::WildfireReach { .. } if pid.is_some_and(|p| im.burning.contains(&p)) => HarmOutcome::Fled,
        _ => HarmOutcome::None,
    }
}

/// Expected lethality of an event for a person (fear intensity in scenes). Outdoor slides use the
/// same `params.burial_death` as the harm roll (s10 3.10).
pub fn expected_lethality(ev: &HazardEvent, indoor: bool, collapsed: bool, height_m: f64, params: &HazardParams) -> f64 {
    if collapsed {
        return COLLAPSE_LETHALITY;
    }
    match &ev.data {
        HazardKind::Tsunami { death, .. } => *death,
        HazardKind::Eruption { death, collapse, .. } => (death + COLLAPSE_LETHALITY * collapse).min(1.0),
        HazardKind::Quake { collapse, .. } if indoor => COLLAPSE_LETHALITY * collapse,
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

fn effects_of(out: &mut Vec<WorldEffect>, eid: &str, who: &PersonInfo, place: Option<&PlaceInfo>, o: HarmOutcome, ev: &HazardEvent, ledger: &mut HazardLedger) {
    match o {
        HarmOutcome::None => {}
        HarmOutcome::Wounds(ws) => {
            for w in ws {
                out.push(WorldEffect::Wound { event: eid.into(), person: who.id, wound: w });
            }
        }
        HarmOutcome::Death(c) => out.push(WorldEffect::Death { event: eid.into(), person: who.id, cause: c }),
        HarmOutcome::Fled => {
            let displaced = who
                .home
                .filter(|h| place.is_some_and(|p| p.is_room_of(*h)))
                .map(|home| Displaced { day: ev.day, cause: ev.data.cause(), home });
            // The flight from the home is told once; a flight from elsewhere once per event.
            let told = displaced.is_some_and(|d| ledger.fled.insert(who.id, d).is_some());
            if !told {
                out.push(WorldEffect::Fled { event: eid.into(), person: who.id, displaced });
            }
        }
    }
}

/// Apply one due event.
fn apply(ledger: &mut HazardLedger, ctx: &SettlementCtx, ev: &HazardEvent, out: &mut Vec<WorldEffect>) {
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
    out.push(WorldEffect::Rumour { event: eid.clone(), cause, strength: strength_of(&ev.data) });
    let places = sorted_places(ctx.places);
    let im = impact_of(ev, &places, ctx.settle_km, ctx.dice, ctx.params, &ledger.burning);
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
            let b = BurningPlace { fuel, area_m2: None, moisture_pct, day: ev.day, until: Some(ev.end()) };
            ledger.burning.insert(p.id, b);
            out.push(WorldEffect::PlaceBurning { event: eid.clone(), place: p.id, burning: b });
        }
    }
    let mut people = ctx.people.to_vec();
    people.sort_by_key(|p| p.id);
    let done = ledger.applied.entry(eid.clone()).or_default().clone();
    for who in people.iter().filter(|p| p.alive && !p.in_scene && !done.contains(&p.id)) {
        let place = who.place.and_then(|id| places.iter().find(|p| p.id == id));
        let o = harm(ev, &im, who.id, place, who.height_m, who.mass_kg, ctx.dice, ctx.params);
        ledger.applied.entry(eid.clone()).or_default().insert(who.id);
        effects_of(out, &eid, who, place, o, ev, ledger);
    }
    // Displacement: the home (or a room of it) damaged to level >= 3 on this event's day, wherever
    // the person is. Lighter damage of the home place does not hide a wrecked room.
    for who in people.iter().filter(|p| p.alive) {
        let Some(home) = who.home else { continue };
        let wrecked = |id: PlaceId| ledger.damage.get(&id).copied().filter(|d| d.level >= 3 && d.day == ev.day);
        let d = wrecked(home).or_else(|| places.iter().filter(|p| p.is_room_of(home)).filter_map(|p| wrecked(p.id)).max_by_key(|d| d.level));
        if let Some(d) = d {
            if !ledger.displaced.contains_key(&who.id) {
                let x = Displaced { day: ev.day, cause: d.cause, home };
                ledger.displaced.insert(who.id, x);
                out.push(WorldEffect::Displaced { event: eid.clone(), person: who.id, displaced: x });
            }
        }
    }
}

/// Step the settlement up to `day` and apply due consequences.
pub fn daily(ledger: &mut HazardLedger, ctx: &SettlementCtx, day: WorldDay) -> Vec<WorldEffect> {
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
        apply(ledger, ctx, &e, &mut out);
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
    // later strike, house fire or front can set the place burning again), and an old-save row
    // without an end is kept until the ledger forgets its day.
    ledger.burning.retain(|_, b| b.day >= keep_from && b.burning_at(now));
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

pub fn place_fires(ledger: &HazardLedger) -> BTreeMap<PlaceId, BurningPlace> {
    ledger.burning.clone()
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
    /// Highest expected lethality seen in the window (output; fear intensity).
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
pub fn scene_resolve(ledger: &mut HazardLedger, ctx: &SettlementCtx, window: (AbsMinute, AbsMinute), actors: &mut [SceneActor]) -> Vec<SceneHazardEffect> {
    let places = sorted_places(ctx.places);
    let evs: Vec<HazardEvent> = events_between(ledger, window.0, window.1).into_iter().cloned().collect();
    let mut out = Vec::new();
    for ev in evs {
        if !ev.near || matches!(ev.data, HazardKind::Drought { .. } | HazardKind::DroughtEnd { .. } | HazardKind::Wildfire { .. } | HazardKind::VolcanoSigns { .. }) {
            continue;
        }
        let im = impact_of(&ev, &places, ctx.settle_km, ctx.dice, ctx.params, &ledger.burning);
        for a in actors.iter_mut().filter(|a| a.alive) {
            let place = a.place.and_then(|id| places.iter().find(|p| p.id == id));
            let collapsed = a.place.is_some_and(|p| im.collapsed.contains(&p));
            a.threat = a.threat.max(expected_lethality(&ev, place.is_some_and(|p| p.indoor), collapsed, a.height_m, ctx.params));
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
