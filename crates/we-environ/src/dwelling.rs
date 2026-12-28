//! Dwelling physics (s09 2.7, 3.2; `layout_build.build`): walls, roof, U-values, ceiling and floor heights,
//! room areas, windows, stairs and yard of a home derived from tech era, climate and household.

use crate::consts::{anthro, settlement_area_km2};
use crate::materials;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use we_contracts::genesis::TechTier;
use we_contracts::space::{Climate, Materials};
use we_core::math;
use we_planet::Biome;

/// Heating base temperature, deg C (CIBSE TM41).
pub const HEATING_BASE_C: f64 = 15.5;
/// Inner surface resistance, m2K/W (ISO 6946).
pub const RSI: f64 = 0.13;
/// Outer surface resistance, m2K/W (ISO 6946).
pub const RSE: f64 = 0.04;
/// Shutter board thickness, m.
pub const SHUTTER_BOARD_M: f64 = 0.025;
/// Window-to-floor ratio (IBC 2018 1204.2).
pub const WFR: f64 = 0.08;
/// Smallest habitable room, m2 (IBC 2018 1208.3).
pub const ROOM_MIN_M2: f64 = 7.0;
/// Raised-arm height / stature (Drillis & Contini 1966).
pub const REACH_K: f64 = 1.25;
/// Normal ceiling 2.5 m at the 1.71 m reference stature.
pub const NORM_CEILING_M: f64 = 2.5;
/// Riser and Blondel rule 2R + G = 0.63 m; flight width 1 m; landing 1.2 m.
pub const RISER_M: f64 = 0.17;
pub const BLONDEL_M: f64 = 0.63;
pub const FLIGHT_W_M: f64 = 1.0;
pub const LANDING_M: f64 = 1.2;
/// Slope above which stone is the local material, deg.
pub const STONE_SLOPE_DEG: f64 = 15.0;
/// Coldest-month temperature below which turf is the local material, deg C.
pub const TURF_COLD_C: f64 = -10.0;
/// Mineral wool added to modern walls, m.
pub const MODERN_INSULATION_M: f64 = 0.10;

/// Housing class of a household (s09 2.7).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HousingClass {
    Flat,
    RoomInFlat,
    Dorm,
    House,
    RoomInHouse,
}

impl HousingClass {
    /// In a multi-unit building (flat, room in a flat, dorm).
    pub fn in_building(self) -> bool {
        matches!(self, HousingClass::Flat | HousingClass::RoomInFlat | HousingClass::Dorm)
    }
    /// Shared with owners or neighbours.
    pub fn shared(self) -> bool {
        matches!(self, HousingClass::RoomInFlat | HousingClass::RoomInHouse | HousingClass::Dorm)
    }
}

/// Wall material.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WallMat {
    Log,
    Wattle,
    Adobe,
    Turf,
    Stone,
    Brick,
    Concrete,
}

impl WallMat {
    /// Wall thickness, m: log 0.22, wattle 0.15, adobe 0.40, turf 0.60, stone 0.50, brick 0.38, concrete 0.20.
    pub fn thickness_m(self) -> f64 {
        match self {
            WallMat::Log => 0.22,
            WallMat::Wattle => 0.15,
            WallMat::Adobe => 0.40,
            WallMat::Turf => 0.60,
            WallMat::Stone => 0.50,
            WallMat::Brick => 0.38,
            WallMat::Concrete => 0.20,
        }
    }
    /// Row of the materials table holding lambda (concrete wall: reinforced concrete).
    pub fn lam_row(self) -> &'static str {
        match self {
            WallMat::Log => "log",
            WallMat::Wattle => "wattle",
            WallMat::Adobe => "adobe",
            WallMat::Turf => "turf",
            WallMat::Stone => "stone",
            WallMat::Brick => "brick",
            WallMat::Concrete => "concrete_rc",
        }
    }
    /// Material key of the materials table.
    pub fn key(self) -> &'static str {
        match self {
            WallMat::Log => "log",
            WallMat::Wattle => "wattle",
            WallMat::Adobe => "adobe",
            WallMat::Turf => "turf",
            WallMat::Stone => "stone",
            WallMat::Brick => "brick",
            WallMat::Concrete => "concrete",
        }
    }
    pub fn combustible(self) -> bool {
        matches!(self, WallMat::Log | WallMat::Wattle)
    }
    /// Floor slab, m: concrete 0.22, brick 0.25, stone 0.25, timber (others) 0.25.
    pub fn slab_m(self) -> f64 {
        match self {
            WallMat::Concrete => 0.22,
            _ => 0.25,
        }
    }
}

