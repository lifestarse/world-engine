//! What it takes to lay the dead away: the hole, the stones and the carrying, by the size of the body (data/burial.json).
//! Pure functions; who does it and by which custom is not decided here. The rates of digging are those of any pit: the
//! row 'dig_pit' of the elements tables.

use crate::elements;
use serde::Deserialize;
use std::sync::OnceLock;

pub const BURIAL_JSON: &str = include_str!("../data/burial.json");

/// Row of the elements tables with the rates of digging.
const DIG_ROW: &str = "dig_pit";
/// Keys of its factors.
const FROZEN: &str = "frozen_ground";
const MUD: &str = "mud";
const S_PER_H: f64 = 3600.0;

/// burial.json. All its numbers are estimates \[unverified\].
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BurialData {
    /// Length in m of a body of 1 kg; it grows with kg^(1/3).
    pub length_m_kg13: f64,
    pub width_of_length: f64,
    pub height_of_length: f64,
    /// Room left at every side of the body in the hole, m.
    pub side_m: f64,
    /// Earth over the body, m, and the least that is still a grave.
    pub cover_m: f64,
    pub least_cover_m: f64,
    /// Time of filling up, as a share of the time of digging.
    pub refill_share: f64,
    /// Days of work after which people dig no deeper.
    pub most_days: f64,
    /// Frost deeper than this is broken only by the tools of 'breaks_frost', m.
    pub thin_frost_m: f64,
    pub breaks_frost: Vec<String>,
    /// Stones over and around the body, m, the share of the heap that is stone, and its density.
    pub stones_over_m: f64,
    pub stones_solid: f64,
    pub stone_kg_m3: f64,
    /// Stones one takes at a time, kg, and the time of picking up and laying them, s.
    pub load_kg: f64,
    pub lay_load_s: f64,
    /// Speed of who carries nothing, m/s, and the share of it lost under a load of his own mass.
    pub walk_m_s: f64,
    pub load_slows: f64,
    pub bearer_kg: f64,
    /// The most one bearer moves, carrying or dragging, as a share of his own mass.
    pub most_load_of_bearer: f64,
    /// Work of one day, h.
    pub day_h: f64,
    /// How long the dead waits for his kin, h, and for the neighbours, days.
    pub wait_kin_h: f64,
    pub wait_neighbours_d: f64,
}

impl BurialData {
    fn parse(json: &str) -> Result<BurialData, String> {
        let d: BurialData = serde_json::from_str(json).map_err(|e| e.to_string())?;
        d.check()?;
        Ok(d)
    }

    fn check(&self) -> Result<(), String> {
        for (what, x) in [
            ("length_m_kg13", self.length_m_kg13),
            ("width_of_length", self.width_of_length),
            ("height_of_length", self.height_of_length),
            ("cover_m", self.cover_m),
            ("most_days", self.most_days),
            ("stones_over_m", self.stones_over_m),
            ("stones_solid", self.stones_solid),
            ("stone_kg_m3", self.stone_kg_m3),
            ("load_kg", self.load_kg),
            ("walk_m_s", self.walk_m_s),
            ("bearer_kg", self.bearer_kg),
            ("most_load_of_bearer", self.most_load_of_bearer),
            ("day_h", self.day_h),
        ] {
            if !(x.is_finite() && x > 0.0) {
                return Err(format!("{what} is not above 0"));
            }
        }
        for (what, x) in [
            ("side_m", self.side_m),
            ("least_cover_m", self.least_cover_m),
            ("refill_share", self.refill_share),
            ("thin_frost_m", self.thin_frost_m),
            ("lay_load_s", self.lay_load_s),
            ("load_slows", self.load_slows),
            ("wait_kin_h", self.wait_kin_h),
            ("wait_neighbours_d", self.wait_neighbours_d),
        ] {
            if !(x.is_finite() && x >= 0.0) {
                return Err(format!("{what} is below 0"));
            }
        }
        if self.least_cover_m > self.cover_m {
            return Err("least_cover_m is over cover_m".into());
        }
        if self.stones_solid > 1.0 {
            return Err("stones_solid is over 1".into());
        }
        // Who moves the most he can still moves, and so does who carries stones.
        let heaviest = self.most_load_of_bearer.max(self.load_kg / self.bearer_kg);
        if self.load_slows * heaviest >= 1.0 {
            return Err("load_slows: the heaviest load cannot be moved".into());
        }
        let rows = &elements::data().world.work;
        let dig = rows
            .get(DIG_ROW)
            .ok_or_else(|| format!("the elements tables have no {DIG_ROW}"))?;
        for t in &self.breaks_frost {
            if !dig.rate_m3_h.contains_key(t) {
                return Err(format!("breaks_frost: {t} has no rate of digging"));
            }
        }
        Ok(())
    }