/// Roof material.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RoofMat {
    Thatch,
    Bark,
    Shingles,
    Tiles,
    Turf,
    Metal,
    Earth,
    Concrete,
}

impl RoofMat {
    /// Minimum pitch, deg: thatch 45, bark 30, shingles 30, tiles 30, turf 25, metal 10, earth 2, concrete 2.
    pub fn pitch_deg(self) -> f64 {
        match self {
            RoofMat::Thatch => 45.0,
            RoofMat::Bark | RoofMat::Shingles | RoofMat::Tiles => 30.0,
            RoofMat::Turf => 25.0,
            RoofMat::Metal => 10.0,
            RoofMat::Earth | RoofMat::Concrete => 2.0,
        }
    }
    pub fn combustible(self) -> bool {
        matches!(self, RoofMat::Thatch | RoofMat::Bark | RoofMat::Shingles)
    }
}

/// Keys of the area table.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AreaKey {
    Room,
    Kitchen,
    Hall,
    Stairs,
    Yard,
    DormRoom,
    DormHall,
}

/// Window cover: glass or an open hole closed by a shutter.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WindowCover {
    Glass,
    Shutter,
}

/// Walls of a build.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Walls {
    pub material: WallMat,
    pub thickness_m: f64,
    pub insulation_m: f64,
    /// Rounded to 3 dp.
    pub u_w_m2k: f64,
    pub u_range: (f64, f64),
    /// False when lambda came from the fallback table.
    pub lam_verified: bool,
    pub combustible: bool,
}

/// Roof of a build.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Roof {
    pub material: RoofMat,
    pub pitch_deg: f64,
    pub combustible: bool,
}

/// One window.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Window {
    pub area_m2: f64,
    pub height_m: f64,
    pub glazed: bool,
    pub cover: WindowCover,
}

/// The built fabric of one dwelling (s09 2.7).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Build {
    pub class: HousingClass,
    pub tech: TechTier,
    pub walls: Walls,
    pub roof: Roof,
    pub ceiling_m: f64,
    /// Ceiling + slab.
    pub floor_m: f64,
    pub glazed: bool,
    pub living_rooms: u32,
    /// Rounded to 0.01; yard None without settlement people.
    pub area_m2: BTreeMap<AreaKey, Option<f64>>,
    /// Windows of Room, Kitchen and DormRoom.
    pub windows: BTreeMap<AreaKey, Window>,
    pub per_person_m2: f64,
    pub residents: u32,
}

impl Build {
    pub fn area(&self, k: AreaKey) -> Option<f64> {
        self.area_m2.get(&k).copied().flatten()
    }
}

/// Climate input of a dwelling (defaults of s09 3.2: t_mean 10, t_cold = t_mean, precip 2 koppen_dry(t), slope 0).
/// The default mean temperature serves callers that only want an example dwelling: `built` refuses a dwelling whose
/// place gives no mean temperature.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct DwellingClimate {
    pub t_mean_c: Option<f64>,
    pub t_cold_c: Option<f64>,
    pub precip_mm: Option<f64>,
    pub biome: Option<Biome>,
    pub slope_deg: Option<f64>,
}

/// Resolved climate numbers.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct ClimateNums {
    pub t: f64,
    pub cold: f64,
    pub p: f64,
    pub biome: Option<Biome>,
    pub slope: f64,
}

impl DwellingClimate {
    /// From the contracts climate (biome key in the planet's snake_case names) and a slope.
    pub fn from_contract(c: &Climate, slope_deg: Option<f64>) -> DwellingClimate {
        DwellingClimate {
            t_mean_c: c.t_mean_c,
            t_cold_c: c.t_cold_c,
            precip_mm: c.precip_mm,
            biome: c.biome.as_ref().and_then(|b| biome_of_key(b.as_str())),
            slope_deg,
        }
    }
    pub fn nums(&self) -> ClimateNums {
        let t = self.t_mean_c.filter(|x| x.is_finite()).unwrap_or(10.0);
        ClimateNums {
            t,
            cold: self.t_cold_c.filter(|x| x.is_finite()).unwrap_or(t),
            p: self.precip_mm.filter(|x| x.is_finite()).unwrap_or(2.0 * koppen_dry_mm(t)),
            biome: self.biome,
            slope: self.slope_deg.filter(|x| x.is_finite()).unwrap_or(0.0),
        }
    }
}

/// Planet biome of a snake_case key ("temperate_forest").
pub fn biome_of_key(k: &str) -> Option<Biome> {
    Biome::ALL.iter().copied().find(|b| serde_json::to_value(b).ok().and_then(|v| v.as_str().map(|s| s == k)).unwrap_or(false))
}

/// Snake_case key of a planet biome.
pub fn biome_key(b: Biome) -> String {
    serde_json::to_value(b).ok().and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default()
}

/// Forest biomes (log is the local material).
pub fn is_forest(b: Option<Biome>) -> bool {
    matches!(
        b,
        Some(Biome::Taiga | Biome::TemperateForest | Biome::TemperateRainforest | Biome::TropicalSeasonalForest | Biome::TropicalRainforest)
    )
}

/// Stony biomes (stone is the local material).
pub fn is_stony(b: Option<Biome>) -> bool {
    matches!(b, Some(Biome::Alpine | Biome::Barren | Biome::IceSheet))
}

/// Output per person of a tech era (society TECHS): 90, 120, 150, 180, 260, 900, 6000.
pub fn tech_output(t: TechTier) -> f64 {
    match t {
        TechTier::Neolithic => 90.0,
        TechTier::Bronze => 120.0,
        TechTier::Iron => 150.0,
        TechTier::Medieval => 180.0,
        TechTier::EarlyModern => 260.0,
        TechTier::Industrial => 900.0,
        TechTier::Modern => 6000.0,
    }
}

/// Koppen 1936 aridity threshold, mm/y: 20 T + 280 (rain year-round).
pub fn koppen_dry_mm(t_mean_c: f64) -> f64 {
    20.0 * t_mean_c + 280.0
}

/// Local natural material: forest Log; dry Adobe; t_cold < -10 Turf; stony biome or slope > 15 Stone; else Wattle.
pub fn local_material(c: &ClimateNums) -> WallMat {
    if is_forest(c.biome) {
        WallMat::Log
    } else if c.p < koppen_dry_mm(c.t) {
        WallMat::Adobe
    } else if c.cold < TURF_COLD_C {
        WallMat::Turf
    } else if is_stony(c.biome) || c.slope > STONE_SLOPE_DEG {
        WallMat::Stone
    } else {
        WallMat::Wattle
    }
}

/// Wall material by class, tech and climate (s09 3.2).
pub fn wall_material(class: HousingClass, tech: TechTier, c: &ClimateNums) -> WallMat {
    let local = local_material(c);
    if tech >= TechTier::Modern {
        return if class.in_building() { WallMat::Concrete } else { WallMat::Brick };
    }
    if tech == TechTier::Industrial {
        return if !class.in_building() && local == WallMat::Log { WallMat::Log } else { WallMat::Brick };
    }
    if class.in_building() && tech >= TechTier::Bronze {
        return if local == WallMat::Stone { WallMat::Stone } else { WallMat::Brick };
    }
    if local == WallMat::Log && tech < TechTier::Bronze {
        return WallMat::Wattle; // a log cabin needs a metal axe
    }
    local
}