    /// Speed under a load, m/s.
    fn speed_m_s(&self, load_kg: f64) -> f64 {
        self.walk_m_s * (1.0 - self.load_slows * load_kg / self.bearer_kg)
    }
}

static DATA: OnceLock<Result<BurialData, String>> = OnceLock::new();

/// The embedded table, checked once.
#[allow(clippy::panic)]
pub fn data() -> &'static BurialData {
    match DATA.get_or_init(|| BurialData::parse(BURIAL_JSON)) {
        Ok(d) => d,
        Err(e) => panic!("the embedded burial table is invalid: {e}"),
    }
}

/// Length, width and height of a lying body of this mass, m.
pub fn body_box(kg: f64) -> [f64; 3] {
    let d = data();
    let length = d.length_m_kg13 * we_core::math::powf(kg.max(0.0), 1.0 / 3.0);
    [
        length,
        length * d.width_of_length,
        length * d.height_of_length,
    ]
}

/// The hole for a body: earth moved, m3, and person-hours of digging and filling up. 'tool' is a key of the rates of
/// digging ("dig_shovel", "hands"), 'frost_m' how deep the ground is frozen. Where the work is more than so many hands do
/// in 'most_days', the hole gets shallower. None: even the shallowest grave is too much, or the frost cannot be broken.
pub fn grave(kg: f64, tool: &str, frost_m: f64, mud: bool, hands: u32) -> Option<(f64, f64)> {
    let d = data();
    let dig = elements::data().world.work.get(DIG_ROW)?;
    let rate = dig.rate_m3_h.get(tool).copied().filter(|r| *r > 0.0)?;
    if !(kg.is_finite() && kg > 0.0) || !frost_m.is_finite() || hands == 0 {
        return None;
    }
    let frost = frost_m.max(0.0);
    if frost > d.thin_frost_m && !d.breaks_frost.iter().any(|t| t == tool) {
        return None;
    }
    let times = |key: &str| dig.mult.get(key).copied().unwrap_or(1.0).max(1.0);
    let hard = times(FROZEN);
    let [length, width, height] = body_box(kg);
    let area = (length + 2.0 * d.side_m) * (width + 2.0 * d.side_m);
    let muddy = if mud { times(MUD) } else { 1.0 };
    // Hours for one metre of depth in ground that is not frozen.
    let per_m = area / rate * muddy * (1.0 + d.refill_share);
    // The depth in metres of soft ground that they manage in the time.
    let soft_m = d.most_days * d.day_h * f64::from(hands) / per_m;
    let reach = if soft_m <= hard * frost {
        soft_m / hard
    } else {
        soft_m - (hard - 1.0) * frost
    };
    let depth = (height + d.cover_m).min(reach);
    if depth < height + d.least_cover_m {
        return None;
    }
    let hours = per_m * (depth + (hard - 1.0) * frost.min(depth));
    Some((area * depth, hours))
}

/// The heap of stones over a body: kg of stones, and person-hours to bring them from 'dist_m' away in loads and lay them.
pub fn cairn(kg: f64, dist_m: f64) -> (f64, f64) {
    let d = data();
    let [length, width, height] = body_box(kg);
    let over = d.stones_over_m;
    let heap = (length + 2.0 * over) * (width + 2.0 * over) * (height + over);
    let stones = (heap - length * width * height) * d.stones_solid * d.stone_kg_m3;
    let loads = (stones / d.load_kg).ceil();
    let dist = dist_m.max(0.0);
    let load_s = dist / d.speed_m_s(d.load_kg) + dist / d.walk_m_s + d.lay_load_s;
    (stones, loads * load_s / S_PER_H)
}

/// Person-hours to bring a body so far, all hands together. None: it is too heavy for so few.
pub fn carry(kg: f64, dist_m: f64, hands: u32) -> Option<f64> {
    let d = data();
    if hands == 0 || !(kg >= 0.0) || !(dist_m >= 0.0) {
        return None;
    }
    let n = f64::from(hands);
    let each = kg / n;
    if each > d.most_load_of_bearer * d.bearer_kg {
        return None;
    }
    Some(n * dist_m / d.speed_m_s(each) / S_PER_H)
}