/// Roof material by class, tech and climate (s09 3.2).
pub fn roof_material(class: HousingClass, tech: TechTier, c: &ClimateNums) -> RoofMat {
    if tech >= TechTier::Modern {
        return if class.in_building() { RoofMat::Concrete } else { RoofMat::Tiles };
    }
    if tech == TechTier::Industrial {
        return RoofMat::Metal; // galvanised sheet, 1829
    }
    if class.in_building() && tech >= TechTier::Iron {
        return RoofMat::Tiles;
    }
    if c.p < koppen_dry_mm(c.t) {
        return RoofMat::Earth;
    }
    if c.cold < TURF_COLD_C && !is_forest(c.biome) {
        return RoofMat::Turf;
    }
    if is_forest(c.biome) {
        return if tech >= TechTier::Medieval { RoofMat::Shingles } else { RoofMat::Bark };
    }
    RoofMat::Thatch
}

/// Fallback lambda, W/mK, when the table has none: turf 0.4, stone 2.3, concrete_rc 2.3 [unverified].
pub fn lambda_fallback(row: &str) -> Option<f64> {
    match row {
        "turf" => Some(0.4),
        "stone" => Some(2.3),
        "concrete_rc" => Some(2.3),
        _ => None,
    }
}

/// (lo, hi, verified) lambda of a table row, W/mK.
pub fn lambda_w_mk(m: &dyn Materials, row: &str) -> Option<(f64, f64, bool)> {
    match materials::bounds(m, row, "lam") {
        Some((a, b)) => Some((a, b, true)),
        None => lambda_fallback(row).map(|v| (v, v, false)),
    }
}

/// U = 1/(Rsi + d/lambda + d_ins/lambda_ins + Rse), W/m2K (ISO 6946).
pub fn u_of(thickness_m: f64, lam: f64, insulation_m: f64, lam_ins: f64) -> f64 {
    let mut r = RSI + thickness_m / lam + RSE;
    if insulation_m > 0.0 {
        r += insulation_m / lam_ins;
    }
    1.0 / r
}

/// U of a 25 mm board shutter with the mid lambda of "wood" (s09 3.2: 2.8897 W/m2K).
pub fn shutter_u(m: &dyn Materials) -> f64 {
    let lam = materials::mid(m, "wood", "lam").unwrap_or(0.142);
    u_of(SHUTTER_BOARD_M, lam, 0.0, 1.0)
}

/// Glazed iff tech >= early modern.
pub fn glazed(tech: TechTier) -> bool {
    tech >= TechTier::EarlyModern
}

/// Ceiling height, m: round(1.25 h, 2) unglazed in a cold climate, else round((2.5/1.71) h, 2).
pub fn ceiling_m(tech: TechTier, c: &ClimateNums, stature_m: f64) -> f64 {
    let h = if stature_m > 0.0 && stature_m.is_finite() { stature_m } else { anthro::ADULT_HEIGHT_M };
    if !glazed(tech) && c.t < HEATING_BASE_C {
        math::round_to(REACH_K * h, 2)
    } else {
        math::round_to(NORM_CEILING_M / anthro::ADULT_HEIGHT_M * h, 2)
    }
}

/// Living area per person, m2: 8 (output/180)^b, b = ln(40/8)/ln(6000/180) (power law through medieval 8 m2,
/// Dyer 1986 [unverified], and modern 40 m2, Eurostat [unverified]).
pub fn area_per_person_m2(tech: TechTier) -> f64 {
    let b = math::ln(40.0 / 8.0) / math::ln(tech_output(TechTier::Modern) / tech_output(TechTier::Medieval));
    8.0 * math::powf(tech_output(tech) / tech_output(TechTier::Medieval), b)
}

/// Stair-well footprint per storey, m2: two Blondel flights 1 m wide and a 1.2 m landing (stairs_m2(3.0) = 8.0).
pub fn stairs_m2(floor_m: f64) -> f64 {
    let risers = (floor_m / RISER_M).ceil();
    let going = BLONDEL_M - 2.0 * RISER_M;
    math::round_to((risers / 2.0 * going + LANDING_M) * (2.0 * FLIGHT_W_M + 0.1), 2)
}

/// Window area of a room, m2: 8 % of the floor; unglazed in a cold climate scaled by U_wall/SHUTTER_U.
pub fn window_m2(floor_m2: f64, tech: TechTier, c: &ClimateNums, u_wall: f64, shutter_u: f64) -> f64 {
    let a = WFR * floor_m2;
    if glazed(tech) || c.t >= HEATING_BASE_C {
        return math::round_to(a, 2);
    }
    math::round_to(a * (u_wall / shutter_u).min(1.0), 2)
}

fn window(floor_m2: f64, ceiling: f64, tech: TechTier, c: &ClimateNums, u_wall: f64, su: f64) -> Window {
    let a = window_m2(floor_m2, tech, c, u_wall, su);
    let h = if a > 0.0 { math::round_to((ceiling - 0.9).max(0.3).min(math::sqrt(a).max(0.3)), 2) } else { 0.0 };
    let g = glazed(tech);
    Window { area_m2: a, height_m: h, glazed: g, cover: if g { WindowCover::Glass } else { WindowCover::Shutter } }
}

/// Build a dwelling (s09 3.2, `layout_build.build`) with the embedded materials table.
pub fn build_dwelling(class: HousingClass, tech: TechTier, climate: &DwellingClimate, residents: u32, people: Option<u32>, stature_m: f64) -> Build {
    build_dwelling_with(materials::table(), class, tech, climate, residents, people, stature_m)
}

/// Build a dwelling with a given materials table.
pub fn build_dwelling_with(
    m: &dyn Materials,
    class: HousingClass,
    tech: TechTier,
    climate: &DwellingClimate,
    residents: u32,
    people: Option<u32>,
    stature_m: f64,
) -> Build {
    let c = climate.nums();
    let n = residents.max(1);
    let wall = wall_material(class, tech, &c);
    let roof = roof_material(class, tech, &c);
    let ins = if tech >= TechTier::Modern { MODERN_INSULATION_M } else { 0.0 };
    let (lo, hi, verified) = lambda_w_mk(m, wall.lam_row()).unwrap_or((1.0, 1.0, false));
    let (ilo, ihi, _) = lambda_w_mk(m, "mineral_wool").unwrap_or((0.04, 0.04, false));
    let d = wall.thickness_m();
    let u = u_of(d, 0.5 * (lo + hi), ins, 0.5 * (ilo + ihi));
    let u_a = u_of(d, lo, ins, ilo);
    let u_b = u_of(d, hi, ins, ihi);
    let u_range = (math::round_to(u_a.min(u_b), 3), math::round_to(u_a.max(u_b), 3));
    let ceil = ceiling_m(tech, &c, stature_m);
    let floor_m = math::round_to(ceil + wall.slab_m(), 2);
    let app = area_per_person_m2(tech);
    let shared = class.shared();
    let nf = f64::from(n);
    let n_all = if shared { nf + 1.0 } else { nf };
    let total = (app * n_all).max(ROOM_MIN_M2);
    let kitchen = 0.25 * total;
    let hall = 0.10 * total;
    let living = total - kitchen - hall;
    let rooms: u32 = if shared { 1 } else { ((living / ROOM_MIN_M2).floor() as u32).min(n).max(1) };
    let room = if shared { ((app * nf).max(ROOM_MIN_M2) * 0.65).max(ROOM_MIN_M2) } else { (living / f64::from(rooms)).max(ROOM_MIN_M2) };
    let lot = people.filter(|p| *p > 0).map(|p| settlement_area_km2(f64::from(p)) * 1e6 * nf / f64::from(p));
    let foot = total + 2.0 * math::sqrt(total) * d;
    let r2 = |x: f64| math::round_to(x, 2);
    let mut area = BTreeMap::new();
    area.insert(AreaKey::Room, Some(r2(room)));
    area.insert(AreaKey::Kitchen, Some(r2(kitchen)));
    area.insert(AreaKey::Hall, Some(r2(hall)));
    area.insert(AreaKey::Stairs, Some(stairs_m2(floor_m)));
    area.insert(AreaKey::DormRoom, Some(r2((app * nf).max(ROOM_MIN_M2))));
    area.insert(AreaKey::DormHall, Some(r2(hall)));
    area.insert(AreaKey::Yard, lot.map(|l| r2((l - foot).max(ROOM_MIN_M2))));
    let su = shutter_u(m);
    let u_r = math::round_to(u, 3);
    let mut windows = BTreeMap::new();
    for k in [AreaKey::Room, AreaKey::Kitchen, AreaKey::DormRoom] {
        let a = area.get(&k).copied().flatten().unwrap_or(0.0);
        windows.insert(k, window(a, ceil, tech, &c, u, su));
    }
    Build {
        class,
        tech,
        walls: Walls { material: wall, thickness_m: d, insulation_m: ins, u_w_m2k: u_r, u_range, lam_verified: verified, combustible: wall.combustible() },
        roof: Roof { material: roof, pitch_deg: roof.pitch_deg(), combustible: roof.combustible() },
        ceiling_m: ceil,
        floor_m,
        glazed: glazed(tech),
        living_rooms: rooms,
        area_m2: area,
        windows,
        per_person_m2: math::round_to(app, 2),
        residents: n,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temperate_forest() -> DwellingClimate {
        DwellingClimate { t_mean_c: Some(5.0), t_cold_c: Some(-8.0), precip_mm: Some(600.0), biome: Some(Biome::TemperateForest), slope_deg: None }
    }

    #[test]
    fn modern_flat_worked_example() {
        let b = build_dwelling(HousingClass::Flat, TechTier::Modern, &DwellingClimate::default(), 1, Some(20_000), 1.71);
        assert_eq!(b.walls.material, WallMat::Concrete);
        assert!((b.walls.u_w_m2k - 0.33).abs() < 0.015, "U {}", b.walls.u_w_m2k);
        assert_eq!(b.ceiling_m, 2.5);
        assert_eq!(b.floor_m, 2.72);
        assert_eq!(b.area(AreaKey::Room), Some(26.0));
        assert_eq!(b.area(AreaKey::Kitchen), Some(10.0));
        assert_eq!(b.area(AreaKey::Hall), Some(4.0));
        assert_eq!(b.area(AreaKey::Stairs), Some(7.39));
        let yard = b.area(AreaKey::Yard).unwrap();
        assert!((yard - 982.56).abs() < 1.0, "yard {yard}");
        let w = &b.windows[&AreaKey::Room];
        assert_eq!(w.area_m2, 2.08);
        assert_eq!(w.height_m, 1.44);
        assert_eq!(w.cover, WindowCover::Glass);
    }

    #[test]
    fn medieval_house_worked_example() {
        let b = build_dwelling(HousingClass::House, TechTier::Medieval, &temperate_forest(), 5, Some(500), 1.71);
        assert_eq!(b.walls.material, WallMat::Log);
        assert!((b.walls.u_w_m2k - 0.582).abs() < 0.002, "U {}", b.walls.u_w_m2k);
        assert!((b.walls.u_range.0 - 0.422).abs() < 0.002 && (b.walls.u_range.1 - 0.732).abs() < 0.002, "{:?}", b.walls.u_range);
        assert_eq!(b.roof.material, RoofMat::Shingles);
        assert_eq!(b.roof.pitch_deg, 30.0);
        assert_eq!(b.ceiling_m, 2.14);
        assert_eq!(b.floor_m, 2.39);
        assert_eq!(b.living_rooms, 3);
        assert_eq!(b.area(AreaKey::Room), Some(8.67));
        assert_eq!(b.area(AreaKey::Kitchen), Some(10.0));
        assert_eq!(b.area(AreaKey::Hall), Some(4.0));
        assert_eq!(b.windows[&AreaKey::Room].area_m2, 0.14);
        assert_eq!(b.windows[&AreaKey::Room].cover, WindowCover::Shutter);
    }

    #[test]
    fn small_formulas() {
        assert_eq!(stairs_m2(3.0), 8.0);
        assert!((area_per_person_m2(TechTier::Medieval) - 8.0).abs() < 1e-12);
        assert!((area_per_person_m2(TechTier::Modern) - 40.0).abs() < 1e-9);
        let want = [5.82, 6.64, 7.36, 8.0, 9.47, 16.75, 40.0];
        for (t, w) in TechTier::ALL.iter().zip(want) {
            assert!((area_per_person_m2(*t) - w).abs() < 0.01, "{t:?}");
        }
        assert!((shutter_u(materials::table()) - 2.8897).abs() < 1e-3, "{}", shutter_u(materials::table()));
        // unglazed cold room window = 0.08 floor U/SHUTTER_U
        let c = DwellingClimate { t_mean_c: Some(0.0), ..Default::default() }.nums();
        let su = shutter_u(materials::table());
        assert_eq!(window_m2(10.0, TechTier::Iron, &c, 1.0, su), math::round_to(0.8 * 1.0 / su, 2));
        assert_eq!(biome_of_key("temperate_forest"), Some(Biome::TemperateForest));
        assert_eq!(biome_key(Biome::IceSheet), "ice_sheet");
    }

    #[test]
    fn material_rules() {
        let dry = DwellingClimate { t_mean_c: Some(20.0), precip_mm: Some(200.0), ..Default::default() }.nums();
        assert_eq!(local_material(&dry), WallMat::Adobe);
        assert_eq!(roof_material(HousingClass::House, TechTier::Iron, &dry), RoofMat::Earth);
        let forest = temperate_forest().nums();
        assert_eq!(wall_material(HousingClass::House, TechTier::Neolithic, &forest), WallMat::Wattle);
        assert_eq!(roof_material(HousingClass::House, TechTier::Iron, &forest), RoofMat::Bark);
        assert_eq!(wall_material(HousingClass::Flat, TechTier::Iron, &forest), WallMat::Brick);
        assert_eq!(wall_material(HousingClass::House, TechTier::Industrial, &forest), WallMat::Log);
        assert_eq!(roof_material(HousingClass::House, TechTier::Industrial, &forest), RoofMat::Metal);
        let cold = DwellingClimate { t_mean_c: Some(-5.0), t_cold_c: Some(-20.0), precip_mm: Some(800.0), ..Default::default() }.nums();
        assert_eq!(local_material(&cold), WallMat::Turf);
        let steep = DwellingClimate { slope_deg: Some(20.0), ..Default::default() }.nums();
        assert_eq!(local_material(&steep), WallMat::Stone);
        let b = build_dwelling(HousingClass::House, TechTier::Iron, &DwellingClimate::default(), 2, None, 1.71);
        assert_eq!(b.area(AreaKey::Yard), None);
        let d = build_dwelling(HousingClass::Dorm, TechTier::Modern, &DwellingClimate::default(), 3, Some(5000), 1.71);
        assert_eq!(d.living_rooms, 1);
        assert!(d.area(AreaKey::DormRoom).unwrap() >= ROOM_MIN_M2);
    }
}
